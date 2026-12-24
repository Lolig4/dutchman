//! Bodies the stored states stop holding without a step that takes them away.
//!
//! Two equal states only say that a step changes nothing when both hold every body there is. A
//! reader that loses a body loses it on both sides of the next step too, which then looks like
//! one without an effect. [`LostBodies`] follows the bodies through the timeline and says so.

use std::collections::{BTreeMap, BTreeSet};

use dutchman_core::design_history::states::Recorded;
use serde_json::Value;

/// The property of a feature whose stored states lack a body: why they prove nothing.
pub(super) const INCOMPLETE: &str = "recorded_incomplete";

/// The bodies of one component's history, followed step by step.
#[derive(Default)]
struct Followed {
    /// The bodies with faces the last state holds.
    held: BTreeSet<String>,
    /// Those gone without a step that took them, each with the step they are missing after.
    lost: BTreeMap<String, String>,
}

/// The bodies of every component's history.
#[derive(Default)]
pub(super) struct LostBodies {
    components: BTreeMap<String, Followed>,
    /// The bodies the source moves into another component: gone, but not lost.
    moved: BTreeSet<String>,
}

/// Whether `text` or a text in it is one of `wanted`.
fn mentions(value: &Value, wanted: &BTreeSet<&str>) -> bool {
    match value {
        Value::String(text) => wanted.contains(text.as_str()),
        Value::Array(items) => items.iter().any(|item| mentions(item, wanted)),
        Value::Object(fields) => fields.values().any(|item| mentions(item, wanted)),
        _ => false,
    }
}

/// Whether `feature` can have taken `body` away: it cuts or joins what it meets, or its operands
/// name the body or a face of it.
fn takes(feature: &Value, recorded: &Recorded, body: &str) -> bool {
    let operation = super::operation(feature);
    let meets = super::operation_kind(feature) != Some("combine")
        && matches!(
            operation.get("op").and_then(Value::as_str),
            Some("cut" | "join" | "intersect")
        );
    let mut names = BTreeSet::from([body]);
    if let Some(before) = recorded.before.iter().find(|row| row.id == body) {
        names.extend(before.records.faces.iter().map(|face| face.id.as_str()));
    }
    meets || mentions(operation, &names)
}

impl LostBodies {
    pub(super) fn new(moved: BTreeSet<String>) -> Self {
        Self {
            moved,
            ..Self::default()
        }
    }

    /// Takes in the states around `feature`. The reason they prove nothing about it, when a body
    /// is missing from them.
    pub(super) fn follow(&mut self, feature: &Value, recorded: &Recorded) -> Option<String> {
        let scope = feature.get("product_definition").and_then(Value::as_str);
        let scope = scope.unwrap_or_default().to_owned();
        let Followed { held, lost } = self.components.entry(scope).or_default();
        let name = super::describe(feature);
        let here = |rows: &[dutchman_core::design_history::states::RecordedBody], id: &str| {
            recorded.kept.contains(id) || rows.iter().any(|row| row.id == id)
        };
        for id in std::mem::take(held) {
            if here(&recorded.after, &id) {
                held.insert(id);
            } else if self.moved.contains(&id) {
                continue;
            } else if !here(&recorded.before, &id) || !takes(feature, recorded, &id) {
                lost.insert(id, name.clone());
            }
        }
        for body in &recorded.after {
            if body.records.faces.is_empty() {
                held.remove(&body.id);
            } else {
                held.insert(body.id.clone());
            }
        }
        lost.retain(|id, _| !here(&recorded.after, id));
        let step = lost.values().next()?;
        Some(format!(
            "its stored states are incomplete: {} of the bodies before {step} are missing from there on, and no step takes them away",
            lost.len()
        ))
    }
}

/// Why the stored states around `feature` prove nothing about it: a body is missing from them.
pub(crate) fn incomplete(feature: &Value) -> Option<String> {
    let why = feature.get("source_properties")?.get(INCOMPLETE)?;
    why.as_str().map(str::to_owned)
}

/// [`incomplete`] for a step whose states are equal, which would read as one without an effect.
/// A step that changed a body is held to the states by the replay.
pub(super) fn unproven(feature: &Value) -> Option<String> {
    let changed = feature.pointer("/source_properties/affected_bodies");
    incomplete(feature).filter(|_| changed.is_none())
}

#[cfg(test)]
mod tests {
    use super::LostBodies;
    use dutchman_core::design_history::states::{Recorded, RecordedBody};
    use serde_json::{json, Value};

    fn body(id: &str) -> RecordedBody {
        let face = json!({"id": format!("test:brep:face#{id}"),
            "shell": "test:brep:shell#1", "surface": "test:brep:surface#1", "sense": "forward",
            "loops": {"kind": "unspecified", "loops": ["test:brep:loop#1"]}});
        let mut records = cadmpeg_ir::document::Topology::default();
        records
            .faces
            .push(serde_json::from_value(face).expect("a face"));
        RecordedBody {
            id: id.to_owned(),
            evaluation: None,
            state: 0,
            records,
        }
    }

    fn step(name: &str, kind: &str, value: Value) -> Value {
        json!({"id": name, "name": name, "definition": {"kind": "operation",
            "value": {"kind": kind, "value": value}}})
    }

    #[test]
    fn equal_states_without_a_body_that_no_step_took_prove_nothing() {
        let states = |before: &[&str], after: &[&str], kept: &[&str]| Recorded {
            before: before.iter().map(|id| body(id)).collect(),
            after: after.iter().map(|id| body(id)).collect(),
            kept: kept.iter().map(|id| (*id).to_owned()).collect(),
        };
        let run = |taker: &Value, around: &Recorded| {
            let mut lost = LostBodies::default();
            let base = step("Base", "extrude", json!({"op": "new_body"}));
            assert_eq!(lost.follow(&base, &states(&[], &["a", "b"], &[])), None);
            lost.follow(taker, around);
            let idle = step("Idle", "move_face", json!({}));
            let quiet = lost.follow(&idle, &states(&[], &[], &["a"]));
            // Once the body is there again the states are whole.
            let back = lost.follow(&idle, &states(&[], &["b"], &["a"]));
            assert_eq!(back, None);
            quiet
        };
        let gone = states(&["b"], &[], &["a"]);
        let round = step("Round", "fillet", json!({"edges": ["test:brep:edge#a"]}));
        assert!(run(&round, &gone).is_some_and(|why| why.contains("Round")));
        // The state before the step lacks it already.
        let absent = states(&[], &[], &["a"]);
        assert!(run(&round, &absent).is_some());
        for taker in [
            step("Merge", "combine", json!({"op": "join", "tools": ["b"]})),
            step("Boss", "extrude", json!({"op": "join"})),
            step(
                "Heal",
                "delete_face",
                json!({"faces": ["test:brep:face#b"]}),
            ),
        ] {
            assert_eq!(run(&taker, &gone), None);
        }
        // A body moved into another component is not lost.
        let mut moved = LostBodies::new(["b".to_owned()].into());
        let base = step("Base", "extrude", json!({"op": "new_body"}));
        assert_eq!(moved.follow(&base, &states(&[], &["a", "b"], &[])), None);
        let idle = step("Idle", "move_face", json!({}));
        assert_eq!(moved.follow(&idle, &states(&[], &[], &["a"])), None);
        // A combine takes only what it names.
        let other = step("Merge", "combine", json!({"op": "join", "tools": ["c"]}));
        assert!(run(&other, &gone).is_some());
    }
}
