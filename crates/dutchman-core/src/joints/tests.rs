//! Synthetic joint rows, independent of native files.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::ir_read::Fallback;

fn frame(id: &str) -> Value {
    json!({"kind":"frame","resolved":{"origin":{"x":0.,"y":0.,"z":0.},
        "x_axis":{"x":1.,"y":0.,"z":0.},"y_axis":{"x":0.,"y":1.,"z":0.},
        "z_axis":{"x":0.,"y":0.,"z":1.}},"after":[],"resolved_in":{},
        "inputs":[{"reference":{"kind":"picks","value":{"at":{"kind":"current"},
            "picks":{"kind":"named","value":[{"target":{"kind":"origin","value":"frame"},
                "context":{"kind":"occurrence","value":[{"occurrence":{"kind":"occurrence","value":id}}]}}]}}}}]})
}
pub(crate) fn joint(motion: Value) -> Value {
    json!({"connectors":[frame("a"),frame("b")],"alignment":{"kind":"aligned"},
        "native_options":{},"source_settings":{},"kind":{"kind":"motion","value":{
            "motion":motion,"offset":{},"limits":[],"drives":[]}}})
}
pub(crate) fn feature(id: &str, joint: Value) -> Value {
    json!({"id":id,"name":id,"suppressed":{"kind":"literal","value":false},
        "definition":{"operation":{"kind":"joint","value":joint}}})
}
pub(crate) fn document(features: Vec<Value>) -> Value {
    let members: Vec<_> = features
        .iter()
        .map(|f| json!({"kind":"feature","value":f["id"]}))
        .collect();
    json!({"model":{"occurrences":[{"id":"a"},{"id":"b"}]},"design":{
        "scopes":[{"definition":"assembly","roots":["timeline"],"occurrences":{}}],
        "containers":[{"kind":"ordered","value":{"id":"timeline","kind":"timeline","members":members}}],
        "features":features}})
}
fn read_document(document: Value) -> ScopeRead<Value, String> {
    read(&ReadView::from_test_document(document), "assembly")
}
pub(crate) fn expected(id: &str, kind: &str) -> Value {
    let connector = |id| {
        json!({"frame":IDENTITY,"operand":{"container":{
        "kind":"occurrence","occurrence":id,"occurrence_path":[]},"subelements":[]}})
    };
    json!({"id":id,"name":id,"suppressed":false,"operands":{"kind":"pair","value":{
        "connectors":[connector("a"),connector("b")],"frame_sense":"aligned",
        "kind":{"kind":kind,"angle":0.,"distance":0.,"translation_offset":[0.,0.,0.]}}}})
}
#[test]
fn ordered_joint_rows_match_the_legacy_shape_without_legacy_arenas() {
    let mut wire = document(vec![
        feature("fixed", joint(json!({"kind":"rigid"}))),
        feature(
            "turn",
            joint(json!({"kind":"revolute","value":{"axis":"z"}})),
        ),
        feature(
            "slide",
            joint(json!({"kind":"slider","value":{"axis":"z"}})),
        ),
    ]);
    // Arena order must not determine joint order.
    wire["design"]["features"].as_array_mut().unwrap().reverse();
    let result = read_document(wire.clone());
    assert_eq!(result.source, Source::Design);
    assert_eq!(
        result.rows,
        vec![
            expected("fixed", "fixed"),
            expected("turn", "revolute"),
            expected("slide", "slider")
        ]
    );
    wire["model"]["assembly_joints"] = json!([{"id":"unrelated"}]);
    assert_eq!(read_document(wire).rows, result.rows);
}
#[test]
fn incomplete_second_joint_discards_the_complete_prefix_and_keeps_the_reason() {
    let mut unread = joint(json!({"kind":"rigid"}));
    unread["connectors"][1]
        .as_object_mut()
        .unwrap()
        .remove("resolved");
    let result = read_document(document(vec![
        feature("first", joint(json!({"kind":"rigid"}))),
        feature("second", unread),
    ]));
    assert_eq!(result.source, Source::Declined);
    assert!(result.rows.is_empty(), "{:?}", result.rows);
    assert!(
        matches!(result.fallback,Some(Fallback::Incomplete(reason)) if reason.contains("where it connects its parts"))
    );
}
#[test]
fn grounding_uses_the_same_row_as_the_existing_ground_mapper() {
    let mut wire = document(vec![feature("fixed", joint(json!({"kind":"rigid"})))]);
    wire["design"]["scopes"][0]["occurrences"] = json!({"a":{"grounded":true}});
    let result = read_document(wire);
    assert_eq!(result.source, Source::Design);
    assert_eq!(
        result.rows[1],
        json!({"id":"a:ground","suppressed":false,
        "operands":{"kind":"grounded","value":{"connector":{"frame":IDENTITY,
        "operand":{"container":{"kind":"occurrence","occurrence":"a"},"subelements":[]}},"offset_frame":IDENTITY}}})
    );
}
#[test]
fn a_fusion_component_grounded_to_its_parent_is_not_joined_to_the_design() {
    let base = "f3d:model:occurrence#1";
    let mut wire = document(vec![feature("fixed", joint(json!({"kind":"rigid"})))]);
    let occurrences = wire["model"]["occurrences"].as_array_mut().unwrap();
    occurrences.push(json!({"id":base}));
    wire["design"]["scopes"][0]["occurrences"] =
        json!({base:{"grounded":true},"a":{"grounded":true}});
    let ids = |rows: &[Value]| -> Vec<Value> { rows.iter().map(|row| row["id"].clone()).collect() };
    let result = read_for_export(&ReadView::from_test_document(wire.clone()), "assembly");
    assert_eq!(ids(&result.rows), [json!("fixed"), json!("a:ground")]);
    // Nor is it reported as a lost joint when the design's joints can't be read.
    let lost = unread(&wire, "assembly", "a reason");
    assert_eq!(ids(&lost), [json!("a:ground"), json!("fixed:unread:0")]);
}
#[test]
fn place_constraints_use_feature_order_and_suppression() {
    let mut wire = document(vec![feature("place", joint(json!({"kind":"rigid"})))]);
    wire["design"]["features"][0]["definition"]["operation"] = json!({"kind":"place","value":{
        "occurrence":"b","constraints":[joint(json!({"kind":"rigid"}))]}});
    wire["design"]["features"][0]["suppressed"]["value"] = json!(true);
    let result = read_document(wire);
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows[0]["id"], "place:constraint:0");
    assert_eq!(result.rows[0]["suppressed"], true);
}
#[test]
fn duplicate_scope_feature_and_cyclic_path_are_declined() {
    let base = document(vec![feature("f", joint(json!({"kind":"rigid"})))]);
    let mut wire = base.clone();
    wire["design"]["scopes"]
        .as_array_mut()
        .unwrap()
        .push(base["design"]["scopes"][0].clone());
    assert_eq!(read_document(wire).fallback, Some(Fallback::AmbiguousScope));
    let mut wire = base.clone();
    wire["design"]["features"]
        .as_array_mut()
        .unwrap()
        .push(base["design"]["features"][0].clone());
    assert_eq!(read_document(wire).source, Source::Declined);
    let mut wire = base;
    let path = wire["design"]["features"][0]["definition"]["operation"]["value"]["connectors"][0]
        ["inputs"][0]["reference"]["value"]["picks"]["value"][0]["context"]["value"]
        .as_array_mut()
        .unwrap();
    path.push(path[0].clone());
    assert!(
        matches!(read_document(wire).fallback,Some(Fallback::Incomplete(reason)) if reason.contains("cyclic"))
    );
}
#[test]
fn configuration_and_arrangement_overrides_fall_back_by_scope() {
    for (key, value) in [
        ("configuration", json!("other")),
        ("arrangements", json!(["exploded"])),
        ("parameters", json!({"p":1})),
    ] {
        let mut wire = document(vec![feature("f", joint(json!({"kind":"rigid"})))]);
        wire["design"]["scopes"][0]["occurrences"] = json!({"a":{key:value}});
        assert_eq!(read_document(wire).source, Source::Declined);
    }
}
#[test]
fn grounding_without_joint_features_is_not_mistaken_for_no_design() {
    let mut wire = document(vec![]);
    wire["design"]["scopes"][0]["occurrences"] = json!({"a":{"grounded":true}});
    let result = read_document(wire);
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows.len(), 1);
}
#[test]
fn limits_keep_their_signed_literal_values() {
    let mut value = joint(json!({"kind":"revolute","value":{"axis":"z"}}));
    value["kind"]["value"]["limits"] = json!([{"kind":"rotation","axis":"z","limits":{
        "min":{"kind":"literal","value":-0.5},"max":{"kind":"literal","value":1.25}}}]);
    let result = read_document(document(vec![feature("f", value)]));
    assert_eq!(result.source, Source::Design);
    assert_eq!(
        result.rows[0]["operands"]["value"]["kind"]["angular_limits"],
        json!({"kind":"range","minimum":-0.5,"maximum":1.25})
    );
}
#[test]
fn missing_design_does_not_claim_that_no_joints_existed() {
    let result = read_document(json!({"model":{"assembly_joints":[{"id":"old"}]}}));
    assert_eq!(result.fallback, Some(Fallback::MissingScope));
    assert!(result.rows.is_empty(), "{:?}", result.rows);
}
#[test]
fn depth_and_record_caps_keep_the_complete_legacy_reading() {
    let mut wire = document(vec![feature("f", joint(json!({"kind":"rigid"})))]);
    let path = wire["design"]["features"][0]["definition"]["operation"]["value"]["connectors"][0]
        ["inputs"][0]["reference"]["value"]["picks"]["value"][0]["context"]["value"]
        .as_array_mut()
        .unwrap();
    path.resize(MAX_PATH + 1, path[0].clone());
    assert!(
        matches!(read_document(wire).fallback,Some(Fallback::Incomplete(reason)) if reason.contains("bounds"))
    );
    assert!(index(&vec![json!({"id":"x"}); MAX_ROWS + 1]).is_err());
}
#[test]
fn slider_distance_is_not_applied_twice_and_unrepresentable_offsets_fall_back() {
    let mut slider = joint(json!({"kind":"slider","value":{"axis":"z"}}));
    slider["kind"]["value"]["offset"] = json!({"z":{"kind":"literal","value":12.}});
    let result = read_document(document(vec![feature("s", slider)]));
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows[0]["operands"]["value"]["kind"]["distance"], 12.);
    assert_eq!(
        result.rows[0]["operands"]["value"]["kind"]["translation_offset"],
        json!([0., 0., 0.])
    );
    let mut turn = joint(json!({"kind":"revolute","value":{"axis":"z"}}));
    turn["kind"]["value"]["offset"] = json!({"x":{"kind":"literal","value":2.}});
    assert!(
        matches!(read_document(document(vec![feature("r",turn)])).fallback,
        Some(Fallback::Incomplete(reason)) if reason.contains("offset"))
    );
}

#[test]
fn stale_connector_dependencies_and_occurrence_placements_keep_legacy_scope() {
    let base = document(vec![feature("f", joint(json!({"kind":"rigid"})))]);
    let mut wire = base.clone();
    wire["design"]["features"][0]["definition"]["operation"]["value"]["connectors"][0]["after"] =
        json!(["missing-state"]);
    let result = read_document(wire);
    assert!(matches!(result.fallback, Some(Fallback::Incomplete(reason))
        if reason.contains("evaluation dependencies")));
    let mut wire = base;
    wire["design"]["scopes"][0]["occurrences"] = json!({"a":{"placement":{"kind":"literal"}}});
    let result = read_document(wire);
    assert!(matches!(result.fallback, Some(Fallback::Incomplete(reason))
        if reason.contains("placement")));
}
#[test]
fn ball_cylindrical_and_planar_motions_read_as_their_own_families() {
    for (motion, family) in [
        (json!({"kind":"ball"}), "ball"),
        (
            json!({"kind":"cylindrical","value":{"axis":"z"}}),
            "cylindrical",
        ),
        (json!({"kind":"planar","value":{"axis":"z"}}), "planar"),
    ] {
        let result = read_document(document(vec![feature("f", joint(motion))]));
        assert_eq!(result.source, Source::Design, "{family}");
        assert_eq!(result.rows[0]["operands"]["value"]["kind"]["kind"], family);
    }
}
fn second_pick(value: &mut Value) -> &mut Value {
    &mut value["connectors"][1]["inputs"][0]["reference"]["value"]["picks"]["value"][0]["context"]
        ["value"][0]["occurrence"]
}
#[test]
fn a_joint_naming_an_unplaced_or_foreign_component_is_left_out_alone() {
    let mut absent = joint(json!({"kind":"rigid"}));
    *second_pick(&mut absent) = json!({"kind":"occurrence","value":"gone"});
    let mut foreign = joint(json!({"kind":"rigid"}));
    *second_pick(&mut foreign) = json!({"kind":"native","value":"elsewhere"});
    let result = read_document(document(vec![
        feature("first", joint(json!({"kind":"rigid"}))),
        feature("absent", absent),
        feature("foreign", foreign),
    ]));
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows.len(), 3);
    assert_eq!(result.rows[0], expected("first", "fixed"));
    assert_eq!(
        result.rows[1]["frame_projection_error"],
        "it joins a component the design does not place"
    );
    assert_eq!(
        result.rows[2]["frame_projection_error"],
        "it joins a component of another design"
    );
}

/// A rigid joint whose sides are named from `assembly`, each by the path of occurrences given.
fn in_context_joint(assembly: &str, targets: [&[&str]; 2]) -> Value {
    let mut value = joint(json!({"kind":"rigid"}));
    for (index, target) in targets.into_iter().enumerate() {
        let steps: Vec<_> = target
            .iter()
            .map(|id| json!({"occurrence":{"kind":"occurrence","value":id}}))
            .collect();
        let mut context = json!({"assembly":{"definition":assembly},
            "own":[{"occurrence":{"kind":"occurrence","value":"a"}}]});
        if !steps.is_empty() {
            context["target"] = json!(steps);
        }
        value["connectors"][index]["inputs"][0]["reference"]["value"]["picks"]["value"][0]
            ["context"] = json!({"kind":"in_context","value":context});
    }
    value
}

#[test]
fn a_joint_named_by_way_of_an_assembly_holds_the_same_parts() {
    let value = in_context_joint("assembly", [&["a"], &["b"]]);
    let result = read_document(document(vec![feature("named", value)]));
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows, [expected("named", "fixed")]);

    let value = in_context_joint("assembly", [&["a", "inner"], &["b"]]);
    let wire = document(vec![feature("nested", value)]);
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    let side = &result.rows[0]["operands"]["value"]["connectors"][0]["operand"]["container"];
    assert_eq!(
        side,
        &json!({"kind":"occurrence","occurrence":"a","occurrence_path":["inner"]})
    );
}

#[test]
fn a_joint_to_the_assembly_it_is_named_from_holds_that_assembly() {
    let read_side = |assembly: &str, occurrences: Value| {
        let value = in_context_joint(assembly, [&[], &["b"]]);
        let mut wire = document(vec![feature("origin", value)]);
        wire["model"]["occurrences"] = occurrences;
        let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
        let row = result.rows[0].clone();
        match row.get("frame_projection_error") {
            Some(reason) => reason.clone(),
            None => row["operands"]["value"]["connectors"][0]["operand"]["container"].clone(),
        }
    };
    let plain = json!([{"id":"a"},{"id":"b"}]);
    assert_eq!(read_side("assembly", plain.clone()), json!({"kind":"root"}));
    // A component inside the design, placed once: its own occurrence, not the design.
    let once = json!([{"id":"a","prototype":"part"},{"id":"b"}]);
    assert_eq!(
        read_side("part", once),
        json!({"kind":"occurrence","occurrence":"a"})
    );
    let twice = json!([{"id":"a","prototype":"part"},{"id":"b"},{"id":"c","prototype":"part"}]);
    assert_eq!(
        read_side("part", twice),
        "it joins the origin of a component placed more than once, which is not supported yet"
    );
    assert_eq!(
        read_side("part", plain),
        "it joins a component the design does not place"
    );
}

#[test]
fn a_joint_to_a_component_without_one_place_is_not_blamed_on_another_design() {
    let read = |occurrences: Value| {
        let mut value = frame("a");
        value["inputs"][0]["reference"]["value"]["picks"]["value"][0]["context"] =
            json!({"kind":"definition","value":{"definition":"part"}});
        let rows = index(occurrences.as_array().unwrap()).unwrap();
        connector_impl(&value, "assembly", &rows, true).unwrap_err()
    };
    assert_eq!(
        read(json!([{"id":"a"}])),
        "left out: it joins a component the design does not place"
    );
    assert_eq!(
        read(json!([{"id":"a","prototype":"part"},{"id":"b","prototype":"part"}])),
        "left out: it joins a component placed more than once, and the design does not say which copy"
    );
}

#[test]
fn an_empty_occurrence_path_names_the_design_root() {
    let mut value = frame("a");
    value["inputs"][0]["reference"]["value"]["picks"]["value"][0]["context"]["value"] = json!([]);
    let row = connector(&value, "assembly", &BTreeMap::new()).unwrap();
    assert_eq!(row["operand"]["container"], json!({"kind": "root"}));
    assert_eq!(row["frame"], json!(IDENTITY));
}

#[test]
fn an_unqualified_connector_keeps_its_root_frame() {
    let mut root = frame("a");
    root["inputs"][0]["reference"]["value"]["picks"]["value"][0]
        .as_object_mut()
        .unwrap()
        .remove("context");
    root["resolved"]["origin"]["x"] = json!(12.0);
    let mapped = connector(&root, "assembly", &BTreeMap::new()).unwrap();
    assert_eq!(mapped["operand"]["container"], json!({"kind":"root"}));
    assert_eq!(mapped["frame"][0][3], json!(12.0));
}

#[test]
fn a_side_without_a_part_or_a_stored_frame_is_not_taken_for_the_root() {
    // How cadmpeg writes a side it cannot tie to a part: no context, as on a root side, but
    // no frame either. A root side states its frame.
    let mut side = frame("a");
    side["inputs"][0]["reference"]["value"]["picks"]["value"][0]
        .as_object_mut()
        .unwrap()
        .remove("context");
    side.as_object_mut().unwrap().remove("resolved");
    side["after"] = json!([{"kind": "fixed", "value": IDENTITY}]);
    assert_eq!(
        connector_impl(&side, "assembly", &BTreeMap::new(), true).unwrap_err(),
        "which parts it connects can't be read yet"
    );
}

#[test]
fn a_fusion_slider_measures_its_limits_from_its_offset() {
    let mut slider = joint(json!({"kind":"slider","value":{"axis":"z"}}));
    slider["kind"]["value"]["offset"]["z"] = json!({"kind":"literal","value":-2.0});
    slider["kind"]["value"]["limits"] = json!([{"kind":"translation","axis":"z",
        "limits":{"min":{"kind":"literal","value":0.0},"max":{"kind":"literal","value":9.0}}}]);
    let limits = |id: &str| {
        let row = export_joint(id, None, false, &slider, "assembly", &BTreeMap::new()).unwrap();
        row["operands"]["value"]["kind"]["linear_limits"].clone()
    };
    assert_eq!(limits("f3d:a"), json!({"minimum":-2.0,"maximum":7.0}));
    // Other sources state them from where the frames meet.
    assert_eq!(limits("test:a"), json!({"minimum":0.0,"maximum":9.0}));
}

#[test]
fn a_motion_links_own_parameters_are_dropped_only_when_they_give_its_ratio() {
    let amount =
        |kind: &str, id: &str| json!({"kind":kind,"value":{"kind":"parameter","value":id}});
    let mut link = joint(json!({"kind":"rigid"}));
    link["kind"] = json!({"kind":"coupling","value":{"coupling":{"kind":"rack_pinion",
        "value":{"ratio":{"kind":"literal","value":-0.5}}}}});
    link["native_options"] = json!({"f3d:d7":amount("angle","p7"),"f3d:d8":amount("length","p8")});
    let settings = |link: &Value, travel: f64| {
        let values = BTreeMap::from([("p7", 10.0), ("p8", travel)]);
        without_link_parameters(link, &values)["native_options"].clone()
    };
    assert_eq!(settings(&link, 20.0), json!({}));
    // They say something else, or there is a setting beside them: all stay, to be refused.
    assert_eq!(settings(&link, 30.0), link["native_options"]);
    link["native_options"]["f3d:other"] = amount("angle", "p7");
    assert_eq!(settings(&link, 20.0), link["native_options"]);
    let refused =
        export_joint("f3d:a", None, false, &link, "assembly", &BTreeMap::new()).unwrap_err();
    assert_eq!(
        refused,
        "part of the joint's native settings can't be read yet: f3d:d7"
    );
}

#[test]
fn export_keeps_independent_bounds_and_relation_values() {
    let mut cylinder = joint(json!({"kind":"cylindrical","value":{"axis":"z"}}));
    cylinder["kind"]["value"]["offset"] = json!({"z":{"kind":"literal","value":2.0}});
    cylinder["kind"]["value"]["limits"] = json!([
        {"kind":"rotation","axis":"z","limits":{"min":{"kind":"literal","value":-0.5}}},
        {"kind":"translation","axis":"z","limits":{"max":{"kind":"literal","value":8.0}}}
    ]);
    let mut distance = joint(json!({"kind":"rigid"}));
    distance["kind"] =
        json!({"kind":"distance","value":{"distance":{"kind":"literal","value":3.0}}});
    let view = ReadView::from_test_document(document(vec![
        feature("cylinder", cylinder),
        feature("distance", distance),
    ]));
    let result = read_for_export(&view, "assembly");
    assert_eq!(result.source, Source::Design);
    let kind = &result.rows[0]["operands"]["value"]["kind"];
    assert_eq!(kind["distance"], 2.0);
    assert_eq!(kind["angular_limits"], json!({"minimum":-0.5}));
    assert_eq!(kind["linear_limits"], json!({"maximum":8.0}));
    assert_eq!(result.rows[1]["operands"]["value"]["kind"]["distance"], 3.0);
}

#[test]
fn export_reads_joints_in_a_mixed_body_timeline_and_holds_rigid_group_members() {
    let mut body = feature("body", joint(json!({"kind":"rigid"})));
    body["definition"]["operation"] = json!({"kind":"stored","value":{}});
    let mut group = feature("group", joint(json!({"kind":"rigid"})));
    let member = |id: &str| json!([{"occurrence":{"kind":"occurrence","value":id}}]);
    group["definition"]["operation"] = json!({"kind":"rigid_group","value":{
        "members":[member("a"),member("b")]}});
    let wire = document(vec![
        body.clone(),
        feature("joint", joint(json!({"kind":"rigid"}))),
        group,
        body,
    ]);
    // Use a distinct identity for the later body feature.
    let mut wire = wire;
    wire["design"]["features"][3]["id"] = json!("later-body");
    wire["design"]["containers"][0]["value"]["members"][3]["value"] = json!("later-body");
    let at = |x: f64| json!([[1., 0., 0., x], [0., 1., 0., 0.], [0., 0., 1., 0.]]);
    wire["model"]["occurrences"] =
        json!([{"id":"a","transform":at(10.)},{"id":"b","transform":at(25.)}]);
    let result = read_for_export(&ReadView::from_test_document(wire.clone()), "assembly");
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows.len(), 2);
    assert_eq!(result.rows[0], expected("joint", "fixed"));
    // Each frame undoes its member's stored placement, so the joint closes where they are.
    assert_eq!(result.rows[1]["id"], "group:member:0");
    let connectors = &result.rows[1]["operands"]["value"]["connectors"];
    assert_eq!(connectors[0]["frame"][0][3], -10.0);
    assert_eq!(connectors[1]["frame"][0][3], -25.0);
    assert_eq!(connectors[1]["operand"]["container"]["occurrence"], "b");

    // A member the design does not place is reported, not guessed.
    wire["model"]["occurrences"] = json!([{"id":"a","transform":at(10.)}]);
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    assert_eq!(result.rows.len(), 2);
    assert!(result.rows[1]["frame_projection_error"]
        .as_str()
        .unwrap()
        .contains("not placed"));
}

#[test]
fn exporting_an_unsuppressed_placement_keeps_the_scopes_grounding() {
    let mut placed = feature("place", joint(json!({"kind":"rigid"})));
    placed.as_object_mut().unwrap().remove("suppressed");
    placed["definition"]["operation"] = json!({"kind":"place","value":{
        "occurrence":"a","constraints":[],"base":"parent",
        "placement":{"inputs":[],"after":[{"kind":"fixed","value":IDENTITY}],"resolved_in":{}}}});
    let mut wire = document(vec![placed]);
    wire["design"]["scopes"][0]["occurrences"] = json!({"a":{"grounded":true}});
    let view = ReadView::from_test_document(wire);
    let result = read_for_export(&view, "assembly");
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0]["id"], "a:ground");
    // The strict rollout reader still requires explicit suppression evidence.
    assert_eq!(read(&view, "assembly").source, Source::Declined);
}

#[test]
fn rigid_group_keeps_a_stated_nested_member_pose() {
    let at = |x: f64| json!([[1., 0., 0., x], [0., 1., 0., 0.], [0., 0., 1., 0.]]);
    let step = |id: &str| json!({"occurrence":{"kind":"occurrence","value":id}});
    let mut group = feature("group", joint(json!({"kind":"rigid"})));
    group["definition"]["operation"] = json!({"kind":"rigid_group","value":{
        "members":[[step("anchor")],[step("link"),step("holder"),step("child")]]}});
    let mut wire = document(vec![group]);
    wire["model"]["occurrences"] = json!([
        {"id":"anchor","transform":at(7.)},
        {"id":"link","transform":at(40.)},
        {"id":"holder","transform":at(13.)},
        {"id":"child","transform":at(9.)}
    ]);
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows.len(), 1);
    let connectors = &result.rows[0]["operands"]["value"]["connectors"];
    assert_eq!(connectors[0]["frame"], at(-7.));
    assert_eq!(connectors[1]["frame"], at(-62.));
    assert_eq!(
        connectors[1]["operand"]["container"]["occurrence_path"],
        json!(["holder", "child"])
    );
}

#[test]
fn rigid_group_preserves_explicit_nested_as_built_frames() {
    let at = |x: f64| json!([[1., 0., 0., x], [0., 1., 0., 0.], [0., 0., 1., 0.]]);
    let step = |id: &str| json!({"occurrence":{"kind":"occurrence","value":id}});
    let mut group = feature("group", joint(json!({"kind":"rigid"})));
    group["definition"]["operation"] = json!({"kind":"rigid_group","value":{
    "members":[[step("holder"),step("child")],[step("anchor")]],
    "native_options":{
        "f3d:locator.0":{"kind":"text","value":{"kind":"literal","value":"holder/child: 1 0 0 17 0 1 0 0 0 0 1 0"}},
        "f3d:locator.1":{"kind":"text","value":{"kind":"literal","value":"anchor: 1 0 0 0 0 1 0 0 0 0 1 0"}}
    }}});
    let mut wire = document(vec![group]);
    wire["model"]["occurrences"] = json!([
        {"id":"holder","transform":at(0.)},
        {"id":"child","transform":at(0.)},
        {"id":"anchor","transform":at(0.)}
    ]);
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    assert_eq!(result.source, Source::Design);
    let connectors = &result.rows[0]["operands"]["value"]["connectors"];
    assert_eq!(connectors[0]["frame"], at(17.));
    assert_eq!(connectors[1]["frame"], at(0.));
    // Closing the fixed joint moves the nested member to its as-built pose.
    let frame: [[f64; 4]; 3] = serde_json::from_value(connectors[0]["frame"].clone()).unwrap();
    assert_eq!(
        crate::placement::inverse(&frame),
        serde_json::from_value::<[[f64; 4]; 3]>(at(-17.)).unwrap()
    );
}

#[test]
fn rigid_group_uses_locator_order_instead_of_sorted_members() {
    let step = |id: &str| json!({"occurrence":{"kind":"occurrence","value":id}});
    let mut group = feature("group", joint(json!({"kind":"rigid"})));
    group["definition"]["operation"] = json!({"kind":"rigid_group","value":{
        "members":[[step("left")],[step("right")],[step("z-carrier")]],
        "native_options":{
            "f3d:locator.0":{"kind":"text","value":{"kind":"literal","value":"z-carrier: 1 0 0 7 0 1 0 0 0 0 1 0"}},
            "f3d:locator.2":{"kind":"text","value":{"kind":"literal","value":"left: 1 0 0 3 0 1 0 0 0 0 1 0"}},
            "f3d:locator.10":{"kind":"text","value":{"kind":"literal","value":"right: 1 0 0 3 0 1 0 0 0 0 1 0"}}
        }
    }});
    let mut wire = document(vec![group]);
    wire["model"]["occurrences"] = json!([
        {"id":"z-carrier","transform":IDENTITY},
        {"id":"left","transform":IDENTITY},
        {"id":"right","transform":IDENTITY}
    ]);
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows.len(), 2);
    assert!(result.rows.iter().all(|row| row["as_built_group"] == true));
    for (row, target) in result.rows.iter().zip(["left", "right"]) {
        let connectors = &row["operands"]["value"]["connectors"];
        assert_eq!(
            connectors[0]["operand"]["container"]["occurrence"],
            "z-carrier"
        );
        assert_eq!(connectors[1]["operand"]["container"]["occurrence"], target);
        assert_eq!(connectors[0]["frame"][0][3], 7.0);
        assert_eq!(connectors[1]["frame"][0][3], 3.0);
        let anchor: [[f64; 4]; 3] = serde_json::from_value(connectors[0]["frame"].clone()).unwrap();
        let target: [[f64; 4]; 3] = serde_json::from_value(connectors[1]["frame"].clone()).unwrap();
        let resolved = crate::placement::compose(&anchor, &crate::placement::inverse(&target));
        assert_eq!(resolved[0][3], 4.0);
    }
}

fn located(path: &str, x: f64) -> Value {
    json!({"kind":"text","value":{"kind":"literal","value":format!("{path}: 1 0 0 {x} 0 1 0 0 0 0 1 0")}})
}

/// A rigid group of `left` and `right`, anchored as `anchor` says, in a definition that the
/// occurrence `host` places.
fn anchored_group(anchor: &str) -> Value {
    let member = |id: &str| json!([{"occurrence":{"kind":"occurrence","value":id}}]);
    let mut group = feature("group", joint(json!({"kind":"rigid"})));
    group["definition"]["operation"] = json!({"kind":"rigid_group","value":{
    "members":[member("left"),member("right")],
    "native_options":{
        "f3d:locator.0":located(anchor, 7.),
        "f3d:locator.1":located("left", 3.),
        "f3d:locator.2":located("right", 5.),
    }}});
    let mut wire = document(vec![
        group,
        feature("joint", joint(json!({"kind":"rigid"}))),
    ]);
    wire["model"]["occurrences"] = json!([
        {"id":"a","transform":IDENTITY},
        {"id":"b","transform":IDENTITY},
        {"id":"host","prototype":"assembly","transform":IDENTITY},
        {"id":"stranger","prototype":"other","transform":IDENTITY},
        {"id":"left","transform":IDENTITY},
        {"id":"right","transform":IDENTITY}
    ]);
    wire
}

fn reasons(rows: &[Value]) -> Vec<&str> {
    rows.iter()
        .filter_map(|row| row.get("frame_projection_error").and_then(Value::as_str))
        .collect()
}

#[test]
fn a_rigid_group_anchored_to_its_own_design_holds_every_member_to_it() {
    for anchor in [
        "host/00000000-0000-0000-0000-000000000000",
        "00000000-0000-0000-0000-000000000000",
    ] {
        let wire = anchored_group(anchor);
        let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
        assert_eq!(result.rows.len(), 3, "{:?}", result.rows);
        assert!(reasons(&result.rows).is_empty());
        for (row, (target, x)) in result.rows.iter().zip([("left", 3.), ("right", 5.)]) {
            let connectors = &row["operands"]["value"]["connectors"];
            assert_eq!(connectors[0]["operand"]["container"]["occurrence"], "host");
            assert_eq!(connectors[0]["frame"][0][3], 7.0);
            assert_eq!(connectors[1]["operand"]["container"]["occurrence"], target);
            assert_eq!(connectors[1]["frame"][0][3], x);
        }
    }
}

#[test]
fn a_rigid_group_member_no_part_matches_is_reported_and_the_others_stay_held() {
    // The root of another design, and an identity nothing carries.
    for anchor in ["stranger/00000000-0000-0000-0000-000000000000", "nothing"] {
        let wire = anchored_group(anchor);
        let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
        // One member reported, `left` held to `right`, and the other joint.
        assert_eq!(result.rows.len(), 3, "{:?}", result.rows);
        assert_eq!(
            reasons(&result.rows),
            ["the design does not say which part this member of the rigid group is"]
        );
        let held = &result.rows[1]["operands"]["value"]["connectors"];
        assert_eq!(held[0]["operand"]["container"]["occurrence"], "left");
        assert_eq!(held[1]["operand"]["container"]["occurrence"], "right");
        assert_eq!(result.rows[2]["id"], "joint");
    }
}

#[test]
fn a_joint_that_cannot_be_read_leaves_the_others_in_place_and_says_why() {
    let mut wire = anchored_group("host/00000000-0000-0000-0000-000000000000");
    wire["design"]["features"][0]["definition"]["operation"]["value"]["native_options"]
        ["f3d:locator.1"] = located("left", f64::NAN);
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    assert_eq!(result.rows.len(), 2, "{:?}", result.rows);
    assert_eq!(
        reasons(&result.rows),
        ["a rigid group connector frame is not finite"]
    );
    assert_eq!(result.rows[1], expected("joint", "fixed"));
}

#[test]
fn a_step_that_holds_no_parts_does_not_drop_the_joints() {
    for kind in [
        "patch",
        "knit",
        "thicken",
        "rib",
        "component_pattern",
        "place_set",
    ] {
        let mut step = feature("step", joint(json!({"kind":"rigid"})));
        step["definition"]["operation"] = json!({"kind":kind,"value":{}});
        let wire = document(vec![step, feature("joint", joint(json!({"kind":"rigid"})))]);
        let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
        assert_eq!(result.rows, [expected("joint", "fixed")], "{kind}");
    }
}

#[test]
fn every_joint_of_a_design_that_cannot_be_read_is_reported() {
    let mut wire = anchored_group("host/00000000-0000-0000-0000-000000000000");
    wire["design"]["scopes"][0]["active_arrangements"] = json!(["open"]);
    let view = ReadView::from_test_document(wire.clone());
    let result = read_for_export(&view, "assembly");
    assert_eq!(result.source, Source::Declined);
    let rows = unread(&wire, "assembly", "a reason");
    assert_eq!(rows.len(), 2);
    assert_eq!(reasons(&rows), ["a reason", "a reason"]);
    let mut ids: Vec<_> = rows.iter().filter_map(|row| row["id"].as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["group:unread:0", "joint:unread:0"]);
}

#[test]
fn a_root_stated_by_locator_and_by_an_empty_member_path_is_held_once() {
    let mut wire = anchored_group("host/00000000-0000-0000-0000-000000000000");
    wire["design"]["features"][0]["definition"]["operation"]["value"]["members"]
        .as_array_mut()
        .unwrap()
        .push(json!([]));
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    assert_eq!(result.rows.len(), 3, "{:?}", result.rows);
    assert!(reasons(&result.rows).is_empty());
    let connectors = &result.rows[0]["operands"]["value"]["connectors"];
    assert_eq!(connectors[0]["operand"]["container"]["occurrence"], "host");
    assert_eq!(connectors[0]["frame"][0][3], 7.0);
}

#[test]
fn a_rigid_group_member_inside_a_linked_design_keeps_its_whole_path_and_frame() {
    let mut wire = anchored_group("host/00000000-0000-0000-0000-000000000000");
    let value = &mut wire["design"]["features"][0]["definition"]["operation"]["value"];
    value["members"][1] = json!([
        {"occurrence":{"kind":"occurrence","value":"left"}},
        {"occurrence":{"kind":"occurrence","value":"right"}}
    ]);
    value["native_options"]["f3d:locator.2"] = located("left/right", 5.);
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    assert_eq!(result.rows.len(), 3, "{:?}", result.rows);
    assert!(reasons(&result.rows).is_empty());
    let inner = &result.rows[1]["operands"]["value"]["connectors"][1];
    assert_eq!(inner["operand"]["container"]["occurrence"], "left");
    assert_eq!(
        inner["operand"]["container"]["occurrence_path"],
        json!(["right"])
    );
    assert_eq!(inner["frame"][0][3], 5.0);
}

#[test]
fn a_root_with_an_empty_path_keeps_its_stated_frame() {
    for stated in [true, false] {
        let mut wire = anchored_group("");
        if stated {
            wire["design"]["features"][0]["definition"]["operation"]["value"]["members"]
                .as_array_mut()
                .unwrap()
                .push(json!([]));
        }
        let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
        assert_eq!(result.rows.len(), 3, "{:?}", result.rows);
        assert!(reasons(&result.rows).is_empty());
        let connectors = &result.rows[0]["operands"]["value"]["connectors"];
        assert_eq!(connectors[0]["operand"]["container"]["occurrence"], "host");
        assert_eq!(connectors[0]["frame"][0][3], 7.0);
    }
}

#[test]
fn a_joint_the_decoder_could_not_build_is_reported() {
    for (family, reported) in [("joint", 1), ("rigid_group", 1), ("extrude", 0)] {
        let mut step = feature("step", joint(json!({"kind":"rigid"})));
        step["definition"]["operation"] = json!({"kind":"unresolved","value":{"family":family}});
        let wire = document(vec![step, feature("joint", joint(json!({"kind":"rigid"})))]);
        let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
        assert_eq!(reasons(&result.rows).len(), reported, "{family}");
        assert_eq!(result.rows.len(), reported + 1, "{family}");
        assert_eq!(result.rows.last(), Some(&expected("joint", "fixed")));
    }
}

#[test]
fn an_unresolved_member_is_counted_once_with_or_without_its_locator() {
    for (number, reported) in [("2", 0), ("3", 1)] {
        let mut wire = anchored_group("host/00000000-0000-0000-0000-000000000000");
        wire["design"]["features"][0]["definition"]["operation"]["value"]["native_options"]
            [format!("f3d:unresolved_member.{number}")] =
            json!({"kind":"text","value":{"kind":"literal","value":"unknown"}});
        let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
        assert_eq!(reasons(&result.rows).len(), reported, "{number}");
        assert_eq!(result.rows.len(), reported + 3, "{number}");
    }
}

#[test]
fn a_root_named_by_two_locators_is_held_once() {
    let mut wire = anchored_group("");
    wire["design"]["features"][0]["definition"]["operation"]["value"]["native_options"]
        ["f3d:locator.3"] = located("host/00000000-0000-0000-0000-000000000000", 7.);
    let result = read_for_export(&ReadView::from_test_document(wire), "assembly");
    assert_eq!(result.rows.len(), 3, "{:?}", result.rows);
    assert!(reasons(&result.rows).is_empty());
}

#[test]
fn a_grounded_part_of_a_design_that_cannot_be_read_is_reported() {
    let mut wire = document(vec![feature("joint", joint(json!({"kind":"rigid"})))]);
    wire["design"]["scopes"][0]["occurrences"] =
        json!({"a":{"grounded":true},"b":{"grounded":false}});
    let rows = unread(&wire, "assembly", "a reason");
    assert_eq!(
        reasons(&rows),
        ["a part held in place: a reason", "a reason"]
    );
}

#[test]
fn export_accepts_only_duplicate_fixed_frames() {
    for family in ["revolute", "slider"] {
        for (steps, accepted) in [
            (json!([{"kind":"fixed","value":IDENTITY}]), true),
            (
                json!([{"kind":"fixed","value":[[1.,0.,0.,2.],[0.,1.,0.,0.],[0.,0.,1.,0.]]}]),
                false,
            ),
            (
                json!([{"kind":"fixed","value":IDENTITY},{"kind":"fixed","value":IDENTITY}]),
                false,
            ),
        ] {
            let mut source = joint(json!({"kind":family,"value":{"axis":"z"}}));
            source["connectors"][0]["after"] = steps;
            let wire = document(vec![feature("moving", source)]);
            let view = ReadView::from_test_document(wire);
            let exported = read_for_export(&view, "assembly");
            assert_eq!(
                exported.rows[0].get("frame_projection_error").is_none(),
                accepted
            );
            if accepted {
                assert_eq!(
                    exported.rows[0]["operands"]["value"]["connectors"][0]["frame"],
                    json!(IDENTITY)
                );
                assert_eq!(
                    exported.rows[0]["operands"]["value"]["kind"]["kind"],
                    family
                );
            }
            assert_ne!(read(&view, "assembly").source, Source::Design);
        }
    }
}

#[test]
fn export_classifies_native_options_without_losing_normal_limits() {
    for key in [
        "f3d:joint_mode",
        "f3d:rest_value",
        "f3d:rest_flag",
        "f3d:limit_first_flag",
        "f3d:limit_second_flag",
        "f3d:limit_minimum",
        "f3d:limit_maximum",
        "f3d:zero_lane_limit_minimum",
        "f3d:zero_lane_limit_maximum",
        "f3d:scope_limit_minimum",
        "f3d:scope_limit_maximum",
        "dutchman:legacy_tangent_contact",
        "f3d:freedom_2_driven_value",
        "f3d:freedom_2_unknown",
        "f3d:freedom_2_rest_value",
        "f3d:freedom_8_limit_maximum",
        "f3d:driven_value",
        "f3d:freedom__driven_value",
        "f3d:freedom_x_driven_value",
        "f3d:unknown",
    ] {
        let mut source = joint(json!({"kind":"revolute","value":{"axis":"z"}}));
        source["native_options"][key] = json!({"value":{"kind":"literal","value":1.}});
        source["kind"]["value"]["limits"] = json!([{"kind":"rotation","axis":"z",
            "limits":{"min":{"kind":"literal","value":-1.},"max":{"kind":"literal","value":1.}}}]);
        let view = ReadView::from_test_document(document(vec![
            feature("option", source),
            feature("other", joint(json!({"kind":"rigid"}))),
        ]));
        let exported = read_for_export(&view, "assembly");
        assert_eq!(exported.rows.len(), 2);
        assert!(exported.rows[1].get("frame_projection_error").is_none());
        assert_ne!(read(&view, "assembly").source, Source::Design);
        let row = &exported.rows[0];
        if key.contains("unknown")
            || key.contains("__")
            || key.contains("_x_")
            || key == "f3d:driven_value"
        {
            assert!(row["frame_projection_error"]
                .as_str()
                .unwrap()
                .contains("native settings"));
        } else {
            assert!(row.get("frame_projection_error").is_none(), "{key}");
            let notes = row["written_notes"].to_string();
            // The range of another freedom doesn't stand for the one that isn't carried over.
            let one_of_several = key.contains("freedom_8_limit");
            assert_eq!(
                notes.contains("second range"),
                key.contains("limit") && !one_of_several
            );
            assert_eq!(notes.contains("rest position"), key.contains("rest"));
            assert_eq!(notes.contains("expression"), key.contains("driven"));
            assert_eq!(notes.contains("can move further"), one_of_several);
            assert_eq!(
                row["operands"]["value"]["kind"]["angular_limits"]["minimum"],
                -1.
            );
        }
    }
}

#[test]
fn duplicate_frame_tolerances_do_not_apply_the_frame_twice() {
    for (axis_delta, origin_delta, accepted) in
        [(5e-10, 5e-7, true), (2e-9, 0., false), (0., 2e-6, false)]
    {
        let mut connector = frame("a");
        connector["resolved"]["origin"]["x"] = json!(4.);
        connector["after"] = json!([{"kind":"fixed","value":[
            [1. + axis_delta,0.,0.,4. + origin_delta],
            [0.,1.,0.,0.],[0.,0.,1.,0.]]}]);
        let result = connector_impl(&connector, "assembly", &BTreeMap::new(), true);
        assert_eq!(result.is_ok(), accepted);
        if accepted {
            assert_eq!(result.unwrap()["frame"][0][3], 4.);
        }
    }
}

#[test]
fn a_connector_without_its_frame_is_left_out_with_a_readable_reason() {
    let mut connector = frame("a");
    connector.as_object_mut().unwrap().remove("resolved");
    let result = connector_impl(&connector, "assembly", &BTreeMap::new(), true);
    assert_eq!(
        result.unwrap_err(),
        "where it connects its parts can't be read yet"
    );
    connector["inputs"][0]["reference"]["value"]["picks"]["value"][0]
        .as_object_mut()
        .unwrap()
        .remove("context");
    assert_eq!(
        connector_impl(&connector, "assembly", &BTreeMap::new(), true).unwrap_err(),
        "which parts it connects can't be read yet"
    );
}

#[test]
fn a_limit_with_a_rest_position_keeps_its_range() {
    let mut source = joint(json!({"kind":"revolute","value":{"axis":"z"}}));
    source["kind"]["value"]["limits"] = json!([{"kind":"rotation","axis":"z",
        "rest":{"kind":"literal","value":0.25},
        "limits":{"min":{"kind":"literal","value":-1.},"max":{"kind":"literal","value":1.}}}]);
    let view = ReadView::from_test_document(document(vec![feature("rest", source.clone())]));
    let exported = read_for_export(&view, "assembly");
    let row = &exported.rows[0];
    assert!(row.get("frame_projection_error").is_none(), "{row}");
    let limits = &row["operands"]["value"]["kind"]["angular_limits"];
    assert_eq!(
        (&limits["minimum"], &limits["maximum"]),
        (&json!(-1.), &json!(1.))
    );
    source["kind"]["value"]["limits"][0]["axis"] = json!("x");
    let view = ReadView::from_test_document(document(vec![feature("axis", source)]));
    assert!(
        read_for_export(&view, "assembly").rows[0]["frame_projection_error"]
            .as_str()
            .unwrap()
            .contains("limit axis")
    );
}

#[test]
fn a_rest_position_never_leaves_a_joint_out_and_is_reported() {
    let rest = json!({"kind":"literal","value":0.25});
    let range = json!({"min":{"kind":"literal","value":-1.},"max":{"kind":"literal","value":1.}});
    let read = |limits: Value, native: &[&str], settings: &[&str], motion: Value| {
        let mut source = joint(motion);
        source["kind"]["value"]["limits"] = limits;
        for key in native {
            source["native_options"][*key] = json!({"value":{"kind":"literal","value":1.}});
        }
        for key in settings {
            source["source_settings"][*key] = json!({"value":{"kind":"literal","value":1.}});
        }
        let view = ReadView::from_test_document(document(vec![feature("rest", source)]));
        let row = read_for_export(&view, "assembly").rows[0].clone();
        assert!(row.get("frame_projection_error").is_none(), "{row}");
        let limits = row["operands"]["value"]["kind"]["angular_limits"].clone();
        (limits, row["written_notes"].to_string())
    };
    let turning = || json!({"kind":"revolute","value":{"axis":"z"}});
    let limit = |parts: &[(&str, &Value)]| {
        let mut row = json!({"kind":"rotation","axis":"z"});
        for (key, value) in parts {
            row[*key] = (*value).clone();
        }
        json!([row])
    };
    let (limits, notes) = read(
        limit(&[("rest", &rest), ("limits", &range)]),
        &[],
        &[],
        turning(),
    );
    assert_eq!(limits["minimum"], -1.);
    assert!(notes.contains("rest position") && !notes.contains("limits"));
    let (limits, notes) = read(limit(&[("rest", &rest)]), &[], &[], turning());
    assert!(limits.is_null());
    assert!(notes.contains("rest position") && !notes.contains("limits"));
    let (_, notes) = read(json!([]), &["f3d:limit_maximum"], &[], turning());
    assert!(notes.contains("can move further"));
    for disabled in [
        "f3d:rest_value_disabled",
        "f3d:freedom_2_rest_value_disabled",
    ] {
        let (_, notes) = read(json!([]), &[], &[disabled], turning());
        assert_eq!(notes, "null", "{disabled}");
    }
    let (_, notes) = read(
        json!([]),
        &[
            "f3d:scope_limit_maximum",
            "f3d:rest_value",
            "f3d:freedom_2_driven_value",
        ],
        &[],
        json!({"kind":"rigid"}),
    );
    assert_eq!(notes, "null");
}

#[test]
fn a_joint_with_no_facing_stated_says_that_one_is_assumed() {
    let row = |alignment: Option<&str>| {
        let mut source = joint(json!({"kind":"rigid"}));
        match alignment {
            Some(kind) => source["alignment"] = json!({"kind":kind}),
            None => {
                source.as_object_mut().unwrap().remove("alignment");
            }
        }
        let view = ReadView::from_test_document(document(vec![feature("joint", source)]));
        read_for_export(&view, "assembly").rows[0].clone()
    };
    assert_eq!(row(None)["facing_assumed"], true);
    for stated in ["aligned", "opposed", "nearest"] {
        assert!(row(Some(stated)).get("facing_assumed").is_none());
    }
}

#[test]
fn a_coupling_names_the_two_joints_it_picks_by_feature() {
    let pick = |id: &str| json!({"target": {"kind": "feature", "value": id}});
    let coupling = |picks: Value| json!({"joints": {"picks": {"kind": "named", "value": picks}}});
    let pair = coupling(json!([pick("first"), pick("second")]));
    assert_eq!(coupled_joints(&pair), Some(["first", "second"]));
    assert_eq!(coupled_joints(&coupling(json!([pick("first")]))), None);
    assert_eq!(coupled_joints(&json!({})), None);
}
