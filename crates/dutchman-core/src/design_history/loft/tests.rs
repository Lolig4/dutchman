use super::*;
fn position(id: &str, side: &str) -> Value {
    json!({"kind":"state","value":{"kind":side,"value":{"kind":"feature","value":id}}})
}
fn document() -> Value {
    let pick = |id| json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"sketch","value":id}}]}});
    let delta = json!({"records":{},"removed":[],"names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]});
    json!({"design":{
        "scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
            {"kind":"feature","value":"a"},{"kind":"feature","value":"b"},
            {"kind":"feature","value":"loft"}]}}],
        "features":[{"id":"a","definition":{"operation":{"kind":"sketch"}}},
            {"id":"b","definition":{"operation":{"kind":"sketch"}}},
            {"id":"loft","name":"Transition","suppressed":false,"definition":{"operation":{"kind":"loft","value":{
                "sections":[{"form":pick("test:design:sketch#2")},{"form":pick("test:design:sketch#1")}],
                "cross":[],"guides":[],"shape":{},"output":{"body":{"kind":"solid"},"boolean":{"kind":"new_body"}},
                "native_options":{},"source_settings":{}}}}}],
        "sketches":[{"id":"test:design:sketch#1","owner":"a"},{"id":"test:design:sketch#2","owner":"b"}],
        "evaluations":[{"id":"in","scope":"part","status":"current","of":position("loft","before"),"content":{"base":{"kind":"empty"},"delta":delta}},
            {"id":"out","scope":"part","status":"current","of":position("loft","after"),"content":{"base":{"kind":"evaluation","value":"in"},"delta":delta}}]
    }})
}

fn operand(doc: &Value) -> Result<Value, String> {
    operand_with_inputs(doc, Vec::new())
}

fn operand_with_inputs(doc: &Value, inputs: Vec<Value>) -> Result<Value, String> {
    let design = &doc["design"];
    let sketches_rows: Vec<Value> = super::super::json::rows(design, "sketches")
        .cloned()
        .collect();
    let sketches = index(&sketches_rows)?;
    let entities = BTreeMap::new();
    let positions = BTreeMap::from([("a", 0), ("b", 1), ("loft", 2)]);
    let projected = Sketches::new(design);
    let selections = Selections {
        input_after: None,
        profile: &|_| Err("this document has no mapped profile".to_owned()),
        faces: &|_| Err("this document has no input topology".to_owned()),
        projected: &projected,
        sketches: &sketches,
        entities: &entities,
        positions: &positions,
        consumer: 2,
    };
    let op = &design["features"][2]["definition"]["operation"]["value"];
    let mut plan = Plan::new(design)?;
    plan.input_topologies = inputs;
    normalize(op, &selections, "loft", &plan)
}
#[test]
fn projects_source_operands_and_refuses_unknown_settings() {
    let doc = document();
    let row = operand(&doc).unwrap();
    assert!(row.is_object());
    let mut doc = doc;
    doc["design"]["features"][2]["definition"]["operation"]["value"]["source_settings"] =
        json!({"unknown":true});
    assert!(operand(&doc).is_err());
}

#[test]
fn only_a_plain_loft_end_maps_and_another_is_refused_by_name() {
    use cadmpeg_ir::design::{ops::swept::PointCondition, options::SectionCondition};
    let doc = document();
    let plain = operand(&doc).unwrap();
    let loft = "/design/features/2/definition/operation/value";
    let with = |place: &str, value: Value| {
        let mut doc = doc.clone();
        *doc.pointer_mut(loft).unwrap().pointer_mut(place).unwrap() = value;
        operand(&doc)
    };
    let section = |condition: &Value| {
        let _: SectionCondition = serde_json::from_value(condition.clone()).unwrap();
        let mut section = doc.pointer(loft).unwrap()["sections"][0].clone();
        section["condition"] = condition.clone();
        with("/sections/0", section)
    };
    // Stating that an end is free is the same as not stating a condition.
    assert_eq!(section(&json!({"kind":"free","value":{}})).unwrap(), plain);
    for name in ["tangent", "curvature", "normal_to_profile"] {
        let refused = section(&json!({"kind":name,"value":{}})).unwrap_err();
        assert!(refused.contains(&name.replace('_', " ")), "{refused}");
    }
    let point = |condition: &Value| {
        let _: PointCondition = serde_json::from_value(condition.clone()).unwrap();
        let mut doc = doc.clone();
        doc.pointer_mut(loft).unwrap()["start"] = json!({"condition":condition,
            "point":{"resolved":{"x":0.,"y":0.,"z":9.},"resolved_in":{}}});
        operand(&doc)
    };
    let sharp = point(&json!({"kind":"sharp"})).unwrap();
    assert_eq!(sharp["sections"][0]["kind"], "point");
    assert!(point(&json!({"kind":"tangent"}))
        .unwrap_err()
        .contains("tangent"));
}

#[test]
fn unread_topological_edge_rails_keep_the_named_refusal() {
    let mut doc = document();
    let path =
        json!({"at":{"kind":"input"},"picks":{"kind":"unread"},"native":["topological-edge rail"]});
    let _: cadmpeg_ir::design::selection::OrderedSelection =
        serde_json::from_value(path.clone()).unwrap();
    doc["design"]["features"][2]["definition"]["operation"]["value"]["guides"] =
        json!([{"path":path}]);
    assert_eq!(
        operand(&doc).unwrap_err(),
        "a guide rail of topological edges is not mapped yet"
    );
}

#[test]
fn selected_section_regions_survive_projection_and_keep_timeline_checks() {
    let mut doc = document();
    doc["design"]["sketch_entities"] = json!([crate::design_history::tests::typed_region_carrier(
        "test:design:sketch#1",
        "test:design:sketch-entity#1",
        "circle",
        json!({"center":{"u":0.,"v":0.},"radius":5.})
    )]);
    let region = json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"sketch_region","value":{"sketch":"test:design:sketch#1","region":{"outer":[{"entity":"test:design:sketch-entity#1"}],"holes":[]}}}}]}});
    doc["design"]["features"][2]["definition"]["operation"]["value"]["sections"][0]["form"] =
        region.clone();
    // Shared projection keeps the explicit region; loft consumes whole loop indices.
    let projected = Sketches::new(&doc["design"]);
    assert_eq!(
        projected.selected(&region, "test:design:sketch#1"),
        json!({"kind":"sketch_regions","value":{"sketch":"test:design:sketch#1","regions":[{"kind":"loops","outer":0,"holes":[]}]}})
    );
    let row = operand(&doc).unwrap();
    assert_eq!(
        row["sections"][0]["value"],
        json!({"kind":"sketch_profiles","value":{"sketch":"test:design:sketch#1","profiles":[0]}})
    );
    doc["design"]["sketches"][0]["owner"] = json!("loft");
    assert!(operand(&doc).unwrap_err().contains("not available before"));
}

#[test]
fn named_native_regions_reuse_the_extrude_profile_proof() {
    use super::super::tests::{feature_id, sketch_id, square_sketch};
    let (sketch, entities) = square_sketch(1, 1);
    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
            {"kind":"feature","value":feature_id(1)},
            {"kind":"feature","value":feature_id(2)}]}}],
        "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
            {"id":feature_id(2),"definition":{"operation":{"kind":"loft","value":{}}}}],
        "sketches":[sketch],"sketch_entities":entities});
    let plan = Plan::new(&design).unwrap();
    let projected = Sketches::new(&design);
    let profile = |selection: &Value| {
        let (sketch, _) =
            super::super::ops::profile(Some(selection), &feature_id(2), &plan, &projected)?;
        let selection = projected.profile_selection(selection, sketch)?;
        Ok(projected.selected(&selection, sketch))
    };
    let selections = Selections {
        input_after: None,
        profile: &profile,
        faces: &|_| Err("no topology".into()),
        projected: &projected,
        sketches: &BTreeMap::new(),
        entities: &BTreeMap::new(),
        positions: &BTreeMap::new(),
        consumer: 1,
    };
    let mut selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
        {"target":{"kind":"sketch","value":sketch_id(1)}},
        {"target":{"kind":"native","value":{"codec":"inventor","value":{"kind":"text","value":"synthetic-region"}}}}]}});
    assert_eq!(
        selections.selection(&selection, false).unwrap(),
        json!({"kind":"sketch_selection","value":{"sketch":sketch_id(1),"selections":["synthetic-region"]}})
    );
    selection["picks"]["value"][0]["target"]["value"] = json!("missing-sketch");
    assert!(selections.selection(&selection, false).is_err());
    selection["picks"]["value"][0]["target"]["value"] = json!(sketch_id(1));
    selection["picks"]["value"][1]["context"] = json!({});
    assert!(selections.selection(&selection, false).is_err());
}

#[test]
fn unresolved_selection_kinds_have_distinct_stops() {
    let cases = [
        (
            json!({"kind":"profile","at":{"kind":"current"},"picks":{"kind":"unread"}}),
            "not selected in its input state",
        ),
        (
            json!({"kind":"profile","at":{"kind":"input"}}),
            "has no picks",
        ),
        (
            json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"unread"}}),
            "has unread picks",
        ),
        (
            json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"rule","terms":[],"excluded":[]}}),
            "selection rules are not supported yet",
        ),
        (
            json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[]}}),
            "selection is empty",
        ),
        (
            json!({"kind":"profile","at":{"kind":"input"},"native":["synthetic"],"picks":{"kind":"named","value":[]}}),
            "native selection record",
        ),
        (
            json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"sketch","value":"a"}},{"target":{"kind":"sketch","value":"b"}}]}}),
            "several loft sketch picks",
        ),
        (
            json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"entity","value":{}}}]}}),
            "pick of kind entity",
        ),
        (
            json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"principal","value":{"entity":{"kind":"origin"}}}}]}}),
            "pick of kind principal",
        ),
    ];
    for (form, reason) in cases {
        let mut doc = document();
        doc["design"]["features"][2]["definition"]["operation"]["value"]["sections"][0]["form"] =
            form;
        assert!(operand(&doc).unwrap_err().contains(reason), "{reason}");
    }
}

#[test]
fn ambiguous_regions_contexts_and_unproven_faces_still_stop() {
    let mut doc = document();
    let form = &mut doc["design"]["features"][2]["definition"]["operation"]["value"]["sections"][0]
        ["form"];
    *form = json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[
        {"target":{"kind":"sketch_region","value":{"sketch":"test:design:sketch#1","region":{"outer":[],"holes":[[]]}}}}]}});
    // The holes of a region are left to the writer, which knows how the sections pair up.
    assert!(operand(&doc).is_ok());
    doc["design"]["features"][2]["definition"]["operation"]["value"]["sections"][0]["form"] = json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"sketch","value":"test:design:sketch#1"},"context":{}}]}});
    assert!(operand(&doc).unwrap_err().contains("selection contexts"));
    doc["design"]["features"][2]["definition"]["operation"]["value"]["sections"][0]["form"] = json!({"kind":"profile","at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"entity","value":{}},"resolved":[{}]}]}});
    assert_eq!(
        operand(&doc).unwrap_err(),
        "this document has no input topology"
    );
}

#[test]
fn unread_loft_targets_use_only_the_sole_stored_input_body() {
    let mut doc = document();
    doc["design"]["features"][2]["definition"]["operation"]["value"]["output"]["boolean"] = json!({"kind":"apply","op":{"kind":"cut"},"targets":{
            "kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}}});
    let row = operand_with_inputs(&doc, vec![json!({"input_of":"loft","bodies":["a"]})]).unwrap();
    assert_eq!(row["op"], "cut");
    doc["design"]["features"][2]["definition"]["operation"]["value"]["output"]["body"] =
        json!({"kind":"sheet"});
    assert_eq!(
        operand_with_inputs(&doc, vec![json!({"input_of":"loft","bodies":["a"]})]).unwrap_err(),
        "named loft combination targets are not supported yet"
    );
    doc["design"]["features"][2]["definition"]["operation"]["value"]["output"]["body"] =
        json!({"kind":"solid"});
    assert_eq!(
        operand_with_inputs(&doc, vec![json!({"input_of":"loft","bodies":["a","b"]})]).unwrap_err(),
        "named loft combination targets are not supported yet"
    );
}

#[test]
fn a_solid_loft_keeps_the_input_bodies_it_is_limited_to() {
    let mut doc = document();
    let output = "/design/features/2/definition/operation/value/output";
    let pick = |body: &str| json!({"target":{"kind":"native","value":{}},"resolved":[{"kind":"body","value":body}]});
    *doc.pointer_mut(output).unwrap() = json!({"body":{"kind":"solid"},"boolean":{
        "kind":"apply","op":{"kind":"join"},"targets":{"kind":"selected","at":{"kind":"input"},
        "picks":{"kind":"named","value":[pick("a")]}}}});
    let inputs = |bodies: Value| vec![json!({"id":"in","input_of":"loft","bodies":bodies})];
    let row = operand_with_inputs(&doc, inputs(json!(["a", "b"]))).unwrap();
    assert_eq!(row["op"], "join");
    assert_eq!(row["targets"], json!({"kind":"bodies","value":["a"]}));
    // The only body there is needs no list.
    let row = operand_with_inputs(&doc, inputs(json!(["a"]))).unwrap();
    assert_eq!(row.get("targets"), None);
    // A body that is not there before the loft is no target.
    assert!(operand_with_inputs(&doc, inputs(json!(["b", "c"]))).is_err());
}
