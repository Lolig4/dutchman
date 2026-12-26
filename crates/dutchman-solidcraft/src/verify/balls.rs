//! Ball faces SolidCraft measures as free-form ones.
//!
//! The corner where round edges meet is a piece of a ball. SolidCraft may build it as a
//! free-form surface that describes the ball exactly, and then counts one spherical face fewer
//! than the source has. A count can't tell that from a missing face, the faces themselves can:
//! each ball face of the source has to be there as a face of its own, in the same place, with the
//! same area and with its whole boundary on that ball.

use std::time::Duration;

use serde_json::{json, Value};

use super::{evidence::vector, replayed_edge, Eval, ReplayedEdge};
use crate::tolerances::FACE_POSITION_MM;
use crate::SolidCraftEvaluator;

type V3 = [f64; 3];

/// Bodies with more faces or edges than this keep their counts.
const LIMIT: usize = 20_000;

/// A face of the source that lies on a ball.
struct Ball {
    center: V3,
    radius: f64,
    centroid: V3,
    area: f64,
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

impl Ball {
    fn read(face: &Value) -> Option<Self> {
        let sphere = face.get("sphere")?;
        Some(Self {
            center: vector(sphere.get("center"))?,
            radius: sphere
                .get("radius")?
                .as_f64()
                .filter(|radius| radius.is_finite() && *radius > FACE_POSITION_MM)?,
            centroid: vector(face.get("centroid"))?,
            area: area(face)?,
        })
    }

    /// Whether `face`, bounded by `edges`, is this one: as large as it to within a shift of
    /// [`FACE_POSITION_MM`] along the ball's radius, in its place, and with its boundary on the
    /// ball.
    fn is(&self, face: &Value, edges: &[&ReplayedEdge]) -> bool {
        let on = |p: V3| (distance(p, self.center) - self.radius).abs() <= FACE_POSITION_MM;
        let shift = 2.0 * FACE_POSITION_MM * self.area / self.radius;
        matches!(kind(face), Some("sphere" | "other"))
            && area(face).is_some_and(|area| (area - self.area).abs() <= shift)
            && vector(face.get("centroid"))
                .is_some_and(|at| distance(at, self.centroid) <= FACE_POSITION_MM)
            && !edges.is_empty()
            && edges
                .iter()
                .all(|edge| [edge.start, edge.mid, edge.end].into_iter().all(on))
    }
}

/// Whether every ball face among the source's `faces` is one of the `written` ones, each
/// another one.
fn all_there(faces: &[Value], written: &[Value], edges: &[ReplayedEdge]) -> Option<bool> {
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
    let mut balls = 0usize;
    for face in faces.iter().filter(|face| kind(face) == Some("sphere")) {
        let ball = Ball::read(face)?;
        balls = balls.saturating_add(1);
        let found = written
            .iter()
            .zip(&around)
            .zip(&mut taken)
            .find(|((face, edges), taken)| !**taken && ball.is(face, edges));
        let Some((_, taken)) = found else {
            return Some(false);
        };
        *taken = true;
    }
    Some(balls > 0)
}

/// Whether the replay lacks spherical faces and nothing else by their counts: `check` is a
/// failed comparison of them.
fn only_balls_missing(check: &Value) -> bool {
    let count = |side: &str, kind: &str| check.get(side)?.get(kind)?.as_u64();
    let enough = |kind: &str| {
        count("source", kind)
            .zip(count("written", kind))
            .is_some_and(|(source, written)| written >= source)
    };
    check.get("status").and_then(Value::as_str) == Some("fail")
        && ["plane", "cylinder", "cone"].into_iter().all(enough)
        && count("source", "sphere") > count("written", "sphere")
}

/// Passes the count of analytic faces in `evidence` for each body whose ball faces are all in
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
        if !only_balls_missing(check) {
            continue;
        }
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
            all_there(&faces, &there, &edges)
        })();
        if let (Some(true), Some(fields)) = (proven, check.as_object_mut()) {
            fields.insert("status".to_owned(), json!("pass"));
            fields.insert(
                "reason".to_owned(),
                json!("each spherical source face has a replayed face of its own with its place, area and boundary; SolidCraft measures some of them as free-form"),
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
            faces.push(corner(name, kind, *x));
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
                if step["command"] == "model.faces" {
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
        let edits: [(&str, Edit); 8] = [
            ("another place", |body| {
                body.0[0]["centroid"][1] = json!(1.001)
            }),
            ("another size", |body| body.0[0]["area"] = json!(6.2835)),
            ("another boundary", |body| body.1[1]["mid"][2] = json!(1.5)),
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
