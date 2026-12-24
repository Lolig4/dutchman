//! The recorded bodies around each feature, in the form the history mapping reads them.
//!
//! The design layer keeps the states of a history as differences. The mapping asks for whole
//! bodies: which ones a feature made, changed or consumed, and where every body stood after it.
//! [`attach`] reads the states once and adds the answers to the JSON view of the model.

use dutchman_core::design_history::states::measures::StoredStep;
use dutchman_core::design_history::states::{RecordedBody, StateIndex};
use serde_json::{json, Map, Value};

/// The number of a record in its stored history, the same in every state: what its id ends in.
pub(super) fn slot(id: &str) -> Option<u64> {
    let digits = id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    id.get(digits..)?.parse().ok()
}

/// One recorded body as a row of `history_bodies`: `key` names the feature that `produced_by`
/// or `consumed_by` it.
fn row(body: &RecordedBody, key: &str, feature: &str, ends: bool) -> Option<Value> {
    let mut topology = serde_json::to_value(&body.records).ok()?;
    let fields = topology.as_object_mut()?;
    let own = fields.remove("bodies")?.as_array()?.first()?.clone();
    fields.insert("body".to_owned(), own);
    let mut row = json!({
        "id": format!("recorded:{key}:{feature}:{}", body.id),
        "state": {"identifier": body.state},
        "evaluation": body.evaluation,
        "topology": topology,
    });
    let fields = row.as_object_mut()?;
    fields.insert(key.to_owned(), json!(feature));
    if ends {
        fields.insert("state_of".to_owned(), json!(body.id));
    }
    Some(row)
}

/// Where each body of `step` stands: the entries `slot:x,y,z` and the slots with an exact box.
fn centers(step: &StoredStep) -> Option<(String, String)> {
    let mut entries = Vec::new();
    for body in &step.bodies {
        let slot = slot(&body.id)?;
        let bounds = body.bounds.as_ref()?;
        let (low, high) = bounds.outer;
        let at: Vec<String> = low
            .iter()
            .zip(high)
            .map(|(low, high)| f64::midpoint(*low, high).to_string())
            .collect();
        let exact = crate::verify::states::exact_box(bounds).is_some();
        entries.push((slot, at.join(","), exact));
    }
    entries.sort_by_key(|(slot, ..)| *slot);
    let exact: Vec<String> = entries
        .iter()
        .filter(|(.., exact)| *exact)
        .map(|(slot, ..)| slot.to_string())
        .collect();
    let all: Vec<String> = entries
        .iter()
        .map(|(slot, at, _)| format!("{slot}:{at}"))
        .collect();
    Some((all.join(";"), exact.join(",")))
}

/// Adds to the JSON `model` the recorded bodies around each feature as `history_bodies`, and to
/// each feature the slots it changed (`affected_bodies`) and where the bodies stood after it
/// (`body_centers`), which `step` reads. What the source does not record is left out.
pub(super) fn attach(
    model: &mut Value,
    states: &StateIndex<'_>,
    ends: &dyn Fn(&str) -> bool,
    step: &mut dyn FnMut(&str) -> Option<StoredStep>,
) {
    let mut bodies = Vec::new();
    let features = model.get_mut("features").and_then(Value::as_array_mut);
    for feature in features.into_iter().flatten() {
        let Some(id) = feature.get("id").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        // A state the reader does not vouch for says nothing about the step.
        let Some(after) = step(&id) else {
            continue;
        };
        let mut properties: Map<String, Value> = Map::new();
        if let Some(recorded) = states.recorded(&id) {
            let mut slots: Vec<u64> = recorded
                .before
                .iter()
                .chain(&recorded.after)
                .filter_map(|body| slot(&body.id))
                .collect();
            slots.sort_unstable();
            slots.dedup();
            if !slots.is_empty() {
                let list: Vec<String> = slots.iter().map(u64::to_string).collect();
                properties.insert("affected_bodies".to_owned(), json!(list.join(",")));
            }
            if slots.is_empty() && after.complete && !after.may_be_short {
                properties.insert("transition_geometry".to_owned(), json!("unchanged"));
            }
            // What a join takes in is gone after it.
            let join = super::operation(feature).get("op").and_then(Value::as_str) == Some("join");
            let gone: Vec<String> = recorded
                .before
                .iter()
                .filter(|body| recorded.after.iter().all(|left| left.id != body.id))
                .filter_map(|body| slot(&body.id).map(|slot| slot.to_string()))
                .collect();
            if join && !gone.is_empty() {
                properties.insert("consumed_bodies".to_owned(), json!(gone.join(",")));
            }
            for (key, side) in [
                ("consumed_by", &recorded.before),
                ("produced_by", &recorded.after),
            ] {
                bodies.extend(
                    side.iter()
                        .filter_map(|body| row(body, key, &id, ends(&body.id))),
                );
            }
        }
        if let Some((all, exact)) = centers(&after) {
            properties.insert("body_centers".to_owned(), json!(all));
            properties.insert("body_centers_exact".to_owned(), json!(exact));
        }
        let Some(fields) = feature.as_object_mut().filter(|_| !properties.is_empty()) else {
            continue;
        };
        let own = fields
            .entry("source_properties")
            .or_insert_with(|| json!({}));
        for (name, value) in properties {
            if let Some(own) = own.as_object_mut() {
                own.entry(name).or_insert(value);
            }
        }
    }
    if let Some(fields) = model.as_object_mut().filter(|_| !bodies.is_empty()) {
        fields.insert("history_bodies".to_owned(), Value::Array(bodies));
    }
}

#[cfg(test)]
mod tests {
    use super::slot;

    #[test]
    fn a_slot_is_the_number_an_id_ends_in() {
        assert_eq!(slot("f3d:brep:entity#12"), Some(12));
        assert_eq!(slot("part@f3d:brep:entity#h4-7"), Some(7));
        assert_eq!(slot("body"), None);
    }
}
