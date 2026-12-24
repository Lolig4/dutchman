//! The regions of a design's own sketch that a recorded body shows an extrude used.
//!
//! A source can name an extrude's sketch and leave out which of its regions it took. The outline
//! read from the recorded body tells: where each of its edges runs along curves of that sketch,
//! the extrude is written on the sketch itself, so its dimensions keep driving the feature. The
//! replay's comparison with the recorded body decides, as for every other candidate.

use serde_json::{json, Value};

use super::crossing::Piece;
use super::region_points;
use super::sketch::{dot, Mapped, P2, V3};
use super::Context;

/// The field of a candidate feature that names the sketch and the regions found on it.
const FIELD: &str = "profile_on_source";

/// How far (mm) a recorded edge lies from the sketch curve that made it.
const REACH: f64 = crate::tolerances::FACE_POSITION_MM;

/// A curve in model space.
enum Drawn {
    Line(V3, V3),
    Circle(V3, f64),
    /// Center, ends in counter-clockwise order seen along the normal, and that normal.
    Arc(V3, V3, V3, V3),
}

fn near(a: V3, b: V3) -> bool {
    let mut b = b.into_iter();
    let d = a.map(|a| a - b.next().unwrap_or(0.0));
    dot(d, d) <= REACH * REACH
}

impl Drawn {
    fn read(row: &Value, on: &Mapped) -> Option<Self> {
        let at = |key: &str| {
            let index = usize::try_from(row.get(key)?.as_u64()?).ok()?;
            Some(on.world(on.points.get(index)?.1))
        };
        Some(match row.get("type")?.as_str()? {
            "line" => Self::Line(at("a")?, at("b")?),
            "circle" => Self::Circle(at("c")?, row.get("r")?.as_f64()?),
            "arc" => Self::Arc(at("c")?, at("a")?, at("b")?, on.normal),
            _ => return None,
        })
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Line(a, b), Self::Line(c, d)) => {
                near(*a, *c) && near(*b, *d) || near(*a, *d) && near(*b, *c)
            }
            (Self::Circle(a, r), Self::Circle(b, s)) => near(*a, *b) && (r - s).abs() <= REACH,
            (Self::Arc(c, a, b, n), Self::Arc(d, e, f, m)) => {
                let ends = if dot(*n, *m) > 0.0 { (e, f) } else { (f, e) };
                near(*c, *d) && near(*a, *ends.0) && near(*b, *ends.1)
            }
            _ => false,
        }
    }
}

/// The solid curves of the written sketch `row`, by id.
fn solid<'r>(row: &'r Value, on: &Mapped) -> Option<Vec<(&'r str, Option<Drawn>)>> {
    row.pointer("/sketch/curves")?
        .as_array()?
        .iter()
        .filter(|curve| curve.get("construction").and_then(Value::as_bool) != Some(true))
        .map(|curve| Some((curve.get("id")?.as_str()?, Drawn::read(curve, on))))
        .collect()
}

/// The regions of a sketch an outline covers, and its curves that bound them.
struct Found {
    profiles: Value,
    bounds: Vec<String>,
    copy: bool,
}

/// `reading`, an extrude whose profile is read from its recorded body, written on the regions of
/// `sketch` instead: on the sketch as it is, then on a copy in which only the curves of those
/// regions bound any. Regions are named by their curves where each edge of the outline is a whole
/// curve of the sketch, since those follow it when it changes, and after that by points inside
/// them. Empty when an edge of the outline runs along no curve of the sketch.
pub(super) fn candidates(
    feature: &Value,
    reading: &Value,
    sketch: &str,
    ctx: &Context,
    written: &[Value],
) -> Vec<Value> {
    found(reading, sketch, ctx, written)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|found| {
            let mut candidate = feature.clone();
            candidate.as_object_mut()?.insert(
                FIELD.to_owned(),
                json!({"sketch": sketch, "profiles": found.profiles, "bounds": found.bounds,
                    "copy": found.copy}),
            );
            Some(candidate)
        })
        .collect()
}

fn found(reading: &Value, sketch: &str, ctx: &Context, written: &[Value]) -> Option<Vec<Found>> {
    let into = ctx.sketches.get(sketch)?;
    let row = written
        .iter()
        .find(|row| row.get("id").and_then(Value::as_u64) == Some(into.feature))?;
    let mut trial = ctx.clone();
    let (key, selection) =
        super::recovered_profile::map(reading, super::operation(reading), &mut trial).ok()?;
    let outline = (trial.extra.last()?, trial.sketches.get(&key)?);
    let mut found = Vec::new();
    if let Some(profiles) = regions(&selection, outline, (row, into)) {
        let bounds = bounds(&profiles);
        found.extend([false, true].map(|copy| Found {
            profiles: profiles.clone(),
            bounds: bounds.clone(),
            copy,
        }));
    }
    found.extend(by_points(&selection, outline, (row, into)).unwrap_or_default());
    Some(found)
}

/// The curves that bound the regions of `profiles`.
fn bounds(profiles: &Value) -> Vec<String> {
    let rows = profiles.get("profiles").and_then(Value::as_array);
    rows.into_iter()
        .flatten()
        .flat_map(|profile| {
            let holes = profile.get("holes").and_then(Value::as_array);
            profile
                .get("outer")
                .into_iter()
                .chain(holes.into_iter().flatten())
        })
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|id| Some(id.as_str()?.to_owned()))
        .collect()
}

/// The curve in the plane of `on`.
fn piece(curve: &Drawn, on: &Mapped) -> Piece {
    let local = |at: V3| -> P2 {
        let mut origin = on.origin.into_iter();
        let d = at.map(|at| at - origin.next().unwrap_or(0.0));
        [dot(d, on.x_dir), dot(d, on.y_dir)]
    };
    let angle = |[cu, cv]: P2, [u, v]: P2| (v - cv).atan2(u - cu);
    match *curve {
        Drawn::Line(a, b) => Piece::Line(local(a), local(b)),
        Drawn::Circle(c, r) => Piece::Arc(local(c), r, 0.0, std::f64::consts::TAU),
        Drawn::Arc(c, a, b, normal) => {
            let (a, b) = if dot(normal, on.normal) > 0.0 {
                (a, b)
            } else {
                (b, a)
            };
            let (c, a, b) = (local(c), local(a), local(b));
            let start = angle(c, a);
            Piece::Arc(
                c,
                (a[0] - c[0]).hypot(a[1] - c[1]),
                start,
                (angle(c, b) - start).rem_euclid(std::f64::consts::TAU),
            )
        }
    }
}

/// The regions `selection` picks on the sketch `outline`, named by points on `source`.
fn by_points(
    selection: &Value,
    outline: (&Value, &Mapped),
    source: (&Value, &Mapped),
) -> Option<Vec<Found>> {
    let picked = match selection.get("type")?.as_str()? {
        "all" => None,
        "whole_boundaries" => Some(bounds(selection)),
        _ => return None,
    };
    let across = super::sketch::cross(outline.1.normal, source.1.normal);
    if dot(across, across).sqrt() > crate::tolerances::FACE_DIRECTION {
        return None;
    }
    let edges = solid(outline.0, outline.1)?
        .into_iter()
        .filter(|(id, _)| {
            picked
                .as_ref()
                .is_none_or(|picked| picked.iter().any(|other| other == id))
        })
        .map(|(_, edge)| {
            let edge = edge?;
            // The two sketches lie in one plane.
            let on = match edge {
                Drawn::Line(a, ..) | Drawn::Circle(a, _) | Drawn::Arc(a, ..) => a,
            };
            let mut origin = source.1.origin.into_iter();
            let off = on.map(|on| on - origin.next().unwrap_or(0.0));
            (dot(off, source.1.normal).abs() <= REACH).then(|| piece(&edge, source.1))
        })
        .collect::<Option<Vec<_>>>()?;
    let curves = solid(source.0, source.1)?;
    // A curve of another kind divides regions in a way not followed here.
    let all_followed = curves.iter().all(|(_, curve)| curve.is_some());
    let (ids, pieces): (Vec<&str>, Vec<Piece>) = curves
        .iter()
        .filter_map(|(id, curve)| Some((*id, piece(curve.as_ref()?, source.1))))
        .unzip();
    let used = region_points::under(&edges, &pieces)?;
    let bounds: Vec<String> = used
        .iter()
        .filter_map(|index| Some((*ids.get(*index)?).to_owned()))
        .collect();
    let bounding: Vec<Piece> = used
        .iter()
        .filter_map(|index| pieces.get(*index).copied())
        .collect();
    let named = |curves: &[Piece], copy: bool| {
        Some(Found {
            profiles: json!({"type": "points",
                "points": region_points::inside_of(&edges, curves)?}),
            bounds: bounds.clone(),
            copy,
        })
    };
    Some(
        all_followed
            .then(|| named(&pieces, false))
            .flatten()
            .into_iter()
            .chain(named(&bounding, true))
            .collect(),
    )
}

/// The regions `selection` picks on the sketch `outline`, picked on `source` instead.
fn regions(
    selection: &Value,
    outline: (&Value, &Mapped),
    source: (&Value, &Mapped),
) -> Option<Value> {
    if selection.get("type").and_then(Value::as_str) != Some("whole_boundaries") {
        return None;
    }
    let edges = solid(outline.0, outline.1)?;
    let curves = solid(source.0, source.1)?;
    let ring = |ids: &Value| -> Option<Vec<String>> {
        let ids = ids
            .as_array()?
            .iter()
            .map(|id| {
                let edge = edges
                    .iter()
                    .find(|(other, _)| Some(*other) == id.as_str())?;
                let edge = edge.1.as_ref()?;
                let mut on = curves
                    .iter()
                    .filter(|(_, curve)| curve.as_ref().is_some_and(|curve| edge.same(curve)));
                let (id, _) = on.next()?;
                on.next().is_none().then(|| (*id).to_owned())
            })
            .collect::<Option<Vec<_>>>()?;
        Some(super::profile::canonical_loop(ids, source.1))
    };
    let profiles = selection
        .get("profiles")?
        .as_array()?
        .iter()
        .map(|profile| {
            let holes = profile
                .get("holes")?
                .as_array()?
                .iter()
                .map(&ring)
                .collect::<Option<Vec<_>>>()?;
            Some(json!({"outer": ring(profile.get("outer")?)?, "holes": holes}))
        })
        .collect::<Option<Vec<_>>>()?;
    super::profile::sorted_whole(json!({"type": "whole_boundaries", "profiles": profiles})).ok()
}

/// The sketch and the regions of a candidate from [`candidates`].
pub(super) fn selection(feature: &Value) -> Option<(String, Value)> {
    let field = feature.get(FIELD)?;
    Some((
        field.get("sketch")?.as_str()?.to_owned(),
        field.get("profiles")?.clone(),
    ))
}

/// The copy of the sketch a candidate asks for, with every curve that bounds none of its
/// regions as construction.
pub(super) fn copy(feature: &Value, ctx: &mut Context, written: &[Value]) -> Option<u64> {
    let field = feature.get(FIELD)?;
    if field.get("copy")?.as_bool() != Some(true) {
        return None;
    }
    let source = ctx.sketches.get(field.get("sketch")?.as_str()?)?.feature;
    let mut row = written
        .iter()
        .find(|row| row.get("id").and_then(Value::as_u64) == Some(source))?
        .clone();
    let used: Vec<&str> = field
        .get("bounds")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for curve in row.pointer_mut("/sketch/curves")?.as_array_mut()? {
        let bounds = curve
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| used.contains(&id));
        if !bounds {
            curve
                .as_object_mut()?
                .insert("construction".to_owned(), json!(true));
        }
    }
    let id = ctx.id();
    let fields = row.as_object_mut()?;
    fields.insert("id".to_owned(), json!(id));
    fields.insert(
        "name".to_owned(),
        json!(format!(
            "{} profile",
            super::name(feature).unwrap_or("Extrude")
        )),
    );
    ctx.extra.push(row);
    Some(id)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::super::sketch::synthesized;
    use super::*;

    type Frame = (V3, V3, V3);
    const FLAT: Frame = ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);

    fn circle(id: &str, u: f64, radius: f64) -> Value {
        json!({"id": id, "construction": false, "geometry":
            {"kind": "circle", "center": {"u": u, "v": 0.0}, "radius": radius}})
    }

    fn line(id: &str, from: [f64; 2], to: [f64; 2]) -> Value {
        json!({"id": id, "construction": false, "geometry": {"kind": "line",
            "start": {"u": from[0], "v": from[1]}, "end": {"u": to[0], "v": to[1]}}})
    }

    fn drawn(id: u64, frame: Frame, entities: &[Value]) -> (Value, Mapped) {
        synthesized(id, "Sketch", frame, entities).unwrap()
    }

    fn whole(profiles: Value) -> Value {
        json!({"type": "whole_boundaries", "profiles": profiles})
    }

    /// The outline of a ring from 1 to 3 around the origin, as read from a body, on `source`.
    fn ring_on(source: &[Value]) -> Option<Value> {
        // Seen from the other side, and shifted along x.
        let behind = ([5.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let outline = drawn(
            9,
            behind,
            &[circle("in", 5.0, 1.0), circle("out", 5.0, 3.0)],
        );
        let source = drawn(1, FLAT, source);
        regions(
            &whole(json!([{"outer": ["c2"], "holes": [["c1"]]}])),
            (&outline.0, &outline.1),
            (&source.0, &source.1),
        )
    }

    #[test]
    fn a_recorded_outline_is_picked_on_the_curves_it_runs_along() {
        let other = circle("other", 9.0, 2.0);
        assert_eq!(
            ring_on(&[other.clone(), circle("a", 0.0, 3.0), circle("b", 0.0, 1.0)]),
            Some(whole(json!([{"outer": ["c2"], "holes": [["c3"]]}])))
        );
        // An edge no curve has, and one that two have, leave it as recorded.
        assert_eq!(ring_on(&[other.clone(), circle("a", 0.0, 3.0)]), None);
        let twice = [
            circle("a", 0.0, 3.0),
            circle("b", 0.0, 1.0),
            circle("c", 0.0, 1.0),
        ];
        assert_eq!(ring_on(&twice), None);
        let mut helper = circle("b", 0.0, 1.0);
        helper["construction"] = json!(true);
        assert_eq!(ring_on(&[circle("a", 0.0, 3.0), helper]), None);
    }

    #[test]
    fn a_part_of_a_line_is_not_the_line() {
        let square = |right: f64| {
            [
                line("a", [0.0, 0.0], [right, 0.0]),
                line("b", [4.0, 0.0], [4.0, 4.0]),
                line("c", [4.0, 4.0], [0.0, 0.0]),
            ]
        };
        let outline = drawn(9, FLAT, &square(4.0));
        let pick = whole(json!([{"outer": ["l1", "l2", "l3"], "holes": []}]));
        for (right, found) in [(4.0, true), (6.0, false)] {
            let source = drawn(1, FLAT, &square(right));
            let picked = regions(&pick, (&outline.0, &outline.1), (&source.0, &source.1));
            assert_eq!(picked.is_some(), found, "{right}");
        }
    }

    #[test]
    fn an_edge_along_part_of_a_line_names_the_region_by_a_point() {
        let triangle = |right: f64| {
            [
                line("a", [0.0, 0.0], [right, 0.0]),
                line("b", [4.0, 0.0], [4.0, 4.0]),
                line("c", [4.0, 4.0], [0.0, 0.0]),
            ]
        };
        let outline = drawn(9, FLAT, &triangle(4.0));
        let pick = whole(json!([{"outer": ["l1", "l2", "l3"], "holes": []}]));
        let named = |entities: &[Value]| {
            let source = drawn(1, FLAT, entities);
            by_points(&pick, (&outline.0, &outline.1), (&source.0, &source.1))
        };
        let mut entities = triangle(6.0).to_vec();
        entities.push(circle("d", 3.0, 0.5));
        let found = named(&entities).unwrap();
        // On the sketch itself the circle divides the triangle, on the copy it does not.
        let points = |at: usize| {
            let points: Vec<P2> =
                serde_json::from_value(found[at].profiles["points"].clone()).unwrap();
            points
        };
        assert_eq!(found.len(), 2);
        assert!(!found[0].copy && found[1].copy);
        assert!(points(0).iter().any(|p| (p[0] - 3.0).hypot(p[1]) < 0.5));
        assert!(points(0).iter().any(|p| (p[0] - 3.0).hypot(p[1]) > 0.5));
        assert_eq!(points(1).len(), 1);
        for at in [0, 1] {
            assert_eq!(found[at].bounds, ["l1", "l2", "l3"]);
            let inside = |p: &P2| p[0] < 4.0 && p[1] > 0.0 && p[1] < p[0];
            assert!(points(at).iter().all(inside));
        }
        // A side the sketch does not have.
        assert!(named(&entities[..2]).is_none());
    }

    #[test]
    fn the_copy_keeps_the_sketch_and_leaves_only_the_region_solid() {
        let (mut row, mapped) = drawn(1, FLAT, &[circle("a", 0.0, 3.0), circle("b", 1.0, 3.0)]);
        row["sketch"]["constraints"] =
            json!([{"id": "k1", "type": "diameter", "c": 0, "param": "d1"}]);
        let model = json!({});
        let mut ctx = Context::new(&model);
        ctx.sketches.insert("s".to_owned(), mapped);
        let candidate = |copy: bool| {
            json!({"name": "Cut", FIELD: {"sketch": "s", "copy": copy, "bounds": ["c1"],
                "profiles": whole(json!([{"outer": ["c1"], "holes": []}]))}})
        };
        let written = [row.clone()];
        assert_eq!(copy(&candidate(false), &mut ctx, &written), None);
        assert!(ctx.extra.is_empty());
        let id = copy(&candidate(true), &mut ctx, &written).unwrap();
        let made = ctx.extra.last().unwrap();
        assert_eq!(made["id"], json!(id));
        assert_eq!(made["name"], "Cut profile");
        assert_eq!(made["sketch"]["constraints"], row["sketch"]["constraints"]);
        assert_eq!(made["sketch"]["points"], row["sketch"]["points"]);
        let solid = |at: usize| made["sketch"]["curves"][at]["construction"] != json!(true);
        assert!(solid(0) && !solid(1));
    }
}
