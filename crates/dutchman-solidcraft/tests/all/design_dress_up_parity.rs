//! Internal reader refusal parity with the writer; no converter uses the reader.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use dutchman_core::design_port::{
    read_drafts, read_offset_faces, read_shells, DressUp, ReadView, Source,
};
use dutchman_core::{ir_wire, FeatureOutcome, Loss, Model, Report};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[test]
fn unresolved_dress_up_scopes_preserve_legacy_operands_and_refusals() {
    for family in ["draft", "shell", "move_face"] {
        let pick = json!({"kind":"unresolved"});
        let operands = match family {
            "draft" => {
                json!({"faces":pick,"angle":0.1,"outward":false,"anchor":{"kind":"neutral_plane","plane":pick}})
            }
            "shell" => json!({"removed_faces":pick,"thickness":2.0,"outward":false}),
            _ => json!({"faces":pick,"motion":{"kind":"offset","distance":2.0}}),
        };
        let operation = json!({"kind":family,"value":operands});
        let legacy = vec![DressUp {
            feature: json!({"id":"synthetic:model:feature#1","definition":{"kind":"operation","value":operation}}),
            operation,
            topology: Value::Null,
            input: BTreeMap::new(),
        }];
        let view = ReadView::from_test_document(json!({"design":{
            "scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","members":[{"kind":"feature","value":"f"}],"rollback":{"kind":"end"}}}],
            "features":[{"id":"f","definition":{"operation":{"kind":"unresolved","value":{"family":family}}}}]
        }}));
        let result = if family == "draft" {
            read_drafts(&view, "part", |_| legacy.clone())
        } else if family == "shell" {
            read_shells(&view, "part", |_| legacy.clone())
        } else {
            read_offset_faces(&view, "part", |_| legacy.clone())
        };
        assert_eq!(result.source, Source::Legacy);
        assert_eq!(result.rows, legacy);
        let mut wire = ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
        let mut feature = legacy[0].feature.clone();
        feature["ordinal"] = json!(0);
        feature["dependencies"] = json!([]);
        feature["outputs"] = json!([]);
        feature["source_properties"] = json!({});
        feature["source_content"] = json!([]);
        wire["model"]["features"] = json!([feature]);
        let expected = mapped(wire.clone());
        let mut feature = result.rows[0].feature.clone();
        for key in [
            "ordinal",
            "dependencies",
            "outputs",
            "source_properties",
            "source_content",
        ] {
            feature[key] = wire["model"]["features"][0][key].clone();
        }
        wire["model"]["features"] = json!([feature]);
        assert_eq!(mapped(wire), expected);
        assert!(format!("{:?}", result.fallback).contains("operands are not resolved"));
    }
}

fn mapped(mut wire: Value) -> (Value, Vec<FeatureOutcome>, Vec<Loss>) {
    // The proof applies only the internal reader's rows. Do not invoke production projection.
    wire["design"] =
        ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap()["design"].clone();
    let model = Model {
        ir: ir_wire::from_value(wire).unwrap(),
        fidelity: None,
        name: "Sketch proof".into(),
        source_file: None,
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: None,
        assembly: None,
    };
    let mut report = Report::default();
    let mapped = dutchman_solidcraft::mapped_history(&model, &mut report);
    let rows = json!({"features":mapped.features,"sketches":mapped.sketches,
        "parameters":mapped.parameter_values});
    (rows, mapped.outcomes, report.losses().to_vec())
}

fn doc(family: &str) -> Value {
    let cube = cadmpeg_ir::examples::unit_cube().unwrap();
    let geometry = serde_json::to_value(&cube.geometry).unwrap();
    let face = geometry["faces"][0]["id"].as_str().unwrap();
    let pick = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"face","value":face}}]}});
    let operands = if family == "draft" {
        json!({"faces":pick,"angle":{"kind":"literal","value":0.1},"outward":{"kind":"literal","value":false},"anchor":{"kind":"neutral_plane","plane":pick}})
    } else if family == "move_face" {
        json!({"faces":pick,"motion":{"kind":"offset","distance":{"kind":"literal","value":2.0}}})
    } else {
        json!({"removed_faces":pick,"thickness":{"kind":"literal","value":2.0},"outward":{"kind":"literal","value":false}})
    };
    let evaluations: Vec<_> = ["before", "after"].into_iter().map(|side| json!({"id":side,"scope":"part","status":"current","of":{"kind":"state","value":{"kind":side,"value":{"kind":"feature","value":"f"}}},"content":{"base":{"kind":"empty"},"delta":{"records":geometry,"removed":[],"names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]}}})).collect();
    json!({"design":{"scopes":[{"definition":"part","roots":["root"]}],"containers":[{"kind":"ordered","value":{"id":"root","members":[{"kind":"feature","value":"f"}],"rollback":{"kind":"end"}}}],"features":[{"id":"f","definition":{"operation":{"kind":family,"value":operands}}}],"evaluations":evaluations}})
}

#[test]
fn evaluated_design_only_operands_keep_the_same_writer_rows_and_losses() {
    for family in ["draft", "shell", "move_face"] {
        let mut document = doc(family);
        qualify(&mut document);
        let view = ReadView::from_test_document(document);
        let read = if family == "draft" {
            read_drafts(&view, "part", |_| vec![])
        } else if family == "shell" {
            read_shells(&view, "part", |_| vec![])
        } else {
            read_offset_faces(&view, "part", |_| vec![])
        };
        assert_eq!(read.source, Source::Design, "{:?}", read.fallback);
        let row = &read.rows[0];
        let mut baseline = ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
        let face = baseline["geometry"]["faces"][0]["id"].clone();
        let pick = json!({"kind":"historical","value":{"state":"synthetic:model:feature#1:design-input","faces":[face],"native":"design input faces"}});
        let operands = if family == "draft" {
            json!({"faces":pick,"angle":0.1,"outward":false,"anchor":{"kind":"neutral_plane","plane":pick}})
        } else if family == "move_face" {
            json!({"faces":pick,"motion":{"kind":"offset","distance":2.0}})
        } else {
            json!({"removed_faces":pick,"thickness":2.0,"outward":false})
        };
        let legacy_operation = json!({"kind":family,"value":operands});
        assert_eq!(row.operation, legacy_operation);
        let source = json!({"id":"synthetic:model:feature#1","ordinal":0,"name":"Dress up","dependencies":[],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":legacy_operation}});
        baseline["model"]["features"] = json!([source]);
        baseline["model"]["feature_input_topologies"] = json!([row.topology]);
        let expected = mapped(baseline.clone());
        // Apply the real reader to the same checkpoint, preserving the envelope.
        baseline["model"]["features"][0]["definition"]["value"] = row.operation.clone();
        assert_eq!(mapped(baseline), expected);
    }
}
fn qualify(value: &mut Value) {
    match value {
        Value::String(s) if s == "f" => *s = "synthetic:model:feature#1".into(),
        Value::Array(v) => v.iter_mut().for_each(qualify),
        Value::Object(v) => v.values_mut().for_each(qualify),
        _ => (),
    }
}
