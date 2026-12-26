//! The bodies a Fusion design stores after each step of a history, for the check that compares
//! the replay with them step by step.

use std::collections::{BTreeMap, BTreeSet};

use dutchman_core::design_history::states::measures::{DesignStates, MeasuredBody, StoredStep};
use dutchman_core::Model;
use serde_json::Value;

use super::{base, History, Mapping};
use crate::verify::{states, StoredBody};

/// The steps of `history` that can be compared with a stored state, in timeline order: the id
/// of the last feature written for each source row, and the row. The source states the bodies
/// only after the whole source feature, so a helper written ahead of it is no step of its own.
/// Sketches build no body.
pub(crate) fn steps(history: &History) -> Vec<(u64, usize)> {
    let mut steps: Vec<(u64, usize)> = Vec::new();
    for feature in &history.features {
        if feature.get("type").and_then(Value::as_str) == Some("sketch") {
            continue;
        }
        let Some(id) = feature.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let Some(row) = history.sources.get(&id).copied() else {
            continue;
        };
        match steps.last_mut() {
            Some((last, at)) if *at == row => *last = id,
            _ => steps.push((id, row)),
        }
    }
    steps
}

/// Takes from `stored` the source's own state after every step of a history about to be kept
/// in part. A step without a usable state is left out, which is unknown.
pub(crate) fn measure(mapping: &mut Mapping, stored: &DesignStates<'_>, part: &Model) {
    let Mapping {
        result, features, ..
    } = mapping;
    let Ok(history) = result else {
        return;
    };
    // These bodies are written once, as the design ends with them. The replay holds them so from
    // the first step on, whatever the later steps still do to them in the source.
    let finished: BTreeSet<String> = history
        .features
        .iter()
        .flat_map(base::finished_bodies)
        .map(str::to_owned)
        .collect();
    let steps = steps(history);
    let mut found = BTreeMap::new();
    // The joined face count of each body as the last step that changed it left it.
    let mut shown: BTreeMap<&str, Option<u64>> = BTreeMap::new();
    let mut changes = history.shown_faces.iter().peekable();
    for (_, row) in &steps {
        let Some(outcome) = features.get(*row) else {
            continue;
        };
        let Some(source) = outcome.source_id.as_deref() else {
            continue;
        };
        let Some(mut step) = stored.after(part, source) else {
            continue;
        };
        while let Some((_, bodies)) = changes.next_if(|(at, _)| *at <= row) {
            shown.extend(bodies.iter().map(|(id, count)| (id.as_str(), *count)));
        }
        for body in &mut step.bodies {
            body.shown = shown.get(body.id.as_str()).copied().flatten();
        }
        let stated = step.bodies.len();
        step.bodies
            .retain(|body| body.as_it_ends || !finished.contains(&body.id));
        step.complete &= step.bodies.len() == stated;
        found.insert(*row, step);
    }
    history.stored_states = found;
}

/// Gives each step of `mapping` that recorded no bodies of its own the ones the source states
/// after it, where its list is complete and says exactly where each lies: for a part that has
/// no final shape to compare its history with. `measure` reads a body of the state after a
/// source feature that the source's reader could not place.
pub(crate) fn complete(
    mapping: &mut Mapping,
    stored: &DesignStates<'_>,
    part: &Model,
    mut measure: impl FnMut(&str, &str) -> Option<StoredBody>,
) {
    let Mapping {
        result, features, ..
    } = mapping;
    let Ok(history) = result else {
        return;
    };
    for (id, row) in steps(history) {
        let source = features
            .get(row)
            .and_then(|outcome| outcome.source_id.as_deref());
        let (Some(source), false) = (source, history.stored_bodies.contains_key(&id)) else {
            continue;
        };
        let bodies = stored
            .after(part, source)
            .and_then(|step| proving(&step, |body| measure(source, body)));
        if let Some(bodies) = bodies.filter(|bodies| !bodies.is_empty()) {
            history.stored_bodies.insert(id, bodies);
        }
    }
}

/// The bodies of `step` as the replay has to hold them for the state to prove the step: `None`
/// where its list is not complete or a body can't be placed. A state that may lack the step's
/// last changes, as a pattern's can, proves it only where the replay holds those bodies one for
/// one, each with its volume: what is written from the source's pattern makes every instance, so
/// a state short of the step's end can't match it.
fn proving(
    step: &StoredStep,
    mut measure: impl FnMut(&str) -> Option<StoredBody>,
) -> Option<Vec<StoredBody>> {
    if !step.complete {
        return None;
    }
    let bodies = step.bodies.iter().map(|body| {
        let mut found = placed_body(body).or_else(|| measure(&body.id))?;
        if step.may_be_short {
            found.volume?;
            // Nothing beside the listed bodies may be in the replay.
            found.complete = true;
        }
        Some(found)
    });
    bodies.collect()
}

#[cfg(test)]
mod proving_tests {
    use super::*;

    #[test]
    fn a_state_that_may_be_short_proves_only_bodies_held_one_for_one_with_volumes() {
        let measured = StoredBody {
            lengths: Some([1.0; 3]),
            center: [0.0; 3],
            exact: true,
            volume: Some(1.0),
            volume_bound: 0.0,
            faces: Some(6),
            merged: None,
            complete: false,
        };
        let mut step = StoredStep {
            bodies: vec![MeasuredBody {
                id: "body".to_owned(),
                bounds: None,
                faces: None,
                shown: None,
                volume: None,
                centroid: None,
                pieces: 1,
                as_it_ends: false,
            }],
            counted: true,
            complete: true,
            may_be_short: false,
        };
        assert_eq!(proving(&step, |_| Some(measured)), Some(vec![measured]));
        assert_eq!(proving(&step, |_| None), None);
        step.may_be_short = true;
        assert!(proving(&step, |_| Some(measured)).unwrap()[0].complete);
        let no_volume = StoredBody {
            volume: None,
            ..measured
        };
        assert_eq!(proving(&step, |_| Some(no_volume)), None);
        step.complete = false;
        assert_eq!(proving(&step, |_| Some(measured)), None);
    }
}

/// A stored step as exact bodies, for the checks made while features map. `None` unless the
/// source's list is complete, the state can't lack anything unsaid, and every body has an exact
/// box and volume: a box alone can't tell one profile region from another.
pub(crate) fn exact(step: &StoredStep) -> Option<Vec<StoredBody>> {
    if !step.complete || step.may_be_short || step.bodies.is_empty() {
        return None;
    }
    step.bodies.iter().map(exact_body).collect()
}

fn exact_body(body: &MeasuredBody) -> Option<StoredBody> {
    // Equal boxes and face counts can hold pockets of different depths.
    placed_body(body).filter(|body| body.volume.is_some())
}

/// A stored body by its exact box and its faces, with its volume where that is known exactly.
fn placed_body(body: &MeasuredBody) -> Option<StoredBody> {
    let ([x, y, z], [to_x, to_y, to_z]) = states::exact_box(body.bounds.as_ref()?)?;
    let volume = body.volume.filter(|volume| states::exact_volume(*volume));
    Some(StoredBody {
        complete: false,
        // By the rule the replayed bodies are counted by, where the record was read with it.
        merged: body.shown.or_else(|| {
            let (joined, stored) = body.faces?;
            (joined != stored).then_some(joined)
        }),
        volume_bound: 0.0,
        lengths: Some([to_x - x, to_y - y, to_z - z]),
        center: [(x + to_x) * 0.5, (y + to_y) * 0.5, (z + to_z) * 0.5],
        exact: true,
        volume: volume.map(|(volume, _)| volume),
        // As stored: a source that splits a surface refuses the inference, which is the safe way
        // to be wrong before the feature is written.
        faces: body.faces.map(|(_, stored)| stored),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use dutchman_core::design_history::states::measures::StoredBox;
    use dutchman_core::{Report, Severity};
    use serde_json::json;

    #[test]
    fn a_step_is_the_last_body_feature_of_its_source_row() {
        let history = History {
            features: vec![
                json!({"id": 1, "type": "sketch"}),
                // An import written ahead of the feature that uses it.
                json!({"id": 2, "type": "import"}),
                json!({"id": 3, "type": "extrude"}),
                json!({"id": 4, "type": "sketch"}),
                json!({"id": 5, "type": "fillet"}),
                // No source row: nothing to compare it with.
                json!({"id": 6, "type": "extrude"}),
            ],
            sources: BTreeMap::from([(1, 0), (2, 1), (3, 1), (4, 2), (5, 3)]),
            ..History::default()
        };
        assert_eq!(steps(&history), [(3, 1), (5, 3)]);
    }

    const SCOPE: &str = "test:design:product-definition#1";
    const CUBE: &str = "synthetic:cube:body#0";

    fn feature_id(n: usize) -> String {
        format!("test:design:feature#{n}")
    }

    /// The cadmpeg example cube, 10 mm a side, as a Fusion design of three features. States are
    /// stored after the first two, where the cube still stood 7 mm away along X: the third
    /// feature changes the body.
    pub(crate) fn design() -> Model {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
        let format = dutchman_core::Format::FusionArchive;
        let mut model = dutchman_core::read(format, &path, &mut Report::default()).unwrap();
        let cube = cadmpeg_ir::examples::unit_cube().unwrap();
        let mut wire = dutchman_core::ir_wire::to_value(&cube).unwrap();
        let mut earlier = serde_json::to_value(&cube.geometry).unwrap();
        for (arena, key) in [
            ("points", "position"),
            ("surfaces", "origin"),
            ("curves", "origin"),
        ] {
            for row in earlier[arena].as_array_mut().unwrap() {
                shift(row, key);
            }
        }
        let mut nothing = earlier.clone();
        for rows in nothing.as_object_mut().unwrap().values_mut() {
            *rows = json!([]);
        }
        let at = |n: usize| json!({"kind": "after", "value": {"kind": "feature", "value": feature_id(n)}});
        let state = |n: usize, records: &Value, base: Value| {
            json!({"id": format!("test:design:evaluation#{n}"), "scope": SCOPE,
                "status": "current", "of": {"kind": "state", "value": at(n)},
                "content": {"base": base, "delta": {"records": records, "removed": [],
                    "names": [], "owners": {}, "members": {}, "instance_bodies": [],
                    "poses": []}}})
        };
        let definitions = wire["model"]["product_definitions"].as_array_mut().unwrap();
        for definition in definitions.iter_mut() {
            definition["bodies"] = json!([]);
        }
        definitions.push(json!({"id": SCOPE, "storage": {"kind": "embedded"},
            "bom_properties": {}, "bodies": [CUBE], "occurrences": [], "instance_bodies": []}));
        let members: Vec<Value> = (1..4)
            .map(|n| json!({"kind": "feature", "value": feature_id(n)}))
            .collect();
        let design = &mut wire["design"];
        design["scopes"] = json!([{"definition": SCOPE, "roots": ["test:design:timeline#1"],
            "active_arrangements": [], "occurrences": {}, "unproduced": [],
            "current": [{"at": at(3), "bodies": [CUBE], "poses": [], "status": "current"}]}]);
        design["containers"] = json!([{"kind": "ordered", "value": {
            "id": "test:design:timeline#1", "kind": "timeline", "members": members,
            "folders": [], "rollback": {"kind": "end"}}}]);
        design["features"] = (1..4)
            .map(|n| {
                json!({"id": feature_id(n), "name": format!("Step {n}"),
                    "definition": {"operation": {"kind": "native", "value": {
                        "kind": "f3d:Align", "native_options": {}, "source_settings": {}}}}})
            })
            .collect();
        design["evaluations"] = json!([
            state(2, &earlier, json!({"kind": "current", "value": at(3)})),
            state(
                1,
                &nothing,
                json!({"kind": "evaluation", "value": "test:design:evaluation#2"})
            ),
        ]);
        let source = model.ir.source.clone();
        model.ir = dutchman_core::ir_wire::from_value(wire).unwrap();
        model.ir.source = source;
        model
    }

    /// Moves every point stored under `key` in `value` by 7 mm along X.
    fn shift(value: &mut Value, key: &str) {
        match value {
            Value::Object(fields) => {
                for (name, child) in fields {
                    if name == key {
                        if let Some(x) = child.get_mut("x") {
                            *x = json!(x.as_f64().unwrap() + 7.0);
                        }
                    } else {
                        shift(child, key);
                    }
                }
            }
            Value::Array(rows) => rows.iter_mut().for_each(|row| shift(row, key)),
            _ => {}
        }
    }

    /// The stored states taken for a history of [`design`]: an extrude, a fillet and a chamfer.
    /// `imported`: the first step is written as the body the design ends with.
    fn measured_design(imported: bool, losses: &[(&str, &str)]) -> BTreeMap<usize, StoredStep> {
        let model = design();
        let mut report = Report::default();
        for (code, text) in losses {
            report.push_coded(
                Severity::Info,
                *code,
                code,
                format!("scope {SCOPE}: {text}"),
            );
        }
        let mut history = History::default();
        let mut features = Vec::new();
        for (row, kind) in ["extrude", "fillet", "chamfer"].into_iter().enumerate() {
            let id = row as u64 + 1;
            let mut written = json!({"id": id, "type": kind, "name": format!("Step {id}")});
            if imported && row == 0 {
                written["type"] = json!("import");
                written["_bodies"] = json!([CUBE]);
            }
            history.features.push(written);
            history.sources.insert(id, row);
            features.push(dutchman_core::FeatureOutcome {
                source_id: Some(feature_id(row + 1)),
                selected_face_ids: Vec::new(),
                fillet_order_evidence: None,
                blend_diagnostics: Vec::new(),
                output: Default::default(),
                name: Some(format!("Step {id}")),
                kind: kind.to_owned(),
                status: dutchman_core::FeatureStatus::Mapped,
                reason: None,
                ordinal: None,
                variant: None,
                profile_unverified: false,
                body_unchecked: false,
                reapplied: false,
                imported: false,
                final_body: false,
                inferred: None,
            });
        }
        let mut mapping = Mapping {
            causes: Default::default(),
            notes: Report::default(),
            result: Ok(history),
            features,
            references: History::default(),
            keep_sketches: false,
        };
        let stored = DesignStates::new(&model, report.losses(), true);
        measure(&mut mapping, &stored, &model);
        mapping.result.unwrap().stored_states
    }

    #[test]
    fn each_step_gets_the_body_stored_after_it() {
        let steps = measured_design(false, &[]);
        // No state is stored after the last step: the final check compares it.
        assert_eq!(steps.keys().copied().collect::<Vec<_>>(), [0, 1]);
        let volume = |row: usize| steps[&row].bodies[0].volume.map(|(volume, _)| volume);
        // A box can't show a pocket of the wrong depth, so every step has its volume.
        for row in [0, 1] {
            assert!((volume(row).unwrap() - 1000.0).abs() < 1e-6);
        }
    }

    #[test]
    fn a_body_written_as_the_design_ends_waits_for_its_last_change() {
        // The last step still changes the body, so neither step before it has anything to
        // compare. Written as its own feature makes it, the body is compared.
        let bodies = |imported: bool| {
            let steps = measured_design(imported, &[]);
            [0, 1].map(|row| steps[&row].bodies.len())
        };
        assert_eq!(bodies(true), [0, 0]);
        assert_eq!(bodies(false), [1, 1]);
        // What is left out is known to be missing.
        let complete = |imported: bool| {
            let steps = measured_design(imported, &[]);
            [0, 1].map(|row| steps[&row].complete)
        };
        assert_eq!(complete(true), [false, false]);
        assert_eq!(complete(false), [true, true]);
    }

    #[test]
    fn what_the_reader_assumed_reaches_the_steps_of_a_history() {
        let steps = measured_design(
            false,
            &[("f3d/history.state-inferred", "worded in another way.")],
        );
        assert!(steps.is_empty());
        let omitted = "the states after its timeline items omit the bodies f3d:x:body#8 of the head of x.smbh: y.";
        let steps = measured_design(false, &[("f3d/history.state-body-omitted", omitted)]);
        assert!(steps.len() == 2 && steps.values().all(|step| !step.counted && !step.complete));
    }

    #[test]
    fn only_a_complete_step_of_exact_bodies_proves_an_inference() {
        let cube = ([0.0; 3], [10.0; 3]);
        let body = MeasuredBody {
            id: "synthetic:body#1".to_owned(),
            bounds: Some(StoredBox {
                outer: cube,
                inner: Some(cube),
            }),
            faces: Some((6, 7)),
            shown: None,
            volume: Some((1000.0, 1e-3)),
            centroid: Some(([5.0; 3], 1e-6)),
            pieces: 1,
            as_it_ends: false,
        };
        let step = StoredStep {
            bodies: vec![body.clone()],
            counted: true,
            complete: true,
            may_be_short: false,
        };
        let found = exact(&step).unwrap();
        assert_eq!(found[0].center, [5.0; 3]);
        assert_eq!(found[0].lengths, Some([10.0; 3]));
        assert_eq!((found[0].volume, found[0].faces), (Some(1000.0), Some(7)));

        let mut loose = step.clone();
        loose.bodies[0].volume = Some((1000.0, 5.0));
        assert_eq!(exact(&loose), None);
        let mut open = step.clone();
        open.complete = false;
        assert_eq!(exact(&open), None);
        let mut short = step.clone();
        short.may_be_short = true;
        assert_eq!(exact(&short), None);
        let mut unmeasured = step;
        unmeasured.bodies.push(MeasuredBody {
            bounds: None,
            ..body
        });
        assert_eq!(exact(&unmeasured), None);
    }
}
