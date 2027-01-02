use super::*;

fn selection(target: impl Into<Value>) -> Value {
    let target: Value = target.into();
    json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":target}]}})
}
fn position(id: &str, side: &str) -> Value {
    json!({"kind":"state","value":{"kind":side,"value":{"kind":"feature","value":id}}})
}
fn document() -> Value {
    let mut section = selection(json!({"kind":"sketch","value":"test:model:sketch#s"}));
    section["kind"] = json!("profile");
    let delta = json!({"records":{},"removed":[],"names":[],"owners":{},"members":{},"instance_bodies":[],"poses":[]});
    json!({"design":{
        "scopes":[{"definition":"part","roots":["t"]}],
        "containers":[{"kind":"ordered","value":{"id":"t","kind":"timeline","members":[
            {"kind":"feature","value":"sk"},{"kind":"feature","value":"sw"}]}}],
        "features":[{"id":"sw","name":"Sweep","suppressed":false,
            "definition":{"operation":{"kind":"sweep","value":{
                "section":section,"path":selection(json!({"kind":"sketch","value":"test:model:sketch#s"})),"controls":{},"guides":[],
                "limits":{},"output":{"body":{"kind":"solid"},"boolean":{"kind":"new_body"}},
                "native_options":{},"source_settings":{}}}}}, {"id":"sk"}],
        "sketches":[{"id":"test:model:sketch#s","owner":"sk"}],
        "evaluations":[
            {"id":"in","scope":"part","status":"current","of":position("sw","before"),"content":{"base":{"kind":"empty"},"delta":delta}},
            {"id":"out","scope":"part","status":"current","of":position("sw","after"),"content":{"base":{"kind":"evaluation","value":"in"},"delta":delta}}]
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
    let positions = BTreeMap::from([("sk", 0), ("sw", 1)]);
    let selections = Selections {
        sketches: &sketches,
        entities: &entities,
        positions: &positions,
        consumer: "sw",
        topologies: &[],
    };
    let op = &design["features"][0]["definition"]["operation"]["value"];
    let mut plan = Plan::new(design)?;
    plan.input_topologies = inputs;
    normalize(op, &selections, &plan)
}
#[test]
fn projects_source_operands_and_refuses_unknown_options() {
    let doc = document();
    let row = operand(&doc).unwrap();
    assert!(row.is_object());
    let mut doc = doc;
    doc["design"]["features"][0]["definition"]["operation"]["value"]["path"] =
        json!({"at":{"kind":"input"},"picks":{"kind":"unresolved"}});
    assert!(operand(&doc).is_err());
}

/// Two sketches of one curve each, the second built after the first, and the sweep after both.
fn two_sketches() -> (Value, Value, Value, Value) {
    let sketch = |id: &str, owner: &str| json!({"id":id,"owner":owner});
    let curve = |sketch: &str, id: &str| json!({"id":id,"sketch":sketch});
    (
        sketch("s1", "one"),
        sketch("s2", "two"),
        curve("s1", "e1"),
        curve("s2", "e2"),
    )
}

fn across(kind: &str) -> Value {
    json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
        {"target":{"kind":kind,"value":"e2"}},
        {"target":{"kind":kind,"value":"e1"}}]}})
}

#[test]
fn a_path_over_several_3d_sketches_states_each_curve_with_its_sketch() {
    let (first, second, a, b) = two_sketches();
    let sketches = BTreeMap::from([("s1", &first), ("s2", &second)]);
    let entities = BTreeMap::from([("e1", &a), ("e2", &b)]);
    let positions = BTreeMap::from([("one", 0usize), ("two", 1), ("sweep", 2)]);
    let reader = Selections {
        sketches: &sketches,
        entities: &entities,
        positions: &positions,
        consumer: "sweep",
        topologies: &[],
    };
    let path = reader
        .read(&across("spatial_sketch_entity"), "path")
        .unwrap();
    assert_eq!(path["kind"], "spatial_sketch_curves_across_sketches");
    assert_eq!(
        path["value"]["curves"],
        json!([{"sketch":"s2","entity":"e2"},{"sketch":"s1","entity":"e1"}])
    );
    // Only curves drawn in one position space are proven to meet across sketches, and a
    // guide rail follows one sketch.
    let planar = reader.read(&across("sketch_entity"), "path").unwrap_err();
    assert!(planar.contains("only for 3D sketch curves"), "{planar}");
    let rail = reader
        .read(&across("spatial_sketch_entity"), "guide rail")
        .unwrap_err();
    assert!(rail.contains("spans several sketches"), "{rail}");
    // A sketch built after the sweep gives no path.
    let positions = BTreeMap::from([("one", 0usize), ("sweep", 1), ("two", 2)]);
    let later = Selections {
        sketches: &sketches,
        entities: &entities,
        positions: &positions,
        consumer: "sweep",
        topologies: &[],
    };
    assert!(later
        .read(&across("spatial_sketch_entity"), "path")
        .unwrap_err()
        .contains("not available at input"));
}

#[test]
fn native_edge_picks_require_unique_members_of_the_captured_input() {
    let sketches = BTreeMap::new();
    let entities = BTreeMap::new();
    let positions = BTreeMap::new();
    let states = vec![
        json!({"id":"test:design:evaluation#input","input_of":"sweep",
        "edges":["test:brep:edge#rail"]}),
    ];
    let reader = Selections {
        sketches: &sketches,
        entities: &entities,
        positions: &positions,
        consumer: "sweep",
        topologies: &states,
    };
    let mut selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
        "target":{"kind":"native","value":{}},"resolved":[{"kind":"edge","value":"test:brep:edge#rail"}]
    }]}});
    let _: cadmpeg_ir::design::selection::SetSelection =
        serde_json::from_value(selection.clone()).unwrap();
    let path = reader.read(&selection, "path").unwrap();
    assert_eq!(path["kind"], "historical_edges");
    assert_eq!(path["value"]["edges"], json!(["test:brep:edge#rail"]));
    selection["picks"]["value"][0]["resolved"][0]["value"] = json!("test:brep:edge#other");
    assert!(reader
        .read(&selection, "path")
        .unwrap_err()
        .contains("not in its historical input topology"));
    selection["picks"]["value"][0]["resolved"] = json!([]);
    assert!(reader.read(&selection, "path").is_err());
}

#[test]
fn native_path_picks_name_the_unresolved_selection() {
    let mut doc = document();
    doc["design"]["features"][0]["definition"]["operation"]["value"]["path"] =
        selection(json!({"kind":"native","value":{}}));
    let reason = operand(&doc).unwrap_err();
    assert!(reason.contains("native selection records"), "{reason}");
    assert!(reason.contains("select resolved sketch curves"), "{reason}");
}

#[test]
fn supported_sweep_defaults_are_admitted_and_unknown_options_still_refuse() {
    for arena in ["native_options", "source_settings"] {
        for (key, value) in [
            ("dutchman:path_tangent", json!(false)),
            ("dutchman:linearize", json!(false)),
            ("dutchman:extra_sections", json!(false)),
            ("dutchman:transformation", json!("constant")),
        ] {
            let mut operation = json!({"native_options":{},"source_settings":{}});
            operation
                .get_mut(arena)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(
                    key.to_owned(),
                    json!({"kind":if value.is_boolean() {"bool"} else {"text"},
                    "value":{"kind":"literal","value":value}}),
                );
            native_options(&operation).unwrap();
        }
        let mut operation = json!({"native_options":{},"source_settings":{}});
        operation
            .get_mut(arena)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(
                "synthetic:unknown".to_owned(),
                json!({"kind":"bool","value":{"kind":"literal","value":false}}),
            );
        assert!(native_options(&operation)
            .unwrap_err()
            .contains("not supported yet"));
    }
}

#[test]
fn explicit_sweep_targets_are_preserved_or_refused() {
    for operation in ["join", "cut", "intersect"] {
        let mut doc = document();
        doc["design"]["features"][0]["definition"]["operation"]["value"]["output"]["boolean"] = json!({"kind":"apply","op":{"kind":operation},"targets":{
                "kind":"selected","at":{"kind":"input"},"picks":{"kind":"named","value":[
                    {"target":{"kind":"body","value":"body-a"}},
                    {"target":{"kind":"body","value":"body-a"}}]}}});
        assert_eq!(
            operand(&doc).unwrap()["targets"],
            json!({"kind":"bodies","value":["body-a"]})
        );
        let targets = &mut doc["design"]["features"][0]["definition"]["operation"]["value"]
            ["output"]["boolean"]["targets"];
        *targets = json!({"kind":"all"});
        assert!(operand(&doc).unwrap().get("targets").is_none());
        doc["design"]["features"][0]["definition"]["operation"]["value"]["output"]["boolean"]
            ["targets"] =
            json!({"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}});
        assert_eq!(
            operand(&doc).unwrap_err(),
            "its sweep target members are not read yet"
        );
    }
}

#[test]
fn sweep_target_refusals_identify_the_typed_form() {
    for (anchor, reason) in [
        (
            json!({"kind":"pinned","value":{"kind":"start","value":"container"}}),
            "its sweep targets at a pinned position are not supported yet",
        ),
        (
            json!({"kind":"current"}),
            "its sweep targets at the current state are not supported yet",
        ),
        (
            json!({"kind":"native","value":"state"}),
            "its sweep targets at a native state are not supported yet",
        ),
    ] {
        let mut value = selection(json!({"kind":"body","value":"body-a"}));
        value["kind"] = json!("selected");
        value["at"] = anchor;
        assert_eq!(targets(&value).unwrap_err(), reason);
    }
    let mut value = selection(json!({"kind":"body","value":"body-a"}));
    value["kind"] = json!("selected");
    value["picks"] = json!({"kind":"rule","terms":[],"excluded":[]});
    assert_eq!(
        targets(&value).unwrap_err(),
        "its sweep target selection rule is not supported yet"
    );
    value["picks"] = json!({"kind":"named","value":[{"target":{"kind":"native"}}]});
    assert_eq!(
        targets(&value).unwrap_err(),
        "its sweep target pick is not an explicit body"
    );
    value["picks"] = json!({"kind":"named","value":[{"target":{"kind":"body","value":"body-a"},"resolved":[{"kind":"body","value":"body-b"}]}]});
    assert_eq!(
        targets(&value).unwrap_err(),
        "its sweep target pick qualifiers are not supported yet"
    );
    value["native"] = json!({});
    assert_eq!(
        targets(&value).unwrap_err(),
        "its sweep targets with a native selection record are not supported yet"
    );
}

#[test]
fn explicit_sweep_targets_keep_source_order() {
    let picks: Vec<_> = (0..1024)
        .rev()
        .map(|i| {
            json!({"target":{"kind":"entity","value":{"kind":"generated","value":{
            "kind":"body","feature":format!("synthetic:design:feature#{:04}", 1023 - i)}}},
            "resolved":[{"kind":"body","value":format!("synthetic:design:body#{i:04}")}]})
        })
        .collect();
    let selection = json!({"kind":"selected","at":{"kind":"input"},
        "picks":{"kind":"named","value":picks}});
    let mut typed_selection = selection.clone();
    typed_selection.as_object_mut().unwrap().remove("kind");
    let typed: cadmpeg_ir::design::selection::SetSelection = {
        typed_selection["picks"]["value"]
            .as_array_mut()
            .unwrap()
            .sort_by_key(|pick| pick["target"].to_string());
        serde_json::from_value(typed_selection).unwrap()
    };
    // Read the serialized CADIR form, as production does after decoding a file.
    let mut selection = serde_json::to_value(typed).unwrap();
    let body_selection = selection.clone();
    selection["kind"] = json!("selected");
    let projected = targets(&selection).unwrap().unwrap();
    let expected: Vec<_> = (0..1024)
        .rev()
        .map(|i| format!("synthetic:design:body#{i:04}"))
        .collect();
    assert_eq!(projected["value"], json!(expected));
    assert_eq!(
        super::super::body::selection(Some(&body_selection)).unwrap(),
        expected
    );
    let pick = &mut selection["picks"]["value"][0];
    pick["resolved"] = json!([]);
    assert!(targets(&selection).is_err());
    selection["picks"]["value"][0]["resolved"] = json!([
        {"kind":"face","value":"synthetic:design:face#0"}]);
    assert!(targets(&selection).is_err());
}

#[test]
fn unread_sweep_targets_need_exactly_one_input_body_and_keep_other_refusals() {
    let mut doc = document();
    for op in ["join", "cut", "intersect"] {
        doc["design"]["features"][0]["definition"]["operation"]["value"]["output"]["boolean"] = json!({"kind":"apply","op":{"kind":op},"targets":{
                "kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}}});
        let input = json!({"input_of":"sw","bodies":["test:geometry:body#1"]});
        let row = operand_with_inputs(&doc, vec![input.clone()]).unwrap();
        assert_eq!(row["shape"]["op"], op);
        assert!(row.get("targets").is_none());
        doc["design"]["features"][0]["definition"]["operation"]["value"]["output"]["body"] =
            json!({"kind":"sheet"});
        assert_eq!(
            operand_with_inputs(&doc, vec![input.clone()]).unwrap_err(),
            "its sweep target members are not read yet"
        );
        doc["design"]["features"][0]["definition"]["operation"]["value"]["output"]["body"] =
            json!({"kind":"solid"});
        for inputs in [
            vec![],
            vec![json!({"input_of":"sw","bodies":[]})],
            vec![json!({"input_of":"sw","bodies":["a","b"]})],
            vec![input.clone(), input.clone()],
        ] {
            assert_eq!(
                operand_with_inputs(&doc, inputs).unwrap_err(),
                "its sweep target members are not read yet"
            );
        }
        for (at, reason) in [
            (
                "pinned",
                "its sweep targets at a pinned position are not supported yet",
            ),
            (
                "current",
                "its sweep targets at the current state are not supported yet",
            ),
        ] {
            doc["design"]["features"][0]["definition"]["operation"]["value"]["output"]["boolean"]
                ["targets"]["at"] = json!({"kind":at});
            assert_eq!(
                operand_with_inputs(&doc, vec![input.clone()]).unwrap_err(),
                reason
            );
        }
        let targets = &mut doc["design"]["features"][0]["definition"]["operation"]["value"]
            ["output"]["boolean"]["targets"];
        targets["at"] = json!({"kind":"input"});
        targets["native"] = json!({});
        assert_eq!(
            operand_with_inputs(&doc, vec![input]).unwrap_err(),
            "its sweep targets with a native selection record are not supported yet"
        );
    }
}

#[test]
fn complete_named_sweep_targets_use_the_same_unscoped_proof() {
    let mut doc = document();
    let bodies = ["test:geometry:body#1", "test:geometry:body#2"];
    let picks: Vec<_> = bodies
        .iter()
        .map(|id| {
            json!({
        "target":{"kind":"feature_result","value":"test:design:feature#producer"},
        "resolved":[{"kind":"body","value":id}]})
        })
        .collect();
    doc["design"]["features"][0]["definition"]["operation"]["value"]["output"]["boolean"] = json!({"kind":"apply","op":{"kind":"cut"},"targets":{
            "kind":"selected","at":{"kind":"input"},"picks":{"kind":"named","value":picks}}});
    let row = operand_with_inputs(&doc, vec![json!({"input_of":"sw","bodies":bodies})]).unwrap();
    assert_eq!(row["shape"]["op"], "cut");
    assert!(row.get("targets").is_none());
    // A named subset retains the existing explicit-target route, never an unscoped cut.
    let row = operand_with_inputs(
        &doc,
        vec![json!({"input_of":"sw","bodies":[
        bodies[0],bodies[1],"test:geometry:body#3"]})],
    )
    .unwrap();
    assert_eq!(row["targets"]["value"], json!(bodies));
}

/// A line of the 3D sketch `sketch`, with the length from its start as its parameter.
fn spatial_line(id: &str, sketch: &str, from: [f64; 3], along: [f64; 3], length: f64) -> Value {
    let point = |p: [f64; 3]| json!({"x":p[0],"y":p[1],"z":p[2]});
    json!({"id":id,"sketch":sketch,"construction":false,"roles":[],
        "definition":{"kind":"free","value":{"kind":"bounded","value":{
            "carrier":{"kind":"line","origin":point(from),"direction":point(along)},
            "range":[0.0,length]}}}})
}

/// The square of the 3D sketch `square`, its sides picked one by one, along the line of `rail`.
fn square_of_a_3d_sketch() -> Value {
    let picks = |ids: &[&str]| {
        let picks: Vec<Value> = ids
            .iter()
            .map(|id| json!({"target":{"kind":"spatial_sketch_entity","value":id}}))
            .collect();
        json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}})
    };
    let mut doc = document();
    let design = &mut doc["design"];
    design["containers"][0]["value"]["members"] = json!([
        {"kind":"feature","value":"sk"},{"kind":"feature","value":"sk2"},
        {"kind":"feature","value":"sw"}]);
    design["features"] = json!([design["features"][0], {"id":"sk"}, {"id":"sk2"}]);
    design["sketches"] = json!([]);
    design["spatial_sketches"] = json!([
        {"id":"test:model:spatial-sketch#square","owner":"sk","profiles":[]},{"id":"test:model:spatial-sketch#rail","owner":"sk2","profiles":[]}]);
    design["spatial_sketch_entities"] = json!([
        spatial_line(
            "test:model:spatial-sketch-entity#e0",
            "test:model:spatial-sketch#square",
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            10.0
        ),
        spatial_line(
            "test:model:spatial-sketch-entity#e1",
            "test:model:spatial-sketch#square",
            [10.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            10.0
        ),
        spatial_line(
            "test:model:spatial-sketch-entity#e2",
            "test:model:spatial-sketch#square",
            [10.0, 10.0, 0.0],
            [-1.0, 0.0, 0.0],
            10.0
        ),
        spatial_line(
            "test:model:spatial-sketch-entity#e3",
            "test:model:spatial-sketch#square",
            [0.0, 10.0, 0.0],
            [0.0, -1.0, 0.0],
            10.0
        ),
        spatial_line(
            "test:model:spatial-sketch-entity#along",
            "test:model:spatial-sketch#rail",
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            30.0
        )
    ]);
    let operation = &mut design["features"][0]["definition"]["operation"]["value"];
    operation["section"] = picks(&[
        "test:model:spatial-sketch-entity#e0",
        "test:model:spatial-sketch-entity#e1",
        "test:model:spatial-sketch-entity#e2",
        "test:model:spatial-sketch-entity#e3",
    ]);
    operation["section"]["kind"] = json!("profile");
    operation["path"] = picks(&["test:model:spatial-sketch-entity#along"]);
    doc
}

fn projected(doc: &Value) -> Result<(Value, Vec<String>), String> {
    let design = &doc["design"];
    let plan = Plan::new(design)?;
    project(
        &design["features"][0]["definition"]["operation"]["value"],
        "sw",
        &plan,
        &Sketches::new(design),
        &Binder::new(design),
    )
}

#[test]
fn a_section_of_3d_sketch_curves_is_the_region_they_bound() {
    let doc = square_of_a_3d_sketch();
    let (row, dependencies) = projected(&doc).unwrap();
    let section = &row["value"]["shape"]["section"];
    assert_eq!(section["kind"], "profile", "{row}");
    assert_eq!(section["value"]["kind"], "spatial_sketch_pieces", "{row}");
    assert_eq!(
        section["value"]["value"]["sketch"],
        "test:model:spatial-sketch#square"
    );
    assert_eq!(
        section["value"]["value"]["pieces"].as_array().map(Vec::len),
        Some(4)
    );
    assert_eq!(dependencies, ["sk", "sk2"]);
    // Three sides bound no region.
    let mut open = doc.clone();
    open["design"]["features"][0]["definition"]["operation"]["value"]["section"]["picks"]["value"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(projected(&open).is_err());
    // A sketch built after the sweep gives no section.
    let mut late = doc;
    late["design"]["containers"][0]["value"]["members"] = json!([
        {"kind":"feature","value":"sk2"},{"kind":"feature","value":"sw"},
        {"kind":"feature","value":"sk"}]);
    let refused = projected(&late).unwrap_err();
    assert!(
        refused.contains("section sketch is not available"),
        "{refused}"
    );
}
