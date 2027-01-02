//! Lofts, as SolidCraft loft features.
//!
//! A loft through sketch profiles maps when SolidCraft builds the same shape from it: open,
//! with no degree limit, through two to fifty sections (several may be profiles of one
//! sketch), guided by at most two rails of sketch curves or one-curve whole sketches (not by
//! a centerline). A ruled loft maps through two sections without rails, where SolidCraft's loft
//! is ruled too. A surface loft becomes a SolidCraft surface loft (walls only, a new surface
//! body). A first or last section of a solid loft that is a point (a position or a vertex)
//! becomes a sketch holding that point, written just before the loft, since SolidCraft takes a
//! loft's point end as a sketch point. Edge and face simplification after the loft changes no
//! shape and is left to SolidCraft.

use serde_json::{json, Value};

use super::extrude::{body_names, operation};
use super::profile::{profile, profile_count};
use super::sketch::v3;
use super::sketch::{Mapped, Shape};
use super::sweep::curves;
use super::{name, Context};

/// Why a loft through an open section is refused: SolidCraft lofts closed profiles only.
const OPEN_SECTION: &str =
    "its loft section is an open curve chain; lofts through open curves are not \
    supported yet";

/// Why a loft over a spline written as exact pieces is refused: a loft runs its surface
/// through each section's edges, so more edges would make another surface (and can stall
/// SolidCraft), even though each piece is exact.
const SPLIT: &str = "lofts through a spline written as exact pieces are not mapped yet: the \
pieces would change the lofted surface";

/// Why a loft section that takes several of a sketch's loops is refused: the source's loft can
/// fill the outer loop where the loops read as a ring, so neither reading is proven.
const SEVERAL_LOOPS: &str = "a loft section that takes several loops of its sketch is not mapped \
yet: whether the inner loops are holes in the lofted shape is not known";

/// Why a loft through sections of several holes each needs a recorded body: SolidCraft pairs the
/// holes of its sections by their places, and the source does not say how it pairs them.
const PAIRING: &str = "a loft through sections with several holes each is not mapped without a \
recorded body: which hole goes with which is not known";

/// How many holes the regions of a section have together.
fn holes(section: &Value) -> usize {
    let regions = section
        .pointer("/value/regions")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    regions
        .iter()
        .filter_map(|region| {
            region
                .get("holes")
                .or_else(|| region.get("hole_boundaries"))
        })
        .filter_map(Value::as_array)
        .map(Vec::len)
        .sum()
}

/// How many of its sketch's loops a section selects, when it selects whole loops by kind
/// (the whole sketch, or a list of its profiles). Other selections name their regions.
fn loops_selected(section: &Value, ctx: &Context) -> usize {
    let section = super::profile::planar(section);
    let value = section.get("value");
    match section.get("kind").and_then(Value::as_str) {
        Some("sketch") => value.and_then(Value::as_str).map_or(0, |sketch| {
            // Other consumers' region picks need not list every whole-sketch
            // loop. Complete line rings can add a refusal, not a new selection.
            let entities = super::profile::sketch_entities(ctx, sketch);
            let recovered = super::infer::line_rings::recover(&entities)
                .and_then(|row| row.get("profiles").and_then(Value::as_array).map(Vec::len))
                .unwrap_or(0);
            profile_count(ctx, sketch).max(recovered)
        }),
        Some("sketch_profiles") => value
            .and_then(|value| value.get("profiles"))
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        _ => 0,
    }
}

/// Whether `sketch` carries a spline split into exact pieces, among the curves `ids` when given.
fn split_spline(sketch: &Mapped, ids: Option<&[&str]>) -> bool {
    sketch.shapes.values().any(|shape| match shape {
        Shape::Curve(curve) if !curve.pieces.is_empty() => ids.is_none_or(|ids| {
            curve
                .pieces
                .iter()
                .any(|piece| ids.contains(&piece.id.as_str()))
        }),
        _ => false,
    })
}

/// Maps a loft feature whose operation is `definition`, appending any apex sketches
/// to `preceding` only once the complete loft has mapped.
pub(crate) fn map(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
    preceding: &mut Vec<Value>,
) -> Result<Value, String> {
    let guidance = definition.get("guidance").unwrap_or(&Value::Null);
    let guides = match guidance.get("kind").and_then(Value::as_str) {
        None => &[][..],
        Some("guides") => guidance
            .get("value")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice),
        Some("centerline") => return Err("lofts along a centerline are not mapped yet".to_owned()),
        Some(_) => return Err("its guidance is malformed".to_owned()),
    };
    if guides.len() > 2 {
        return Err("lofts along more than two guide rails are not mapped yet".to_owned());
    }
    let rails = guides
        .iter()
        .map(|guide| {
            curves(Some(guide), ctx, "guide rail")
                .map(|(sketch, curves)| json!({"sketch": sketch, "curves": curves}))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for rail in &rails {
        let feature = rail.get("sketch").and_then(Value::as_u64);
        let ids: Vec<&str> = rail
            .get("curves")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if ctx
            .sketches
            .values()
            .filter(|mapped| Some(mapped.feature) == feature)
            .any(|mapped| split_spline(mapped, Some(&ids)))
        {
            return Err(SPLIT.to_owned());
        }
    }
    let flag = |key: &str, default: bool| {
        definition
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    };
    if flag("closed", false) {
        return Err("closed lofts are not mapped yet".to_owned());
    }
    let surface = !flag("solid", true);
    let ruled = flag("ruled", false);
    if definition.get("max_degree").is_some_and(|d| !d.is_null()) {
        return Err("lofts with a degree limit are not mapped yet".to_owned());
    }

    let sources = definition
        .get("sections")
        .and_then(Value::as_array)
        .ok_or("its sections are malformed")?;
    if !(2..=50).contains(&sources.len()) {
        return Err("a loft needs between two and fifty sections".to_owned());
    }
    // SolidCraft rules a loft between two sections and runs one smooth surface through
    // three or more, so a ruled loft is the same shape only through two, without rails.
    if ruled && sources.len() > 2 {
        return Err("ruled lofts through more than two sections are not mapped yet".to_owned());
    }
    if ruled && !rails.is_empty() {
        return Err("ruled lofts along guide rails are not mapped yet".to_owned());
    }
    let mut sections = Vec::with_capacity(sources.len());
    let mut apex_sketches = Vec::new();
    // Keep CADIR section order, including when it opposes sketch creation order.
    // Do not sort by sketch id: correspondence along the loft depends on this order.
    for (index, section) in sources.iter().enumerate() {
        let section = section
            .get("value")
            .ok_or("its loft section has no value")?;
        if matches!(
            section.get("kind").and_then(Value::as_str),
            Some("point" | "native_point" | "vertex")
        ) {
            if surface {
                return Err("surface lofts to a point are not mapped yet".to_owned());
            }
            if index != 0 && index + 1 != sources.len() {
                return Err("lofts with an interior point section are not mapped yet".to_owned());
            }
            let position = match section.get("kind").and_then(Value::as_str) {
                Some("point") => v3(section.get("value")),
                Some("vertex") => section
                    .get("value")
                    .and_then(Value::as_str)
                    .and_then(|id| ctx.row("vertices", id))
                    .and_then(|vertex| vertex.get("point"))
                    .and_then(Value::as_str)
                    .and_then(|id| ctx.row("points", id))
                    .and_then(|point| v3(point.get("position"))),
                _ => {
                    return Err(
                        "lofts that close to an unresolved point are not mapped yet".to_owned()
                    )
                }
            }
            .ok_or("a loft point section has no resolved position")?;
            let id = ctx.id();
            let apex_name = ctx.unique_name(
                &json!({"name": format!("Loft apex {id}")}),
                preceding.iter(),
            );
            apex_sketches.push(json!({
                "id": id,
                "name": apex_name,
                "type": "sketch",
                "suppressed": false,
                "plane": {"type": "custom", "plane": {
                    "origin": position,
                    "x_dir": [1.0, 0.0, 0.0],
                    "y_dir": [0.0, 1.0, 0.0],
                }},
                "sketch": {
                    "points": [{"id": "origin", "pos": [0.0, 0.0], "fixed": true}],
                    "curves": [],
                    "constraints": [],
                },
            }));
            sections.push(json!({"sketch": id, "point": "origin", "profiles": {"type": "all"}}));
            continue;
        }
        if loops_selected(section, ctx) > 1 {
            return Err(SEVERAL_LOOPS.to_owned());
        }
        // A section of open curves (a surface loft through arcs, say) is no profile, and
        // SolidCraft's loft takes closed profiles only.
        if super::profile::open_chains(Some(section), ctx)?.is_some() {
            return Err(OPEN_SECTION.to_owned());
        }
        // A face of the model as it was earlier is a section through the sketch of its
        // boundary; the replay proves that face exists, and which side the sketch faces
        // does not change the lofted shape.
        let reference = super::profile::planar(section);
        if reference.get("kind").and_then(Value::as_str) == Some("native") {
            return Err("its loft section is a native profile: cadmpeg has not supplied a resolved boundary or point; this profile is not supported yet".to_owned());
        }
        // SolidCraft lofts a section with its holes, and says so where the sections' holes do not
        // match in number. Its surface loft has walls around the outline only.
        let holes = holes(reference);
        if holes > 0 && surface {
            return Err("surface lofts through regions with holes are not mapped yet".to_owned());
        }
        if holes > 1
            && super::captured_centers(feature, ctx).is_none()
            && super::infer::measured_result(feature, ctx).is_none()
        {
            return Err(PAIRING.to_owned());
        }
        let (sketch_id, profiles) =
            if reference.get("kind").and_then(Value::as_str) == Some("historical_faces") {
                super::face_profile::map(
                    feature,
                    reference.get("value").unwrap_or(&Value::Null),
                    ctx,
                    Some(index),
                )?
            } else {
                profile(Some(section), ctx)?
            };
        let sketch = ctx
            .sketches
            .get(&sketch_id)
            .ok_or("a section's sketch is not an earlier mapped sketch")?;
        if split_spline(sketch, None) {
            return Err(SPLIT.to_owned());
        }
        if reference.get("kind").and_then(Value::as_str) == Some("sketch_entities")
            && profiles
                .get("loops")
                .and_then(Value::as_array)
                .is_some_and(|loops| loops.len() > 1)
        {
            return Err(SEVERAL_LOOPS.to_owned());
        }
        sections.push(json!({"sketch": sketch.feature, "profiles": profiles}));
    }
    // A surface loft is a sheet of its own; SolidCraft makes it a new surface body.
    let operation = if surface {
        "new_body"
    } else {
        operation(definition.get("op"))?
    };
    let targets = definition
        .get("targets")
        .map(|selection| {
            if !crate::VersionGate::ScopedBodies.supported(ctx.target_version) {
                return Err("its loft targets need a newer SolidCraft; choose a newer target to keep this feature editable".to_owned());
            }
            super::modify::body_names(feature, selection, ctx)
                .map_err(|reason| format!("its loft target bodies could not be mapped: {reason}"))
        })
        .transpose()?;
    let body_names = body_names(feature, ctx, operation);

    let id = ctx.id();
    ctx.builds = true;
    let mut out = json!({
        "id": id,
        "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("Loft{id}")),
        "type": if surface { "surface_loft" } else { "loft" },
        "suppressed": false,
        "sections": sections,
        "operation": operation,
    });
    if let Some(fields) = out.as_object_mut() {
        if surface {
            fields.remove("operation");
        }
        if !rails.is_empty() {
            fields.insert("rails".to_owned(), json!(rails));
        }
        if let Some(names) = body_names {
            fields.insert("body_names".to_owned(), json!(names));
        }
        if let Some(targets) = targets {
            fields.insert("targets".to_owned(), json!(targets));
        }
    }
    ctx.native_loft_replay_required |= definition.get("native_option_names").is_some();
    preceding.extend(apex_sketches);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{json, Value};

    use super::super::sketch::{Curve, Mapped, Shape};
    use super::Context;

    fn curve(id: &str, pieces: Vec<Curve>) -> Curve {
        Curve {
            pieces,
            index: 0,
            id: id.to_owned(),
            kind: "spline",
            start: None,
            end: None,
            center: None,
        }
    }

    fn sketch(shapes: Vec<(&str, Curve)>) -> Mapped {
        Mapped {
            feature: 7,
            normal: [0.0, 0.0, 1.0],
            origin: [0.0; 3],
            x_dir: [1.0, 0.0, 0.0],
            y_dir: [0.0, 1.0, 0.0],
            point_displacement: 0.0,
            points: Vec::new(),
            shapes: shapes
                .into_iter()
                .map(|(id, c)| (id.to_owned(), Shape::Curve(c)))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    /// A sketch of rectangles, each a profile of its own: name, lower and upper corner.
    fn rect_sketch(
        sketch_id: &str,
        feature_id: u64,
        z: f64,
        rects: &[(&str, [f64; 2], [f64; 2])],
    ) -> (Value, Vec<Value>, Mapped) {
        let mut profiles = Vec::new();
        let mut entities = Vec::new();
        let mut shapes = BTreeMap::new();
        let mut curve_num = 1u64;
        for (prefix, lo, hi) in rects {
            let pts = [
                [lo[0], lo[1]],
                [hi[0], lo[1]],
                [hi[0], hi[1]],
                [lo[0], hi[1]],
            ];
            let mut members = Vec::new();
            for i in 0..4 {
                let a = pts[i];
                let b = pts[(i + 1) % 4];
                let eid = format!("{sketch_id}:{prefix}-{i}");
                let cid = format!("l{curve_num}");
                curve_num += 1;
                entities.push(json!({
                    "id": eid,
                    "sketch": sketch_id,
                    "geometry": {"kind": "line", "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}
                }));
                members.push(json!({"entity": eid, "reversed": false}));
                shapes.insert(
                    eid,
                    Shape::Curve(Curve {
                        pieces: Vec::new(),
                        index: (curve_num - 2) as usize,
                        id: cid,
                        kind: "line",
                        start: Some(0),
                        end: Some(1),
                        center: None,
                    }),
                );
            }
            profiles.push(Value::Array(members));
        }
        let row = json!({
            "id": sketch_id,
            "placement": {"frame": {
                "origin": {"x": 0.0, "y": 0.0, "z": z},
                "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
                "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0},
            }},
            "profiles": profiles,
        });
        let mapped = Mapped {
            feature: feature_id,
            normal: [0.0, 0.0, 1.0],
            origin: [0.0, 0.0, z],
            x_dir: [1.0, 0.0, 0.0],
            y_dir: [0.0, 1.0, 0.0],
            point_displacement: 0.0,
            points: Vec::new(),
            shapes,
        };
        (row, entities, mapped)
    }

    #[test]
    fn a_section_keeps_its_holes_and_several_need_a_recorded_body() {
        let outline = ("o", [-15.0, -10.0], [15.0, 10.0]);
        let hole = |name, x: f64| (name, [x - 2.0, -2.0], [x + 2.0, 2.0]);
        let rects = [outline, hole("i", -6.0), hole("j", 6.0)];
        let (s1, mut entities, m1) = rect_sketch("s1", 1, 0.0, &rects);
        let (s2, more, m2) = rect_sketch("s2", 2, 25.0, &rects);
        entities.extend(more);
        let model = json!({"sketches": [s1, s2], "sketch_entities": entities});
        let run = |holes: &[u64], solid: bool| {
            let mut ctx = Context::new(&model);
            ctx.sketches.insert("s1".to_owned(), m1.clone());
            ctx.sketches.insert("s2".to_owned(), m2.clone());
            ctx.next_id = 3;
            let feature = json!({"id": "f", "name": "Loft"});
            let section = |sketch: &str| {
                json!({"kind": "profile", "value": {"kind": "sketch_regions", "value": {"sketch": sketch,
                    "regions": [{"kind": "loops", "outer": 0, "holes": holes}]}}})
            };
            let definition = json!({"solid": solid, "op": "new_body",
                "sections": [section("s1"), section("s2")]});
            super::map(&feature, &definition, &mut ctx, &mut Vec::new())
        };
        let ring = run(&[1], true).unwrap();
        for section in ring["sections"].as_array().unwrap() {
            assert_eq!(section["profiles"]["type"], "whole_boundaries");
            assert_eq!(
                section["profiles"]["profiles"][0]["holes"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
        }
        assert!(run(&[1], false).unwrap_err().contains("surface"));
        assert!(run(&[1, 2], true).unwrap_err().contains("which hole"));
    }

    #[test]
    fn whole_sections_count_loops_missing_from_the_profile_table() {
        let mut entities = Vec::new();
        for offset in [0.0, 3.0] {
            let points = [
                [offset, 0.0],
                [offset + 1.0, 0.0],
                [offset + 1.0, 1.0],
                [offset, 1.0],
            ];
            for i in 0..4 {
                let a = points[i];
                let b = points[(i + 1) % 4];
                entities.push(
                    json!({"id":format!("line-{offset}-{i}"),"sketch":"s","geometry":{
                    "kind":"line","start":{"u":a[0],"v":a[1]},"end":{"u":b[0],"v":b[1]}}}),
                );
            }
        }
        let mut model = json!({"sketches":[{"id":"s","profiles":[[]]}],"sketch_entities":entities});
        let whole = json!({"kind":"sketch","value":"s"});
        let single = json!({"kind":"sketch_profiles","value":{"sketch":"s","profiles":[0]}});
        assert_eq!(
            super::loops_selected(&whole, &super::Context::new(&model)),
            2
        );
        assert_eq!(
            super::loops_selected(&single, &super::Context::new(&model)),
            1
        );
        model["sketch_entities"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"open","sketch":"s",
            "geometry":{"kind":"line","start":{"u":10.0,"v":0.0},"end":{"u":11.0,"v":0.0}}}));
        assert_eq!(
            super::loops_selected(&whole, &super::Context::new(&model)),
            1
        );
        model["sketch_entities"][8]["construction"] = json!(true);
        assert_eq!(
            super::loops_selected(&whole, &super::Context::new(&model)),
            2
        );
    }

    #[test]
    fn a_loft_section_or_rail_through_a_split_spline_is_found() {
        let split = curve("s1", vec![curve("s1", vec![]), curve("s2", vec![])]);
        let mapped = sketch(vec![("whole", split), ("line", curve("l1", vec![]))]);
        assert!(super::split_spline(&mapped, None));
        assert!(super::split_spline(&mapped, Some(&["s2"])));
        assert!(!super::split_spline(&mapped, Some(&["l1"])));
        let plain = sketch(vec![("one", curve("s1", vec![]))]);
        assert!(!super::split_spline(&plain, None));
    }
}
