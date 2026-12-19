//! Internal sheet reader parity against the unchanged production mapper.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
use dutchman_core::design_port::{read_sheet, ReadView, Source};
use dutchman_core::{ir_wire, FeatureOutcome, Loss, Model, Report};
use serde_json::{json, Value};
fn mapped(mut wire: Value) -> (Value, Vec<FeatureOutcome>, Vec<Loss>) {
    // The proof applies only the internal reader's rows. Do not invoke production projection.
    wire["design"] =
        ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap()["design"].clone();
    let model = Model {
        ir: ir_wire::from_value(wire).unwrap(),
        fidelity: None,
        name: "Sheet proof".into(),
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
fn flat_pattern_rows_and_refusals_match_without_legacy_design_input() {
    let mut baseline = ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
    let id = "synthetic:model:feature#1";
    baseline["model"]["features"] = json!([{"id":id,"ordinal":0,"name":"Flat pattern","suppressed":false,"dependencies":[],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":{"kind":"native","value":{"kind":"FlatPattern","parameters":{}}}}}]);
    let expected = mapped(baseline.clone());
    for omit_legacy in [false, true] {
        let mut input = baseline.clone();
        input["design"] = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[{"kind":"feature","value":id}]}}],
            "features":[{"id":id,"name":"Flat pattern","definition":{"operation":{"kind":"sheet_metal","value":{"kind":{"kind":"flat_pattern","value":{}},"native_options":{},"source_settings":{}}}}}]});
        if omit_legacy {
            input.as_object_mut().unwrap().remove("model");
        }
        let result = read_sheet(&ReadView::from_test_document(input), "part", |_| {
            panic!("fallback hides a missing reader")
        });
        assert_eq!(result.source, Source::Design, "{:?}", result.fallback);
        let mut projected = baseline.clone();
        projected["model"]["features"][0]["definition"]["value"] = result.rows[0].operation.clone();
        assert_eq!(
            projected["model"]["features"],
            baseline["model"]["features"]
        );
        assert_eq!(mapped(projected), expected);
    }
}

#[test]
fn base_flange_operands_and_mapped_rows_match_legacy() {
    let mut baseline = ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
    let sketch = "synthetic:model:sketch#1";
    let producer = "synthetic:model:feature#1";
    let consumer = "synthetic:model:feature#2";
    let legacy = json!({"kind":"sheet_metal_base_flange","value":{"profile":{"kind":"sketch","value":sketch},"thickness":1.25,"side":"reverse"}});
    baseline["model"]["features"] = json!([
        {"id":producer,"ordinal":0,"name":"Panel profile","suppressed":false,"dependencies":[],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":{"kind":"sketch","value":{"sketch":{"kind":"planar","sketch":sketch}}}}},
        {"id":consumer,"ordinal":1,"name":"Panel","suppressed":false,"dependencies":[producer],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":legacy}}
    ]);
    baseline["model"]["sketches"] = json!([{"id":sketch,"name":"Panel profile","profiles":[],"placement":{"kind":"resolved","frame":{"origin":{"x":0,"y":0,"z":0},"normal":{"x":0,"y":0,"z":1},"u_axis":{"x":1,"y":0,"z":0}}}}]);
    let points = [[0, 0], [8, 0], [8, 6], [0, 6], [0, 0]];
    baseline["model"]["sketch_entities"] = json!((0..4).map(|i| json!({
        "id":format!("synthetic:model:sketch-entity#{}", i+1),"sketch":sketch,"construction":false,"endpoint_refs":[],
        "geometry":{"kind":"line","start":{"u":points[i][0],"v":points[i][1]},"end":{"u":points[i+1][0],"v":points[i+1][1]}}
    })).collect::<Vec<_>>());
    let expected = mapped(baseline.clone());
    assert!(
        expected.0["features"].to_string().contains("sheet_base"),
        "{:?}",
        expected
    );
    for omit_legacy in [false, true] {
        let mut input = baseline.clone();
        input["design"] = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[{"kind":"feature","value":producer},{"kind":"feature","value":consumer}]}}],
            "sketches":[{"id":sketch,"owner":producer}],
            "features":[{"id":producer,"definition":{"operation":{"kind":"sketch","value":sketch}}},
                {"id":consumer,"definition":{"operation":{"kind":"sheet_metal","value":{"kind":{"kind":"wall","value":{
                    "profile":{"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"sketch","value":sketch}}]}},"thickness":{"kind":"literal","value":1.25},"side":"against"
                }},"native_options":{},"source_settings":{}}}}}]});
        if omit_legacy {
            input.as_object_mut().unwrap().remove("model");
        }
        let result = read_sheet(&ReadView::from_test_document(input), "part", |_| {
            panic!("no fallback permitted")
        });
        assert_eq!(result.source, Source::Design, "{:?}", result.fallback);
        assert_eq!(result.rows[0].operation, legacy);
        let mut projected = baseline.clone();
        projected["model"]["features"][1]["definition"]["value"] = result.rows[0].operation.clone();
        assert_eq!(mapped(projected), expected);
    }
}

#[test]
fn edge_flange_input_rows_and_named_refusal_match_legacy() {
    // Public cadmpeg synthetic unit cube: its first edge runs (0,0,0) to (10,0,0).
    let mut baseline = ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
    let id = "synthetic:model:feature#1";
    let state = format!("{id}:stored-input-edges");
    let edge = baseline["geometry"]["edges"][0]["id"].clone();
    let input = json!({"id":state,"input_of":id,"edges":[edge],"edge_geometry":[{
        "edge":edge,"start":{"x":0.0,"y":0.0,"z":0.0},"end":{"x":10.0,"y":0.0,"z":0.0},
        "interior":{"x":5.0,"y":0.0,"z":0.0},"tangent":{"x":1.0,"y":0.0,"z":0.0},"faces":[],"supports":[]
    }],"bodies":[],"faces":[],"face_owners":[],"face_geometry":[],"body_writers":[],"vertices":[]});
    let operation = json!({"kind":"sheet_metal_edge_flange","value":{
        "edges":{"kind":"historical","value":{"state":state,"edges":[edge],"native":"design input edges"}},
        "height":{"kind":"distance","value":5.0},"angle":1.0,"width":{"kind":"full_edge"},"height_datum":"outer_faces","bend_position":"outside","bend_radius":1.0
    }});
    baseline["model"]["features"] = json!([{"id":id,"ordinal":0,"name":"Edge flange","suppressed":false,"dependencies":[],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":operation}}]);
    baseline["model"]["feature_input_topologies"] = json!([input]);
    let expected = mapped(baseline.clone());
    assert!(!expected.1.is_empty());
    let position =
        |side| json!({"kind":"state","value":{"kind":side,"value":{"kind":"feature","value":id}}});
    let delta = |records| json!({"records":records,"removed":[],"names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]});
    for omit_legacy in [false, true] {
        let mut wire = baseline.clone();
        wire["design"] = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[{"kind":"feature","value":id}]}}],
        "features":[{"id":id,"definition":{"operation":{"kind":"sheet_metal","value":{"kind":{"kind":"flange","value":{
            "edges":{"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"entity","value":{"kind":"generated","value":{"kind":"edge","feature":"synthetic:model:feature#base","index":0}}}}]}},
            "height":{"kind":"distance","value":{"kind":"literal","value":5.0}},"angle":{"kind":"literal","value":1.0},"width":{"kind":"full"},
            "bend":{"radius":{"kind":"literal","value":1.0},"radius_side":"inside"},"height_datum":"outer_sharp","position":"material_outside"
        }},"native_options":{},"source_settings":{}}}}}],
        "evaluations":[
            {"id":"before","scope":"part","status":"current","of":position("before"),"content":{"base":{"kind":"empty"},"delta":delta(baseline["geometry"].clone())}},
            {"id":"after","scope":"part","status":"current","of":position("after"),"content":{"base":{"kind":"evaluation","value":"before"},"delta":delta(json!({}))}}
        ]});
        wire["design"]["evaluations"][0]["content"]["delta"]["names"] = json!([[{"kind":"edge","value":edge},{"name":{"kind":"generated","value":{"kind":"edge","feature":"synthetic:model:feature#base","index":0}}}]]);
        if omit_legacy {
            wire.as_object_mut().unwrap().remove("model");
        }
        let result = read_sheet(&ReadView::from_test_document(wire), "part", |_| {
            panic!("no fallback permitted")
        });
        assert_eq!(result.source, Source::Design, "{:?}", result.fallback);
        assert_eq!(result.rows[0].operation, operation);
        assert_eq!(result.rows[0].input_topologies, vec![input.clone()]);
        let mut projected = baseline.clone();
        projected["model"]["features"][0]["definition"]["value"] = result.rows[0].operation.clone();
        projected["model"]["feature_input_topologies"] = json!(result.rows[0].input_topologies);
        assert_eq!(mapped(projected), expected);
    }
}

fn panel_baseline(legacy: Value) -> Value {
    let mut baseline = ir_wire::to_value(&cadmpeg_ir::examples::unit_cube().unwrap()).unwrap();
    let sketch = "synthetic:model:sketch#1";
    let producer = "synthetic:model:feature#1";
    let consumer = "synthetic:model:feature#2";
    baseline["model"]["features"] = json!([
        {"id":producer,"ordinal":0,"name":"Panel profile","suppressed":false,"dependencies":[],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":{"kind":"sketch","value":{"sketch":{"kind":"planar","sketch":sketch}}}}},
        {"id":consumer,"ordinal":1,"name":"Panel","suppressed":false,"dependencies":[producer],"outputs":[],"source_properties":{},"source_content":[],"definition":{"kind":"operation","value":legacy}}
    ]);
    baseline["model"]["sketches"] = json!([{"id":sketch,"name":"Panel profile","profiles":[],"placement":{"kind":"resolved","frame":{"origin":{"x":0,"y":0,"z":0},"normal":{"x":0,"y":0,"z":1},"u_axis":{"x":1,"y":0,"z":0}}}}]);
    let points = [[0, 0], [8, 0], [8, 6], [0, 6], [0, 0]];
    baseline["model"]["sketch_entities"] = json!((0..4).map(|i| json!({
        "id":format!("synthetic:model:sketch-entity#{}", i+1),"sketch":sketch,"construction":false,"endpoint_refs":[],
        "geometry":{"kind":"line","start":{"u":points[i][0],"v":points[i][1]},"end":{"u":points[i+1][0],"v":points[i+1][1]}}
    })).collect::<Vec<_>>());
    baseline
}

fn panel_design(operation: Value) -> Value {
    let sketch = "synthetic:model:sketch#1";
    let producer = "synthetic:model:feature#1";
    let consumer = "synthetic:model:feature#2";
    json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[{"kind":"feature","value":producer},{"kind":"feature","value":consumer}]}}],
        "sketches":[{"id":sketch,"owner":producer,"plane":{"kind":"placed","resolved":{"origin":[0,0,0],"x_axis":[1,0,0],"z_axis":[0,0,1]}}}],
        "sketch_entities":[{"id":"synthetic:model:sketch-entity#1","sketch":sketch},{"id":"synthetic:model:sketch-entity#2","sketch":sketch}],
        "features":[{"id":producer,"definition":{"operation":{"kind":"sketch","value":sketch}}},{"id":consumer,"definition":{"operation":operation}}]})
}
fn compare_panel(legacy: Value, operation: Value, mapped_kind: Option<&str>) {
    let baseline = panel_baseline(legacy.clone());
    let expected = mapped(baseline.clone());
    if let Some(kind) = mapped_kind {
        assert!(
            expected.0["features"].to_string().contains(kind),
            "{:?}",
            expected
        );
    }
    for omit_legacy in [false, true] {
        let mut wire = baseline.clone();
        wire["design"] = panel_design(operation.clone());
        if omit_legacy {
            wire.as_object_mut().unwrap().remove("model");
        }
        let result = read_sheet(&ReadView::from_test_document(wire), "part", |_| {
            panic!("no fallback permitted")
        });
        assert_eq!(result.source, Source::Design, "{:?}", result.fallback);
        assert_eq!(result.rows[0].operation, legacy);
        let mut projected = baseline.clone();
        projected["model"]["features"][1]["definition"]["value"] = result.rows[0].operation.clone();
        assert_eq!(mapped(projected), expected);
    }
}
#[test]
fn contour_flange_operands_and_history_match_legacy() {
    let sketch = "synthetic:model:sketch#1";
    let entities = [
        "synthetic:model:sketch-entity#1",
        "synthetic:model:sketch-entity#2",
    ];
    let legacy = json!({"kind":"sheet_metal_contour_flange","value":{"construction":{
        "profile":{"kind":"sketch_entities","value":{"sketch":sketch,"entities":entities}},
        "direction":{"x":0.0,"y":0.0,"z":1.0},"extent":{"kind":"one_sided","side":{"termination":{"kind":"blind","length":12.0}}},
        "thickness":2.0,"inside_radius":3.0,"side":"right"
    }}});
    let operation = json!({"kind":"sheet_metal","value":{"kind":{"kind":"contour_flange","value":{
        "profile":{"at":{"kind":"input"},"picks":{"kind":"named","value":entities.iter().map(|id| json!({"target":{"kind":"sketch_entity","value":id}})).collect::<Vec<_>>()}},
        "extent":{"kind":"between","start":{"kind":"at_origin"},"end":{"kind":"amount","value":{"kind":"literal","value":12.0}}},
        "thickness":{"kind":"one_side","value":{"value":{"kind":"literal","value":2.0},"side":{"kind":"right"}}},
        "bend":{"radius":{"kind":"literal","value":3.0},"radius_side":"inside"},"vertex_bends":[]
    }},"native_options":{},"source_settings":{}}});
    compare_panel(legacy, operation, Some("sheet_contour"));
}
#[test]
fn ordinary_cut_operands_and_named_refusal_match_legacy() {
    let sketch = "synthetic:model:sketch#1";
    let legacy = json!({"kind":"extrude","value":{
        "profile":{"kind":"planar","value":{"kind":"sketch","value":sketch}},"direction":{"kind":"profile_normal"},"start":{"kind":"profile_plane"},
        "extent":{"kind":"one_sided","side":{"termination":{"kind":"through_all"}}},"op":"cut","solid":true
    }});
    let operation = json!({"kind":"extrude","value":{
        "profile":{"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"sketch","value":sketch}}]}},
        "direction":{"kind":"profile_normal"},"origin":{"kind":"profile_plane"},"span":{"kind":"between","start":{"kind":"at_origin"},"end":{"kind":"through_all"}},
        "output":{"boolean":{"kind":"apply","op":{"kind":"cut"}},"body":{"kind":"solid"}},"native_options":{},"source_settings":{}
    }});
    compare_panel(legacy, operation, None);
}

#[test]
fn native_sheet_cut_controls_keep_the_entire_legacy_scope_and_losses() {
    use dutchman_core::design_port::Sheet;
    let sketch = "synthetic:model:sketch#1";
    let legacy = json!({"kind":"extrude","value":{
        "profile":{"kind":"planar","value":{"kind":"sketch","value":sketch}},"direction":{"kind":"profile_normal"},"start":{"kind":"profile_plane"},
        "extent":{"kind":"one_sided","side":{"termination":{"kind":"through_all"}}},"op":"cut","solid":true
    }});
    for control in ["cut_across_bends", "cut_normal_to_flat"] {
        let mut baseline = panel_baseline(legacy.clone());
        baseline["model"]["features"][1]["source_properties"][control] = json!("true");
        let expected = mapped(baseline.clone());
        let mut source =
            panel_design(json!({"kind":"extrude","value":{"sheet_cut":{control:true}}}));
        source["features"][0]["definition"]["operation"] = json!({"kind":"sheet_metal","value":{"kind":{"kind":"flat_pattern","value":{}},"native_options":{},"source_settings":{}}});
        let mut wire = baseline.clone();
        wire["design"] = source;
        let result = read_sheet(&ReadView::from_test_document(wire), "part", |_| {
            baseline["model"]["features"]
                .as_array()
                .unwrap()
                .iter()
                .map(|feature| Sheet {
                    feature: feature.clone(),
                    operation: feature["definition"]["value"].clone(),
                    input_topologies: Vec::new(),
                })
                .collect()
        });
        assert_eq!(result.source, Source::Legacy);
        assert!(format!("{:?}", result.fallback).contains("cut_across_bends"));
        let mut actual = baseline.clone();
        actual["model"]["features"] = json!(result
            .rows
            .into_iter()
            .map(|row| row.feature)
            .collect::<Vec<_>>());
        assert_eq!(actual["model"], baseline["model"]);
        assert_eq!(mapped(actual), expected);
    }
}
