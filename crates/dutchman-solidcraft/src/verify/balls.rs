//! Ball and cylinder faces SolidCraft measures as free-form ones.
//!
//! The corner where round edges meet is a piece of a ball. SolidCraft may build it as a
//! free-form surface that describes the ball exactly, and then counts one spherical face fewer
//! than the source has. A count can't tell that from a missing face, the faces themselves can:
//! each ball face of the source has to be there as a face of its own, in the same place, with the
//! same area, with its whole boundary on that ball and with the ball's points inside it on it.
//!
//! A cylinder that a later rounding runs on to may become such a surface too. Walls are often
//! split otherwise than in the source, so not every cylinder face finds its own: the free-form
//! faces proven in the same way to lie on a cylinder face of the source are counted as the
//! cylinders they are, and then the count has to be the source's. Unlike a ball corner such a
//! face can be hollowed out by its neighbors, and the way from its middle to an edge leave it:
//! the source's own face tells which points are inside.

use std::time::Duration;

use serde_json::{json, Value};

use super::{evidence::vector, replayed_edge, Eval, ReplayedEdge};
use crate::tolerances::FACE_POSITION_MM;
use crate::SolidCraftEvaluator;

type V3 = [f64; 3];

/// Bodies with more faces or edges than this keep their counts.
const LIMIT: usize = 20_000;

/// How far from the middle of a face toward its boundary its inside is looked at.
const INSIDE: [f64; 3] = [0.25, 0.5, 0.75];

/// The surface of a round face: the points at `radius` from `center`, or, with an axis, from the
/// line through it.
struct Round {
    center: V3,
    axis: Option<V3>,
    radius: f64,
}

/// How far, in millimeters, the middle of a cylinder face may lie from the source's, and its
/// boundary along it. The face's points lie on the cylinder to [`FACE_POSITION_MM`], but the
/// source trims it along curves fitted to where it crosses other round faces.
const TRIMMED_MM: f64 = 1e-3;

/// A point that has to lie on a free-form face of the replay.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Inside {
    /// The index of that face.
    face: u64,
    /// The index of the source's face, where only that can tell whether the point is inside it.
    source: Option<u64>,
    /// The edge of the face the point is on the way to.
    edge: usize,
    at: V3,
}

/// A face of the source that lies on a ball or a cylinder.
struct Ball {
    round: Round,
    centroid: V3,
    area: f64,
}

fn sub([ax, ay, az]: V3, [bx, by, bz]: V3) -> V3 {
    [ax - bx, ay - by, az - bz]
}

fn dot([ax, ay, az]: V3, [bx, by, bz]: V3) -> f64 {
    ax * bx + ay * by + az * bz
}

fn unit(v: V3) -> Option<V3> {
    let length = dot(v, v).sqrt();
    (length.is_finite() && length > 0.0).then(|| v.map(|part| part / length))
}

fn distance([ax, ay, az]: V3, [bx, by, bz]: V3) -> f64 {
    ((ax - bx).powi(2) + (ay - by).powi(2) + (az - bz).powi(2)).sqrt()
}

fn area(face: &Value) -> Option<f64> {
    face.get("area")?
        .as_f64()
        .filter(|area| area.is_finite() && *area > 0.0)
}

fn kind(face: &Value) -> Option<&str> {
    face.get("surface_type")?.as_str()
}

impl Round {
    fn read(face: &Value) -> Option<Self> {
        let (shape, axis, center) = match kind(face)? {
            "sphere" => (face.get("sphere")?, None, "center"),
            "cylinder" => {
                let shape = face.get("cylinder")?;
                (shape, Some(unit(vector(shape.get("axis"))?)?), "origin")
            }
            _ => return None,
        };
        Some(Self {
            center: vector(shape.get(center))?,
            axis,
            radius: shape
                .get("radius")?
                .as_f64()
                .filter(|radius| radius.is_finite() && *radius > FACE_POSITION_MM)?,
        })
    }

    /// The point of the center, or of the axis, nearest to `p`.
    fn middle(&self, p: V3) -> V3 {
        let Some(axis) = self.axis else {
            return self.center;
        };
        let along = dot(sub(p, self.center), axis);
        let ([cx, cy, cz], [ax, ay, az]) = (self.center, axis);
        [cx + ax * along, cy + ay * along, cz + az * along]
    }

    fn holds(&self, p: V3) -> bool {
        (distance(p, self.middle(p)) - self.radius).abs() <= FACE_POSITION_MM
    }

    /// The point of the surface in the direction of `at` from its middle.
    fn toward(&self, at: V3) -> Option<V3> {
        let middle = self.middle(at);
        let far = distance(at, middle);
        let [x, y, z] = at;
        let [cx, cy, cz] = middle;
        let on = |p: f64, c: f64| c + (p - c) * self.radius / far;
        (far > FACE_POSITION_MM).then(|| [on(x, cx), on(y, cy), on(z, cz)])
    }

    /// Whether SolidCraft may list a face on this surface as `face`: by its own kind, as a
    /// free-form one (a cylinder only so: the others are counted already), or, for a ball, as a torus whose center line has shrunk to the ball's
    /// center.
    fn listed_as(&self, face: &Value) -> bool {
        match (kind(face), self.axis) {
            (Some("other" | "spline"), _) | (Some("sphere"), None) => true,
            (Some("torus"), None) => face.get("torus").is_some_and(|torus| {
                let size = |key: &str| torus.get(key).and_then(Value::as_f64);
                size("major").is_some_and(|major| major.abs() <= FACE_POSITION_MM)
                    && size("minor")
                        .is_some_and(|minor| (minor - self.radius).abs() <= FACE_POSITION_MM)
                    && vector(torus.get("center"))
                        .is_some_and(|at| distance(at, self.center) <= FACE_POSITION_MM)
            }),
            _ => false,
        }
    }
}

impl Ball {
    fn read(face: &Value) -> Option<Self> {
        Some(Self {
            round: Round::read(face)?,
            centroid: vector(face.get("centroid"))?,
            area: area(face)?,
        })
    }

    /// Whether `face`, bounded by `edges`, is this one: as large as it to within a shift of
    /// [`FACE_POSITION_MM`] ([`TRIMMED_MM`] for a cylinder) along the surface's radius, in its
    /// place, and with its boundary on the surface.
    fn is(&self, face: &Value, edges: &[&ReplayedEdge]) -> bool {
        let on = |p: V3| self.round.holds(p);
        let slack = self.round.axis.map_or(FACE_POSITION_MM, |_| TRIMMED_MM);
        let shift = 2.0 * slack * self.area / self.round.radius;
        self.round.listed_as(face)
            && area(face).is_some_and(|area| (area - self.area).abs() <= shift)
            && vector(face.get("centroid")).is_some_and(|at| distance(at, self.centroid) <= slack)
            && !edges.is_empty()
            && edges
                .iter()
                .all(|edge| [edge.start, edge.mid, edge.end].into_iter().all(on))
    }

    /// Points of the surface inside the face `edges` bound: its middle, and some on the way from
    /// there to each edge, each with that edge's place in `edges`.
    fn inside(&self, edges: &[&ReplayedEdge]) -> Option<Vec<(usize, V3)>> {
        let middle = self.round.toward(self.centroid)?;
        let mut points = vec![(0, middle)];
        for (place, edge) in edges.iter().enumerate() {
            for end in [edge.start, edge.mid] {
                for part in INSIDE {
                    let [x, y, z] = middle;
                    let [ex, ey, ez] = end;
                    let at = |from: f64, to: f64| from + (to - from) * part;
                    let on = self.round.toward([at(x, ex), at(y, ey), at(z, ez)])?;
                    points.push((place, on));
                }
            }
        }
        Some(points)
    }
}

/// How far a point is from a face, measured on the face itself. None where SolidCraft answers
/// from its display mesh, whose points lie beside a round face.
fn off(answer: &Value) -> Option<f64> {
    (answer.get("closest_exact").and_then(Value::as_bool) != Some(false))
        .then(|| answer.get("distance_mm")?.as_f64())
        .flatten()
        .filter(|off| off.is_finite())
}

/// The points that have to lie on free-form faces, where of each of the `lacking` kinds as many of the source's `faces` as it says are among the `written` ones,
/// each another one: of balls every one, of cylinders the free-form ones the count lacks. None
/// where they aren't or something is unread.
fn all_there(
    faces: &[Value],
    written: &[Value],
    edges: &[ReplayedEdge],
    lacking: &[(&str, u64)],
) -> Option<Vec<Inside>> {
    let names: Vec<&str> = written
        .iter()
        .map(|face| face.get("name")?.as_str())
        .collect::<Option<_>>()?;
    let mut around: Vec<Vec<&ReplayedEdge>> = vec![Vec::new(); written.len()];
    for edge in edges {
        for name in edge.faces()? {
            let mut named = names
                .iter()
                .enumerate()
                .filter(|(_, other)| **other == name);
            // A name two faces share tells neither of them.
            let (Some((at, _)), None) = (named.next(), named.next()) else {
                return None;
            };
            around.get_mut(at)?.push(edge);
        }
    }
    let mut taken = vec![false; written.len()];
    let mut points = Vec::new();
    for (lacks, missing) in lacking {
        let mut found = 0;
        for source in faces.iter().filter(|face| kind(face) == Some(lacks)) {
            let ball = Ball::read(source)?;
            let there = written
                .iter()
                .zip(&around)
                .zip(&mut taken)
                .find(|((face, edges), taken)| !**taken && ball.is(face, edges));
            let Some(((face, edges), taken)) = there else {
                if ball.round.axis.is_some() {
                    continue;
                }
                return None;
            };
            *taken = true;
            found += 1;
            if kind(face) != Some("sphere") {
                let index = |face: &Value| face.get("index")?.as_u64();
                let face = index(face)?;
                let source = match ball.round.axis {
                    Some(_) => Some(index(source)?),
                    None => None,
                };
                points.extend(ball.inside(edges)?.into_iter().map(|(edge, at)| Inside {
                    face,
                    source,
                    edge,
                    at,
                }));
            }
        }
        if *lacks == "cylinder" && found != *missing {
            return None;
        }
    }
    Some(points)
}

/// The `points` that lie on the source's faces, each with the index of its replayed face: `on`
/// says so for those the source's face was asked about. None where none is left on the way to one
/// of a face's edges.
fn on_source(points: Vec<Inside>, on: &[bool]) -> Option<Vec<(u64, V3)>> {
    let mut on = on.iter();
    let mut left = Vec::new();
    let mut ways: Vec<((u64, usize), bool)> = Vec::new();
    for point in points {
        let kept = point.source.is_none() || *on.next()?;
        let way = (point.face, point.edge);
        match ways.iter_mut().find(|(known, _)| *known == way) {
            Some((_, some)) => *some |= kept,
            None => ways.push((way, kept)),
        }
        if kept {
            left.push((point.face, point.at));
        }
    }
    (on.next().is_none() && ways.iter().all(|(_, some)| *some)).then_some(left)
}

/// The kinds of round faces the replay lacks and how many of each, where it lacks nothing else
/// by their counts: `check` is a failed comparison of them.
fn only_rounds_missing(check: &Value) -> Option<Vec<(&'static str, u64)>> {
    let count = |side: &str, kind: &str| check.get(side)?.get(kind)?.as_u64();
    let missing = |kind: &str| {
        let (source, written) = count("source", kind).zip(count("written", kind))?;
        Some(source.saturating_sub(written))
    };
    if check.get("status").and_then(Value::as_str) != Some("fail")
        || missing("plane")? > 0
        || missing("cone")? > 0
    {
        return None;
    }
    let mut lacking = Vec::new();
    for kind in ["cylinder", "sphere"] {
        let missing = missing(kind)?;
        if missing > 0 {
            lacking.push((kind, missing));
        }
    }
    (!lacking.is_empty()).then_some(lacking)
}

/// Passes the count of analytic faces in `evidence` for each body whose round faces are all in
/// the replay, some as free-form ones. Anything unread or unproven leaves the count refused.
pub(super) fn confirm(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    (original, source): (&[u8], &Eval),
    (history, written): (&[u8], &Eval),
    evidence: &mut Value,
) {
    let rows = evidence.get_mut("bodies").and_then(Value::as_array_mut);
    for row in rows.into_iter().flatten() {
        let name = |eval: &Eval, side: &str| {
            let at = usize::try_from(row.get(side)?.as_u64()?).ok()?;
            let body = eval.raw.get("bodies")?.get(at)?;
            Some(body.get("name")?.as_str()?.to_owned())
        };
        let names = name(source, "source_index").zip(name(written, "written_index"));
        let check = row.pointer_mut("/checks/analytic_faces");
        let (Some((from, to)), Some(check)) = (names, check) else {
            continue;
        };
        let Some(lacking) = only_rounds_missing(check) else {
            continue;
        };
        let list = |design: &[u8], body: &str, wanted: &[&str]| -> Option<Vec<Vec<Value>>> {
            let script: Vec<Value> = wanted
                .iter()
                .map(|key| json!({"command": format!("model.{key}"), "params": {"body": body}}))
                .collect();
            let answers = cli.run(design, &script, timeout, "faces").ok()?;
            let rows = answers.iter().zip(wanted).map(|(answer, key)| {
                let rows = answer.get(key)?.as_array()?;
                let own = answer.get("body")?.as_str()? == body;
                (own && rows.len() <= LIMIT).then(|| rows.clone())
            });
            (answers.len() == wanted.len())
                .then(|| rows.collect())
                .flatten()
        };
        let proven = (|| {
            let [faces]: [Vec<Value>; 1] = list(original, &from, &["faces"])?.try_into().ok()?;
            let [there, edges]: [Vec<Value>; 2] =
                list(history, &to, &["faces", "edges"])?.try_into().ok()?;
            let edges: Vec<ReplayedEdge> = edges
                .iter()
                .map(replayed_edge)
                .collect::<Result<_, _>>()
                .ok()?;
            // The middle of a display triangle, which SolidCraft lists for such a face, isn't on
            // it. These are points of the round surface, measured to the face itself.
            let points = all_there(&faces, &there, &edges, &lacking)?;
            let measured = |design: &[u8], body: &str, points: &[(u64, V3)]| {
                let script: Vec<Value> = points
                    .iter()
                    .map(|(face, at)| {
                        json!({"command": "inspect.measure", "params": {"items": [
                            {"type": "vertex", "body": body, "point": at},
                            {"type": "face", "body": body, "index": face}]}})
                    })
                    .collect();
                let answers = cli.run(design, &script, timeout, "face points").ok()?;
                let on = |answer| off(answer).map(|off| off <= FACE_POSITION_MM);
                let on: Vec<bool> = answers.iter().map(on).collect::<Option<_>>()?;
                (on.len() == points.len()).then_some(on)
            };
            let asked: Vec<(u64, V3)> = points
                .iter()
                .filter_map(|point| Some((point.source?, point.at)))
                .collect();
            let there = if asked.is_empty() {
                Vec::new()
            } else {
                measured(original, &from, &asked)?
            };
            let points = on_source(points, &there)?;
            let on = measured(history, &to, &points)?;
            Some(!on.is_empty() && on.into_iter().all(|on| on))
        })();
        if let (Some(true), Some(fields)) = (proven, check.as_object_mut()) {
            fields.insert("status".to_owned(), json!("pass"));
            fields.insert(
                "reason".to_owned(),
                json!("each spherical source face, and as many cylindrical ones as the count lacks, has a replayed face of its own with its place, area, boundary and inside; SolidCraft measures some of them as free-form"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::super::{compare_measurements, evidence, parse, Expected, Outcome};
    use super::*;

    /// An eighth of a ball of radius 2 whose center is at `x`, as a face of the kind `kind`.
    fn corner(name: &str, kind: &str, x: f64) -> Value {
        let mut face = json!({"name": name, "surface_type": kind,
            "area": 2.0 * std::f64::consts::PI, "centroid": [x + 1.0, 1.0, 1.0],
            "point": [x, 0.0, 2.0]});
        if kind == "sphere" {
            face["sphere"] = json!({"center": [x, 0.0, 0.0], "radius": 2.0});
        }
        face
    }

    /// The three quarter circles around it, each shared with a wall of its own.
    fn around(name: &str, x: f64) -> Vec<Value> {
        let half = 2.0_f64.sqrt();
        [
            ([2.0, 0.0, 0.0], [half, half, 0.0], [0.0, 2.0, 0.0]),
            ([0.0, 2.0, 0.0], [0.0, half, half], [0.0, 0.0, 2.0]),
            ([0.0, 0.0, 2.0], [half, 0.0, half], [2.0, 0.0, 0.0]),
        ]
        .into_iter()
        .enumerate()
        .map(|(at, (start, mid, end))| {
            let shift = |[px, y, z]: V3| [px + x, y, z];
            json!({"name": format!("{name}|{name}w{at}"), "start": shift(start),
                "mid": shift(mid), "end": shift(end), "length": std::f64::consts::PI})
        })
        .collect()
    }

    /// The faces and edges of a body with round corners at `corners`: name, kind and place.
    fn body(corners: &[(&str, &str, f64)]) -> (Vec<Value>, Vec<Value>) {
        let mut faces = Vec::new();
        let mut edges = Vec::new();
        for (name, kind, x) in corners {
            let mut face = corner(name, kind, *x);
            face["index"] = json!(faces.len());
            faces.push(face);
            faces.extend((0..3).map(|at| {
                json!({"name": format!("{name}w{at}"), "surface_type": "cylinder", "area": 5.0,
                    "centroid": [x, 5.0, 5.0], "point": [x, 5.0, 5.0]})
            }));
            edges.extend(around(name, *x));
        }
        (faces, edges)
    }

    #[derive(Debug)]
    struct Host([(Vec<Value>, Vec<Value>); 2]);

    impl Host {
        fn side(&self, design: &[u8]) -> &(Vec<Value>, Vec<Value>) {
            &self.0[usize::from(design == b"history")]
        }
    }

    impl SolidCraftEvaluator for Host {
        fn evaluate(&self, design: &[u8], _: Duration, _: &str) -> Result<Value, String> {
            let faces = &self.side(design).0;
            let count = |kind: &str| {
                faces
                    .iter()
                    .filter(|face| face["surface_type"] == kind)
                    .count()
            };
            Ok(
                json!({"bodies": [{"name": "Round", "volume_mm3": 1000.0, "area_mm2": 600.0,
                "bbox": {"min": [0, 0, 0], "max": [10, 10, 10]}, "center_of_mass": [5, 5, 5],
                "closed": true, "faces": faces.len(), "edges": 12,
                "face_types": {"cylinder": count("cylinder"), "sphere": count("sphere"),
                    // One face that is free-form on both sides.
                    "other": 1 + count("other")}}], "timeline": []}),
            )
        }
        fn run(
            &self,
            design: &[u8],
            script: &[Value],
            _: Duration,
            _: &str,
        ) -> Result<Vec<Value>, String> {
            let (faces, edges) = self.side(design);
            let answer = |step: &Value| {
                if step["command"] == "inspect.measure" {
                    // A face is on its ball but where the test dents it, and says so itself.
                    let items = &step["params"]["items"];
                    let face =
                        &faces[usize::try_from(items[1]["index"].as_u64().unwrap()).unwrap()];
                    let at = vector(items[0].get("point")).unwrap();
                    let center = [face["centroid"][0].as_f64().unwrap() - 1.0, 0.0, 0.0];
                    assert!((distance(at, center) - 2.0).abs() < 1e-9);
                    let middle = (at[1] - at[2]).abs() < 1e-9 && at[1] > 1.15 && at[1] < 1.16;
                    let dent = face["dent"].as_f64().filter(|_| middle);
                    json!({"distance_mm": dent.unwrap_or(1e-8), "closest_exact": face.get("exact")})
                } else if step["command"] == "model.faces" {
                    json!({"body": step["params"]["body"], "faces": faces})
                } else {
                    json!({"body": step["params"]["body"], "edges": edges})
                }
            };
            Ok(script.iter().map(answer).collect())
        }
    }

    fn compared(source: (Vec<Value>, Vec<Value>), written: (Vec<Value>, Vec<Value>)) -> Value {
        let host = Host([source, written]);
        let mut evidence = Value::Null;
        let one = Expected {
            surfaced: 0,
            solids: 1,
            sheets: 0,
            single_body_regions: 1,
        };
        let outcome = compare_measurements(
            &host,
            Duration::from_secs(1),
            b"history",
            b"original",
            one,
            None,
            "part",
            "check",
            false,
            Some(&mut evidence),
        );
        assert_eq!(outcome, Outcome::Matches);
        evidence["bodies"][0]["checks"]["analytic_faces"]["status"].take()
    }

    #[test]
    fn a_ball_corner_measured_as_free_form_is_there() {
        let source = || {
            body(&[
                ("a", "sphere", 0.0),
                ("b", "sphere", 20.0),
                ("c", "sphere", 40.0),
            ])
        };
        let written = |edit: &dyn Fn(&mut (Vec<Value>, Vec<Value>))| {
            let mut written = body(&[
                ("p", "other", 40.0),
                ("q", "sphere", 0.0),
                ("r", "other", 20.0),
            ]);
            edit(&mut written);
            compared(source(), written)
        };
        assert_eq!(written(&|_| {}), "pass");
        // Face 0 is the free-form corner at 40 mm, edges 0 to 2 bound it.
        type Edit = fn(&mut (Vec<Value>, Vec<Value>));
        let edits: [(&str, Edit); 11] = [
            ("another place", |body| {
                body.0[0]["centroid"][1] = json!(1.001)
            }),
            ("another size", |body| body.0[0]["area"] = json!(6.2835)),
            ("another boundary", |body| body.1[1]["mid"][2] = json!(1.5)),
            // As deep as a display triangle lies inside a round face of this size.
            ("a dent in its middle", |body| {
                body.0[0]["dent"] = json!(0.0078)
            }),
            ("points measured on the mesh", |body| {
                body.0[0]["exact"] = json!(false)
            }),
            ("no index", |body| {
                body.0[0].as_object_mut().unwrap().remove("index");
            }),
            ("another kind", |body| {
                body.0[0]["surface_type"] = json!("torus")
            }),
            ("no boundary", |body| {
                body.1.drain(..3);
            }),
            ("two faces of one name", |body| {
                body.0[1]["name"] = json!("p")
            }),
            ("an unread edge", |body| {
                body.1[0] = json!({"name": "p|pw0"})
            }),
            ("no such face", |body| {
                body.0.remove(0);
                body.1.drain(..3);
            }),
        ];
        for (what, edit) in edits {
            assert_eq!(written(&edit), "fail", "{what}");
        }
    }

    #[test]
    fn a_ball_corner_measured_as_a_torus_without_a_hole_is_there() {
        let source = || body(&[("a", "sphere", 0.0)]);
        let torus = |major: f64, minor: f64, x: f64| {
            let mut written = body(&[("p", "torus", 0.0)]);
            written.0[0]["torus"] =
                json!({"center": [x, 0, 0], "axis": [0, 0, 1], "major": major, "minor": minor});
            compared(source(), written)
        };
        assert_eq!(torus(1e-15, 2.0, 0.0), "pass");
        assert_eq!(torus(0.001, 2.0, 0.0), "fail");
        assert_eq!(torus(0.0, 2.001, 0.0), "fail");
        assert_eq!(torus(0.0, 2.0, 0.001), "fail");
    }

    #[test]
    fn a_cylinder_face_is_found_by_its_place_size_and_boundary() {
        // A quarter of a cylinder of radius 2 about the z axis, 3 high.
        let half = 2.0_f64.sqrt();
        let middle = 4.0 / std::f64::consts::PI;
        let face = |kind: &str| {
            let mut face = json!({"name": "a", "index": 7, "surface_type": kind,
                "area": 3.0 * std::f64::consts::PI, "centroid": [middle, middle, 1.5]});
            if kind == "cylinder" {
                face["cylinder"] = json!({"origin": [0, 0, 9], "axis": [0, 0, -1], "radius": 2.0});
            }
            face
        };
        let edge = |start: V3, mid: V3, end: V3| {
            replayed_edge(
                &json!({"name": "a|b", "start": start, "mid": mid, "end": end,
                "length": 3.0}),
            )
            .unwrap()
        };
        let edges = |lean: f64| {
            [
                edge([2.0, 0.0, 0.0], [half, half, 0.0], [0.0, 2.0, 0.0]),
                edge([2.0, 0.0, 3.0], [half, half, 3.0], [0.0, 2.0, 3.0]),
                edge([2.0, 0.0, 0.0], [2.0 + lean, 0.0, 1.5], [2.0, 0.0, 3.0]),
                edge([0.0, 2.0, 0.0], [0.0, 2.0, 1.5], [0.0, 2.0, 3.0]),
            ]
        };
        let there = |written: Value, lean: f64, lacking: &[(&str, u64)]| {
            let other = json!({"name": "b", "surface_type": "plane"});
            all_there(
                &[face("cylinder")],
                &[written, other],
                &edges(lean),
                lacking,
            )
        };
        let one = &[("cylinder", 1)][..];
        let points = there(face("spline"), 0.0, one).unwrap();
        assert_eq!(points.len(), 1 + 4 * 2 * INSIDE.len());
        for point in &points {
            let [x, y, z] = point.at;
            assert_eq!((point.face, point.source), (7, Some(7)));
            assert!((x.hypot(y) - 2.0).abs() < 1e-12 && (0.0..=3.0).contains(&z));
        }
        // Points off the source's face are not inside (the fifth is on the way to the middle of an
        // edge, where no other is); one has to be left toward each edge.
        let mut on = vec![true; points.len()];
        on[5] = false;
        let left = on_source(points.clone(), &on).unwrap();
        assert_eq!(left.len(), points.len() - 1);
        assert!(left.iter().all(|(_, at)| *at != points[5].at));
        for (on, point) in on.iter_mut().zip(&points) {
            *on = point.edge != 2;
        }
        assert_eq!(on_source(points.clone(), &on), None);
        assert_eq!(on_source(points, &[true]), None);
        // The source trims round faces along fitted curves: its middle may lie a little off.
        let moved = |by: f64| {
            let mut face = face("spline");
            face["centroid"][2] = json!(1.5 + by);
            there(face, 0.0, one).is_some()
        };
        assert!(moved(1e-4));
        assert!(!moved(2e-3));
        // One listed as a cylinder is counted already; one whose edge leaves the cylinder is not
        // it; and one found does not stand for two missing.
        assert_eq!(there(face("cylinder"), 0.0, one), None);
        assert_eq!(there(face("spline"), 0.0001, one), None);
        assert_eq!(there(face("torus"), 0.0, one), None);
        assert_eq!(there(face("spline"), 0.0, &[("cylinder", 2)]), None);
    }

    #[test]
    fn one_face_is_not_two_and_other_kinds_stay_counted() {
        // Two source corners in one place, one replayed.
        let twice = body(&[("a", "sphere", 0.0), ("b", "sphere", 0.0)]);
        let once = || body(&[("p", "other", 0.0), ("q", "other", 9.0)]);
        assert_eq!(compared(twice, once()), "fail");
        // A missing round wall is not made up for by corners that are all there.
        let mut fewer = body(&[("p", "other", 0.0)]);
        fewer.0[1]["surface_type"] = json!("other");
        let source = body(&[("a", "sphere", 0.0)]);
        assert_eq!(compared(source, fewer), "fail");
    }

    #[test]
    fn a_body_without_a_name_keeps_its_count() {
        let host = Host([body(&[("a", "sphere", 0.0)]), body(&[("p", "other", 0.0)])]);
        let eval = |design: &[u8]| {
            let mut value = host.evaluate(design, Duration::ZERO, "").unwrap();
            value["bodies"][0].as_object_mut().unwrap().remove("name");
            parse(&value).unwrap()
        };
        let (source, written) = (eval(b"original"), eval(b"history"));
        let mut found = evidence::measurements(&source, &written);
        confirm(
            &host,
            Duration::ZERO,
            (b"original", &source),
            (b"history", &written),
            &mut found,
        );
        assert_eq!(
            found["bodies"][0]["checks"]["analytic_faces"]["status"],
            "fail"
        );
    }
}
