//! Cross-crate proof using the real core reader behind its test-only feature.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use dutchman_core::design_port::{read_constraints, ReadView, Source};
use dutchman_core::{ir_wire, FeatureOutcome, Loss, Model, Report};
use serde_json::{json, Value};

fn document() -> Value {
    let mut wire = ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
    wire["model"]["features"] = json!([{"id":"f","ordinal":0,"name":"Sketch","dependencies":[],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":{"kind":"sketch","value":{"sketch":{"kind":"planar","sketch":"s"}}}}}]);
    wire["model"]["sketches"] = json!([{"id":"s","name":"Sketch","placement":{"kind":"resolved","frame":{"origin":{"x":0,"y":0,"z":0},"normal":{"x":0,"y":0,"z":1},"u_axis":{"x":1,"y":0,"z":0}}},"profiles":[]}]);
    wire["model"]["sketch_entities"] = json!([
        {"id":"a","sketch":"s","construction":false,"endpoint_refs":[],"geometry":{"kind":"line","start":{"u":0,"v":0},"end":{"u":4,"v":0}}},
        {"id":"b","sketch":"s","construction":false,"endpoint_refs":[],"geometry":{"kind":"circle","center":{"u":0,"v":0},"radius":2}}
    ]);
    // Horizontal circle: a deliberately unmappable neutral relation, to prove loss rows.
    wire["model"]["sketch_constraints"] = json!([
        {"id":"c0","name":"Level","sketch":"s","definition":{"kind":"horizontal","entity":"a"}},
        {"id":"c1","name":"Circle level","sketch":"s","definition":{"kind":"horizontal","entity":"b"}}
    ]);
    wire["design"] = json!({
        "scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","members":[{"kind":"feature","value":"f"}],"rollback":{"kind":"end"}}}],
        "features":[{"id":"f"}],
        "sketches":[{"id":"s","owner":"f","plane":{"kind":"placed","resolved":{"origin":[0,0,0],"x_axis":[1,0,0],"z_axis":[0,0,1]}}}],
        "sketch_entities":[
            {"id":"a","sketch":"s","construction":false,"roles":[],"definition":{"kind":"free","value":{"kind":"line","value":{"start":{"u":0,"v":0},"end":{"u":4,"v":0}}}}},
            {"id":"b","sketch":"s","construction":false,"roles":[],"definition":{"kind":"free","value":{"kind":"circle","value":{"center":{"u":0,"v":0},"radius":2}}}}
        ],
        "sketch_constraints":[
            {"id":"c0","name":"Level","sketch":"s","relation":{"kind":"horizontal","value":{"a":{"kind":"entity","value":"a"}}}},
            {"id":"c1","name":"Circle level","sketch":"s","relation":{"kind":"horizontal","value":{"a":{"kind":"entity","value":"b"}}}}
        ]
    });
    qualify(&mut wire);
    wire
}
fn qualify(value: &mut Value) {
    match value {
        Value::String(id) => {
            let qualified = match id.as_str() {
                "f" => Some("synthetic:model:feature#1"),
                "s" => Some("synthetic:model:sketch#1"),
                "a" => Some("synthetic:model:sketch-entity#1"),
                "b" => Some("synthetic:model:sketch-entity#2"),
                "c0" => Some("synthetic:model:sketch-constraint#1"),
                "c1" => Some("synthetic:model:sketch-constraint#2"),
                _ => None,
            };
            if let Some(qualified) = qualified {
                *id = qualified.into();
            }
        }
        Value::Array(values) => values.iter_mut().for_each(qualify),
        Value::Object(values) => values.values_mut().for_each(qualify),
        _ => (),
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
#[test]
fn constraint_rows_and_nonempty_loss_rows_match_legacy() {
    let _integration_test = crate::parallel_test();
    let baseline = document();
    let expected = mapped(baseline.clone());
    assert!(
        !expected.2.is_empty(),
        "the proof must exercise dropped constraints"
    );
    let losses = expected
        .2
        .iter()
        .map(|loss| loss.detail.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(losses.contains("constraints not carried"), "{losses}");
    assert!(losses.contains("Circle level"), "{losses}");
    for omit_legacy in [false, true] {
        let mut input = baseline.clone();
        if omit_legacy {
            input.as_object_mut().unwrap().remove("model");
        }
        let view = ReadView::from_test_document(input);
        let result = read_constraints(&view, "part", |_| panic!("no fallback permitted"));
        assert_eq!(result.source, Source::Design);
        let mut projected = baseline.clone();
        projected["model"]["sketch_constraints"] = json!(result
            .rows
            .into_iter()
            .flat_map(|r| r.rows)
            .collect::<Vec<_>>());
        assert_eq!(
            projected["model"]["sketch_constraints"],
            baseline["model"]["sketch_constraints"]
        );
        assert_eq!(mapped(projected), expected);
    }
}
