//! Sketches on faces, attached so that they follow their face.
//!
//! The converter writes such a sketch with a point on its face and the plane it was drawn on.
//! Only those the source says lie on a face are attached: a sketch the converter makes of a
//! face's outline follows that face by its link, and where faces of several features are one,
//! the attachment can follow another of them than the link does.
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
#[derive(Clone)]
struct Sketch<'a> {
    at: usize,
    id: u64,
    component: Option<&'a Value>,
    plane: &'a Value,
    /// What tells SolidCraft the face.
    face: Value,
}

/// `design` with the sketches marked [`on_face`] attached to their faces, and the marks of the
/// others taken off, or `None` where none is marked.
pub(crate) fn attached(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    timeout: Duration,
) -> Option<Vec<u8>> {
    let mut document = document(design)?;
    let marked = unmark(document.get_mut("features")?.as_array_mut()?);
    if marked.is_empty() {
        return None;
    }
    let plain = write(design, &document, &BTreeMap::new())?;
    Some(proved(cli, &plain, &document, &marked, timeout).unwrap_or(plain))
}

/// The plane of a sketch the source says lies on a face, given by the point `at` on that face.
/// It waits for its attachment until the design is finished.
pub(crate) fn on_face(plane: &mut Map<String, Value>, at: Value) {
    plane.insert("type".to_owned(), json!("face"));
    plane.insert("at".to_owned(), at);
    plane.insert("anchor".to_owned(), Value::Null);
}

/// Takes the marks of [`on_face`] off, and gives the places of the sketches that had one.
fn unmark(features: &mut [Value]) -> Vec<usize> {
    let mut marked = Vec::new();
    for (at, feature) in features.iter_mut().enumerate() {
        let plane = feature.get_mut("plane").and_then(Value::as_object_mut);
        let Some(plane) = plane.filter(|plane| plane.get("anchor") == Some(&Value::Null)) else {
            continue;
        };
        plane.remove("anchor");
        marked.push(at);
    }
    marked
}

/// `design` with those of its sketches at `marked` attached that change no step.
fn proved(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    document: &Value,
    marked: &[usize],
    timeout: Duration,
) -> Option<Vec<u8>> {
    let features = document.get("features")?.as_array()?;
    let mut planes = ask(cli, design, sketches(features, marked), timeout);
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
        let written = write(design, document, &planes)?;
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

fn sketches<'a>(features: &'a [Value], marked: &[usize]) -> Vec<Sketch<'a>> {
    let sketch = |at: &usize| {
        let feature = features.get(*at)?;
        let plane = feature.get("plane")?;
        Some(Sketch {
            at: *at,
            id: id(feature)?,
            component: feature.get("component"),
            plane,
            face: json!({"face": plane.get("at")}),
        })
    };
    marked.iter().filter_map(sketch).collect()
}

/// The planes with SolidCraft's attachment, by the place of the sketch.
fn ask(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    sketches: Vec<Sketch<'_>>,
    timeout: Duration,
) -> BTreeMap<usize, Map<String, Value>> {
    let (mut found, refused) = redefined(cli, design, sketches, timeout);
    // Where bodies touch, a point is on a face of each.
    let named = exact(cli, design, refused, timeout).unwrap_or_default();
    found.extend(redefined(cli, design, named, timeout).0);
    found
}

/// The planes SolidCraft gives `sketches` on their faces, and the sketches it refuses.
fn redefined<'a>(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    mut sketches: Vec<Sketch<'a>>,
    timeout: Duration,
) -> (BTreeMap<usize, Map<String, Value>>, Vec<Sketch<'a>>) {
    let mut found = BTreeMap::new();
    let mut refused = Vec::new();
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
                        "sketch": sketch.id, "plane": sketch.face}}),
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
        let answered = answers.len() / 3;
        refused.extend(sketches.get(answered).cloned());
        sketches = sketches.split_off(answered.saturating_add(1).min(sketches.len()));
    }
    (found, refused)
}

/// Those of `sketches` whose point one flat face facing their way is given by, each with the
/// body and the number of that face.
fn exact<'a>(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    sketches: Vec<Sketch<'a>>,
    timeout: Duration,
) -> Option<Vec<Sketch<'a>>> {
    if sketches.is_empty() {
        return None;
    }
    let look = json!({"command": "document.inspect", "params": {"measure": false}});
    let commands: Vec<Value> = sketches
        .iter()
        .flat_map(|sketch| [rolled_to(sketch.at), look.clone()])
        .collect();
    let looks = cli.run(design, &commands, timeout, "sketch bodies").ok()?;
    let mut commands = Vec::new();
    // The sketch and the body each answer is about.
    let mut about: Vec<Option<(usize, Value)>> = Vec::new();
    for (k, (sketch, look)) in sketches
        .iter()
        .zip(looks.iter().skip(1).step_by(2))
        .enumerate()
    {
        commands.push(rolled_to(sketch.at));
        about.push(None);
        for body in look.get("bodies").and_then(Value::as_array)? {
            let name = body.get("name")?;
            commands.push(json!({"command": "model.faces", "params": {"body": name}}));
            about.push(Some((k, name.clone())));
        }
    }
    let answers = cli.run(design, &commands, timeout, "sketch faces").ok()?;
    let mut picks: Vec<Vec<Value>> = vec![Vec::new(); sketches.len()];
    for (about, answer) in about.iter().zip(&answers) {
        let Some((k, body)) = about else {
            continue;
        };
        let (sketch, picks) = (sketches.get(*k)?, picks.get_mut(*k)?);
        let faces = answer.get("faces").and_then(Value::as_array);
        for face in faces.into_iter().flatten() {
            if given_by(face, sketch.plane) == Some(true) {
                picks.push(json!({"face": sketch.plane.get("at"), "body": body,
                    "index": face.get("index")?}));
            }
        }
    }
    let one = |(sketch, picks): (Sketch<'a>, Vec<Value>)| {
        let [face]: [Value; 1] = picks.try_into().ok()?;
        Some(Sketch { face, ..sketch })
    };
    Some(sketches.into_iter().zip(picks).filter_map(one).collect())
}

/// Whether `face` is given by the point of `plane` and faces its way.
fn given_by(face: &Value, plane: &Value) -> Option<bool> {
    let from = minus(vector(face.get("point")?)?, vector(plane.get("at")?)?);
    let axis = |key: &str| vector(plane.get("plane")?.get(key)?);
    let normal = cross(axis("x_dir")?, axis("y_dir")?);
    let facing = dot(vector(face.get("plane_normal")?)?, normal);
    Some(dot(from, from) <= OFF * OFF && facing > 0.0)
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
    /// the face, about the point (1, 2). It cannot attach the sketches in `refused`, and those
    /// in `touching` only by the number of the face. A step on an attached sketch in `moved`
    /// gives another body.
    #[derive(Debug, Default)]
    struct Host {
        refused: Vec<u64>,
        touching: Vec<u64>,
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
                        let sketch = params["sketch"].as_u64().unwrap();
                        let numbered = params["plane"].get("index").is_some();
                        if self.refused.contains(&sketch)
                            || (self.touching.contains(&sketch) && !numbered)
                        {
                            break;
                        }
                        json!({"attachment": "exact_face"})
                    }
                    // Two faces against each other at the point of the first sketch.
                    "model.faces" => json!({"faces": [
                        {"index": 3, "point": [2, 3, 4], "plane_normal": [0, 0, -1]},
                        {"index": 5, "point": [2, 3, 4], "plane_normal": [0, 0, 1]},
                        {"index": 7, "point": [8, 3, 4], "plane_normal": [0, 0, 1]}]}),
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
                "at": [id, 3.0, 4.0], "anchor": null, "plane": {"origin": origin, "x_dir": x, "y_dir": y}}})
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
    fn a_point_where_two_faces_touch_is_told_by_the_face_that_faces_the_same_way() {
        let [origin, x, y] = DRAWN;
        let host = Host {
            touching: vec![2, 4],
            ..Host::default()
        };
        let planes = planes(&host, &design(origin, x, y)).unwrap();
        assert!(planes[0].get("anchor").is_some());
        // No face is given by the point of the second sketch.
        assert!(planes[1].get("anchor").is_none());
        let asked = host.asked.into_inner().unwrap();
        assert_eq!(
            asked.last().unwrap()["plane"],
            json!({"face": [2, 3.0, 4.0], "body": "Body", "index": 5})
        );
    }

    #[test]
    fn a_sketch_off_its_face_or_facing_the_other_way_stays_on_its_plane() {
        let [origin, x, y] = DRAWN;
        let host = Host::default();
        for design in [
            design([5.0, 0.0, 4.1], x, y),
            design(origin, y, x),
            design(origin, x, [0.0, -0.8, 0.6]),
        ] {
            let planes = planes(&host, &design).unwrap();
            assert!(planes.iter().all(|plane| plane.get("anchor").is_none()));
        }
    }

    #[test]
    fn only_a_sketch_the_source_puts_on_a_face_is_attached() {
        let [origin, x, y] = DRAWN;
        let marked = design(origin, x, y);
        let mut plain = document(&marked).unwrap();
        unmark(plain["features"].as_array_mut().unwrap());
        let plain = write(&marked, &plain, &BTreeMap::new()).unwrap();
        assert_eq!(planes(&Host::default(), &plain), None);
    }
}
