//! Tests of the hole and thread projection on synthetic design JSON.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use serde_json::{json, Value};

use super::super::tests::{
    blind, design_only, extrude, feature, feature_id, new_body, sketch_id, square_sketch,
};
use crate::Report;

fn lit(value: Value) -> Value {
    json!({"kind": "literal", "value": value})
}

fn xyz(v: [f64; 3]) -> Value {
    json!({"x": v[0], "y": v[1], "z": v[2]})
}

/// A sketch 10 mm up on XY owned by feature 2, holding a point at (5, 5) and a circle about (2, 2).
fn hole_sketch() -> (Value, Vec<Value>) {
    let sketch = json!({"id": sketch_id(2), "owner": feature_id(2), "name": "Holes",
        "plane": {"kind": "placed", "inputs": [], "after": [], "resolved_in": {},
            "resolved": {"origin": xyz([0.0, 0.0, 10.0]), "x_axis": xyz([1.0, 0.0, 0.0]),
                "y_axis": xyz([0.0, 1.0, 0.0]), "z_axis": xyz([0.0, 0.0, 1.0])}},
        "solve": {"status": "current"}, "loops": [], "native_options": {}, "source_settings": {}});
    let entities = vec![
        json!({"id": "test:design:sketch-entity#21", "sketch": sketch_id(2),
            "definition": {"kind": "free", "value": {"kind": "point", "value": {"u": 5.0, "v": 5.0}}},
            "roles": [], "native_options": {}, "source_settings": {}}),
        json!({"id": "test:design:sketch-entity#22", "sketch": sketch_id(2),
            "definition": {"kind": "free", "value": {"kind": "circle", "value": {
                "center": {"u": 2.0, "v": 2.0}, "radius": 1.0}}},
            "roles": [], "native_options": {}, "source_settings": {}}),
    ];
    (sketch, entities)
}

fn whole_hole_sketch() -> Value {
    json!({"at": {"kind": "input"},
        "picks": {"kind": "named", "value": [{"target": {"kind": "sketch", "value": sketch_id(2)}}]}})
}

fn drilling_down() -> Value {
    json!({"inputs": [], "after": [], "resolved_in": {}, "resolved": xyz([0.0, 0.0, -1.0])})
}

/// A hole of `shape` through the cube at the sketch's points.
fn hole(shape: Value, change: impl FnOnce(&mut Value)) -> Value {
    let mut value = json!({
        "positions": {"kind": "points", "value": {"points": whole_hole_sketch(),
            "centers": ["points"]}},
        "direction": drilling_down(),
        "shape": shape,
        "extent": {"kind": "through_all"},
        "series": [], "native_options": {}, "source_settings": {}});
    change(&mut value);
    json!({"kind": "hole", "value": value})
}

fn bore(diameter: f64) -> Value {
    json!({"kind": "bore", "diameter": lit(json!(diameter))})
}

fn project_hole(operation: Value) -> (Vec<Value>, Report) {
    let ir = design_only(
        vec![
            feature(1, "Block", extrude(1, Some(blind(10.0)), new_body())),
            feature(2, "Hole", operation),
        ],
        vec![square_sketch(1, 1), hole_sketch()],
        None,
    );
    let mut report = Report::default();
    super::super::project(&ir, &mut report);
    let mut rows = crate::ir_wire::to_value(&ir).unwrap()["model"]["features"]
        .as_array()
        .unwrap()
        .clone();
    rows.sort_by_key(|row| row["ordinal"].as_u64().unwrap());
    (rows, report)
}

/// The hole row, the last of the history.
fn hole_row(operation: Value) -> Value {
    let (rows, _) = project_hole(operation);
    rows.last().unwrap()["definition"]["value"].clone()
}

fn refusal(operation: Value) -> String {
    let (rows, report) = project_hole(operation);
    assert_eq!(
        rows.last().unwrap()["definition"]["value"]["kind"],
        "native"
    );
    report
        .losses()
        .iter()
        .find(|loss| loss.code.as_deref() == Some(super::super::CODE_FEATURE))
        .unwrap()
        .detail
        .clone()
}

#[test]
fn a_simple_through_hole_at_sketch_points_is_a_hole_row() {
    let (rows, _) = project_hole(hole(bore(4.0), |_| {}));
    let row = rows.last().unwrap();
    assert_eq!(row["definition"]["value"]["kind"], "hole");
    // The hole depends on the sketch feature it reads, which the owner's own row carries.
    assert_eq!(row["dependencies"].as_array().unwrap().len(), 1);
    let value = &row["definition"]["value"]["value"];
    assert_eq!(
        value["profile"],
        json!({"kind": "sketch", "value": sketch_id(2)})
    );
    assert_eq!(value["profile_filter"], "points");
    assert_eq!(value["direction"], xyz([0.0, 0.0, -1.0]));
    assert_eq!(value["shape"]["diameter"], 4.0);
    assert_eq!(
        value["shape"]["construction"],
        json!({"kind": "form", "value": {"kind": {"kind": "simple"}}})
    );
    assert_eq!(value["extent"], json!({"kind": "through_all"}));
    assert!(value.get("bottom").is_none() && value.get("face").is_none());
}

#[test]
fn position_sources_and_entity_picks_become_the_profile() {
    for (centers, filter) in [
        (json!(["circles"]), "circles"),
        (json!(["points", "circles"]), "points_and_circles"),
        (json!(["arcs"]), "arcs"),
        (json!(["circles", "arcs"]), "circles_and_arcs"),
        (json!(["points", "circles", "arcs"]), "all"),
    ] {
        let row = hole_row(hole(bore(4.0), |hole| {
            hole["positions"]["value"]["centers"] = centers;
        }));
        assert_eq!(row["value"]["profile_filter"], filter);
    }
    let row = hole_row(hole(bore(4.0), |hole| {
        hole["positions"]["value"] = json!({"points": {"at": {"kind": "input"},
            "picks": {"kind": "named", "value": [
                {"target": {"kind": "sketch_entity", "value": "test:design:sketch-entity#22"}}]}}});
    }));
    assert_eq!(
        row["value"]["profile"],
        json!({"kind": "sketch_entities", "value": {"sketch": sketch_id(2),
            "entities": ["test:design:sketch-entity#22"]}})
    );
    // A whole sketch with no stated position source is not guessed at.
    let why = refusal(hole(bore(4.0), |hole| {
        hole["positions"]["value"]
            .as_object_mut()
            .unwrap()
            .remove("centers");
    }));
    assert!(why.contains("does not state which geometry"), "{why}");
}

#[test]
fn counterbores_countersinks_and_drill_points_keep_their_dimensions() {
    let counterbore = hole_row(hole(
        json!({"kind": "bore", "diameter": lit(json!(4.0)),
            "head": {"kind": "counterbore", "value": {
                "diameter": lit(json!(8.0)), "depth": lit(json!(3.0))}},
            "bottom": {"kind": "drill_point", "value": {
                "angle": lit(json!(2.0)), "depth_to": "shoulder"}}}),
        |hole| hole["extent"] = json!({"kind": "amount", "value": lit(json!(6.0))}),
    ));
    let value = &counterbore["value"];
    assert_eq!(
        value["shape"]["construction"]["value"]["kind"],
        json!({"kind": "counterbore", "diameter": 8.0, "depth": 3.0})
    );
    assert_eq!(value["extent"], json!({"kind": "blind", "length": 6.0}));
    assert_eq!(
        value["bottom"],
        json!({"kind": "angled", "included_angle": 2.0, "depth_to_tip": false})
    );

    let countersink = hole_row(hole(
        json!({"kind": "bore", "diameter": lit(json!(4.0)),
            "head": {"kind": "countersink", "value": {
                "diameter": lit(json!(8.0)), "angle": lit(json!(1.5))}}}),
        |_| {},
    ));
    assert_eq!(
        countersink["value"]["shape"]["construction"]["value"]["kind"],
        json!({"kind": "countersink", "diameter": 8.0, "angle": 1.5})
    );

    let drilled = hole_row(hole(
        json!({"kind": "bore", "diameter": lit(json!(4.0)),
            "bottom": {"kind": "drill_point", "value": {
                "angle": lit(json!(2.0)), "depth_to": "tip"}}}),
        |hole| hole["extent"] = json!({"kind": "amount", "value": lit(json!(6.0))}),
    ));
    assert_eq!(
        drilled["value"]["shape"]["construction"]["value"]["kind"],
        json!({"kind": "simple_drilled", "drill_point_angle": 2.0})
    );
    assert_eq!(drilled["value"]["bottom"]["depth_to_tip"], true);

    // A recess missing one of its dimensions is the row's own partial state.
    let partial = hole_row(hole(
        json!({"kind": "bore", "diameter": lit(json!(4.0)),
            "head": {"kind": "counterbore", "value": {"diameter": lit(json!(8.0))}}}),
        |_| {},
    ));
    assert_eq!(
        partial["value"]["shape"]["construction"]["value"]["kind"]["kind"],
        "partial_counterbore"
    );
    // An entry chamfer is the row's chamfer form; an exit chamfer is left for the mapper to refuse.
    let chamfer = hole_row(hole(
        json!({"kind": "bore", "diameter": lit(json!(4.0)),
            "near_chamfer": {"diameter": lit(json!(6.0)), "angle": lit(json!(1.5))},
            "far_chamfer": {"diameter": lit(json!(6.0)), "angle": lit(json!(1.5))}}),
        |_| {},
    ));
    assert_eq!(
        chamfer["value"]["shape"]["construction"]["value"]["kind"]["kind"],
        "chamfer"
    );
    assert!(chamfer["value"]["shape"]["exit_kind"].is_object());
}

#[test]
fn a_tapped_hole_keeps_its_designation_hand_class_and_thread_length() {
    let row = hole_row(hole(bore(5.0), |hole| {
        hole["thread"] = json!({
            "standard": {"standard": "ISO", "size": lit(json!("M6")), "class": "6H"},
            "pitch": lit(json!(1.0)), "hand": "left",
            "length": {"kind": "blind", "value": lit(json!(8.0))},
            "modeled": lit(json!(false))});
    }));
    assert_eq!(
        row["value"]["shape"]["construction"]["value"]["specification"],
        json!({"kind": "threaded", "standard": "ISO", "designation": "M6", "class": "6H", "pitch": 1.0,
            "hand": "left", "modeled": false, "depth": {"kind": "blind", "depth": 8.0}})
    );
}

#[test]
fn a_full_tapped_length_stays_distinct_from_an_unstated_thread_length() {
    for length in [None, Some(json!({"kind":"full"}))] {
        let row = hole_row(hole(bore(5.0), |hole| {
            hole["thread"] = json!({"standard":{"standard":"ISO","size":lit(json!("M6"))},
                "modeled":lit(json!(false))});
            if let Some(value) = &length {
                hole["thread"]["length"] = value.clone();
            }
        }));
        let spec = &row["value"]["shape"]["construction"]["value"]["specification"];
        if length.is_some() {
            assert_eq!(spec["depth"], json!({"kind":"hole_depth"}));
        } else {
            assert!(spec.get("depth").is_none());
        }
    }
}

#[test]
fn tapped_holes_keep_the_selected_standard_and_its_designation_together() {
    for own_standard in [false, true] {
        let row = hole_row(hole(bore(5.0), |hole| {
            hole["standard"] = json!({"standard":"ISO", "size":lit(json!("M6"))});
            hole["thread"] = json!({"modeled":lit(json!(false))});
            if own_standard {
                hole["thread"]["standard"] =
                    json!({"standard":"ANSI", "size":lit(json!("1/4-20"))});
            }
        }));
        let spec = &row["value"]["shape"]["construction"]["value"]["specification"];
        assert_eq!(spec["standard"], if own_standard { "ANSI" } else { "ISO" });
        assert_eq!(
            spec["designation"],
            if own_standard { "1/4-20" } else { "M6" }
        );
        assert_eq!(spec["modeled"], false);
    }
}

#[test]
fn placed_holes_state_their_position_and_drilling_direction() {
    let point =
        |x, y, z| json!({"inputs": [], "after": [], "resolved_in": {}, "resolved": xyz([x, y, z])});
    let placed = |hole: &mut Value| {
        hole["positions"] = json!({"kind": "placed", "value": [point(5.0, 5.0, 10.0)]});
    };
    let row = hole_row(hole(bore(4.0), placed));
    assert_eq!(
        row["value"]["placements"],
        json!([{"kind": "directed", "position": xyz([5.0, 5.0, 10.0]),
            "direction": xyz([0.0, 0.0, -1.0])}])
    );
    assert!(row["value"].get("profile").is_none());
    let why = refusal(hole(bore(4.0), |hole| {
        placed(hole);
        hole.as_object_mut().unwrap().remove("direction");
    }));
    assert!(why.contains("drilling direction is not stated"), "{why}");
    let why = refusal(hole(bore(4.0), |hole| {
        hole["positions"] = json!({"kind": "placed",
            "value": [{"inputs": [], "after": [], "resolved_in": {}}]});
    }));
    assert!(why.contains("not resolved"), "{why}");
}

#[test]
fn a_start_face_the_pick_resolved_is_carried_as_faces() {
    let pick = json!({"at": {"kind": "input"}, "picks": {"kind": "named", "value": [{
        "target": {"kind": "feature_result", "value": feature_id(1)},
        "resolved": [{"kind": "face", "value": "synthetic:cube:face#top"}]}]}});
    let row = hole_row(hole(bore(4.0), |hole| hole["start"] = pick));
    assert_eq!(
        row["value"]["face"],
        json!({"kind": "faces", "value": ["synthetic:cube:face#top"]})
    );
    // A start the design neither resolves nor holds in its input topology is refused.
    let unresolved = json!({"at": {"kind": "input"}, "picks": {"kind": "named", "value": [{
        "target": {"kind": "feature_result", "value": feature_id(1)}}]}});
    let why = refusal(hole(bore(4.0), |hole| hole["start"] = unresolved));
    assert!(why.contains("start face"), "{why}");
}

#[test]
fn extents_and_what_the_row_cannot_state() {
    for (limit, kind) in [
        (json!({"kind": "next"}), "to_first"),
        (json!({"kind": "last"}), "to_last"),
        (json!({"kind": "native", "value": "x"}), "unresolved"),
    ] {
        let row = hole_row(hole(bore(4.0), |hole| hole["extent"] = limit));
        assert_eq!(row["value"]["extent"]["kind"], kind);
    }
    let tapered = hole_row(hole(
        json!({"kind": "bore", "diameter": lit(json!(4.0)), "taper": lit(json!(0.1))}),
        |_| {},
    ));
    assert_eq!(tapered["value"]["taper_angle"], 0.1);
    let negative = hole_row(hole(bore(4.0), |hole| {
        hole["extent"] = json!({"kind": "amount", "value": lit(json!(-3.0))});
    }));
    assert_eq!(
        negative["value"]["extent"],
        json!({"kind": "blind", "length": -3.0})
    );
    let why = refusal(hole(
        json!({"kind": "bore", "diameter": lit(json!(4.0)),
            "head": {"kind": "spotface", "value": {"diameter": lit(json!(8.0))}}}),
        |_| {},
    ));
    assert!(why.contains("spotface"), "{why}");
    let why = refusal(hole(
        json!({"kind": "bore", "diameter": lit(json!(4.0)),
            "bottom": {"kind": "drill_point", "value": {"angle": lit(json!(2.0))}}}),
        |hole| hole["extent"] = json!({"kind": "amount", "value": lit(json!(6.0))}),
    ));
    assert!(why.contains("tip or its shoulder"), "{why}");
    let why = refusal(hole(bore(4.0), |hole| {
        hole["shape"] = json!({"kind": "slot", "bore": {"diameter": lit(json!(4.0))},
            "direction": drilling_down()});
    }));
    assert!(why.contains("slot"), "{why}");
}

fn thread_operation(change: impl FnOnce(&mut Value)) -> Value {
    let mut value = json!({
        "face": {"at": {"kind": "input"}, "picks": {"kind": "named", "value": [{
            "target": {"kind": "feature_result", "value": feature_id(1)},
            "resolved": [{"kind": "face", "value": "synthetic:cube:face#right"}]}]}},
        "spec": {"standard": {"standard": "ISO Metric profile", "size": lit(json!("M8x1.25"))},
            "pitch": lit(json!(1.25)), "modeled": lit(json!(false)),
            "length": {"kind": "blind", "value": lit(json!(5.0))}},
        "native_options": {}, "source_settings": {}});
    change(&mut value);
    json!({"kind": "thread", "value": value})
}

#[test]
fn a_cosmetic_thread_names_its_face_size_pitch_and_length() {
    let row = hole_row(thread_operation(|_| {}));
    assert_eq!(row["kind"], "cosmetic_thread");
    assert_eq!(
        row["value"],
        json!({"face": {"kind": "faces", "value": ["synthetic:cube:face#right"]},
            "standard": {"standard": "ISO Metric profile", "size": "M8x1.25"},
            "designation": "M8x1.25", "pitch": 1.25, "modeled": false,
            "extent": {"kind": "blind", "length": 5.0}})
    );
    let through = hole_row(thread_operation(|thread| {
        thread["spec"]["length"] = json!({"kind": "full"});
    }));
    assert_eq!(through["value"]["extent"], json!({"kind": "through"}));
    // A designation-less thread states its diameter instead.
    let sized = hole_row(thread_operation(|thread| {
        thread["spec"]["standard"]
            .as_object_mut()
            .unwrap()
            .remove("size");
        thread["spec"]["major_diameter"] = lit(json!(8.0));
    }));
    assert_eq!(sized["value"]["diameter"], 8.0);
    assert!(sized["value"].get("designation").is_none());
    assert_eq!(sized["value"]["standard"], "ISO Metric profile");
    let why = refusal(thread_operation(|thread| {
        thread["spec"]["length"] = json!({"kind": "standard"});
    }));
    assert!(why.contains("tapped-hole rule"), "{why}");
}

fn axis_position(resolved: Option<Value>) -> Value {
    let mut position = json!({"inputs":[{
        "role":{"subject":"whole","relation":{"kind":"coincident"}},
        "reference":{"kind":"built","value":{"kind":"axis",
            "inputs":[],"after":[],"resolved_in":{},
            "resolved":{"origin":xyz([5.0,5.0,6.0]),"direction":xyz([0.0,0.0,1.0])}}}
    }],"after":[],"resolved_in":{}});
    if let Some(resolved) = resolved {
        position["resolved"] = resolved;
    }
    position
}

#[test]
fn axis_positions_keep_an_unresolved_entry_intersection() {
    let operation = hole(bore(4.0), |value| {
        value.as_object_mut().unwrap().remove("direction");
        value["positions"] = json!({"kind":"placed","value":[axis_position(None)]});
    });
    let row = hole_row(operation);
    assert_eq!(row["kind"], "hole");
    assert_eq!(
        row["value"]["placements"][0],
        json!({"kind":"axis",
        "origin":xyz([5.0,5.0,6.0]),"axis":xyz([0.0,0.0,1.0])})
    );
}

#[test]
fn resolved_points_on_axes_keep_each_drilling_direction() {
    let operation = hole(bore(4.0), |value| {
        value.as_object_mut().unwrap().remove("direction");
        let first = axis_position(Some(xyz([5.0, 5.0, 10.0])));
        let mut second = axis_position(Some(xyz([7.0, 7.0, 10.0])));
        second["inputs"][0]["reference"]["value"]["resolved"]["origin"] = xyz([7.0, 7.0, 6.0]);
        second["inputs"][0]["reference"]["value"]["resolved"]["direction"] = xyz([0.0, 0.0, -1.0]);
        value["positions"] = json!({"kind":"placed","value":[first,second]});
    });
    let row = hole_row(operation);
    assert_eq!(
        row["value"]["placements"][0]["direction"],
        xyz([0.0, 0.0, 1.0])
    );
    assert_eq!(
        row["value"]["placements"][1]["direction"],
        xyz([0.0, 0.0, -1.0])
    );
}

#[test]
fn an_axis_position_with_additional_steps_is_refused() {
    let mut position = axis_position(None);
    position["after"] = json!([{"kind":"flip"}]);
    assert!(super::placement_axis(&position)
        .unwrap_err()
        .contains("additional constraints"));
}

#[test]
fn native_and_offset_face_limits_keep_their_meaning() {
    let native = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"native","value":{}}}]}});
    for offset in [None, Some(1.0)] {
        let operation = hole(bore(4.0), |v| {
            v["extent"] = json!({"kind":"to_geometry","value":{"target":native}});
            if let Some(offset) = offset {
                v["extent"]["value"]["offset"] =
                    json!({"kind":"translated","value":lit(json!(offset))});
            }
        });
        let row = hole_row(operation);
        let extent = &row["value"]["extent"];
        assert_eq!(extent["kind"], "to_face");
        assert_eq!(extent["face"]["kind"], "native");
        if let Some(offset) = offset {
            assert_eq!(extent["offset"], offset);
        }
    }
}

#[test]
fn geometric_threads_keep_the_native_geometry_refusal() {
    let operation = hole(bore(4.0), |v| {
        v["thread"] = json!({"major_diameter":lit(json!(6.0)),"pitch":lit(json!(1.0)),"modeled":lit(json!(true))});
    });
    assert!(refusal(operation).contains("a hole with native thread geometry is not mapped yet"));
}

#[test]
fn exit_chamfers_are_preserved_for_the_mapper_to_refuse() {
    let row = hole_row(hole(bore(4.0), |v| {
        v["shape"]["far_chamfer"] = json!({"diameter":lit(json!(6.0)),"angle":lit(json!(1.5))});
    }));
    assert_eq!(row["value"]["shape"]["exit_kind"]["kind"], "chamfer");
}

#[test]
fn a_native_recess_keeps_the_hole_with_an_unresolved_entry_form() {
    let mut shape = bore(4.0);
    shape["head"] = json!({"kind":"native","value":"chamfer"});
    let row = hole_row(hole(shape, |_| {}));
    assert_eq!(row["kind"], "hole");
    assert_eq!(
        row["value"]["shape"]["construction"]["value"]["kind"]["kind"],
        "unresolved"
    );
}

#[test]
fn explicit_hole_targets_require_the_complete_unique_input_body_set() {
    let ir = design_only(
        vec![
            feature(1, "Block", extrude(1, Some(blind(10.0)), new_body())),
            feature(2, "Hole", hole(bore(4.0), |_| {})),
        ],
        vec![square_sketch(1, 1), hole_sketch()],
        None,
    );
    let design = serde_json::to_value(&ir.design).unwrap();
    let targets = |bodies: &[&str]| {
        json!({"at":{"kind":"input"},
        "picks":{"kind":"named","value":bodies.iter().map(|body| json!({
            "target":{"kind":"feature_result","value":feature_id(1)},
            "resolved":[{"kind":"body","value":body}]})).collect::<Vec<_>>()}})
    };
    let body = "test:geometry:body#block";
    let other = "test:geometry:body#other";
    let check = |selected: Value, states: Vec<Value>| {
        let mut plan = super::Plan::new(&design).unwrap();
        plan.input_topologies = states;
        let mut operation = hole(bore(4.0), |_| {});
        operation["value"]["targets"] = selected;
        super::project(
            &operation["value"],
            &feature_id(2),
            &plan,
            &super::Sketches::new(&design),
            &super::Binder::new(&design),
        )
    };
    let state = |bodies: Value| {
        json!({"id":"test:design:input-topology#hole",
        "input_of":feature_id(2),"bodies":bodies})
    };
    for absent in [Value::Null, json!([]), json!({}), json!("")] {
        assert_eq!(check(absent, vec![]).unwrap().0["kind"], "hole");
    }
    let before = state(json!([body]));
    let (projected, _) = check(targets(&[body]), vec![before.clone()]).unwrap();
    assert_eq!(projected["kind"], "hole");
    assert_eq!(projected["value"]["shape"]["diameter"], 4.0);
    assert!(check(targets(&[body]), vec![])
        .unwrap_err()
        .contains("missing"));
    assert!(check(targets(&[body]), vec![before.clone(), before])
        .unwrap_err()
        .contains("ambiguous"));
    assert!(check(targets(&[body]), vec![state(json!([body, other]))])
        .unwrap_err()
        .contains("some input bodies"));
    assert!(check(targets(&[body, body]), vec![state(json!([body]))])
        .unwrap_err()
        .contains("repeats"));
    assert!(
        check(targets(&[body, other]), vec![state(json!([body, body]))])
            .unwrap_err()
            .contains("some input bodies")
    );
    let mut wrong_feature = state(json!([body]));
    wrong_feature["input_of"] = json!(feature_id(1));
    assert!(check(targets(&[body]), vec![wrong_feature])
        .unwrap_err()
        .contains("missing"));
}

#[test]
fn unread_through_hole_targets_keep_resolved_parameter_bound_positions_for_replay() {
    let operation = hole(bore(2.0), |v| {
        v["targets"] = json!({"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}});
        v["positions"] = json!({"kind":"placed","value":[{
            "inputs":[{"value":{"kind":"length","value":{"kind":"parameter","value":"test:design:parameter#offset"}}}],"after":[],"resolved_in":{},"resolved":xyz([3.0,4.0,10.0])}]});
    });
    let row = hole_row(operation);
    assert_eq!(row["kind"], "hole");
    assert_eq!(row["value"]["infer_target_face"], true);
    assert_eq!(
        row["value"]["placements"][0]["position"],
        xyz([3.0, 4.0, 10.0])
    );
}

#[test]
fn unread_hole_body_target_requires_one_stored_input_body() {
    let mut plan =
        super::super::Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],
        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]}))
        .unwrap();
    let target = json!({"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}});
    plan.input_topologies
        .push(json!({"input_of":"hole","bodies":["body"]}));
    assert!(super::unread_target_body(Some(&target), "hole", &plan).unwrap());
    plan.input_topologies[0]["bodies"] = json!([]);
    assert!(super::unread_target_body(Some(&target), "hole", &plan)
        .unwrap_err()
        .contains("exactly one body"));
    plan.input_topologies[0]["bodies"] = json!(["first", "second"]);
    assert!(super::unread_target_body(Some(&target), "hole", &plan)
        .unwrap_err()
        .contains("exactly one body"));
}

#[test]
fn a_native_target_can_name_the_only_earlier_extrusion_without_evaluation() {
    let ir = design_only(
        vec![
            feature(1, "Block", extrude(1, Some(blind(10.0)), new_body())),
            feature(2, "Hole", hole(bore(4.0), |_| {})),
        ],
        vec![square_sketch(1, 1), hole_sketch()],
        None,
    );
    let design = serde_json::to_value(&ir.design).unwrap();
    let mut plan = super::Plan::new(&design).unwrap();
    assert!(plan.input_topologies.is_empty());
    let mut operation = hole(bore(4.0), |v| {
        v.as_object_mut().unwrap().remove("direction");
        v["positions"]["value"] = json!({"points":{"at":{"kind":"input"},
            "picks":{"kind":"named","value":[{"target":{"kind":"sketch_entity",
                "value":"test:design:sketch-entity#21"}}]}}});
        v["targets"] = json!({"kind":"selected","at":{"kind":"input"},
            "picks":{"kind":"named","value":[{"target":{"kind":"native",
                "value":{"within":{"kind":"feature","value":feature_id(1)}}},
                "native":{"codec":"onshape","value":{"kind":"text","value":"body"}}}]}});
    });
    let project = |plan: &super::Plan, operation: &Value| {
        super::project(
            &operation["value"],
            &feature_id(2),
            plan,
            &super::Sketches::new(&design),
            &super::Binder::new(&design),
        )
    };
    let row = project(&plan, &operation).unwrap().0;
    assert_eq!(row["kind"], "hole");
    assert_eq!(row["value"]["prove_design_entry"], true);
    assert_eq!(
        row["value"]["profile"]["value"]["entities"],
        json!(["test:design:sketch-entity#21"])
    );
    operation["value"]["targets"]["picks"]["value"][0]["target"]["value"]["within"]["value"] =
        json!(feature_id(2));
    assert!(project(&plan, &operation)
        .unwrap_err()
        .contains("unique earlier"));
    operation["value"]["targets"]["picks"]["value"][0]["target"]["value"]["within"]["value"] =
        json!(feature_id(1));
    plan.features.insert(
        feature_id(3),
        feature(3, "Other body", extrude(1, Some(blind(8.0)), new_body())),
    );
    plan.positions.insert(feature_id(3), 0);
    plan.owners.insert(
        feature_id(3),
        plan.owners.get(&feature_id(1)).unwrap().clone(),
    );
    assert!(project(&plan, &operation)
        .unwrap_err()
        .contains("ambiguous"));
}

#[test]
fn a_hole_in_a_body_named_by_its_feature_maps_like_the_resolved_body() {
    let rows = |pick: Value| {
        let ir = design_only(
            vec![
                feature(1, "Block", extrude(1, Some(blind(10.0)), new_body())),
                feature(
                    2,
                    "Hole",
                    hole(bore(4.0), |value| {
                        value["targets"] = json!({"kind": "selected", "at": {"kind": "input"},
                            "picks": {"kind": "named", "value": [pick]}});
                    }),
                ),
            ],
            vec![square_sketch(1, 1), hole_sketch()],
            None,
        );
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        let records: Value = serde_json::from_str(
            &serde_json::to_string(&ir.geometry)
                .unwrap()
                .replace("synthetic:cube:", "synthetic:earlier:"),
        )
        .unwrap();
        wire["design"]["evaluations"] = json!([{
            "id": "test:design:evaluation#1", "scope": "test:design:product-definition#1",
            "status": "current",
            "of": {"kind": "state", "value": {"kind": "after",
                "value": {"kind": "feature", "value": feature_id(1)}}},
            "content": {"base": {"kind": "empty"}, "delta": {"records": records, "removed": [],
                "names": [], "owners": {}, "members": {}, "instance_bodies": [], "poses": []}}
        }]);
        let ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        super::super::project(&ir, &mut Report::default())
            .unwrap()
            .0
    };
    let by_feature = rows(json!({"target": {"kind": "feature_result", "value": feature_id(1)}}));
    let by_body = rows(json!({"target": {"kind": "native", "value": {}},
        "resolved": [{"kind": "body", "value": "synthetic:earlier:body#0"}]}));
    assert_eq!(by_feature["features"], by_body["features"]);
    let made = by_feature["features"].as_array().unwrap();
    assert!(
        made.iter()
            .any(|row| row.pointer("/definition/value/kind") == Some(&json!("hole"))),
        "{by_feature}"
    );
}

/// The projected hole and its report, for a hole whose target body the source leaves unread.
/// `change` edits the design's features: the block, then the hole.
fn unread_target(change: impl FnOnce(&mut Vec<Value>)) -> (Value, Report) {
    let active = |mut row: Value| {
        row["suppressed"] = lit(json!(false));
        row
    };
    let mut features = vec![
        active(feature(
            1,
            "Block",
            extrude(1, Some(blind(10.0)), new_body()),
        )),
        active(feature(
            2,
            "Hole",
            hole(bore(4.0), |hole| {
                hole["targets"] = json!({"kind": "selected", "at": {"kind": "input"},
                    "picks": {"kind": "unread"}});
            }),
        )),
    ];
    change(&mut features);
    let ir = design_only(features, vec![square_sketch(1, 1), hole_sketch()], None);
    let mut report = Report::default();
    super::super::project(&ir, &mut report);
    let row = crate::ir_wire::to_value(&ir).unwrap()["model"]["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Hole")
        .unwrap()["definition"]["value"]
        .clone();
    (row, report)
}

fn inferred(report: &Report) -> bool {
    report.losses().iter().any(|loss| {
        loss.subject == "Hole" && loss.code.as_deref() == Some(super::super::CODE_INFERRED_TARGET)
    })
}

#[test]
fn an_unread_target_is_the_only_body_before_the_hole() {
    let (row, report) = unread_target(|_| {});
    assert_eq!(row["kind"], "hole");
    assert_eq!(row["value"]["infer_target_body"], true);
    assert!(inferred(&report));
}

#[test]
fn an_unread_target_stays_unread_with_two_bodies() {
    let (row, report) = unread_target(|features| {
        let mut other = features[0].clone();
        other["id"] = json!(feature_id(3));
        other["name"] = json!("Other");
        features.insert(1, other);
    });
    assert_eq!(row["kind"], "native");
    assert!(!inferred(&report));
}

#[test]
fn an_unread_target_stays_unread_when_an_earlier_step_may_be_inactive() {
    for state in [None, Some(json!(true))] {
        let (row, report) = unread_target(|features| {
            let block = features[0].as_object_mut().unwrap();
            match state {
                Some(state) => block.insert("suppressed".into(), lit(state)),
                None => block.remove("suppressed"),
            };
        });
        assert_eq!(row["kind"], "native");
        assert!(!inferred(&report));
    }
}

#[test]
fn an_unread_target_stops_when_another_component_builds_a_body() {
    let (row, report) = unread_target(|features| {
        let mut other = features[0].clone();
        other["id"] = json!(feature_id(3));
        other["name"] = json!("Other");
        other["component"] = json!("test:design:product-definition#3");
        features.insert(1, other);
    });
    assert_eq!(row["kind"], "native");
    assert!(!inferred(&report));
    assert!(report
        .losses()
        .iter()
        .any(|loss| loss.subject == "Hole" && loss.detail.contains("a body of another component")));
}
