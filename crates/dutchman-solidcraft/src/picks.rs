//! The names SolidCraft follows a feature's picked edges and faces by.
//!
//! The converter writes each pick as a point. A point says which edge or face was meant only
//! while the body stays as it is: after an edit it may lie on another one, or on none. A feature
//! made in SolidCraft also stores the names of what it picked and finds it by them. So SolidCraft
//! is asked for the names of the finished design's picks, by giving each feature the picks it
//! has, and they are kept where every step still gives the same bodies with them. Regions of a
//! sketch picked by points get the curves around them the same way ([`region_picks`]).

use std::collections::BTreeMap;
use std::io::Cursor;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::evaluator::{failed, SolidCraftEvaluator};
use crate::region_picks;

/// The fields in which SolidCraft keeps the names.
const NAMES: [&str; 3] = ["edge_names", "edge_refs", "face_names"];

/// The most features asked about in one design.
const MOST: usize = 512;

/// How often names that change a step are taken back before all of them are.
const ROUNDS: usize = 8;

/// A feature with picks: its place in the timeline, its id and the fields that hold them.
struct Picking {
    at: usize,
    id: u64,
    picks: Map<String, Value>,
    /// Whether the feature takes whole faces away, also those an earlier step split.
    whole: bool,
}

/// `design` with the names of its picks, or `None` when it has none or they cannot be had.
/// `likely` is given each design with names before its bodies are compared.
pub(crate) fn named(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    timeout: Duration,
    likely: &mut dyn FnMut(&[u8]),
) -> Option<Vec<u8>> {
    let document = document(design)?;
    let mut picking = picking(&document);
    let mut names = if picking.is_empty() || picking.len() > MOST {
        picking.clear();
        BTreeMap::new()
    } else {
        ask(cli, design, &picking, timeout)
    };
    for (at, profiles) in region_picks::by_curves(cli, design, &document, timeout) {
        let feature = document.get("features")?.get(at)?;
        if !picking.iter().any(|known| known.at == at) {
            picking.push(Picking {
                at,
                id: feature.get("id")?.as_u64()?,
                picks: Map::new(),
                whole: false,
            });
        }
        let fields = names.entry(at).or_default();
        fields.insert("profiles".to_owned(), profiles);
    }
    picking.sort_by_key(|feature| feature.at);
    if names.is_empty() {
        return None;
    }
    let places: Vec<usize> = picking.iter().map(|feature| feature.at).collect();
    let before = bodies(cli, design, &places, timeout)?;
    for _ in 0..ROUNDS {
        let written = write(design, &document, &names)?;
        likely(&written);
        let after = bodies(cli, &written, &places, timeout)?;
        let changed = picking
            .iter()
            .zip(before.iter().zip(&after))
            .find(|(_, (before, after))| !same(before, after));
        let Some((feature, _)) = changed else {
            let ends = before.last().zip(after.last());
            return ends
                .is_some_and(|(before, after)| same(before, after))
                .then_some(written);
        };
        // Its own names, or else those of a step before it.
        if names.remove(&feature.at).is_none() {
            names.retain(|at, _| *at > feature.at);
        }
        if names.is_empty() {
            return None;
        }
    }
    None
}

pub(crate) fn document(design: &[u8]) -> Option<Value> {
    let mut archive = zip::ZipArchive::new(Cursor::new(design)).ok()?;
    let entry = archive.by_name("document.json").ok()?;
    serde_json::from_reader(entry).ok()
}

pub(crate) fn id(feature: &Value) -> Option<u64> {
    feature.get("id")?.as_u64()
}

fn point(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|row| row.len() == 3 && row.iter().all(Value::is_number))
}

fn points(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|rows| !rows.is_empty() && rows.iter().all(point))
}

fn picking(document: &Value) -> Vec<Picking> {
    let features = document.get("features").and_then(Value::as_array);
    let feature = |(at, feature): (usize, &Value)| {
        let fields = feature.as_object()?;
        let kind = fields.get("type")?.as_str()?;
        if matches!(kind, "sketch" | "import") || NAMES.iter().any(|key| fields.contains_key(*key))
        {
            return None;
        }
        let picks: Map<String, Value> = fields
            .iter()
            .filter(|(key, value)| match key.as_str() {
                "edges" | "faces" => points(value),
                "face" => point(value),
                "extent" => ["to", "from", "to2"]
                    .iter()
                    .any(|end| value.get(end).is_some_and(point)),
                _ => false,
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        (!picks.is_empty()).then_some(Picking {
            at,
            id: fields.get("id")?.as_u64()?,
            picks,
            whole: kind == "delete_face",
        })
    };
    features
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(feature)
        .collect()
}

/// The names SolidCraft gives the picks, by the place of the feature.
fn ask(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    picking: &[Picking],
    timeout: Duration,
) -> BTreeMap<usize, Map<String, Value>> {
    // Later features first: names change what the steps after them are computed from.
    let commands: Vec<Value> = picking
        .iter()
        .rev()
        .flat_map(|feature| {
            [
                rolled_to(feature.at),
                json!({"command": "timeline.edit",
                    "params": {"feature": feature.id, "set": feature.picks}}),
                json!({"command": "timeline.inspect", "params": {"feature": feature.id}}),
            ]
        })
        .collect();
    let Ok(answers) = cli.run(design, &commands, timeout, "pick names") else {
        return BTreeMap::new();
    };
    picking
        .iter()
        .rev()
        .zip(answers.chunks_exact(3))
        .filter_map(|(feature, answers)| {
            if answers.iter().any(failed) {
                return None;
            }
            let given = answers.last()?.get("pick_names")?.as_object()?;
            let mut names = Map::new();
            for key in NAMES {
                let Some(list) = given.get(key).and_then(Value::as_array) else {
                    continue;
                };
                // Some picks with a name and some without would be told apart by place alone.
                if list.is_empty() || list.iter().any(|name| name.as_str() == Some("")) {
                    continue;
                }
                let list = list.iter().map(|name| match name.as_str() {
                    Some(name) if feature.whole => json!(whole_face(name)),
                    _ => name.clone(),
                });
                names.insert(key.to_owned(), list.collect());
            }
            (!names.is_empty()).then_some((feature.at, names))
        })
        .collect()
}

/// A face's name without the neighbours that tell a piece of it from the others. They are gone
/// when an edit leaves the face in one piece; while there are several, the point decides.
///
/// The ball where rounds of one feature meet is named after one of them, with the others as its
/// neighbours: without those the name is that round's own.
fn whole_face(name: &str) -> &str {
    let Some(inner) = name.strip_suffix(']') else {
        return name;
    };
    let mut open = 1usize;
    for (at, letter) in inner.char_indices().rev() {
        match letter {
            ']' => open = open.saturating_add(1),
            '[' => open = open.saturating_sub(1),
            _ => {}
        }
        if open == 0 {
            return inner
                .get(..at)
                .and_then(|face| face.strip_suffix('#'))
                .filter(|face| !face.is_empty())
                .filter(|face| {
                    let beside = inner.get(at.saturating_add(1)..).unwrap_or_default();
                    !ball(face, beside)
                })
                .unwrap_or(name);
        }
    }
    name
}

/// Whether `face` is a round and all its neighbours, listed in `beside`, are rounds of the same
/// feature.
fn ball(face: &str, beside: &str) -> bool {
    let Some((feature, _)) = face.split_once(":blend(") else {
        return false;
    };
    let mut open = 0usize;
    let mut neighbours = beside.split(|letter| {
        match letter {
            '[' | '(' => open = open.saturating_add(1),
            ']' | ')' => open = open.saturating_sub(1),
            _ => {}
        }
        letter == ',' && open == 0
    });
    !feature.contains(['[', '(', '|'])
        && neighbours.all(|name| {
            name.split_once(":blend(")
                .is_some_and(|(other, _)| other == feature)
        })
}

pub(crate) fn rolled_to(at: usize) -> Value {
    json!({"command": "timeline.rollback", "params": {"position": at.saturating_add(1)}})
}

/// The bodies after the feature at each of `places`, and those the design ends with.
pub(crate) fn bodies(
    cli: &dyn SolidCraftEvaluator,
    design: &[u8],
    places: &[usize],
    timeout: Duration,
) -> Option<Vec<Value>> {
    let look = json!({"command": "document.inspect", "params": {"measure": true}});
    let mut commands = vec![look.clone()];
    commands.extend(places.iter().flat_map(|at| [rolled_to(*at), look.clone()]));
    let answers = cli.run(design, &commands, timeout, "picks").ok()?;
    if answers.len() != commands.len() || answers.iter().any(failed) {
        return None;
    }
    let end = answers.first()?.clone();
    let mut found: Vec<Value> = answers.into_iter().skip(2).step_by(2).collect();
    found.push(end);
    Some(found)
}

/// Whether two looks at a design show the same bodies, and the same steps failing.
pub(crate) fn same(before: &Value, after: &Value) -> bool {
    let rows = |look: &Value, key: &str| -> Vec<Value> {
        look.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let near = |before: &Value, after: &Value, key: &str| match (
        before.get(key).and_then(Value::as_f64),
        after.get(key).and_then(Value::as_f64),
    ) {
        (Some(before), Some(after)) => (before - after).abs() <= 1e-6 * before.abs().max(1.0),
        (None, None) => true,
        _ => false,
    };
    let (old, new) = (rows(before, "bodies"), rows(after, "bodies"));
    old.len() == new.len()
        && rows(before, "failing").len() == rows(after, "failing").len()
        && old.iter().zip(&new).all(|(old, new)| {
            old.get("name") == new.get("name")
                && old.get("faces") == new.get("faces")
                && near(old, new, "volume_mm3")
        })
}

pub(crate) fn write(
    design: &[u8],
    document: &Value,
    names: &BTreeMap<usize, Map<String, Value>>,
) -> Option<Vec<u8>> {
    let mut document = document.clone();
    let features = document.get_mut("features")?.as_array_mut()?;
    for (at, names) in names {
        let feature = features.get_mut(*at)?.as_object_mut()?;
        feature.extend(
            names
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    let archive = zip::ZipArchive::new(Cursor::new(design)).ok()?;
    crate::opening::replace_document(archive, &document, &BTreeMap::new()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers `timeline.edit` with names of its own. A fillet that has its names loses a face
    /// when `spoils` is set.
    #[derive(Debug, Default)]
    struct Host {
        spoils: bool,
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
            _: Duration,
            _: &str,
        ) -> Result<Vec<Value>, String> {
            let document = document(design).ok_or("no document")?;
            let features = document["features"].as_array().ok_or("no features")?;
            self.asked.lock().unwrap().extend(commands.iter().cloned());
            let mut position = features.len();
            Ok(commands
                .iter()
                .map(|command| match command["command"].as_str().unwrap() {
                    "timeline.rollback" => {
                        position = command["params"]["position"].as_u64().unwrap() as usize;
                        json!({"features": features.len()})
                    }
                    "document.inspect" => {
                        let spoilt = self.spoils
                            && features[..position]
                                .iter()
                                .any(|feature| feature.get("edge_names").is_some());
                        json!({"failing": [], "bodies": [{"name": "Body",
                            "faces": if spoilt { 6 } else { 7 }, "volume_mm3": 10.0}]})
                    }
                    "timeline.inspect" => json!({"error": null, "pick_names":
                    if command["params"]["feature"] == 2 {
                        json!({"edge_names": ["F1:top|F1:side#1"], "edge_refs": [{"dir": [0, 0, 1],
                                "merged": [["F1:top", "F2:top"], []]}]})
                    } else {
                        json!({"face_names": ["F1:top#[F1:side#1,F2:blend(F1:top#[F1:a])]"]})
                    }}),
                    _ => json!({"recomputed": 0}),
                })
                .collect())
        }
    }

    fn design() -> Vec<u8> {
        let document = json!({"features": [
            {"id": 1, "type": "extrude", "extent": {"type": "distance", "distance": "5 mm"}},
            {"id": 2, "type": "fillet", "edges": [[0.0, 0.0, 1.0]]},
            {"id": 3, "type": "delete_face", "faces": [[0.0, 1.0, 1.0]]},
        ]});
        crate::container::Container::empty()
            .finish(&document)
            .unwrap()
    }

    fn features(design: &[u8]) -> Vec<Value> {
        document(design).unwrap()["features"]
            .as_array()
            .unwrap()
            .clone()
    }

    #[test]
    fn picks_get_the_names_solidcraft_gives_them() {
        let host = Host::default();
        let written = named(&host, &design(), Duration::from_secs(1), &mut |_| {}).unwrap();
        let features = features(&written);
        assert!(NAMES.iter().all(|key| features[0].get(key).is_none()));
        assert_eq!(features[1]["edge_names"], json!(["F1:top|F1:side#1"]));
        // Every field SolidCraft keeps of an edge is taken as it is.
        assert_eq!(
            features[1]["edge_refs"],
            json!([{"dir": [0, 0, 1], "merged": [["F1:top", "F2:top"], []]}])
        );
        // The face a delete takes away goes whole, also when it is in pieces now.
        assert_eq!(features[2]["face_names"], json!(["F1:top"]));
        // Each feature was given the picks it has, with the design rolled to it, the last first.
        let asked = host.asked.lock().unwrap();
        assert_eq!(asked[0]["params"]["position"], 3);
        assert_eq!(asked[3]["params"]["position"], 2);
        assert_eq!(
            asked[4]["params"],
            json!({"feature": 2, "set": {"edges": [[0.0, 0.0, 1.0]]}})
        );
    }

    #[test]
    fn names_that_change_a_body_are_not_kept() {
        let host = Host {
            spoils: true,
            ..Host::default()
        };
        let written = named(&host, &design(), Duration::from_secs(1), &mut |_| {}).unwrap();
        let features = features(&written);
        assert!(features[1].get("edge_names").is_none());
        assert_eq!(features[2]["face_names"], json!(["F1:top"]));
        // With its names, a design is not asked about again.
        assert!(picking(&document(&written).unwrap())
            .iter()
            .all(|feature| feature.id == 2));
    }

    #[test]
    fn a_whole_face_keeps_the_names_inside_its_own() {
        for (piece, whole) in [
            ("F1:top", "F1:top"),
            ("F1:top@F2.1#[F3:top,F1:side@F2.1]", "F1:top@F2.1"),
            ("F4:blend(F1:a|F1:b#[F1:c])", "F4:blend(F1:a|F1:b#[F1:c])"),
            ("F4:blend(F1:a#[F1:c])#[F2:b[1]]", "F4:blend(F1:a#[F1:c])"),
            ("odd]", "odd]"),
            // A ball between rounds of one feature, and a round beside faces of others.
            (
                "F4:blend(F1:a|F1:b)#[F4:blend(F1:a|F1:c),F4:blend(F1:b#[F1:d,F1:e]|F1:c)]",
                "F4:blend(F1:a|F1:b)#[F4:blend(F1:a|F1:c),F4:blend(F1:b#[F1:d,F1:e]|F1:c)]",
            ),
            (
                "F4:blend(F1:a|F1:b)#[F4:blend(F1:a|F1:c),F5:blend(F1:b|F1:c)]",
                "F4:blend(F1:a|F1:b)",
            ),
        ] {
            assert_eq!(whole_face(piece), whole);
        }
    }
}
