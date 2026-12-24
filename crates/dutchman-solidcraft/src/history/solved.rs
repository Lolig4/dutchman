//! Where SolidCraft's solver leaves the curves of a source sketch.
//!
//! A sketch with constraints is solved when the design is read, which moves its points off the
//! positions written by up to about 1e-6 mm. An outline read from the recorded bodies has the
//! source's positions, so its edges run that far beside the round walls the solved circles made.
//! SolidCraft's kernel takes an edge exactly on the seam of a round wall and one clear of it,
//! but refuses one 1e-8 to 1e-6 mm beside it. Such an outline is drawn on the solved curves.

use serde_json::{json, Value};

use super::infer::Check;
use super::sketch::{cross, dot, P2, V3};
use super::{Context, History};

/// The most (mm) an outline is moved. Anything farther is another curve.
const REACH: f64 = crate::tolerances::FACE_POSITION_MM;
/// Solved positions this close (mm) are one place.
const SAME: f64 = 1e-9;

/// The curves of one solved sketch.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Solved {
    normal: V3,
    /// Center, radius and where the wall it sweeps has its seam.
    rounds: Vec<(V3, f64, V3)>,
    ends: Vec<V3>,
}

fn sub(a: V3, b: V3) -> V3 {
    let mut b = b.into_iter();
    a.map(|a| a - b.next().unwrap_or(0.0))
}

fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// Asks SolidCraft once for each source sketch the history holds that has constraints to solve
/// and round curves. Without an answer the outlines stay as recorded.
pub(super) fn ask(ctx: &mut Context, history: &History, params: &[Value], check: &mut Check<'_>) {
    let sketches: Vec<(u64, V3, V3)> = ctx
        .sketches
        .iter()
        .filter(|(id, sketch)| {
            !ctx.solved.contains_key(&sketch.feature) && ctx.row("sketches", id).is_some()
        })
        .map(|(_, sketch)| (sketch.feature, sketch.normal, sketch.x_dir))
        .collect();
    for (id, normal, x_dir) in sketches {
        let of = |row: &&Value| row.get("id").and_then(Value::as_u64) == Some(id);
        let Some(at) = history.features.iter().position(|row| of(&row)) else {
            continue;
        };
        let Some(row) = history.features.get(at) else {
            continue;
        };
        let list = |key: &str| {
            row.pointer(key)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
        };
        let round = |curve: &Value| {
            matches!(
                curve.get("type").and_then(Value::as_str),
                Some("circle" | "arc")
            )
        };
        if list("/sketch/constraints").is_empty() || !list("/sketch/curves").iter().any(round) {
            continue;
        }
        // What the sketch depends on: nothing, unless it lies on or takes curves from earlier
        // features.
        let alone = row.pointer("/sketch/links").is_none()
            && matches!(
                row.pointer("/plane/type").and_then(Value::as_str),
                Some("origin" | "custom")
            );
        let first = if alone { at } else { 0 };
        let features = history
            .features
            .get(first..=at)
            .unwrap_or_default()
            .to_vec();
        let prefix = super::infer::replay_prefix(features, ctx, history, params);
        let solved = check
            .solved(&prefix, id)
            .and_then(|reply| read(row, normal, x_dir, &reply))
            .unwrap_or_default();
        ctx.solved.insert(id, solved);
    }
}

/// The curves of the written sketch `row` at the positions in SolidCraft's `reply`. `None` when
/// it did not solve the sketch or left a point out.
fn read(row: &Value, normal: V3, x_dir: V3, reply: &Value) -> Option<Solved> {
    if reply.get("status")?.as_str()? != "solved" {
        return None;
    }
    let solved = reply.get("points")?.as_array()?;
    let mut places: Vec<V3> = Vec::new();
    for point in row.pointer("/sketch/points")?.as_array()? {
        let id = point.get("id")?;
        let place = solved.iter().find(|solved| solved.get("id") == Some(id))?;
        places.push(serde_json::from_value(place.get("world")?.clone()).ok()?);
    }
    let radii = reply.get("curves")?.as_array()?;
    let mut out = Solved {
        normal,
        ..Solved::default()
    };
    for curve in row.pointer("/sketch/curves")?.as_array()? {
        if curve.get("construction").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let place = |key: &str| -> Option<V3> {
            places
                .get(usize::try_from(curve.get(key)?.as_u64()?).ok()?)
                .copied()
        };
        let mut round = |center: V3, radius: f64| {
            let mut out_from = center.iter().zip(x_dir).map(|(c, x)| c + radius * x);
            let seam = [(); 3].map(|()| out_from.next().unwrap_or(0.0));
            out.rounds.push((center, radius, seam));
        };
        match curve.get("type")?.as_str()? {
            "circle" => {
                let id = curve.get("id")?;
                let radius = radii.iter().find(|solved| solved.get("id") == Some(id))?;
                round(place("c")?, radius.get("radius")?.as_f64()?);
            }
            "arc" => {
                let center = place("c")?;
                round(center, norm(sub(place("a")?, center)));
                out.ends.extend([place("a")?, place("b")?]);
            }
            "line" => out.ends.extend([place("a")?, place("b")?]),
            _ => {}
        }
    }
    Some(out)
}

/// Draws the closed outline `entities`, in the plane of `frame` (origin and axes), on the solved
/// curves it runs along, where each lies within [`REACH`] and no other solved curve lies there
/// too. Curves that met still meet, and arcs keep the directions of their ends.
pub(super) fn seat<'a>(
    entities: Vec<Value>,
    (origin, x, y): (V3, V3, V3),
    solved: impl Iterator<Item = &'a Solved>,
) -> Vec<Value> {
    let local = |place: V3| -> P2 {
        let d = sub(place, origin);
        [dot(d, x), dot(d, y)]
    };
    let across = cross(x, y);
    let (mut rounds, mut places) = (Vec::new(), Vec::new());
    for sketch in solved {
        if norm(cross(sketch.normal, across)) > crate::tolerances::FACE_DIRECTION {
            continue;
        }
        for (center, radius, seam) in &sketch.rounds {
            rounds.push((local(*center), *radius));
            places.push(local(*seam));
        }
        places.extend(sketch.ends.iter().map(|end| local(*end)));
    }
    if rounds.is_empty() {
        return entities;
    }
    draw(&entities, &rounds, &places).unwrap_or(entities)
}

fn far(a: P2, b: P2) -> f64 {
    let ([a, b], [c, d]) = (a, b);
    (a - c).hypot(b - d)
}

/// The one place among `places` within [`REACH`] of `at`.
fn only(at: P2, places: impl Iterator<Item = P2>) -> Option<P2> {
    let mut near = places.filter(|place| far(*place, at) <= REACH);
    let first = near.next()?;
    near.all(|place| far(place, first) <= SAME).then_some(first)
}

fn draw(entities: &[Value], rounds: &[(P2, f64)], places: &[P2]) -> Option<Vec<Value>> {
    let point = |value: Option<&Value>| -> Option<P2> {
        let value = value?;
        Some([value.get("u")?.as_f64()?, value.get("v")?.as_f64()?])
    };
    let written = |[u, v]: P2| json!({"u": u, "v": v});
    let mut out = entities.to_vec();
    // Where the end of an arc was and is, so that the line it meets goes with it.
    let mut ends: Vec<(P2, P2)> = Vec::new();
    for entity in &mut out {
        let geometry = entity.get_mut("geometry")?;
        let kind = geometry.get("kind")?.as_str()?;
        if !matches!(kind, "circle" | "arc") {
            continue;
        }
        let arc = kind == "arc";
        let (center, radius) = (
            point(geometry.get("center"))?,
            geometry.get("radius")?.as_f64()?,
        );
        let on: Vec<&(P2, f64)> = rounds
            .iter()
            .filter(|(c, r)| far(*c, center) <= REACH && (r - radius).abs() <= REACH)
            .collect();
        let mut seated = (center, radius);
        if let Some(first) = on.first() {
            if on
                .iter()
                .all(|(c, r)| far(*c, first.0) <= SAME && (r - first.1).abs() <= SAME)
            {
                seated = **first;
                *geometry.get_mut("center")? = written(first.0);
                *geometry.get_mut("radius")? = json!(first.1);
            }
        }
        if !arc {
            continue;
        }
        for key in ["start_angle", "end_angle"] {
            let angle = geometry.get(key)?.as_f64()?;
            let toward =
                |([u, v], r): (P2, f64), angle: f64| [u + r * angle.cos(), v + r * angle.sin()];
            let (was, mut now) = (toward((center, radius), angle), toward(seated, angle));
            if seated != (center, radius) {
                if let Some(place) = only(now, places.iter().copied()) {
                    let ([u, v], [cu, cv]) = (place, seated.0);
                    // Only along the circle; a place off it belongs to another curve.
                    if (far(place, seated.0) - seated.1).abs() <= SAME {
                        let turn = (v - cv).atan2(u - cu) - angle;
                        let turn =
                            turn - (turn / std::f64::consts::TAU).round() * std::f64::consts::TAU;
                        *geometry.get_mut(key)? = json!(angle + turn);
                        now = place;
                    }
                }
            }
            ends.push((was, now));
        }
    }
    // Two arcs that meet must still do so.
    let apart = |(was, now): &(P2, P2)| {
        ends.iter().any(|(other, there)| {
            far(*was, *other) <= super::sketch::COINCIDENT
                && far(*now, *there) > super::sketch::COINCIDENT
        })
    };
    if ends.iter().any(apart) {
        return None;
    }
    for entity in &mut out {
        let geometry = entity.get_mut("geometry")?;
        if geometry.get("kind")?.as_str()? != "line" {
            continue;
        }
        for key in ["start", "end"] {
            let at = point(geometry.get(key))?;
            let now = match ends
                .iter()
                .find(|(was, _)| far(*was, at) <= super::sketch::COINCIDENT)
            {
                // The arc stays as recorded, and the line with it.
                Some((was, now)) if was == now => None,
                Some((_, now)) => Some(*now),
                None => only(at, places.iter().copied()),
            };
            if let Some(now) = now {
                *geometry.get_mut(key)? = written(now);
            }
        }
        if far(point(geometry.get("start"))?, point(geometry.get("end"))?) <= REACH {
            return None;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: (V3, V3, V3) = ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);

    fn solved(center: P2) -> Solved {
        let [u, v] = center;
        Solved {
            normal: [0.0, 0.0, 1.0],
            rounds: vec![([u, v, 0.0], 2.0, [u + 2.0, v, 0.0])],
            ends: Vec::new(),
        }
    }

    /// A quarter of the disk about the origin: along +x, round the arc, back down +y.
    fn quarter() -> Vec<Value> {
        let line = |a: P2, b: P2| {
            json!({"geometry": {"kind": "line",
            "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}})
        };
        vec![
            line([0.0, 0.0], [2.0, 0.0]),
            json!({"geometry": {"kind": "arc", "center": {"u": 0.0, "v": 0.0}, "radius": 2.0,
                "start_angle": 0.0, "end_angle": std::f64::consts::FRAC_PI_2}}),
            line([0.0, 2.0], [0.0, 0.0]),
        ]
    }

    fn at(value: &Value) -> P2 {
        [value["u"].as_f64().unwrap(), value["v"].as_f64().unwrap()]
    }

    #[test]
    fn an_outline_goes_with_its_solved_circle_and_stays_closed() {
        let circle = solved([4e-7, -3e-7]);
        let out = seat(quarter(), FRAME, [&circle].into_iter());
        let [first, arc, last] = [0, 1, 2].map(|k| out[k]["geometry"].clone());
        assert_eq!(at(&arc["center"]), [4e-7, -3e-7]);
        // The line ends exactly on the seam, and the other one where the arc does.
        assert_eq!(at(&first["end"]), [2.0 + 4e-7, -3e-7]);
        assert!(far(at(&last["start"]), [4e-7, 2.0 - 3e-7]) < 1e-15);
        assert_eq!(arc["start_angle"].as_f64().unwrap(), 0.0);
        // No solved curve ends at the corner.
        assert_eq!(at(&first["start"]), [0.0, 0.0]);
    }

    #[test]
    fn an_outline_stays_as_recorded_without_one_solved_circle_on_it() {
        let plain = quarter();
        let stays = |solved: &[Solved]| seat(quarter(), FRAME, solved.iter()) == plain;
        assert!(stays(&[]));
        // Another curve: farther off than a solver leaves it, or of another size.
        assert!(stays(&[solved([2e-5, 0.0])]));
        let mut larger = solved([4e-7, 0.0]);
        larger.rounds[0].1 = 2.5;
        larger.rounds[0].2 = [2.5, 0.0, 0.0];
        assert!(stays(&[larger]));
        // Two circles near it that do not agree.
        assert!(stays(&[solved([4e-7, 0.0]), solved([-4e-7, 0.0])]));
        // A circle in a plane across this one.
        let mut across = solved([4e-7, 0.0]);
        across.normal = [1.0, 0.0, 0.0];
        assert!(stays(&[across]));
        // Two that agree count as one.
        assert!(!stays(&[solved([4e-7, 0.0]), solved([4e-7, 0.0])]));
    }

    #[test]
    fn an_unsolved_reply_gives_nothing() {
        let row = json!({"sketch": {"points": [{"id": "origin", "pos": [0.0, 0.0]}, {"id": "p1", "pos": [1.0, 0.0]}],
            "curves": [{"id": "c1", "type": "circle", "c": 1, "r": 2.0}, {"id": "c2", "type": "circle", "c": 0, "r": 9.0,
                "construction": true}]}});
        let reply = |status: &str| {
            json!({"status": status, "curves": [{"id": "c1", "radius": 2.0}],
            "points": [{"id": "origin", "world": [0.0, 0.0, 0.0]}, {"id": "p1", "world": [1.0, 1e-7, 0.0]}]})
        };
        let ask = |reply: &Value| read(&row, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], reply);
        let found = ask(&reply("solved")).unwrap();
        assert_eq!(found.rounds, [([1.0, 1e-7, 0.0], 2.0, [3.0, 1e-7, 0.0])]);
        assert!(ask(&reply("failed")).is_none());
        let mut short = reply("solved");
        short["points"].as_array_mut().unwrap().pop();
        assert!(ask(&short).is_none());
    }
}
