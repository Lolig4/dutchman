//! Sketches on faces, attached so that they follow their face.
//!
//! The converter writes such a sketch with a point on its face and the plane it was drawn on.
//! SolidCraft leaves that plane where it is after an edit: a sketch follows its face only with
//! the attachment SolidCraft itself makes. So SolidCraft is asked to put each sketch of the
//! finished design on its face, and the attachment is kept, turned to the axes the sketch was
//! drawn with, where every step still gives the same bodies.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::evaluator::{failed, SolidCraftEvaluator};
use crate::picks::{bodies, document, id, rolled_to, same, write};

/// How often SolidCraft is asked again without a sketch it cannot attach, and how often
/// attachments that change a step are taken back.
const ROUNDS: usize = 32;

/// How far (mm) the plane a sketch was drawn on may be from its face.
const OFF: f64 = 1e-5;

/// How far a direction of the sketch may be out of the plane of its face.
const TURNED: f64 = 1e-9;

type Vector = [f64; 3];

/// A sketch on a face: its place in the timeline, its id and its part.
struct Sketch<'a> {
    at: usize,
    id: u64,
    component: Option<&'a Value>,
    plane: &'a Value,
}

/// `design` with its sketches attached to their faces, or `None` where none can be.
pub(crate) fn attached(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    timeout: Duration,
) -> Option<Vec<u8>> {
    let document = document(design)?;
    let features = document.get("features")?.as_array()?;
    let mut planes = ask(cli, design, sketches(features), timeout);
    // The steps that show whether a sketch moved, each with the sketches it takes.
    let mut steps: Vec<(usize, Vec<usize>)> = Vec::new();
    for (at, feature) in features.iter().enumerate() {
        let taken: Vec<usize> = planes
            .keys()
            .copied()
            .filter(|sketch| *sketch < at)
            .filter(|sketch| {
                features
                    .get(*sketch)
                    .and_then(id)
                    .is_some_and(|id| takes(feature, id))
            })
            .collect();
        if !taken.is_empty() {
            steps.push((at, taken));
        }
    }
    let places: Vec<usize> = steps.iter().map(|(at, _)| *at).collect();
    if planes.is_empty() {
        return None;
    }
    let before = bodies(cli, design, &places, timeout)?;
    for _ in 0..ROUNDS {
        if planes.is_empty() {
            return None;
        }
        let written = write(design, &document, &planes)?;
        let after = bodies(cli, &written, &places, timeout)?;
        let changed = before.iter().zip(&after).position(|(a, b)| !same(a, b));
        let Some(changed) = changed else {
            return Some(written);
        };
        // The sketches of that step, or else all that a step before it takes.
        let count = planes.len();
        match steps.get(changed) {
            Some((at, taken)) => {
                planes.retain(|sketch, _| !taken.contains(sketch));
                if planes.len() == count {
                    planes.retain(|sketch, _| sketch > at);
                }
            }
            None => planes.clear(),
        }
        if planes.len() == count {
            return None;
        }
    }
    None
}

/// Whether anything in `value` refers to the sketch `sketch`.
fn takes(value: &Value, sketch: u64) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            (key.contains("sketch") && value.as_u64() == Some(sketch)) || takes(value, sketch)
        }),
        Value::Array(rows) => rows.iter().any(|row| takes(row, sketch)),
        _ => false,
    }
}

fn sketches(features: &[Value]) -> Vec<Sketch<'_>> {
    let sketch = |(at, feature)| {
        let plane = Value::get(feature, "plane")?;
        let on_face = plane.get("type")?.as_str()? == "face" && plane.get("anchor").is_none();
        (on_face && feature.get("type")?.as_str()? == "sketch").then_some(Sketch {
            at,
            id: id(feature)?,
            component: feature.get("component"),
            plane,
        })
    };
    features.iter().enumerate().filter_map(sketch).collect()
}

/// The planes with SolidCraft's attachment, by the place of the sketch.
fn ask(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    mut sketches: Vec<Sketch<'_>>,
    timeout: Duration,
) -> BTreeMap<usize, Map<String, Value>> {
    let mut found = BTreeMap::new();
    for _ in 0..ROUNDS {
        if sketches.is_empty() {
            break;
        }
        let commands: Vec<Value> = sketches
            .iter()
            .flat_map(|sketch| {
                [
                    rolled_to(sketch.at),
                    json!({"command": "sketch.redefine", "params": {
                        "sketch": sketch.id,
                        "plane": {"face": sketch.plane.get("at")}}}),
                    json!({"command": "timeline.inspect", "params": {"feature": sketch.id}}),
                ]
            })
            .collect();
        let Ok(answers) = cli.run_to_refusal(design, &commands, timeout, "sketch faces") else {
            break;
        };
        for (sketch, answers) in sketches.iter().zip(answers.as_chunks::<3>().0) {
            if answers.iter().any(failed) {
                continue;
            }
            let made = answers.last().and_then(|a| a.pointer("/definition/plane"));
            if let Some(plane) = made.and_then(|made| turned(made, sketch)) {
                let fields = Map::from_iter([("plane".to_owned(), plane)]);
                found.insert(sketch.at, fields);
            }
        }
        // SolidCraft stops at a sketch it cannot attach.
        let answered = answers.len() / 3 + 1;
        sketches = sketches.split_off(answered.min(sketches.len()));
    }
    found
}

/// The attached plane `made`, on which SolidCraft draws with axes of its own, for the frame
/// `sketch` was drawn in. `None` where that is no frame on the face, or the face is another
/// part's.
fn turned(made: &Value, sketch: &Sketch<'_>) -> Option<Value> {
    let anchor = made.get("anchor")?;
    if anchor.get("component") != sketch.component || anchor.get("placement").is_some() {
        return None;
    }
    let frame = |plane: &Value| {
        let plane = plane.get("plane")?;
        Some([
            vector(plane.get("origin")?)?,
            vector(plane.get("x_dir")?)?,
            vector(plane.get("y_dir")?)?,
        ])
    };
    let [origin, x, y] = frame(made)?;
    let [drawn, drawn_x, drawn_y] = frame(sketch.plane)?;
    let normal = cross(x, y);
    let from = minus(drawn, origin);
    let flat = dot(cross(drawn_x, drawn_y), normal) > 0.0
        && [drawn_x, drawn_y]
            .iter()
            .all(|axis| dot(*axis, normal).abs() <= TURNED);
    if !flat || dot(from, normal).abs() > OFF {
        return None;
    }
    // The stored numbers are in the axes of the face itself.
    let pair = |key: &str| {
        let pair = anchor.get(key)?.as_array()?;
        Some([pair.first()?.as_f64()?, pair.get(1)?.as_f64()?])
    };
    let ([u, v], [cos, sin]) = (pair("coordinates")?, pair("x_axis")?);
    let on_face = |along: [f64; 2]| {
        [
            cos.mul_add(along[0], -sin * along[1]),
            sin.mul_add(along[0], cos * along[1]),
        ]
    };
    let [right, up] = on_face([dot(from, x), dot(from, y)]);
    let axis = on_face([dot(drawn_x, x), dot(drawn_x, y)]);
    let mut plane = made.clone();
    let fields = plane.as_object_mut()?;
    fields.insert("plane".to_owned(), sketch.plane.get("plane")?.clone());
    fields.insert("at".to_owned(), sketch.plane.get("at")?.clone());
    let anchor = fields.get_mut("anchor")?.as_object_mut()?;
    anchor.insert("coordinates".to_owned(), json!([u + right, v + up]));
    anchor.insert("x_axis".to_owned(), json!(axis));
    Some(plane)
}

fn vector(value: &Value) -> Option<Vector> {
    let rows = value.as_array()?;
    Some([
        rows.first()?.as_f64()?,
        rows.get(1)?.as_f64()?,
        rows.get(2)?.as_f64()?,
    ])
}

fn dot(a: Vector, b: Vector) -> f64 {
    a[0].mul_add(b[0], a[1].mul_add(b[1], a[2] * b[2]))
}

fn minus(a: Vector, b: Vector) -> Vector {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Vector, b: Vector) -> Vector {
    [
        a[1].mul_add(b[2], -a[2] * b[1]),
        a[2].mul_add(b[0], -a[0] * b[2]),
        a[0].mul_add(b[1], -a[1] * b[0]),
    ]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Attaches sketches to the plane z = 4, with axes of its own: a quarter turn from those of
    /// the face, about the point (1, 2). It cannot attach the sketches in `refused`. A step on
    /// an attached sketch in `moved` gives another body.
    #[derive(Debug, Default)]
    struct Host {
        refused: Vec<u64>,
        moved: Vec<u64>,
        asked: Mutex<Vec<Value>>,
    }

    impl SolidCraftEvaluator for Host {
        fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
            Err("not asked for".to_owned())
        }

        fn run(
            &self,
            design: &[u8],
            commands: &[Value],
            timeout: Duration,
            label: &str,
        ) -> Result<Vec<Value>, String> {
            let answers = self.run_to_refusal(design, commands, timeout, label)?;
            let whole = answers.len() == commands.len();
            whole.then_some(answers).ok_or("refused".to_owned())
        }

        fn run_to_refusal(
            &self,
            design: &[u8],
            commands: &[Value],
            _: Duration,
            _: &str,
        ) -> Result<Vec<Value>, String> {
            let document = document(design).unwrap();
            let features = document["features"].as_array().unwrap();
            let mut position = features.len();
            let mut out = Vec::new();
            for command in commands {
                let params = &command["params"];
                out.push(match command["command"].as_str().unwrap() {
                    "timeline.rollback" => {
                        position = params["position"].as_u64().unwrap() as usize;
                        json!({})
                    }
                    "sketch.redefine" => {
                        self.asked.lock().unwrap().push(params.clone());
                        if self.refused.contains(&params["sketch"].as_u64().unwrap()) {
                            break;
                        }
                        json!({"attachment": "exact_face"})
                    }
                    "timeline.inspect" => json!({"definition": {"plane": {
                        "type": "face", "at": [0, 0, 4], "name": "F1:top#[F1:a]",
                        "plane": {"origin": [1.0, 2.0, 4.0], "x_dir": [0.0, 1.0, 0.0],
                            "y_dir": [-1.0, 0.0, 0.0]},
                        "anchor": {"component": 7, "coordinates": [1.0, 2.0],
                            "x_axis": [0.0, 1.0], "target": {"name": "F1:top"}}}}}),
                    _ => {
                        let spoilt = features[..position].iter().any(|feature| {
                            feature.pointer("/plane/anchor").is_some()
                                && self.moved.contains(&feature["id"].as_u64().unwrap())
                        });
                        json!({"failing": [], "bodies": [{"name": "Body", "faces": 6,
                            "volume_mm3": if spoilt { 11.0 } else { 10.0 }}]})
                    }
                });
            }
            Ok(out)
        }
    }

    fn design(origin: [f64; 3], x: [f64; 3], y: [f64; 3]) -> Vec<u8> {
        let sketch = |id: u64| {
            json!({"id": id, "type": "sketch", "component": 7, "plane": {"type": "face",
                "at": [id, 3.0, 4.0], "plane": {"origin": origin, "x_dir": x, "y_dir": y}}})
        };
        let document = json!({"features": [
            sketch(2),
            {"id": 3, "type": "extrude", "sketch": 2},
            sketch(4),
            {"id": 5, "type": "extrude", "sketch": 4},
        ]});
        crate::container::Container::empty()
            .finish(&document)
            .unwrap()
    }

    fn planes(host: &Host, design: &[u8]) -> Option<Vec<Value>> {
        let written = document(&attached(host, design, Duration::from_secs(1))?).unwrap();
        let features = written["features"].as_array().unwrap();
        Some([0, 2].map(|at| features[at]["plane"].clone()).to_vec())
    }

    const DRAWN: [[f64; 3]; 3] = [[5.0, 0.0, 4.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]];

    #[test]
    fn a_sketch_is_attached_to_its_face_with_the_axes_it_was_drawn_with() {
        let [origin, x, y] = DRAWN;
        let host = Host::default();
        for (id, plane) in [2, 4]
            .iter()
            .zip(planes(&host, &design(origin, x, y)).unwrap())
        {
            assert_eq!(plane["anchor"]["coordinates"], json!([5.0, 0.0]));
            assert_eq!(plane["anchor"]["x_axis"], json!([-1.0, 0.0]));
            assert_eq!(plane["anchor"]["target"], json!({"name": "F1:top"}));
            assert_eq!(plane["plane"]["origin"], json!(origin));
            assert_eq!(plane["plane"]["x_dir"], json!(x));
            assert_eq!(plane["at"], json!([id, 3.0, 4.0]));
        }
        let asked = host.asked.into_inner().unwrap();
        assert_eq!(
            asked[0],
            json!({"sketch": 2, "plane": {"face": [2, 3.0, 4.0]}})
        );
    }

    #[test]
    fn a_sketch_that_cannot_be_attached_leaves_the_others_attached() {
        let [origin, x, y] = DRAWN;
        let refused = Host {
            refused: vec![2],
            ..Host::default()
        };
        let moved = Host {
            moved: vec![2],
            ..Host::default()
        };
        for host in [refused, moved] {
            let planes = planes(&host, &design(origin, x, y)).unwrap();
            assert!(planes[0].get("anchor").is_none());
            assert!(planes[1].get("anchor").is_some());
        }
    }

    #[test]
    fn a_sketch_off_its_face_or_facing_the_other_way_stays_on_its_plane() {
        let [origin, x, y] = DRAWN;
        let host = Host::default();
        assert_eq!(planes(&host, &design([5.0, 0.0, 4.1], x, y)), None);
        assert_eq!(planes(&host, &design(origin, y, x)), None);
        assert_eq!(planes(&host, &design(origin, x, [0.0, -0.8, 0.6])), None);
    }
}
