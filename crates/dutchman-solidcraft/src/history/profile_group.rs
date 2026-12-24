//! A profile that picks closed regions from several coplanar sketches.
//!
//! SolidCraft extrudes the profiles of one sketch, so the picked loops are copied into one
//! sketch on the shared plane, and the extrude takes exactly those loops. The picks come from
//! the typed design layer, which states each pick's sketch; the model-history row of such a
//! feature keeps only a native profile.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::sketch::{cross, dot, p2, synthesized, unit, Mapped, COINCIDENT};
use super::Context;

/// Most loops one grouped profile copies.
const MAX_LOOPS: usize = 256;

/// How parallel two sketch normals must be (as a cosine) to share a plane.
const SAME_PLANE: f64 = 1.0 - 1e-9;

/// A move of points from one sketch's coordinates into another's.
struct Move {
    from: Mapped,
    into: Mapped,
}

impl Move {
    fn point(&self, at: [f64; 2]) -> [f64; 2] {
        let world = self.from.world(at);
        let rel = std::array::from_fn(|i| {
            world.get(i).copied().unwrap_or(0.0) - self.into.origin.get(i).copied().unwrap_or(0.0)
        });
        [dot(rel, self.into.x_dir), dot(rel, self.into.y_dir)]
    }

    /// How far the sketch's x axis turns when moved into the target's.
    fn turn(&self) -> f64 {
        dot(self.from.x_dir, self.into.y_dir).atan2(dot(self.from.x_dir, self.into.x_dir))
    }

    fn is_identity(&self) -> bool {
        self.turn().abs() <= 1e-12
            && self
                .point([0.0, 0.0])
                .iter()
                .all(|offset| offset.abs() <= COINCIDENT * 1e-3)
    }

    fn uv(&self, value: Option<&Value>) -> Option<Value> {
        let [u, v] = self.point(p2(value)?);
        Some(json!({"u": u, "v": v}))
    }

    /// `geometry` as drawn in the target sketch.
    fn geometry(&self, geometry: &Value) -> Result<Value, String> {
        if self.is_identity() {
            return Ok(geometry.clone());
        }
        let mut out = geometry.clone();
        let missing = || "a grouped profile curve has no position".to_owned();
        let kind = geometry.get("kind").and_then(Value::as_str);
        let Some(fields) = out.as_object_mut() else {
            return Err(missing());
        };
        match kind {
            Some("line") => {
                for key in ["start", "end"] {
                    fields.insert(
                        key.to_owned(),
                        self.uv(geometry.get(key)).ok_or_else(missing)?,
                    );
                }
            }
            Some("circle" | "arc") => {
                fields.insert(
                    "center".to_owned(),
                    self.uv(geometry.get("center")).ok_or_else(missing)?,
                );
                if kind == Some("arc") {
                    for key in ["start_angle", "end_angle"] {
                        let angle = geometry
                            .get(key)
                            .and_then(Value::as_f64)
                            .ok_or_else(missing)?;
                        fields.insert(key.to_owned(), json!(angle + self.turn()));
                    }
                }
            }
            other => {
                return Err(format!(
                "a profile group over sketches with different axes is not mapped yet for {} curves",
                other.unwrap_or("unknown")
            ))
            }
        }
        Ok(out)
    }
}

/// One picked region: its sketch, and the ring of its outer boundary and of each hole.
struct Region {
    sketch: String,
    outer: Vec<String>,
    holes: Vec<Vec<String>>,
}

fn ring(value: Option<&Value>) -> Result<Vec<String>, String> {
    let uses = value
        .and_then(Value::as_array)
        .filter(|uses| !uses.is_empty() && uses.len() <= 2000)
        .ok_or("a grouped profile region has an empty boundary")?;
    uses.iter()
        .map(|used| {
            if used
                .get("fragment")
                .is_some_and(|fragment| !fragment.is_null())
            {
                return Err(
                    "a grouped profile region cut out of a larger loop is not mapped yet"
                        .to_owned(),
                );
            }
            used.get("entity")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| "a grouped profile boundary names no curve".to_owned())
        })
        .collect()
}

/// The regions the typed design record of `feature` picks, when it picks only whole-loop
/// regions of two or more sketches.
fn picked(feature: &Value, ctx: &Context) -> Result<Option<Vec<Region>>, String> {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return Ok(None);
    };
    let mut records = ctx
        .design
        .get("features")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.get("id").and_then(Value::as_str) == Some(id));
    let Some(record) = records.next() else {
        return Ok(None);
    };
    if records.next().is_some() {
        return Ok(None);
    }
    let Some(picks) = record
        .pointer("/definition/operation/value/profile/picks")
        .filter(|picks| picks.get("kind").and_then(Value::as_str) == Some("named"))
        .and_then(|picks| picks.get("value"))
        .and_then(Value::as_array)
    else {
        return Ok(None);
    };
    let mut targets = Vec::new();
    for pick in picks {
        let target = pick.get("target");
        if target.and_then(|t| t.get("kind")).and_then(Value::as_str) != Some("sketch_region") {
            return Ok(None);
        }
        let value = target.and_then(|t| t.get("value"));
        let (Some(sketch), Some(region)) = (
            value.and_then(|v| v.get("sketch")).and_then(Value::as_str),
            value.and_then(|v| v.get("region")),
        ) else {
            return Ok(None);
        };
        targets.push((sketch, region));
    }
    let sketches: BTreeSet<&str> = targets.iter().map(|(sketch, _)| *sketch).collect();
    // Regions of one sketch are no group, whatever their boundaries are.
    if sketches.len() < 2 {
        return Ok(None);
    }
    let mut regions = Vec::new();
    for (sketch, region) in targets {
        let holes = region
            .get("holes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|hole| ring(Some(hole)))
            .collect::<Result<Vec<_>, _>>()?;
        regions.push(Region {
            sketch: sketch.to_owned(),
            outer: ring(region.get("outer"))?,
            holes,
        });
    }
    Ok(Some(regions))
}

/// The one sketch holding the loops that the grouped profile of `feature` picks, and its
/// profile selection; `None` when the feature does not pick regions of several sketches.
pub(super) fn map(feature: &Value, ctx: &mut Context) -> Result<Option<(String, Value)>, String> {
    let Some(regions) = picked(feature, ctx)? else {
        return Ok(None);
    };
    if regions.len() > MAX_LOOPS {
        return Err("its profile group exceeds the loop limit".to_owned());
    }
    let first = regions
        .first()
        .and_then(|region| ctx.sketches.get(&region.sketch))
        .cloned()
        .ok_or("its sketch is not an earlier mapped sketch")?;
    let normal = unit(first.normal).ok_or("its profile plane has no normal")?;
    let x = unit(first.x_dir).ok_or("its profile plane has no axis")?;
    let y = unit(cross(normal, x)).ok_or("its profile plane axes are parallel")?;
    let mut entities = Vec::new();
    let mut seen = BTreeSet::new();
    for region in &regions {
        let mapped = ctx
            .sketches
            .get(&region.sketch)
            .cloned()
            .ok_or("its sketch is not an earlier mapped sketch")?;
        let offset = [0, 1, 2].map(|i| {
            mapped.origin.get(i).copied().unwrap_or(0.0)
                - first.origin.get(i).copied().unwrap_or(0.0)
        });
        if dot(mapped.normal, normal) < SAME_PLANE || dot(offset, normal).abs() > COINCIDENT {
            return Err(
                "its profile group spans sketches that do not lie on one plane; this is not mapped yet"
                    .to_owned(),
            );
        }
        let shift = Move {
            from: mapped,
            into: first.clone(),
        };
        for id in region.outer.iter().chain(region.holes.iter().flatten()) {
            if !seen.insert(id.clone()) {
                continue;
            }
            let row = ctx
                .row("sketch_entities", id)
                .filter(|row| row.get("sketch").and_then(Value::as_str) == Some(&region.sketch))
                .ok_or("its profile group uses a missing sketch curve")?;
            let geometry = shift.geometry(
                row.get("geometry")
                    .ok_or("its profile curve has no geometry")?,
            )?;
            entities.push(json!({"id": id, "construction": false, "geometry": geometry}));
        }
    }
    let id = ctx.id();
    let (feature, mapped) = synthesized(id, "Profile group", (first.origin, x, y), &entities)?;
    let mut whole = Vec::with_capacity(regions.len());
    for region in &regions {
        let boundaries = mapped.boundaries(
            std::iter::once(region.outer.clone())
                .chain(region.holes.iter().cloned())
                .collect(),
        )?;
        let mut rings = boundaries.into_iter();
        let outer = rings.next().ok_or("its profile region has no boundary")?;
        whole.push(json!({
            "outer": super::profile::canonical_loop(outer, &mapped),
            "holes": rings
                .map(|hole| super::profile::canonical_loop(hole, &mapped))
                .collect::<Vec<_>>(),
        }));
    }
    let selection =
        super::profile::sorted_whole(json!({"type": "whole_boundaries", "profiles": whole}))?;
    let key = format!("profile-group-{id}");
    ctx.extra.push(feature);
    ctx.sketches.insert(key.clone(), mapped);
    Ok(Some((key, selection)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::super::sketch::V3;
    use super::*;

    fn circle(id: &str, sketch: &str, at: [f64; 2]) -> Value {
        json!({"id": id, "sketch": sketch, "construction": false,
            "geometry": {"kind": "circle", "center": {"u": at[0], "v": at[1]}, "radius": 1.0}})
    }

    fn pick(sketch: &str, entity: &str) -> Value {
        json!({"target": {"kind": "sketch_region", "value": {
            "sketch": sketch, "region": {"outer": [{"entity": entity}], "holes": []}}}})
    }

    fn design(picks: Vec<Value>) -> Value {
        json!({"features": [{"id": "f", "definition": {"operation": {"kind": "extrude",
            "value": {"profile": {"at": {"kind": "input"},
                "picks": {"kind": "named", "value": picks}}}}}}]})
    }

    fn model() -> Value {
        json!({"sketch_entities": [
            circle("a", "s1", [1.0, 2.0]),
            circle("b", "s2", [5.0, 2.0]),
        ]})
    }

    fn put(ctx: &mut Context, id: u64, name: &str, frame: (V3, V3, V3), rows: &[Value]) {
        let (_, mapped) = synthesized(id, name, frame, rows).unwrap();
        ctx.sketches.insert(name.to_owned(), mapped);
    }

    const O: [f64; 3] = [0.0, 0.0, 0.0];
    const X: [f64; 3] = [1.0, 0.0, 0.0];
    const Y: [f64; 3] = [0.0, 1.0, 0.0];

    fn run(
        second: (V3, V3, V3),
        picks: Vec<Value>,
    ) -> (Result<Option<(String, Value)>, String>, usize) {
        let model = model();
        let design = design(picks);
        let mut ctx = Context::testing(&model);
        ctx.design = &design;
        let rows = model["sketch_entities"].as_array().unwrap().clone();
        put(&mut ctx, 1, "s1", (O, X, Y), &rows[..1]);
        put(&mut ctx, 2, "s2", second, &rows[1..]);
        let found = map(&json!({"id": "f"}), &mut ctx);
        (found, ctx.extra.len())
    }

    #[test]
    fn regions_of_two_coplanar_sketches_become_one_sketch_with_both_loops() {
        let (found, extras) = run((O, X, Y), vec![pick("s1", "a"), pick("s2", "b")]);
        let (key, selection) = found.unwrap().unwrap();
        assert!(key.starts_with("profile-group-"));
        assert_eq!(extras, 1);
        assert_eq!(selection["type"], "whole_boundaries");
        assert_eq!(selection["profiles"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_sketch_on_a_shifted_and_turned_frame_is_drawn_in_the_first_frame() {
        // The second sketch's x axis is the first one's y axis, origin at (10, 0).
        let (found, _) = run(
            ([10.0, 0.0, 0.0], Y, [-1.0, 0.0, 0.0]),
            vec![pick("s1", "a"), pick("s2", "b")],
        );
        assert!(found.unwrap().is_some());
        let at = Move {
            from: synthesized(2, "s2", ([10.0, 0.0, 0.0], Y, [-1.0, 0.0, 0.0]), &[])
                .unwrap()
                .1,
            into: synthesized(1, "s1", (O, X, Y), &[]).unwrap().1,
        };
        let [u, v] = at.point([5.0, 2.0]);
        assert!(
            (u - 8.0).abs() < 1e-12 && (v - 5.0).abs() < 1e-12,
            "{u} {v}"
        );
        assert!(!at.is_identity());
    }

    #[test]
    fn sketches_on_different_planes_are_refused() {
        let (found, _) = run(
            ([0.0, 0.0, 3.0], X, Y),
            vec![pick("s1", "a"), pick("s2", "b")],
        );
        assert!(found.unwrap_err().contains("one plane"));
    }

    #[test]
    fn picks_of_one_sketch_are_left_to_the_ordinary_mapping() {
        let mut cut = pick("s1", "a");
        cut["target"]["value"]["region"]["outer"][0]["fragment"] = json!({"from": 0, "to": 1});
        for picks in [vec![pick("s1", "a")], vec![pick("s1", "a"), cut]] {
            let (found, extras) = run((O, X, Y), picks);
            assert!(found.unwrap().is_none());
            assert_eq!(extras, 0);
        }
    }

    #[test]
    fn a_region_cut_out_of_a_loop_is_refused() {
        let mut cut = pick("s2", "b");
        cut["target"]["value"]["region"]["outer"][0]["fragment"] = json!({"from": 0, "to": 1});
        let (found, _) = run((O, X, Y), vec![pick("s1", "a"), cut]);
        assert!(found.unwrap_err().contains("cut out"));
    }

    #[test]
    fn a_pick_that_is_not_a_region_leaves_the_feature_alone() {
        let other = json!({"target": {"kind": "native", "value": {}}});
        let (found, _) = run((O, X, Y), vec![pick("s1", "a"), other]);
        assert!(found.unwrap().is_none());
    }
}
