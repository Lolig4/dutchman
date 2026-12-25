//! The recorded bodies around each feature, in the form the history mapping reads them.
//!
//! The design layer keeps the states of a history as differences. The mapping asks for whole
//! bodies: which ones a feature made, changed or consumed, and where every body stood after it.
//! [`attach`] reads the states once and adds the answers to the JSON view of the model.

use dutchman_core::design_history::states::measures::StoredStep;
use dutchman_core::design_history::states::{RecordedBody, StateIndex};
use serde_json::{json, Map, Value};

/// The property of a feature whose states before and after are stored and the same.
pub(super) const UNCHANGED: &str = "recorded_unchanged";

/// The number of a record in its stored history, the same in every state: what its id ends in.
pub(super) fn slot(id: &str) -> Option<u64> {
    let digits = id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    id.get(digits..)?.parse().ok()
}

/// The mark of a recorded body whose number is that of another body in the state after its step.
pub(super) const ANOTHER_SLOT: &str = "slot_of_another";

/// Whether the state `after` a step holds another body under the number of the body `id`, and not
/// that body: an imported body has the numbers of its own file, which the design's bodies have too.
fn slot_of_another(id: &str, after: &StoredStep) -> bool {
    let number = slot(id);
    after.bodies.iter().all(|body| body.id != id)
        && after
            .bodies
            .iter()
            .any(|body| number.is_some() && slot(&body.id) == number)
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

/// The row of a body the cut `feature` left nothing of: a result without faces, in the state
/// `after` the step. The states themselves do not hold such a body any more.
fn emptied(body: &RecordedBody, after: Option<usize>, feature: &str) -> Option<Value> {
    let own = body.records.bodies.first()?.clone();
    let nothing = RecordedBody {
        id: body.id.clone(),
        evaluation: None,
        state: after.or(body.state.checked_add(1))?,
        records: cadmpeg_ir::document::Topology {
            bodies: vec![own],
            ..Default::default()
        },
    };
    let mut row = row(&nothing, "produced_by", feature, false)?;
    row.get_mut("topology")?
        .as_object_mut()?
        .insert("faces".to_owned(), json!([]));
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

/// Whether the decoder says that the profile of the extrude `feature` names curves its sketch
/// does not hold, or that bound no region of it: such a pick stays native, or reads without them.
pub(super) fn lost_curves(feature: &Value, losses: &[dutchman_core::Loss]) -> bool {
    super::operation_kind(feature) == Some("extrude")
        && losses.iter().any(|loss| {
            // The code for an unresolved region covers other reasons too: only its text tells.
            loss.code.as_deref().is_some_and(|code| {
                code.ends_with("feature.profile-region-identities-stale")
                    || code.contains("feature.profile-")
                        && ["does not hold", "match no unique region"]
                            .iter()
                            .any(|text| loss.detail.contains(text))
            }) && super::base::names_feature(loss, feature)
        })
}

/// Adds to the JSON `model` the recorded bodies around each feature as `history_bodies`, and to
/// each feature the slots it changed (`affected_bodies`) and where the bodies stood after it
/// (`body_centers`), which `step` reads. What the source does not record is left out. An extrude
/// whose profile names curves its sketch lost, as `losses` say, is marked
/// (`profile_from_bodies`) once the bodies after it are recorded.
pub(super) fn attach(
    model: &mut Value,
    states: &StateIndex<'_>,
    ends: &dyn Fn(&str) -> bool,
    step: &mut dyn FnMut(&str) -> Option<StoredStep>,
    losses: &[dutchman_core::Loss],
) {
    let mut bodies = Vec::new();
    let mut lost = super::lost_bodies::LostBodies::new(states.moved_bodies());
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
            let incomplete = lost.follow(feature, &recorded);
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
            if slots.is_empty() && after.complete && !after.may_be_short && incomplete.is_none() {
                properties.insert("transition_geometry".to_owned(), json!("unchanged"));
            }
            if !recorded.after.is_empty() && lost_curves(feature, losses) {
                properties.insert("profile_from_bodies".to_owned(), json!("deleted_curves"));
            }
            if let Some(why) = &incomplete {
                properties.insert(super::lost_bodies::INCOMPLETE.to_owned(), json!(why));
            }
            // Both states are stored, and no body differs between them.
            if recorded.before.is_empty() && recorded.after.is_empty() && incomplete.is_none() {
                properties.insert(UNCHANGED.to_owned(), json!("true"));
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
            let removes = matches!(
                super::operation(feature).get("op").and_then(Value::as_str),
                Some("cut" | "intersect")
            );
            if removes {
                let state = recorded.after.first().map(|body| body.state);
                let gone = recorded
                    .before
                    .iter()
                    .filter(|body| recorded.after.iter().all(|left| left.id != body.id));
                bodies.extend(gone.filter_map(|body| emptied(body, state, &id)));
            }
            for (key, side) in [
                ("consumed_by", &recorded.before),
                ("produced_by", &recorded.after),
            ] {
                bodies.extend(side.iter().filter_map(|body| {
                    let mut row = row(body, key, &id, ends(&body.id))?;
                    if key == "produced_by" && slot_of_another(&body.id, &after) {
                        row.as_object_mut()?
                            .insert(ANOTHER_SLOT.to_owned(), json!(true));
                    }
                    Some(row)
                }));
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
    use super::{lost_curves, slot};
    use serde_json::json;

    #[test]
    fn a_body_of_another_file_does_not_stand_for_the_one_with_its_number() {
        let body = |id: &str| dutchman_core::design_history::states::measures::MeasuredBody {
            id: id.to_owned(),
            bounds: None,
            faces: None,
            shown: None,
            volume: None,
            centroid: None,
            pieces: 1,
            as_it_ends: false,
        };
        let after = super::StoredStep {
            bodies: vec![body("design:body#1"), body("design:body#2")],
            counted: true,
            complete: true,
            may_be_short: false,
        };
        assert!(super::slot_of_another("import:body#1", &after));
        assert!(!super::slot_of_another("design:body#1", &after));
        assert!(!super::slot_of_another("import:body#3", &after));
    }

    #[test]
    fn a_body_a_cut_leaves_nothing_of_stays_on_record_without_faces() {
        let own = json!({"id": "test:brep:body#4", "kind": "solid"});
        let body = super::RecordedBody {
            id: "test:brep:body#4".to_owned(),
            evaluation: None,
            state: 6,
            records: cadmpeg_ir::document::Topology {
                bodies: vec![serde_json::from_value(own).unwrap()],
                ..Default::default()
            },
        };
        let row = super::emptied(&body, None, "cut").unwrap();
        assert_eq!(row["produced_by"], "cut");
        assert_eq!(row["state"]["identifier"], 7);
        assert_eq!(row["topology"]["body"]["id"], "test:brep:body#4");
        assert_eq!(row["topology"]["faces"], json!([]));
        let row = super::emptied(&body, Some(9), "cut").unwrap();
        assert_eq!(row["state"]["identifier"], 9);
    }

    #[test]
    fn only_a_profile_loss_that_names_the_extrude_says_it_lost_curves() {
        let extrude = |kind: &str| {
            json!({"id": "f#4", "definition": {"kind": "operation",
            "value": {"kind": kind, "value": {}}}})
        };
        let loss = |code: &str, detail: &str| dutchman_core::Loss {
            severity: dutchman_core::Severity::Degraded,
            subject: code.to_owned(),
            code: Some(code.to_owned()),
            detail: detail.to_owned(),
            stage: dutchman_core::Stage::Decode,
        };
        let unresolved = "f3d/feature.profile-region-unresolved";
        let lost = "Feature f#4 keeps its profile as a native pick: its curve selections name the curve identities {7}, which its Sketch does not hold.";
        assert!(lost_curves(&extrude("extrude"), &[loss(unresolved, lost)]));
        assert!(!lost_curves(&extrude("revolve"), &[loss(unresolved, lost)]));
        assert!(!lost_curves(
            &extrude("extrude"),
            &[loss("f3d/history.other", lost)]
        ));
        let stale = loss(
            "f3d/feature.profile-region-identities-stale",
            "Feature f#4 uses the atomic regions certified by its stored Cut transition because its region selection contains stale curve identities.",
        );
        assert!(lost_curves(&extrude("extrude"), &[stale]));
        let rings = "Feature f#4 keeps its profile as a native pick: its boundary rings match no unique region.";
        assert!(lost_curves(&extrude("extrude"), &[loss(unresolved, rings)]));
        for other in [
            "Feature f#41 keeps its profile as a native pick: its curve selections name the curve identities {7}, which its Sketch does not hold.",
            "Feature f#4 keeps its profile as a native pick: its sketch is not stored.",
        ] {
            assert!(!lost_curves(&extrude("extrude"), &[loss(unresolved, other)]));
        }
    }

    #[test]
    fn a_slot_is_the_number_an_id_ends_in() {
        assert_eq!(slot("f3d:brep:entity#12"), Some(12));
        assert_eq!(slot("part@f3d:brep:entity#h4-7"), Some(7));
        assert_eq!(slot("body"), None);
    }
}
