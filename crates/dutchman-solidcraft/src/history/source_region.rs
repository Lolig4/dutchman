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

/// How far (mm) the lines taken for a free curve pass beside it at most: less than a point that
/// names a region stays clear of every curve.
const CHORD: f64 = 1e-4;

/// A curve in model space.
enum Drawn {
    Line(V3, V3),
    Circle(V3, f64),
    /// Center, ends in counter-clockwise order seen along the normal, and that normal.
    Arc(V3, V3, V3, V3),
    /// Points along a free curve, close enough together to take the lines between them for it.
    Free(Vec<V3>),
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
            "spline" if row.get("control").and_then(Value::as_bool) == Some(true) => {
                let poles = row
                    .get("pts")?
                    .as_array()?
                    .iter()
                    .map(|index| {
                        let index = usize::try_from(index.as_u64()?).ok()?;
                        Some(on.world(on.points.get(index)?.1))
                    })
                    .collect::<Option<Vec<_>>>()?;
                let degree = usize::try_from(row.get("degree")?.as_u64()?).ok()?;
                let knots: Option<Vec<f64>> = match row.pointer("/nurbs/knots") {
                    Some(knots) => Some(serde_json::from_value(knots.clone()).ok()?),
                    None => None,
                };
                Self::Free(super::recovered_profile::chords(
                    degree, knots, &poles, CHORD,
                )?)
            }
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
            (Self::Free(a), Self::Free(b)) => {
                a.len() == b.len()
                    && (a.iter().zip(b).all(|(a, b)| near(*a, *b))
                        || a.iter().zip(b.iter().rev()).all(|(a, b)| near(*a, *b)))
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
    let (outlined, against) = found(reading, sketch, ctx, written).unwrap_or_default();
    // What the bodies show is judged along the direction the source states from its sketch.
    // An outline states it from the profile as read, which this sketch may face away from.
    outlined
        .into_iter()
        .map(|found| (found, against))
        .chain(by_material(reading, sketch, ctx, written).map(|found| (found, false)))
        .filter_map(|(found, against)| {
            let mut candidate = feature.clone();
            if against {
                turned(&mut candidate)?;
            }
            candidate.as_object_mut()?.insert(
                FIELD.to_owned(),
                json!({"sketch": sketch, "profiles": found.profiles, "bounds": found.bounds,
                    "copy": found.copy}),
            );
            Some(candidate)
        })
        .collect()
}

/// `feature` extruding the other way, seen from its profile.
fn turned(feature: &mut Value) -> Option<()> {
    let definition = feature
        .pointer_mut("/definition/value/value")?
        .as_object_mut()?;
    let kind = match definition
        .get("direction")
        .and_then(|direction| direction.get("kind"))
        .and_then(Value::as_str)
    {
        None | Some("profile_normal") => "reversed_profile_normal",
        Some("reversed_profile_normal") => "profile_normal",
        Some(_) => return None,
    };
    definition.insert("direction".to_owned(), json!({"kind": kind}));
    Some(())
}

/// The regions of `sketch` the outline of `reading` covers, and whether the sketch faces against
/// the profile as read.
fn found(
    reading: &Value,
    sketch: &str,
    ctx: &Context,
    written: &[Value],
) -> Option<(Vec<Found>, bool)> {
    let into = ctx.sketches.get(sketch)?;
    let row = written
        .iter()
        .find(|row| row.get("id").and_then(Value::as_u64) == Some(into.feature))?;
    let mut trial = ctx.clone();
    let (key, selection) =
        super::recovered_profile::map(reading, super::operation(reading), &mut trial).ok()?;
    let plane = trial.sketches.get(&key)?;
    let outline = (trial.extra.last()?, plane);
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
    Some((found, dot(plane.normal, into.normal) < 0.0))
}

/// The regions of `sketch` over which the recorded bodies show the extrude `reading` took or
/// added material. This needs no outline: each region of the sketch is asked for itself.
fn by_material(reading: &Value, sketch: &str, ctx: &Context, written: &[Value]) -> Option<Found> {
    // Where the extrude begins and ends is counted from the plane of this sketch.
    let mut definition = super::operation(reading).clone();
    definition.as_object_mut()?.insert(
        "profile".to_owned(),
        json!({"kind": "planar", "value": {"kind": "sketch_regions", "value": {"sketch": sketch}}}),
    );
    let into = ctx.sketches.get(sketch)?;
    let row = written
        .iter()
        .find(|row| row.get("id").and_then(Value::as_u64) == Some(into.feature))?;
    let curves = solid(row, into)?;
    // A curve of another kind divides regions in a way not followed here.
    let (ids, pieces): (Vec<&str>, Vec<Vec<Piece>>) = curves
        .iter()
        .map(|(id, curve)| Some((*id, pieces(curve.as_ref()?, into))))
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .unzip();
    let pieces = pieces.concat();
    let points = region_points::every(&pieces)?;
    let world: Vec<V3> = points.iter().map(|&at| into.world(at)).collect();
    let changed =
        super::recovered_profile::changed_over(reading, &definition, ctx, into.normal, &world)
            .ok()?;
    let picked: Vec<P2> = points
        .into_iter()
        .zip(changed)
        .filter_map(|(point, changed)| changed.then_some(point))
        .collect();
    (!picked.is_empty()).then(|| Found {
        profiles: json!({"type": "points", "points": picked}),
        bounds: ids.iter().map(|id| (*id).to_owned()).collect(),
        copy: false,
    })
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

/// The curve in the plane of `on`, a free one as the lines along it.
fn pieces(curve: &Drawn, on: &Mapped) -> Vec<Piece> {
    let local = |at: V3| -> P2 {
        let mut origin = on.origin.into_iter();
        let d = at.map(|at| at - origin.next().unwrap_or(0.0));
        [dot(d, on.x_dir), dot(d, on.y_dir)]
    };
    let angle = |[cu, cv]: P2, [u, v]: P2| (v - cv).atan2(u - cu);
    vec![match *curve {
        Drawn::Free(ref along) => {
            let steps = along.iter().zip(along.iter().skip(1));
            return steps
                .map(|(a, b)| Piece::Line(local(*a), local(*b)))
                .collect();
        }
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
    }]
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
                // The lines taken for it run along no curve of the other sketch.
                Drawn::Free(_) => return None,
            };
            let mut origin = source.1.origin.into_iter();
            let off = on.map(|on| on - origin.next().unwrap_or(0.0));
            (dot(off, source.1.normal).abs() <= REACH).then(|| pieces(&edge, source.1))
        })
        .collect::<Option<Vec<_>>>()?
        .concat();
    let curves = solid(source.0, source.1)?;
    // A curve of another kind divides regions in a way not followed here.
    let all_followed = curves.iter().all(|(_, curve)| curve.is_some());
    let (ids, pieces): (Vec<&str>, Vec<Piece>) = curves
        .iter()
        .filter_map(|(id, curve)| Some((*id, pieces(curve.as_ref()?, source.1))))
        .flat_map(|(id, pieces)| pieces.into_iter().map(move |piece| (id, piece)))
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
    ctx.projects_like(source, id);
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
    fn an_extrude_turned_seen_from_the_other_side_turns_back_again() {
        let mut feature = json!({"definition": {"kind": "operation", "value": {
            "kind": "extrude", "value": {"op": "cut"}}}});
        let direction = "/definition/value/value/direction/kind";
        turned(&mut feature).unwrap();
        assert_eq!(
            feature.pointer(direction),
            Some(&json!("reversed_profile_normal"))
        );
        turned(&mut feature).unwrap();
        assert_eq!(feature.pointer(direction), Some(&json!("profile_normal")));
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
        let sketch = mapped.feature;
        ctx.sketches.insert("s".to_owned(), mapped);
        ctx.projections.push(super::super::projection::Pending {
            sketch,
            faces: vec![vec!["c2".to_owned()]],
            curves: vec!["c2".to_owned()],
            ..Default::default()
        });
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
        // What the sketch projects stays in place on the copy as well.
        let held: Vec<(u64, &str)> = ctx
            .projections
            .iter()
            .map(|pending| (pending.sketch, pending.curves[0].as_str()))
            .collect();
        assert_eq!(held, [(sketch, "c2"), (id, "c2")]);
    }

    /// A square sketch of side 10 with `more` curves inside, and the regions of it picked for
    /// an extrude of 4 that turned the bodies `before` into `after`.
    fn by_bodies(
        op: &str,
        more: &[Value],
        before: Vec<Value>,
        after: Vec<Value>,
    ) -> Option<Vec<P2>> {
        let start = (FLAT, json!({"kind": "profile_plane"}));
        by_bodies_from(start, op, more, before, after)
    }

    /// The same for a sketch in another plane and an extrude that starts elsewhere.
    fn by_bodies_from(
        (plane, start): (Frame, Value),
        op: &str,
        more: &[Value],
        before: Vec<Value>,
        after: Vec<Value>,
    ) -> Option<Vec<P2>> {
        let mut entities = vec![
            line("a", [0.0, 0.0], [10.0, 0.0]),
            line("b", [10.0, 0.0], [10.0, 10.0]),
            line("c", [10.0, 10.0], [0.0, 10.0]),
            line("d", [0.0, 10.0], [0.0, 0.0]),
        ];
        entities.extend_from_slice(more);
        let (row, mapped) = drawn(1, plane, &entities);
        let bodies: Vec<Value> = before
            .into_iter()
            .map(|mut body| {
                body["consumed_by"] = json!("x");
                body["produced_by"] = json!("base");
                body
            })
            .chain(after.into_iter().map(|mut body| {
                body["produced_by"] = json!("x");
                body
            }))
            .collect();
        let model = json!({"history_bodies": bodies});
        let mut ctx = Context::new(&model);
        ctx.sketches.insert("s".to_owned(), mapped);
        let reading = json!({"id": "x", "definition": {"kind": "operation", "value": {
            "kind": "extrude", "value": {"op": op, "start": start,
            "direction": {"kind": "profile_normal"},
            "extent": {"kind": "one_sided",
                "side": {"termination": {"kind": "blind", "length": 4.0}}}}}}});
        let found = by_material(&reading, "s", &ctx, &[row])?;
        serde_json::from_value(found.profiles["points"].clone()).ok()
    }

    /// The body of a box from `x0` to `x1` and `y0` to `y1`, `height` high.
    fn slab(name: &str, [x0, x1]: [f64; 2], [y0, y1]: [f64; 2], height: f64) -> Value {
        let mut body =
            super::super::recovered_profile::tests::block(name, x1 - x0, y1 - y0, height);
        // Moved there point by point: a body placed by a transform is not read.
        for (table, field) in [
            ("points", "position"),
            ("curves", "geometry"),
            ("surfaces", "geometry"),
        ] {
            for row in body["topology"][table].as_array_mut().unwrap() {
                let at = &mut row[field];
                let at = if table == "points" {
                    at
                } else {
                    &mut at["value"]["origin"]
                };
                for (key, by) in [("x", x0), ("y", y0)] {
                    at[key] = json!(at[key].as_f64().unwrap() + by);
                }
            }
        }
        body
    }

    /// Whether the points are one in each of the boxes, and none elsewhere.
    fn one_in_each(points: &[P2], boxes: &[[P2; 2]]) -> bool {
        let within =
            |p: &P2, [low, high]: &[P2; 2]| (0..2).all(|k| low[k] < p[k] && p[k] < high[k]);
        boxes.iter().all(|b| points.iter().any(|p| within(p, b)))
            && points.iter().all(|p| boxes.iter().any(|b| within(p, b)))
    }

    #[test]
    fn the_bodies_pick_every_region_a_cut_or_a_join_changed() {
        let across = [
            line("e", [3.0, 0.0], [3.0, 10.0]),
            line("f", [7.0, 0.0], [7.0, 10.0]),
        ];
        let whole = slab("w", [0.0, 10.0], [0.0, 10.0], 4.0);
        let middle = slab("m", [3.0, 7.0], [0.0, 10.0], 4.0);
        let ends = [[[0.0, 0.0], [3.0, 10.0]], [[7.0, 0.0], [10.0, 10.0]]];
        let cut = by_bodies("cut", &across, vec![whole.clone()], vec![middle.clone()]).unwrap();
        assert!(one_in_each(&cut, &ends), "{cut:?}");
        let joined = by_bodies("join", &across, vec![middle.clone()], vec![whole.clone()]).unwrap();
        assert!(one_in_each(&joined, &ends), "{joined:?}");
        // The sketch lies below the body, and the extrude starts above it.
        let below = ([0.0, 0.0, -2.5], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let plane = json!({"origin": {"x": 9.0, "y": 0.0, "z": 0.0},
            "normal": {"x": 0.0, "y": 0.0, "z": 1.0}});
        let bodies = || (vec![whole.clone()], vec![middle.clone()]);
        for start in [
            json!({"kind": "offset_profile_plane", "offset": 2.5}),
            json!({"kind": "from_plane", "plane": plane}),
        ] {
            let (before, after) = bodies();
            let cut = by_bodies_from((below, start), "cut", &across, before, after).unwrap();
            assert!(one_in_each(&cut, &ends), "{cut:?}");
        }
        let (before, after) = bodies();
        let low = (below, json!({"kind": "profile_plane"}));
        assert!(by_bodies_from(low, "cut", &across, before, after).is_none());
        // The region around a part that stays, and not the part.
        let post = [
            line("e", [4.0, 4.0], [6.0, 4.0]),
            line("f", [6.0, 4.0], [6.0, 6.0]),
            line("g", [6.0, 6.0], [4.0, 6.0]),
            line("h", [4.0, 6.0], [4.0, 4.0]),
        ];
        let stays = slab("p", [4.0, 6.0], [4.0, 6.0], 4.0);
        let ring = by_bodies("cut", &post, vec![whole.clone()], vec![stays]).unwrap();
        let inner = |p: &P2| (4.0..6.0).contains(&p[0]) && (4.0..6.0).contains(&p[1]);
        assert!(!ring.is_empty() && !ring.iter().any(inner), "{ring:?}");
        // Every region of a new body, divided by a free curve, with none beside it.
        let wave = json!({"id": "s", "construction": false, "geometry": {"kind": "nurbs", "curve": {
            "degree": 3, "periodic": false, "knots": [0, 0, 0, 0, 1, 1, 1, 1],
            "poles": {"kind": "non_rational", "points": [
                {"u": 3.0, "v": 0.0}, {"u": 1.0, "v": 3.0},
                {"u": 5.0, "v": 7.0}, {"u": 3.0, "v": 10.0}]}}}});
        let curved = [wave, line("f", [7.0, 0.0], [7.0, 10.0])];
        let left = slab("n", [0.0, 7.0], [0.0, 10.0], 4.0);
        let new = by_bodies("new_body", &curved, Vec::new(), vec![left]).unwrap();
        assert!(new.len() == 2 && new.iter().all(|p| p[0] < 7.0), "{new:?}");
        // Changed along half the height only.
        let low = slab("l", [0.0, 10.0], [0.0, 10.0], 2.0);
        assert_eq!(by_bodies("cut", &[], vec![whole], vec![low]), None);
    }
}
