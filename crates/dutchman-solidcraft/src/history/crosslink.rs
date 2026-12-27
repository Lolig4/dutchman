//! Projected sketches whose source is built by another part's steps.
//!
//! An assembly writes one part's history after another, so such a sketch can come before the
//! body it was projected from, where its own history's pass found nothing to link to. Here
//! the sketch and the steps that need it are moved behind the steps that build the source,
//! and the link is made on the finished design. A move is kept only if the design replays to
//! the same bodies and the link proves out; else the design stays as it was.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};

use dutchman_core::{Report, Severity};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{projection, History};

/// What the replay of one design may take.
const REPLAY_BYTES: u64 = 1 << 30;

/// A sketch its own part could not link for want of a source.
#[derive(Clone, Debug)]
pub(crate) struct Unlinked {
    pub pending: projection::Pending,
    pub name: String,
    pub why: String,
}

/// Says why a sketch stays unlinked.
pub(crate) fn note(report: &mut Report, sketch: &Unlinked) {
    report.push(
        Severity::Degraded,
        format!("sketch \"{}\"", sketch.name),
        format!(
            "it doesn't follow the face its curves were projected from, and {}",
            sketch.why
        ),
    );
}

/// Runs a script on a design (a document).
pub(crate) type Run<'a> = dyn Fn(&Value, &[Value]) -> Result<Vec<Value>, String> + Sync + 'a;

/// Links what it can of `unlinked` in `doc`; gives the sketches that stay unlinked.
pub(crate) fn link(doc: &mut Value, unlinked: Vec<Unlinked>, run: &Run<'_>) -> Vec<Unlinked> {
    let mut left = Vec::new();
    // Looking for a source and linking to it ask the same about the same design.
    let known: Mutex<BTreeMap<[u8; 32], Vec<Value>>> = Mutex::default();
    let remembering = |doc: &Value, script: &[Value]| {
        let question = Sha256::new()
            .chain_update(Sha256::digest(doc.to_string()))
            .chain_update(json!(script).to_string());
        let question: [u8; 32] = question.finalize().into();
        let lock = || known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(answer) = lock().get(&question) {
            return Ok(answer.clone());
        }
        let answer = run(doc, script)?;
        lock().insert(question, answer.clone());
        Ok(answer)
    };
    let run: &Run<'_> = &remembering;
    for mut sketch in unlinked {
        // Its source may come before it already.
        let mut done = link_one(doc.clone(), &sketch, run);
        if let Err(why) = &done {
            if !why.contains(projection::NOWHERE) {
                sketch.why = why.clone();
            }
            if let Some(later) = moved(doc, sketch.pending.sketch) {
                // Most moves find no source. Comparing all bodies takes a replay of the whole
                // design each, so only a move that links is compared, link and all.
                done = link_one(later, &sketch, run).and_then(|linked| {
                    if same_bodies(doc, &linked, run) {
                        Ok(linked)
                    } else {
                        Err(
                            "moving it behind the steps that build its source changes a body"
                                .to_owned(),
                        )
                    }
                });
            }
        }
        match done {
            Ok(linked) => *doc = linked,
            Err(why) => {
                // Keep the reason that says most: a try where no source is yet has none.
                if !why.contains(projection::NOWHERE) {
                    sketch.why = why;
                }
                left.push(sketch);
            }
        }
    }
    left
}

/// `tried` with `sketch` linked, or why it stays unlinked.
fn link_one(mut tried: Value, sketch: &Unlinked, run: &Run<'_>) -> Result<Value, String> {
    let Some(features) = tried.get("features").and_then(Value::as_array) else {
        return Err(sketch.why.clone());
    };
    let mut history = History {
        features: features.clone(),
        projections: vec![sketch.pending.clone()],
        ..History::default()
    };
    projection::release(&mut history);
    let shell = tried.clone();
    let mut run = |history: &History, after: &[u64], script: &[Value]| {
        run(&prefix(&shell, &history.features, after), script)
    };
    // Proving a link takes several replays, which a sketch without a source needs none of.
    projection::sourced(&history, &mut run)?;
    let kept = projection::link(&mut history, &mut run);
    let why = kept
        .into_iter()
        .map(|(_, why)| why)
        .chain(history.unlinked.into_iter().map(|sketch| sketch.why))
        .next();
    if let Some(why) = why {
        return Err(why);
    }
    let Some(fields) = tried.as_object_mut() else {
        return Err(sketch.why.clone());
    };
    fields.insert("features".to_owned(), Value::Array(history.features));
    Ok(tried)
}

/// `doc` with `features` up to the last of those in `after`.
fn prefix(doc: &Value, features: &[Value], after: &[u64]) -> Value {
    let end = features
        .iter()
        .rposition(|f| id(f).is_some_and(|id| after.contains(&id)))
        .map_or(features.len(), |last| last + 1);
    let mut doc = doc.clone();
    if let Some(fields) = doc.as_object_mut() {
        fields.insert(
            "features".to_owned(),
            json!(features.get(..end).unwrap_or(features)),
        );
    }
    doc
}

fn id(feature: &Value) -> Option<u64> {
    feature.get("id").and_then(Value::as_u64)
}

/// A body by its component and name; other components use the same names.
type Body<'a> = (u64, &'a str);

fn names_of(feature: &Value) -> impl Iterator<Item = &str> {
    ["bodies", "body_names", "body", "target", "targets", "tools"]
        .into_iter()
        .filter_map(|key| feature.get(key))
        .flat_map(|value| match value {
            Value::Array(rows) => rows.iter().filter_map(Value::as_str).collect(),
            other => other.as_str().into_iter().collect::<Vec<_>>(),
        })
}

/// The bodies a feature picks, makes or changes. A transfer's are in both its components.
fn bodies(feature: &Value) -> impl Iterator<Item = Body<'_>> {
    let at = |key: &str| feature.get(key).and_then(Value::as_u64);
    let components = [at("component").or(Some(0)), at("from"), at("to")];
    names_of(feature).flat_map(move |name| {
        components
            .into_iter()
            .flatten()
            .map(move |component| (component, name))
    })
}

/// Whether `value` names one of the features `ids`.
fn names(value: &Value, ids: &BTreeSet<u64>) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            (matches!(key.as_str(), "sketch" | "path_sketch")
                && value.as_u64().is_some_and(|id| ids.contains(&id)))
                || names(value, ids)
        }),
        Value::Array(rows) => rows.iter().any(|row| names(row, ids)),
        Value::String(text) => ids.iter().any(|id| {
            let name = format!("F{id}:");
            text.match_indices(&name).any(|(at, _)| {
                !text[..at]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric)
            })
        }),
        _ => false,
    }
}

/// `doc` with the sketch and every step that needs it moved behind the steps that neither
/// need it nor share a body with it, up to the first step that joins it with another body.
fn moved(doc: &Value, sketch: u64) -> Option<Value> {
    let features = doc.get("features")?.as_array()?;
    let start = features.iter().position(|f| id(f) == Some(sketch))?;
    let mut ids = BTreeSet::from([sketch]);
    // The bodies the moved steps make, and those they need.
    let mut own: BTreeSet<Body<'_>> = BTreeSet::new();
    let mut block = vec![features.get(start)?.clone()];
    let mut passed = Vec::new();
    let mut passed_bodies: BTreeSet<Body<'_>> = BTreeSet::new();
    let mut end = start + 1;
    let mut next = doc.get("next_id").and_then(Value::as_u64)?;
    for feature in features.iter().skip(start + 1) {
        let needs = names(feature, &ids) || bodies(feature).any(|b| own.contains(&b));
        if !needs {
            passed_bodies.extend(bodies(feature));
            passed.push(feature.clone());
            end += 1;
            continue;
        }
        // A step that also takes a body the passed steps built stays behind them, unless it
        // only removes bodies: that splits into one removal on each side.
        if bodies(feature).any(|b| !own.contains(&b) && passed_bodies.contains(&b)) {
            if feature.get("type").and_then(Value::as_str) != Some("remove") {
                break;
            }
            let component = feature
                .get("component")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let (moved, stays): (Vec<&str>, Vec<&str>) =
                names_of(feature).partition(|&name| own.contains(&(component, name)));
            let (mut first, mut second) = (feature.clone(), feature.clone());
            first["bodies"] = json!(stays);
            second["bodies"] = json!(moved);
            second["id"] = json!(next);
            let name = feature
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            second["name"] = json!(format!("{name} of {}", moved.join(", ")));
            next += 1;
            passed.push(first);
            block.push(second);
            end += 1;
            continue;
        }
        ids.extend(id(feature));
        own.extend(bodies(feature));
        block.push(feature.clone());
        end += 1;
    }
    // Steps passed last only to reach the end of the timeline don't count.
    if passed.is_empty() {
        return None;
    }
    let mut order = features.get(..start)?.to_vec();
    let before_block = order.len() + passed.len();
    order.append(&mut passed);
    let count = block.len();
    order.append(&mut block);
    order.extend_from_slice(features.get(end..)?);
    let mut out = doc.clone();
    regroup(&mut out, &order, before_block, count);
    let fields = out.as_object_mut()?;
    fields.insert("features".to_owned(), Value::Array(order));
    fields.insert("next_id".to_owned(), json!(next));
    Some(out)
}

/// Keeps each timeline folder in one piece after the `count` steps at `at` moved there.
fn regroup(doc: &mut Value, order: &[Value], at: usize, count: usize) {
    let ids: Vec<u64> = order.iter().skip(at).take(count).filter_map(id).collect();
    let neighbor = |place: Option<usize>| place.and_then(|p| id(order.get(p)?));
    let (before, after) = (neighbor(at.checked_sub(1)), neighbor(Some(at + count)));
    let place: BTreeMap<u64, usize> = order
        .iter()
        .enumerate()
        .filter_map(|(k, f)| Some((id(f)?, k)))
        .collect();
    let Some(groups) = doc.get_mut("timeline_groups").and_then(Value::as_array_mut) else {
        return;
    };
    for group in groups.iter_mut() {
        let Some(rows) = group.get_mut("features").and_then(Value::as_array_mut) else {
            continue;
        };
        let held =
            |id: Option<u64>| id.is_some_and(|id| rows.iter().any(|r| r.as_u64() == Some(id)));
        // Moved into the middle of this folder.
        let around = held(before) && held(after);
        rows.retain(|r| r.as_u64().is_some_and(|id| !ids.contains(&id)));
        if around {
            rows.extend(ids.iter().map(|&id| json!(id)));
            rows.sort_by_key(|r| r.as_u64().and_then(|id| place.get(&id).copied()));
        }
    }
    groups.retain(|g| {
        g.get("features")
            .and_then(Value::as_array)
            .is_none_or(|rows| !rows.is_empty())
    });
}

/// Whether both designs replay to the same bodies, with the same steps failing. Each is a replay
/// of the whole design, so they go at once.
fn same_bodies(a: &Value, b: &Value, run: &Run<'_>) -> bool {
    let seen = |doc: &Value| {
        let shown = run(
            doc,
            &[json!({"command": "document.inspect", "params": {"measure": true}})],
        );
        let shown = shown.ok()?.into_iter().next()?;
        let mut rows: Vec<(String, Option<u64>, f64)> = shown
            .get("bodies")?
            .as_array()?
            .iter()
            .map(|b| {
                (
                    b.get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    b.get("faces").and_then(Value::as_u64),
                    b.get("volume_mm3").and_then(Value::as_f64).unwrap_or(0.0),
                )
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.total_cmp(&b.2)));
        let failing = shown
            .get("failing")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        Some((rows, failing))
    };
    // A worker is a thread of its own, which has to be told what the caller is doing.
    let constructing = crate::verify::constructing();
    let designs = [a, b];
    let workers = dutchman_core::parallel::workers(designs.len(), designs.len(), REPLAY_BYTES);
    let found = dutchman_core::parallel::prepare_ordered(&designs, workers, |doc| {
        if constructing {
            crate::verify::construction(|| seen(doc))
        } else {
            seen(doc)
        }
        .ok_or(())
    });
    let [Some((a, failed_a)), Some((b, failed_b))] = found.as_slice() else {
        return false;
    };
    failed_a == failed_b
        && a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.0 == b.0 && a.1 == b.1 && (a.2 - b.2).abs() <= 1e-6 * a.2.abs().max(1.0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn design() -> Value {
        // A sketch and its steps come before the body (`Base`) they will be linked to.
        json!({"next_id": 20, "features": [
            {"id": 1, "type": "sketch"},
            {"id": 2, "type": "extrude", "sketch": 1, "body_names": ["Tool"]},
            {"id": 3, "type": "extrude", "sketch": 9, "body_names": ["Base"]},
            {"id": 4, "type": "move", "bodies": ["Tool"]},
            {"id": 5, "type": "fillet", "body": "Base"},
            {"id": 6, "type": "combine", "target": "Base", "tools": ["Tool"]},
        ], "timeline_groups": [
            {"id": 7, "features": [1, 2]},
            {"id": 8, "features": [3, 4, 5, 6]},
        ]})
    }

    fn order(doc: &Value) -> Vec<u64> {
        doc["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(id)
            .collect()
    }

    #[test]
    fn a_sketch_and_its_steps_move_up_to_the_step_that_joins_them_with_the_source() {
        let out = moved(&design(), 1).unwrap();
        assert_eq!(order(&out), [3, 5, 1, 2, 4, 6]);
        assert_eq!(
            out["timeline_groups"],
            json!([{"id": 8, "features": [3, 5, 1, 2, 4, 6]}])
        );
    }

    #[test]
    fn a_removal_that_also_takes_other_bodies_is_split() {
        let mut doc = design();
        doc["features"][4] = json!({"id": 5, "name": "Clear", "type": "remove",
            "bodies": ["Base", "Tool"]});
        let out = moved(&doc, 1).unwrap();
        assert_eq!(order(&out), [3, 5, 1, 2, 4, 20, 6]);
        assert_eq!(out["features"][1]["bodies"], json!(["Base"]));
        assert_eq!(out["features"][5]["bodies"], json!(["Tool"]));
        assert_eq!(out["next_id"], 21);
    }

    #[test]
    fn a_step_that_names_a_face_of_a_moved_one_moves_with_it() {
        let ids = BTreeSet::from([2]);
        assert!(names(&json!({"faces": ["F2:top"]}), &ids));
        assert!(!names(&json!({"faces": ["F12:top"], "sketch": 3}), &ids));
    }

    /// A design whose sketch waits for `Base`, and a SolidCraft that has its face only once the
    /// steps that build it come before the sketch. `spoils`: the link changes a body. Gives the
    /// design, what stays unlinked and how often all bodies were looked at.
    fn waiting(spoils: bool, has_face: bool) -> (Value, Vec<Unlinked>, usize) {
        let mut doc = design();
        doc["features"][0]["sketch"] = json!({
            "points": [{"id": "p1", "pos": [0.0, 0.0]}, {"id": "p2", "pos": [1.0, 0.0]}],
            "curves": [{"id": "l1", "type": "line", "a": 0, "b": 1}], "constraints": []});
        let pending = projection::Pending {
            sketch: 1,
            faces: vec![vec!["l1".to_owned()]],
            curves: vec!["l1".to_owned()],
            ..projection::Pending::default()
        };
        let unlinked = Unlinked {
            pending,
            name: "Outline".to_owned(),
            why: projection::NOWHERE.to_owned(),
        };
        let whole = std::sync::atomic::AtomicUsize::new(0);
        let left = link(
            &mut doc,
            vec![unlinked],
            &|doc: &Value, script: &[Value]| {
                let features = doc["features"].as_array().unwrap();
                let place = |wanted: u64| features.iter().position(|f| id(f) == Some(wanted));
                let sketch = &features[place(1).unwrap()]["sketch"];
                let there = has_face && place(3).is_some_and(|base| base < place(1).unwrap());
                let linked = sketch.get("links").is_some();
                let asks = script.iter().any(|c| c["command"] == "sketch.project");
                if script.len() == 1 {
                    whole.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                let ends = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
                Ok(script
                .iter()
                .map(|command| match command["command"].as_str().unwrap() {
                    "sketch.inspect" => {
                        let mut shown = json!({"status": "solved", "dof": 0,
                            "constraints": sketch["constraints"],
                            "world_plane": {"x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]},
                            "points": [{"id": "p1", "at": [0.0, 0.0], "world": ends[0]},
                                {"id": "p2", "at": [1.0, 0.0], "world": ends[1]},
                                {"id": "q1", "at": [0.0, 0.0], "world": ends[0]},
                                {"id": "q2", "at": [1.0, 0.0], "world": ends[1]}],
                            "curves": [{"id": "l1", "type": "line", "start": "p1", "end": "p2"}]});
                        if asks {
                            shown["curves"].as_array_mut().unwrap().push(json!({"id": "m1",
                                "type": "line", "start": "q1", "end": "q2", "link": "j1"}));
                            shown["links"] = json!([{"id": "j1", "face_name": "F3:top",
                                "curve_edges": ["F3:top|F3:side"]}]);
                        }
                        shown
                    }
                    "document.inspect" => json!({"failing": [], "bodies": [{"name": "Base",
                        "faces": 6,
                        "volume_mm3": if spoils && linked && script.len() == 1 { 9.0 } else { 8.0 }}]}),
                    "model.edges" if there => json!({"edges": [{"name": "F3:top|F3:side",
                        "start": ends[0], "end": ends[1], "mid": [0.5, 0.0, 0.0]}]}),
                    "model.faces" if there => json!({"faces": [{"name": "F3:top",
                        "point": [0.5, 0.5, 0.0], "plane_normal": [0.0, 0.0, 1.0]}]}),
                    "model.edges" => json!({"edges": []}),
                    "model.faces" => json!({"faces": []}),
                    _ => json!({}),
                })
                .collect())
            },
        );
        (doc, left, whole.into_inner())
    }

    #[test]
    fn a_sketch_is_linked_behind_its_source_where_all_bodies_stay() {
        let (doc, left, whole) = waiting(false, true);
        assert!(left.is_empty());
        assert_eq!(order(&doc), [3, 5, 1, 2, 4, 6]);
        assert_eq!(
            doc["features"][2]["sketch"]["links"][0]["face_name"],
            "F3:top"
        );
        // Before and after.
        assert_eq!(whole, 2);
    }

    #[test]
    fn a_link_behind_its_source_that_changes_a_body_is_not_kept() {
        let (doc, left, _) = waiting(true, true);
        assert_eq!(order(&doc), [1, 2, 3, 4, 5, 6]);
        assert_eq!(doc["features"][0]["sketch"].get("links"), None);
        assert!(left[0].why.contains("changes a body"));
    }

    #[test]
    fn a_move_that_finds_no_source_is_not_compared() {
        let (doc, left, whole) = waiting(false, false);
        assert_eq!(order(&doc), [1, 2, 3, 4, 5, 6]);
        assert_eq!(left[0].why, projection::NOWHERE);
        assert_eq!(whole, 0);
    }
}
