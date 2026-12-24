//! The names a history's bodies have once it stands in the assembly. SolidCraft names the
//! pieces of a split body itself, in an order that depends on the ids of the features, and an
//! assembly gives them new ids: a name read from the replay of the part alone may then mean
//! another piece. The bodies tell which name is which: both replays hold the same ones.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::History;
use crate::verify::Placed;

/// The bodies after each feature, by its id, up to the first feature that did not rebuild.
pub(crate) type Steps = BTreeMap<u64, Vec<(String, Placed)>>;

const LISTS: [&str; 3] = ["bodies", "tools", "targets"];
const SINGLES: [&str; 3] = ["target", "body", "path_body"];

/// What differs in the written history from one renamed word for word.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct AsWritten {
    /// The operands of the features that name other pieces: place, field and value.
    operands: Vec<(usize, &'static str, Value)>,
    /// The bodies at the end, by the name renaming word for word gives each.
    names: BTreeMap<String, String>,
}

impl AsWritten {
    /// Corrects the names in `history`, which has been renamed. Whether they were measured.
    pub(crate) fn apply(self, history: &mut History) -> bool {
        for (at, key, value) in self.operands {
            if let Some(fields) = history.features.get_mut(at).and_then(Value::as_object_mut) {
                fields.insert(key.to_owned(), value);
            }
        }
        if self.names.is_empty() {
            return false;
        }
        let name = |old: &str| {
            self.names
                .get(old)
                .cloned()
                .unwrap_or_else(|| old.to_owned())
        };
        history.looks = std::mem::take(&mut history.looks)
            .into_iter()
            .map(|(old, look)| (name(&old), look))
            .collect();
        for old in &mut history.hidden_bodies {
            *old = name(old);
        }
        for face in &mut history.face_looks {
            if let Some(body) = face.get_mut("body") {
                if let Some(old) = body.as_str() {
                    *body = Value::String(name(old));
                }
            }
        }
        if history.replayed_bodies.is_some() {
            history.replayed_bodies = Some(self.names.into_values().collect());
        }
        true
    }
}

/// The operand names of `feature`, by field.
fn operands(feature: &Value) -> impl Iterator<Item = (&'static str, Vec<&str>)> {
    let lists = LISTS.into_iter().filter_map(|key| {
        let names = feature.get(key)?.as_array()?;
        Some((key, names.iter().filter_map(Value::as_str).collect()))
    });
    let singles = SINGLES
        .into_iter()
        .filter_map(|key| Some((key, vec![feature.get(key)?.as_str()?])));
    lists.chain(singles)
}

/// Whether both replays hold this body: one place, volume and number of faces.
fn same(a: &Placed, b: &Placed) -> bool {
    let (Some(at), Some(other)) = (a.center, b.center) else {
        return false;
    };
    let volumes = match (a.volume, b.volume) {
        (Some(a), Some(b)) => (a - b).abs() <= 1e-6 * a.abs().max(b.abs()),
        (a, b) => a.is_none() && b.is_none(),
    };
    volumes && a.faces == b.faces && at.iter().zip(&other).all(|(a, b)| (a - b).abs() <= 1e-3)
}

/// The name in `written` of the body `alone` calls `name`; `word`, its name renamed word for
/// word, where several bodies are alike and it is one of them.
fn found(
    name: &str,
    word: &str,
    alone: &[(String, Placed)],
    written: &[(String, Placed)],
) -> Option<String> {
    let (_, body) = alone.iter().find(|(other, _)| other == name)?;
    let fits: Vec<&String> = written
        .iter()
        .filter(|(_, other)| same(body, other))
        .map(|(name, _)| name)
        .collect();
    match fits.as_slice() {
        [one] => Some((*one).clone()),
        several => several
            .iter()
            .find(|fit| *fit == &word)
            .map(|fit| (*fit).clone()),
    }
}

/// Whether both replays hold the same bodies.
fn alike(alone: &[(String, Placed)], written: &[(String, Placed)]) -> bool {
    let mut left: Vec<&Placed> = written.iter().map(|(_, body)| body).collect();
    alone.len() == written.len()
        && alone.iter().all(|(_, body)| {
            let fit = left.iter().position(|other| same(body, other));
            fit.map(|at| left.swap_remove(at)).is_some()
        })
}

impl History {
    /// Whether SolidCraft gave `name` itself, to a piece of a body a feature names.
    fn self_named(&self, name: &str) -> bool {
        let names: BTreeSet<&str> = self
            .features
            .iter()
            .filter_map(|feature| feature.get("body_names").and_then(Value::as_array))
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        !names.contains(name)
            && name
                .strip_suffix(')')
                .and_then(|name| name.rsplit_once(" ("))
                .is_some_and(|(_, number)| {
                    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
                })
    }

    /// Whether a name in it may be that of a piece: one SolidCraft gave, or one used after a
    /// feature that can split a body, whose pieces share the names between them.
    pub(crate) fn names_pieces(&self) -> bool {
        let splits = |feature: &Value| {
            let is = |key: &str, words: &[&str]| {
                feature
                    .get(key)
                    .and_then(Value::as_str)
                    .is_some_and(|word| words.contains(&word))
            };
            is("operation", &["cut", "intersect"]) || is("type", &["split", "split_body", "hole"])
        };
        let mut later = self
            .features
            .iter()
            .skip_while(|feature| !splits(feature))
            .skip(1);
        later.any(|feature| operands(feature).next().is_some())
            || self
                .looks
                .keys()
                .chain(&self.hidden_bodies)
                .any(|name| self.self_named(name))
            || self
                .face_looks
                .iter()
                .filter_map(|face| face.get("body")?.as_str())
                .any(|name| self.self_named(name))
    }

    /// The bodies at the end, when `steps` holds them after every feature and all have names.
    pub(crate) fn last_step(&self, mut steps: Steps) -> Option<Vec<(String, Placed)>> {
        let ids: Vec<u64> = self
            .features
            .iter()
            .filter(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            .map(|feature| feature.get("id")?.as_u64())
            .collect::<Option<_>>()?;
        if !ids.iter().all(|id| steps.contains_key(id)) {
            return None;
        }
        let last = steps.remove(ids.last()?)?;
        last.iter()
            .all(|(name, _)| !name.is_empty())
            .then_some(last)
    }

    /// The first source feature whose join, cut or intersection leaves more bodies in the replay
    /// than the source records after it, counted from those both hold before it. The replay may
    /// hold bodies the source does not list, but a step that splits one off made another shape.
    pub(crate) fn splits_off(&self, steps: &Steps) -> Option<(usize, String)> {
        let mut before: Option<(usize, usize)> = None;
        for feature in &self.features {
            let text = |key: &str| feature.get(key).and_then(Value::as_str);
            if text("type") == Some("sketch") {
                continue;
            }
            let id = feature.get("id")?.as_u64()?;
            let replayed = steps.get(&id)?.len();
            let recorded = self.stored_bodies.get(&id).map(Vec::len);
            if let (Some((held, listed)), Some(recorded)) = (before, recorded) {
                let more = replayed.saturating_sub(held);
                if matches!(text("operation"), Some("join" | "cut" | "intersect"))
                    && more > recorded.saturating_sub(listed)
                {
                    return Some((
                        *self.sources.get(&id)?,
                        format!(
                            "{}it leaves {replayed} bodies of the {held} before it, where the source goes from {listed} to {recorded}",
                            super::CONTRADICTED
                        ),
                    ));
                }
            }
            before = recorded.map(|recorded| (replayed, recorded));
        }
        None
    }

    /// The names its bodies have as `written`: this history with its bodies renamed and its
    /// features under the ids they get in the assembly, with `replayed_bodies` left as this
    /// one's. `measure` replays a history step by step. `Err` names the first source feature
    /// the written history does not repeat, and why.
    pub(crate) fn as_written(
        &self,
        renamed: impl FnOnce(&mut History),
        measure: &mut dyn FnMut(&History) -> Steps,
    ) -> Result<AsWritten, (usize, String)> {
        if !self.names_pieces() {
            return Ok(AsWritten::default());
        }
        let alone = measure(self);
        let id = |feature: &Value| feature.get("id").and_then(Value::as_u64);
        let steps: Vec<(usize, &Value, u64)> = self
            .features
            .iter()
            .enumerate()
            .filter(|(_, feature)| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            .filter_map(|(at, feature)| Some((at, feature, id(feature)?)))
            .collect();
        let last: Vec<String> = steps
            .last()
            .and_then(|(_, _, id)| alone.get(id))
            .map(|bodies| bodies.iter().map(|(name, _)| name.clone()).collect())
            .unwrap_or_default();
        let mut written = self.clone();
        written.replayed_bodies = Some(last.clone());
        renamed(&mut written);
        let words = written.replayed_bodies.take().unwrap_or_default();
        let stop = |feature: &Value, own: u64, why: &str| {
            let label = feature.get("name").and_then(Value::as_str).unwrap_or("?");
            let source = self.sources.get(&own).copied().unwrap_or(0);
            Err((
                source,
                format!("feature \"{label}\" {why} once it stands in the assembly"),
            ))
        };
        let mut changed: BTreeMap<(usize, &'static str), Value> = BTreeMap::new();
        // Every round but the last corrects a feature; the ones before it stay as they are.
        'rounds: for _ in 0..=steps.len() {
            let there = measure(&written);
            let mut before: Option<(&Vec<(String, Placed)>, &Vec<(String, Placed)>)> = None;
            for (at, feature, own) in &steps {
                let Some(place) = written.features.get(*at) else {
                    break;
                };
                let mut fields: Vec<(&'static str, Value)> = Vec::new();
                for ((key, names), (_, words)) in operands(feature).zip(operands(place)) {
                    let mut now = Vec::new();
                    for (name, word) in names.iter().zip(&words) {
                        let known = before
                            .filter(|(alone, _)| alone.iter().any(|(other, _)| other == name));
                        now.push(match known {
                            Some((alone, there)) => match found(name, word, alone, there) {
                                Some(name) => name,
                                None => {
                                    return stop(
                                        feature,
                                        *own,
                                        &format!("does not find its body \"{name}\""),
                                    )
                                }
                            },
                            // Nothing measured says which piece SolidCraft calls so.
                            None if self.self_named(name) => {
                                return stop(
                                    feature,
                                    *own,
                                    &format!("cannot tell its body \"{name}\" from the others"),
                                )
                            }
                            None => (*word).to_owned(),
                        });
                    }
                    if now.iter().ne(words.iter()) {
                        let value = match now.as_slice() {
                            [one] if SINGLES.contains(&key) => Value::from(one.as_str()),
                            _ => Value::from(now),
                        };
                        fields.push((key, value));
                    }
                }
                if !fields.is_empty() {
                    if let Some(place) =
                        written.features.get_mut(*at).and_then(Value::as_object_mut)
                    {
                        for (key, value) in fields {
                            place.insert(key.to_owned(), value.clone());
                            changed.insert((*at, key), value);
                        }
                    }
                    continue 'rounds;
                }
                let new = written.features.get(*at).and_then(id);
                before = match (alone.get(own), new.and_then(|new| there.get(&new))) {
                    (Some(alone), Some(there)) if alike(alone, there) => Some((alone, there)),
                    (Some(_), Some(_)) => return stop(feature, *own, "leaves other bodies"),
                    (Some(_), None) => return stop(feature, *own, "does not rebuild"),
                    (None, _) => None,
                };
            }
            let mut names = BTreeMap::new();
            if let Some((alone, there)) = before {
                for (name, word) in last.iter().zip(&words) {
                    if let Some(name) = found(name, word, alone, there) {
                        names.insert(word.clone(), name);
                    }
                }
            }
            let operands = changed
                .into_iter()
                .map(|((at, key), value)| (at, key, value))
                .collect();
            return Ok(AsWritten { operands, names });
        }
        Ok(AsWritten::default())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(name: &str, x: f64, volume: f64) -> (String, Placed) {
        let placed = Placed {
            lengths: None,
            center: Some([x, 0.0, 0.0]),
            size: Some(10.0),
            volume: Some(volume),
            faces: Some(6),
            kernel_faces: Some(6),
        };
        (name.to_owned(), placed)
    }

    /// A body cut into three, one of whose pieces a join then grows.
    fn split() -> History {
        History {
            features: vec![
                json!({"id": 1, "name": "Base", "type": "extrude", "operation": "new_body", "body_names": ["Part"]}),
                json!({"id": 2, "name": "Slots", "type": "extrude", "operation": "cut"}),
                json!({"id": 3, "name": "Join", "type": "extrude", "operation": "join", "targets": ["Part (1)"]}),
            ],
            sources: BTreeMap::from([(1, 10), (2, 11), (3, 12)]),
            looks: BTreeMap::from([("Part (2)".to_owned(), json!("red"))]),
            replayed_bodies: Some(Vec::new()),
            ..History::default()
        }
    }

    /// Names the outer pieces by their order alone, and the other way round under later ids.
    fn replay(history: &History, joins: bool) -> Steps {
        let first = history.features[0]["id"].as_u64().unwrap();
        let part = history.features[0]["body_names"][0].as_str().unwrap();
        let (left, right) = if first < 50 { (1, 2) } else { (2, 1) };
        let name = |n: u32| format!("{part} ({n})");
        let cut = vec![
            body(part, 0.0, 100.0),
            body(&name(left), -20.0, 5.0),
            body(&name(right), 20.0, 6.0),
        ];
        let mut joined = cut.clone();
        for (name, placed) in &mut joined {
            if history.features[2]["targets"] == json!([name.clone()]) && joins {
                placed.volume = placed.volume.map(|volume| volume + 1.0);
            }
        }
        BTreeMap::from([
            (first, vec![body(part, 0.0, 120.0)]),
            (first + 1, cut),
            (first + 2, joined),
        ])
    }

    fn placed_in_assembly(history: &mut History) {
        history.rename_bodies(
            "Second",
            &mut ["Part".to_owned()].into_iter().collect(),
            false,
        );
        for feature in &mut history.features {
            feature["id"] = json!(feature["id"].as_u64().unwrap() + 80);
        }
    }

    #[test]
    fn a_piece_keeps_its_place_where_new_ids_give_it_another_name() {
        let history = split();
        let written = history
            .as_written(placed_in_assembly, &mut |history| replay(history, true))
            .unwrap();
        let mut placed = history.clone();
        placed_in_assembly(&mut placed);
        assert_eq!(placed.features[2]["targets"], json!(["Part (Second) (1)"]));
        assert!(written.apply(&mut placed));
        assert_eq!(placed.features[2]["targets"], json!(["Part (Second) (2)"]));
        assert_eq!(
            placed.looks.keys().collect::<Vec<_>>(),
            ["Part (Second) (1)"]
        );
        assert_eq!(placed.replayed_bodies.unwrap().len(), 3);
        // Under ids that change no name nothing is corrected.
        let same = history
            .as_written(|_| {}, &mut |history| replay(history, true))
            .unwrap();
        assert!(same.operands.is_empty() && same.names.iter().all(|(word, name)| word == name));
    }

    #[test]
    fn a_step_that_splits_off_a_body_the_source_does_not_record_is_named() {
        let mut history = split();
        let steps = replay(&history, true);
        let stored = |count: usize| {
            (0..count)
                .map(|_| crate::verify::StoredBody {
                    lengths: None,
                    center: [0.0; 3],
                    exact: true,
                    volume: None,
                    volume_bound: 0.0,
                    faces: None,
                    merged: None,
                    complete: false,
                })
                .collect::<Vec<_>>()
        };
        // The cut leaves three bodies, as the source has it, or two more than it has.
        history.stored_bodies = BTreeMap::from([(1, stored(1)), (2, stored(3)), (3, stored(3))]);
        assert_eq!(history.splits_off(&steps), None);
        history.stored_bodies = BTreeMap::from([(1, stored(1)), (2, stored(1)), (3, stored(1))]);
        let (source, why) = history.splits_off(&steps).unwrap();
        assert_eq!(source, 11);
        assert!(why.starts_with(crate::history::CONTRADICTED), "{why}");
        // Bodies the source never lists, and a state it lists none for, contradict nothing.
        history.stored_bodies = BTreeMap::from([(2, stored(1)), (3, stored(1))]);
        assert_eq!(history.splits_off(&steps), None);
    }

    #[test]
    fn the_last_step_stands_for_the_replay_only_when_every_step_was_measured() {
        let history = split();
        let steps = replay(&history, true);
        let last = history.last_step(steps.clone()).unwrap();
        assert_eq!(last.len(), 3);
        assert_eq!(last[1].1.volume, steps[&3][1].1.volume);
        // A step that did not replay, or a body without a name, needs the replay itself.
        for missing in [2, 3] {
            let mut short = steps.clone();
            short.remove(&missing);
            assert!(history.last_step(short).is_none());
        }
        let mut unnamed = steps;
        unnamed.get_mut(&3).unwrap()[0].0.clear();
        assert!(history.last_step(unnamed).is_none());
    }

    #[test]
    fn a_step_the_assembly_does_not_repeat_is_named() {
        let history = split();
        let differs = history.as_written(placed_in_assembly, &mut |history| {
            replay(history, history.features[0]["id"] == json!(1))
        });
        let (source, why) = differs.unwrap_err();
        assert_eq!(source, 12);
        assert!(why.contains("\"Join\" leaves other bodies"), "{why}");
        // Without a measurement the piece meant is not known.
        let (source, why) = history
            .as_written(placed_in_assembly, &mut |_| Steps::new())
            .unwrap_err();
        assert_eq!(source, 12);
        assert!(why.contains("Part (1)"), "{why}");
        // A history that splits nothing is not measured.
        let mut whole = split();
        whole.features[1]["operation"] = json!("join");
        whole.features[2]["targets"] = json!(["Part"]);
        whole.looks.clear();
        let mut asked = false;
        let written = whole.as_written(placed_in_assembly, &mut |_| {
            asked = true;
            Steps::new()
        });
        assert_eq!(written, Ok(AsWritten::default()));
        assert!(!asked);
    }
}
