//! Tests of the bodies only a stored state holds, on synthetic CADIR built in code.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use cadmpeg_ir::CadIr;
use serde_json::{json, Value};

use super::{consumed_by, input_topology, made_by, topology};
use crate::design_history::tests::{
    blind, construction, cut, datum, design_only, extrude, feature, feature_id, new_body,
    sketch_id, square_sketch, xyz,
};

const SCOPE: &str = "test:design:product-definition#1";

/// The unit cube's geometry with every id renamed, so that it is a body the final geometry
/// does not hold.
fn elsewhere(ir: &CadIr) -> Value {
    let text = serde_json::to_string(&ir.geometry).unwrap();
    serde_json::from_str(&text.replace("synthetic:cube:", "synthetic:earlier:")).unwrap()
}

/// An evaluation of the state after `feature` holding `records`.
fn state(n: u32, feature: u32, records: &Value) -> Value {
    json!({
        "id": format!("test:design:evaluation#{n}"), "scope": SCOPE, "status": "current",
        "of": {"kind": "state", "value": {"kind": "after",
            "value": {"kind": "feature", "value": feature_id(feature)}}},
        "content": {"base": {"kind": "empty"}, "delta": {"records": records, "removed": [],
            "names": [], "owners": {}, "members": {}, "instance_bodies": [], "poses": []}}
    })
}

/// The cube, then a cut of it, with the evaluations `evaluations` states.
fn history(evaluations: impl FnOnce(&Value, &Value) -> Vec<Value>) -> CadIr {
    let ir = design_only(
        vec![
            feature(1, "Base", extrude(1, Some(blind(5.0)), new_body())),
            feature(2, "Hole", extrude(2, Some(blind(2.0)), cut())),
        ],
        vec![square_sketch(1, 1), square_sketch(2, 2)],
        None,
    );
    let earlier = elsewhere(&ir);
    let mut nothing = earlier.clone();
    for arena in nothing.as_object_mut().unwrap().values_mut() {
        *arena = json!([]);
    }
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["evaluations"] = Value::Array(evaluations(&earlier, &nothing));
    crate::ir_wire::from_str(&wire.to_string()).unwrap()
}

#[test]
fn captured_tools_supplement_state_outputs_without_duplicating_bodies() {
    for distinct in [false, true] {
        let ir = history(|earlier, nothing| {
            let tool_records = if distinct {
                serde_json::from_str::<Value>(
                    &serde_json::to_string(earlier)
                        .unwrap()
                        .replace("synthetic:earlier:", "synthetic:tool:"),
                )
                .unwrap()
            } else {
                earlier.clone()
            };
            let mut tool = state(3, 1, &tool_records);
            tool["of"] = json!({"kind":"tool","value":feature_id(1)});
            vec![state(1, 1, earlier), state(2, 2, nothing), tool]
        });
        let made = made_by(&ir, &feature_id(1));
        assert_eq!(made.len(), if distinct { 2 } else { 1 }, "{made:?}");
        assert_eq!(made[0].id, "synthetic:earlier:body#0");
        for body in &made {
            let records = topology(&ir, body).unwrap();
            assert!(records
                .bodies
                .iter()
                .any(|record| record.id.as_str() == body.id));
            assert!(!records.faces.is_empty());
        }
        if distinct {
            assert_eq!(made[1].id, "synthetic:tool:body#0");
        } else {
            assert_eq!(made[0].evaluation, "test:design:evaluation#1");
        }
    }
}

#[test]
fn a_body_only_a_stored_state_holds_is_the_one_its_feature_made() {
    let ir = history(|earlier, nothing| vec![state(1, 1, earlier), state(2, 2, nothing)]);
    let made = made_by(&ir, &feature_id(1));
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(made[0].id, "synthetic:earlier:body#0");
    assert_eq!(made[0].state_of, None);
    // The second feature made nothing: its state holds no body.
    assert!(made_by(&ir, &feature_id(2)).is_empty());
}

#[test]
fn a_feature_that_fills_an_emptied_body_makes_it() {
    let ir = history(|earlier, nothing| {
        // The body is listed, with none of its faces.
        let mut emptied = nothing.clone();
        emptied["bodies"] = earlier["bodies"].clone();
        vec![state(1, 1, &emptied), state(2, 2, earlier)]
    });
    let made = made_by(&ir, &feature_id(2));
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(made[0].id, "synthetic:earlier:body#0");
    assert!(made_by(&ir, &feature_id(1)).is_empty());
}

#[test]
fn a_body_the_state_before_a_feature_holds_and_after_it_does_not_is_consumed_by_it() {
    let ir = history(|earlier, nothing| vec![state(1, 1, earlier), state(2, 2, nothing)]);
    let consumed = consumed_by(&ir, &feature_id(2));
    assert_eq!(consumed.len(), 1, "{consumed:?}");
    assert_eq!(consumed[0].id, "synthetic:earlier:body#0");
    assert!(consumed_by(&ir, &feature_id(1)).is_empty());
    let records = topology(&ir, &consumed[0]).unwrap();
    assert_eq!(records.bodies.len(), 1);
    assert_eq!(records.bodies[0].id.as_str(), "synthetic:earlier:body#0");
    assert!(!records.faces.is_empty());
}

#[test]
fn no_stored_state_means_no_history_body() {
    let ir = history(|_, _| Vec::new());
    assert!(made_by(&ir, &feature_id(1)).is_empty());
    assert!(consumed_by(&ir, &feature_id(2)).is_empty());
    // Only the state after the consumer is stored: nothing says what it consumed.
    let ir = history(|_, nothing| vec![state(2, 2, nothing)]);
    assert!(consumed_by(&ir, &feature_id(2)).is_empty());
    assert!(made_by(&ir, &feature_id(3)).is_empty());
}

#[test]
fn the_earlier_state_of_a_body_the_final_geometry_still_holds_is_kept_only_when_it_differs() {
    // The same body, the same faces: nothing to keep.
    let same = history(|_, _| Vec::new());
    let geometry = serde_json::to_value(&same.geometry).unwrap();
    let ir = history(|_, nothing| vec![state(1, 1, &geometry), state(2, 2, nothing)]);
    assert!(made_by(&ir, &feature_id(1)).is_empty());
    // The same body with one face fewer: the state a later feature changed.
    let mut fewer = geometry.clone();
    fewer["faces"].as_array_mut().unwrap().pop();
    let ir = history(|_, nothing| vec![state(1, 1, &fewer), state(2, 2, nothing)]);
    let made = made_by(&ir, &feature_id(1));
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(made[0].state_of.as_deref(), Some("synthetic:cube:body#0"));
    // The same body, the same faces, all of it elsewhere: the state before a move.
    let mut moved = geometry.clone();
    for point in moved["points"].as_array_mut().unwrap() {
        let x = point["position"]["x"].as_f64().unwrap();
        point["position"]["x"] = json!(x + 5.0);
    }
    let ir = history(|_, nothing| vec![state(1, 1, &moved), state(2, 2, nothing)]);
    let made = made_by(&ir, &feature_id(1));
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(made[0].state_of.as_deref(), Some("synthetic:cube:body#0"));
}

#[test]
fn the_input_topology_of_a_feature_is_the_state_stored_before_it() {
    let ir = history(|earlier, nothing| vec![state(1, 1, earlier), state(2, 2, nothing)]);
    let input = input_topology(&ir, &feature_id(2)).unwrap();
    assert_eq!(input["input_of"], feature_id(2));
    assert_eq!(input["faces"].as_array().unwrap().len(), 6, "{input}");
    assert_eq!(input["edges"].as_array().unwrap().len(), 12);
    let samples = input["edge_geometry"].as_array().unwrap();
    assert_eq!(samples.len(), 12);
    // Each cube edge borders two faces.
    assert!(samples
        .iter()
        .all(|sample| sample["faces"].as_array().unwrap().len() == 2));
    // And names the vertex at each end, apart on an open edge.
    assert!(samples.iter().all(|sample| {
        sample["ends_vertices"]["start"].is_string()
            && sample["ends_vertices"]["start"] != sample["ends_vertices"]["end"]
    }));
    // Every cube vertex lies on three faces, including a third face not beside
    // this particular edge. The two end caps differ.
    for sample in samples {
        let start = sample["ends_faces"]["start"].as_array().unwrap();
        let end = sample["ends_faces"]["end"].as_array().unwrap();
        assert_eq!(start.len(), 3);
        assert_eq!(end.len(), 3);
        assert_ne!(start, end);
        for face in sample["faces"].as_array().unwrap() {
            assert!(start.contains(face) && end.contains(face));
        }
    }
    let view = crate::ir_wire::to_value(&ir).unwrap();
    assert_eq!(view["model"]["feature_input_topologies"], json!([input]));
    let again = crate::ir_wire::from_value(view).unwrap();
    assert_eq!(
        input_topology(&again, &feature_id(2)),
        input_topology(&ir, &feature_id(2))
    );
    // The first feature has no stored state before it.
    assert!(input_topology(&ir, &feature_id(1)).is_none());
}

#[test]
fn a_short_history_samples_states_with_more_edges_than_a_long_one() {
    assert_eq!(super::most_sampled(5_000), super::SAMPLED_EDGES);
    assert!(super::most_sampled(0) <= super::MOST_SAMPLED_EDGES);
    let ir = history(|earlier, _| {
        let mut many = earlier.clone();
        let edges = many["edges"].as_array_mut().unwrap();
        for n in 0..super::SAMPLED_EDGES {
            let mut edge = edges[n % 12].clone();
            edge["id"] = json!(format!("synthetic:earlier:more#{n}"));
            edges.push(edge);
        }
        vec![state(1, 1, &many)]
    });
    let input = input_topology(&ir, &feature_id(2)).unwrap();
    assert_eq!(
        input["edges"].as_array().unwrap().len(),
        super::SAMPLED_EDGES + 12
    );
}

#[test]
fn final_outputs_bind_only_bodies_first_appearing_after_the_feature() {
    let mut ir = history(|_, _| Vec::new());
    let geometry = serde_json::to_value(&ir.geometry).unwrap();
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["evaluations"] = json!([state(1, 1, &geometry), state(2, 2, &geometry)]);
    ir = crate::ir_wire::from_value(wire).unwrap();
    assert_eq!(
        super::final_outputs(&ir, &feature_id(1)),
        vec!["synthetic:cube:body#0"]
    );
    assert!(super::final_outputs(&ir, &feature_id(2)).is_empty());
    let mut report = crate::Report::default();
    let (rows, _) = crate::design_history::project(&ir, &mut report).unwrap();
    assert_eq!(
        rows["features"][1]["outputs"],
        json!(["synthetic:cube:body#0"])
    );
    assert!(!report
        .losses()
        .iter()
        .any(|loss| loss.code.as_deref() == Some(crate::design_history::CODE_UNBOUND_PARTS)));
}

#[test]
fn indexed_outputs_match_stored_state_bindings() {
    let base = history(|_, _| Vec::new());
    let geometry = serde_json::to_value(&base.geometry).unwrap();
    let ir = history(|_, nothing| vec![state(1, 1, &geometry), state(2, 2, nothing)]);
    let index = super::OutputIndex::new(&ir);
    for id in [feature_id(1), feature_id(2), feature_id(99)] {
        assert_eq!(
            index.final_outputs(&ir, &id),
            super::final_outputs(&ir, &id)
        );
    }
}

#[test]
fn indexed_output_positions_scale_without_changing_order() {
    let ir = design_only(
        (1..=2_000)
            .map(|n| feature(n, "Base", extrude(1, Some(blind(5.0)), new_body())))
            .collect(),
        vec![square_sketch(1, 1)],
        None,
    );
    let index = super::OutputIndex::new(&ir);
    assert_eq!(index.places.len(), 2_000);
    // Check every position against the previous feature, without quadratic reference scans.
    for n in 2..=2_000 {
        let previous = index.places.get(&feature_id(n - 1)).unwrap();
        let current = index.places.get(&feature_id(n)).unwrap();
        assert_eq!(current.before, previous.after);
        assert!(index.final_outputs(&ir, &feature_id(n)).is_empty());
        assert!(index.named_outputs(&feature_id(n)).is_empty());
    }
}

#[test]
fn feature_and_body_reads_share_one_resolution_per_evaluation() {
    let ir = history(|earlier, nothing| vec![state(1, 1, earlier), state(2, 2, nothing)]);
    let index = super::StateIndex::new(&ir);
    let made = index.made_by(&feature_id(1));
    assert_eq!(made, made_by(&ir, &feature_id(1)));
    assert_eq!(
        index.consumed_by(&feature_id(2)),
        consumed_by(&ir, &feature_id(2))
    );
    assert_eq!(index.topology(&made[0]), topology(&ir, &made[0]));
    let first = index.records("test:design:evaluation#1").unwrap();
    let second = index.records("test:design:evaluation#1").unwrap();
    assert!(std::rc::Rc::ptr_eq(&first, &second));
    assert_eq!(index.resolved.borrow().len(), 2);
}

#[test]
fn evaluation_lookup_visits_only_the_requested_position_at_scale() {
    let ir = history(|_, _| Vec::new());
    let scope = ir.design.scopes.first().unwrap();
    let records = serde_json::to_value(cadmpeg_ir::document::Topology::default()).unwrap();
    for n in [64, 256, 1024] {
        let evaluations: Vec<cadmpeg_ir::design::evaluation::Evaluation> = (1..=n)
            .map(|i| serde_json::from_value(state(i, i, &records)).unwrap())
            .collect();
        let index = super::Evaluations::new(&evaluations);
        // Reverse order makes a whole-document scan examine a quadratic number
        // of candidates. Repeated reads model several picks of each feature.
        for i in (1..=n).rev() {
            let position = cadmpeg_ir::design::refs::Position::After(
                cadmpeg_ir::design::refs::Member::Feature(
                    serde_json::from_value(json!(feature_id(i))).unwrap(),
                ),
            );
            for _ in 0..4 {
                let found = index.at(scope, &position).unwrap();
                assert_eq!(found.id.as_str(), format!("test:design:evaluation#{i}"));
                assert!(std::ptr::eq(
                    found,
                    *index.ids.get(found.id.as_str()).unwrap()
                ));
            }
        }
        assert_eq!(index.visited.get(), n as usize * 4);
    }
}

#[test]
fn evaluation_indexes_keep_the_first_matching_duplicate() {
    let ir = history(|_, _| Vec::new());
    let scope = ir.design.scopes.first().unwrap();
    let records = serde_json::to_value(cadmpeg_ir::document::Topology::default()).unwrap();
    let mut no_content = state(1, 1, &records);
    no_content.as_object_mut().unwrap().remove("content");
    let evaluations = vec![
        serde_json::from_value(no_content).unwrap(),
        serde_json::from_value(state(1, 1, &records)).unwrap(),
        serde_json::from_value(state(2, 1, &records)).unwrap(),
    ];
    let index = super::Evaluations::new(&evaluations);
    let position =
        cadmpeg_ir::design::refs::Position::After(cadmpeg_ir::design::refs::Member::Feature(
            serde_json::from_value(json!(feature_id(1))).unwrap(),
        ));
    assert!(std::ptr::eq(
        index.at(scope, &position).unwrap(),
        &evaluations[1]
    ));
    assert!(std::ptr::eq(
        *index.ids.get("test:design:evaluation#1").unwrap(),
        &evaluations[0]
    ));
}

#[test]
fn historical_output_bindings_require_the_producers_stored_geometry() {
    for captured in [false, true] {
        let ir = history(|earlier, nothing| {
            if captured {
                vec![state(1, 1, earlier), state(2, 2, nothing)]
            } else {
                Vec::new()
            }
        });
        let mut wire = serde_json::to_value(&ir).unwrap();
        wire["design"]["names"] = json!([[{"kind":"body","value":"synthetic:earlier:body#0"},
            {"name":{"kind":"generated","value":{"kind":"body","feature":feature_id(1),"role":{"kind":"body"}}}}]]);
        let ir = crate::ir_wire::from_value(wire).unwrap();
        let (rows, _) = crate::design_history::project(&ir, &mut crate::Report::default()).unwrap();
        let base = rows["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == feature_id(1))
            .unwrap();
        assert_eq!(
            base["outputs"],
            if captured {
                json!(["synthetic:earlier:body#0"])
            } else {
                json!([])
            }
        );
    }
}

/// The Base Feature's evaluation is in one stream/scope; the blend and an
/// intervening unevaluated feature are in another. Only the global order connects them.
fn cross_stream_blend() -> Value {
    let ir = crate::design_history::tests::two_scopes(
        vec![
            feature(1, "Base", extrude(1, Some(blind(5.0)), new_body())),
            feature(
                2,
                "Unevaluated",
                crate::design_history::tests::native("test:edit"),
            ),
            feature(
                3,
                "Fillet",
                json!({"kind":"fillet","value":{
                "sets":[{"kind":"edges","edges":{"at":{"kind":"input"},
                    "picks":{"kind":"named","value":[{"target":{"kind":"feature_result","value":feature_id(1)},
                        "resolved":[{"kind":"edge","value":"synthetic:earlier:edge#0"}]}]}},
                    "section":{"size":{"kind":"radius","value":{"kind":"literal","value":1.0}}},
                    "hold":[null,null]}],
                "controls":{"corners":[],"limits":[],"transitions":[]},
                "native_options":{},"source_settings":{}}}),
            ),
        ],
        vec![square_sketch(1, 1)],
        &[2, 3],
    );
    let records = elsewhere(&ir);
    let edge = records["edges"][0]["id"].clone();
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["features"][2]["definition"]["operation"]["value"]["sets"][0]["edges"]
        ["picks"]["value"][0]["resolved"][0]["value"] = edge;
    wire["design"]["evaluations"] = json!([state(1, 1, &records)]);
    wire
}

fn projected_blend(wire: Value) -> Value {
    let ir = crate::ir_wire::from_value(wire).unwrap();
    let (rows, _) = crate::design_history::project(&ir, &mut crate::Report::default()).unwrap();
    rows["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == feature_id(3))
        .unwrap()["definition"]["value"]
        .clone()
}

#[test]
fn blend_input_uses_the_nearest_global_evaluation_across_streams() {
    let wire = cross_stream_blend();
    let edge =
        wire["design"]["evaluations"][0]["content"]["delta"]["records"]["edges"][0]["id"].clone();
    let operation = projected_blend(wire.clone());
    assert_eq!(operation["kind"], "fillet", "{operation}");
    assert_eq!(
        operation["value"]["groups"][0]["edges"]["value"]["edges"],
        json!([edge])
    );
    // An evaluation at or after the consumer cannot supply its input, even if it
    // contains exactly the requested ids.
    let mut only_later = wire.clone();
    only_later["design"]["evaluations"][0]["of"]["value"]["value"]["value"] = json!(feature_id(3));
    only_later["design"]["evaluations"][0]["scope"] = json!("test:design:product-definition#2");
    assert_eq!(projected_blend(only_later)["kind"], "native");
    let mut missing_ids = wire.clone();
    missing_ids["design"]["features"][2]["definition"]["operation"]["value"]["sets"][0]["edges"]
        ["picks"]["value"][0]["resolved"][0]["value"] = json!("test:brep:edge#missing");
    assert_eq!(projected_blend(missing_ids)["kind"], "native");
    // A newer evaluated boundary supersedes the old one. Never search farther
    // back just to find ids that are absent from the nearest state.
    let mut nearer = wire;
    let geometry =
        serde_json::to_value(cadmpeg_ir::examples::unit_cube().unwrap().geometry).unwrap();
    let mut evaluation = state(2, 2, &geometry);
    evaluation["scope"] = json!("test:design:product-definition#2");
    nearer["design"]["evaluations"]
        .as_array_mut()
        .unwrap()
        .push(evaluation);
    assert_eq!(projected_blend(nearer)["kind"], "native");
}

#[test]
fn an_input_state_is_never_another_scopes_when_the_scope_states_its_own() {
    let mut wire = cross_stream_blend();
    let geometry =
        serde_json::to_value(cadmpeg_ir::examples::unit_cube().unwrap().geometry).unwrap();
    // The second scope states only the result of the step that needs an input.
    let mut result = state(2, 3, &geometry);
    result["scope"] = json!("test:design:product-definition#2");
    wire["design"]["evaluations"]
        .as_array_mut()
        .unwrap()
        .push(result);
    let ir = crate::ir_wire::from_value(wire).unwrap();
    assert!(input_topology(&ir, &feature_id(3)).is_none());
}

#[test]
fn pinned_capture_cannot_supply_a_body_before_its_new_body_extrude() {
    let ir = history(|_, _| Vec::new());
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    let geometry = serde_json::to_value(&ir.geometry).unwrap();
    let root = wire["design"]["scopes"][0]["roots"][0].clone();
    let body = geometry["bodies"][0]["id"].clone();
    wire["design"]["names"] = json!([[{"kind":"body","value":body},
        {"name":{"kind":"generated","value":{"kind":"body","feature":feature_id(1),
        "role":{"kind":"body"},"index":0}}}]]);
    let mut captured = state(77, 1, &geometry);
    captured["of"]["value"] = json!({"kind":"start","value":root});
    wire["design"]["evaluations"] = json!([captured]);
    let early = crate::ir_wire::from_value(wire.clone()).unwrap();
    let at = json!({"kind":"pinned","value":{"kind":"start","value":root}});
    assert!(super::StateIndex::new(&early)
        .pinned_input_topology(&feature_id(2), &at)
        .is_none());

    // The identical geometry is admissible once its producer has executed.
    let at = json!({"kind":"pinned","value":{"kind":"after","value":{"kind":"feature","value":feature_id(1)}}});
    wire["design"]["evaluations"][0]["of"]["value"] = at["value"].clone();
    let after = crate::ir_wire::from_value(wire).unwrap();
    assert!(super::StateIndex::new(&after)
        .pinned_input_topology(&feature_id(2), &at)
        .is_some());
}

#[test]
fn pinned_blend_input_honors_the_exact_position_without_fallback() {
    let mut wire = cross_stream_blend();
    let at = json!({"kind":"pinned","value":{"kind":"after","value":{"kind":"feature","value":feature_id(1)}}});
    wire["design"]["features"][2]["definition"]["operation"]["value"]["sets"][0]["edges"]["at"] =
        at;
    let geometry =
        serde_json::to_value(cadmpeg_ir::examples::unit_cube().unwrap().geometry).unwrap();
    let mut evaluation = state(2, 2, &geometry);
    evaluation["scope"] = json!("test:design:product-definition#2");
    wire["design"]["evaluations"]
        .as_array_mut()
        .unwrap()
        .push(evaluation);
    assert_eq!(projected_blend(wire.clone())["kind"], "fillet");
    // The pin exists, but its geometry has none of the requested ids.
    wire["design"]["features"][2]["definition"]["operation"]["value"]["sets"][0]["edges"]["at"]
        ["value"]["value"]["value"] = json!(feature_id(2));
    assert_eq!(projected_blend(wire.clone())["kind"], "native");
    // Removing the pinned evaluation must not fall back to the older Base Feature.
    wire["design"]["evaluations"].as_array_mut().unwrap().pop();
    assert_eq!(projected_blend(wire)["kind"], "native");
}

#[test]
fn blend_input_refuses_ambiguous_boundaries_and_future_pins() {
    let wire = cross_stream_blend();
    let mut ambiguous = wire.clone();
    let mut duplicate = ambiguous["design"]["evaluations"][0].clone();
    duplicate["id"] = json!("test:design:evaluation#2");
    ambiguous["design"]["evaluations"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert_eq!(projected_blend(ambiguous.clone())["kind"], "native");

    let at = json!({"kind":"pinned","value":{"kind":"after","value":{"kind":"feature","value":feature_id(1)}}});
    ambiguous["design"]["features"][2]["definition"]["operation"]["value"]["sets"][0]["edges"]
        ["at"] = at.clone();
    assert_eq!(projected_blend(ambiguous)["kind"], "native");

    let mut future = wire;
    future["design"]["features"][2]["definition"]["operation"]["value"]["sets"][0]["edges"]["at"] =
        at;
    future["design"]["features"][2]["definition"]["operation"]["value"]["sets"][0]["edges"]["at"]
        ["value"]["value"]["value"] = json!(feature_id(3));
    future["design"]["evaluations"][0]["of"]["value"]["value"]["value"] = json!(feature_id(3));
    future["design"]["evaluations"][0]["scope"] = json!("test:design:product-definition#2");
    assert_eq!(projected_blend(future)["kind"], "native");
}

#[test]
fn current_base_delta_samples_unranged_line_edges_for_bounded_blends() {
    let mut wire = cross_stream_blend();
    let mut records =
        serde_json::to_value(cadmpeg_ir::examples::unit_cube().unwrap().geometry).unwrap();
    // SolidWorks evaluation deltas retain curve carriers and endpoint vertices,
    // but omit parameter intervals. Keep the face loops and coedge adjacency.
    for edge in records["edges"].as_array_mut().unwrap() {
        let curve = edge["carrier"]["curve"].clone();
        edge["carrier"] = json!({"curve":curve});
    }
    let edge = records["edges"][0]["id"].clone();
    let mut evaluation = state(1, 1, &records);
    evaluation["content"]["base"] = json!({"kind":"current","value":{
        "kind":"after","value":{"kind":"feature","value":feature_id(1)}}});
    wire["design"]["evaluations"] = json!([evaluation]);
    // Declare which history position the scope's current geometry represents.
    wire["design"]["scopes"][0]["current"] = json!([{
        "at":{"kind":"after","value":{"kind":"feature","value":feature_id(1)}},
        "bodies":["synthetic:cube:body#0"],"poses":[],"status":"current"}]);
    let ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
    let evaluation = ir.design.evaluations.first().unwrap();
    let resolved = ir.resolved_evaluation_state(
        &evaluation.id,
        &cadmpeg_core::decode::ResourceLimits::default(),
    );
    assert!(resolved.is_ok(), "{resolved:?}");
    let input = input_topology(&ir, &feature_id(3)).unwrap();
    assert_eq!(input["edge_geometry"].as_array().unwrap().len(), 12);
    let chosen = input["edge_geometry"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["edge"] == edge)
        .unwrap();
    assert_eq!(chosen["faces"].as_array().unwrap().len(), 2);
    let face_name = |i: usize| {
        json!({"kind":"generated","value":{
        "kind":"face","feature":feature_id(1),"role":{"kind":"side"},
        "generator":{"kind":"sketch_entity","value":format!("test:sketch:entity#{i}")}}})
    };
    let faces = records["faces"].as_array().unwrap();
    let names: Vec<_> = faces
        .iter()
        .enumerate()
        .map(|(i, f)| json!([{"kind":"face","value":f["id"]},{"name":face_name(i)}]))
        .collect();
    wire["design"]["evaluations"][0]["content"]["delta"]["names"] = json!(names);
    let beside = chosen["faces"].as_array().unwrap();
    let adjacent: Vec<_> = faces
        .iter()
        .enumerate()
        .filter(|(_, f)| beside.contains(&f["id"]))
        .map(|(i, _)| face_name(i))
        .collect();
    let ends: Vec<_> = faces
        .iter()
        .enumerate()
        .filter(|(_, f)| !beside.contains(&f["id"]))
        .take(2)
        .map(|(i, _)| face_name(i))
        .collect();
    wire["design"]["features"][2]["definition"]["operation"]["value"]["sets"][0]["edges"]
        ["picks"]["value"][0] = json!({"target":{"kind":"entity","value":{"kind":"bounded","value":{"faces":adjacent,"ends":ends}}},
            "resolved":[{"kind":"edge","value":edge}]});
    let projected = projected_blend(wire);
    assert_eq!(projected["kind"], "fillet", "{projected}");
    assert_eq!(
        projected["value"]["groups"][0]["edges"]["kind"],
        "historical"
    );
}

#[test]
fn input_topology_keeps_native_only_edge_names() {
    let native = json!({"codec":"synthetic","value":{"kind":"text","value":"edge pick"}});
    let ir = history(|earlier, nothing| {
        let mut before = state(1, 1, earlier);
        let edge = earlier["edges"][0]["id"].clone();
        before["content"]["delta"]["names"] = json!([
            [{"kind":"edge","value":edge}, {"native":native}]
        ]);
        vec![before, state(2, 2, nothing)]
    });
    let input = input_topology(&ir, &feature_id(2)).unwrap();
    let rows = input["entity_names"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["native"] == native));
}

#[test]
fn every_input_topology_consumer_requests_the_recorded_previous_state() {
    // Synthetic CADIR supplies the same recorded cube to each consumer. Operation
    // payloads are irrelevant to admission, so vary only the projected kind here.
    let ir = history(|earlier, nothing| vec![state(1, 1, earlier), state(2, 2, nothing)]);
    for kind in [
        "datum",
        "extrude",
        "sweep",
        "loft",
        "revolve",
        "hole",
        "fillet",
        "chamfer",
        "shell",
        "draft",
        "offset",
        "sheet_metal",
        "move_faces",
        "delete_faces",
        "replace_faces",
        "split",
        "pattern",
    ] {
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        wire["design"]["features"][1]["definition"]["operation"]["kind"] = json!(kind);
        let plan = crate::design_history::Plan::new(&wire["design"]).unwrap();
        assert!(plan.reads_input_topology(&feature_id(2)), "{kind}");
        let index = super::StateIndex::new(&ir);
        let input = if kind == "pattern" {
            index.input_bodies(&feature_id(2))
        } else {
            index.input_topology(&feature_id(2))
        }
        .unwrap();
        assert_eq!(
            input["bodies"],
            json!(["synthetic:earlier:body#0"]),
            "{kind}"
        );
    }
}

#[test]
fn replace_faces_uses_the_previous_recorded_state_and_refuses_two_candidates() {
    for ambiguous in [false, true] {
        let mut ir = history(|earlier, nothing| {
            let mut evaluations = vec![state(1, 1, earlier), state(2, 2, nothing)];
            if ambiguous {
                evaluations.push(state(3, 1, earlier));
            }
            evaluations
        });
        let unambiguous =
            history(|earlier, nothing| vec![state(1, 1, earlier), state(2, 2, nothing)]);
        let face = input_topology(&unambiguous, &feature_id(2)).unwrap()["faces"][0].clone();
        let faces = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"entity","value":{"kind":"generated","value":{
                "kind":"face","feature":feature_id(1)}}},"resolved":[{"kind":"face","value":face}]
        }]}});
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        wire["design"]["features"][1]["definition"]["operation"] = json!({
            "kind":"replace_faces","value":{"faces":faces,"replacement":faces,"native_options":{},"source_settings":{}}
        });
        ir = crate::ir_wire::from_value(wire).unwrap();
        let mut report = crate::Report::default();
        let (rows, _) = crate::design_history::project(&ir, &mut report).unwrap();
        let inputs = rows["feature_input_topologies"].as_array().unwrap();
        assert_eq!(inputs.len(), usize::from(!ambiguous), "{rows}");
        let mut plan =
            crate::design_history::Plan::new(&crate::ir_wire::to_value(&ir).unwrap()["design"])
                .unwrap();
        plan.input_topologies = inputs.clone();
        let result = crate::design_history::body::historical(Some(&faces), &feature_id(2), &plan);
        if ambiguous {
            assert_eq!(result.unwrap_err(), "its input topology is missing");
        } else {
            assert_eq!(result.unwrap()["value"]["faces"], json!([face]));
        }
    }
}

#[test]
fn unread_join_uses_one_changed_body_in_adjacent_cadir_states() {
    // Synthetic cube topology only. A retained face and an added face witness
    // the joined body; an independent renamed cube must remain untouched.
    for (two_bodies, touch_both) in [(false, false), (true, false), (true, true)] {
        let ir = history(|earlier, _| {
            let mut before = earlier.clone();
            if two_bodies {
                let second: Value = serde_json::from_str(
                    &earlier
                        .to_string()
                        .replace("synthetic:earlier:", "synthetic:second:"),
                )
                .unwrap();
                for (arena, rows) in second.as_object().unwrap() {
                    before[arena]
                        .as_array_mut()
                        .unwrap()
                        .extend(rows.as_array().unwrap().clone());
                }
            }
            let mut after = before.clone();
            let faces = after["faces"].as_array_mut().unwrap();
            let mut added = faces[0].clone();
            added["id"] = json!("synthetic:joined:face#1");
            faces.push(added);
            if touch_both {
                let mut added = faces
                    .iter()
                    .find(|face| {
                        face["id"]
                            .as_str()
                            .unwrap()
                            .starts_with("synthetic:second:")
                    })
                    .unwrap()
                    .clone();
                added["id"] = json!("synthetic:joined:face#2");
                faces.push(added);
            }
            vec![state(1, 1, &before), state(2, 2, &after)]
        });
        let target = super::StateIndex::new(&ir).unique_join(&feature_id(2));
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        wire["design"]["features"][1]["definition"]["operation"]["value"]["output"] = json!({"body":{"kind":"solid"},"boolean":{"kind":"apply",
                "op":{"kind":"join"},"targets":{"kind":"selected","at":{"kind":"input"},
                "picks":{"kind":"unread"}}}});
        let mut plan = crate::design_history::Plan::new(&wire["design"]).unwrap();
        plan.collect_join_proofs(&super::StateIndex::new(&ir));
        assert_eq!(plan.proven_joins.get(&feature_id(2)), target.as_ref());
        assert_eq!(
            target.as_deref(),
            if touch_both {
                None
            } else {
                Some("synthetic:earlier:body#0")
            }
        );
    }
}

/// A cube feature, `between` members that leave the bodies as they are, then a cut. The state
/// after the cube is stored; the cut is the last feature.
fn input_after_of_cut_after(between: Vec<Value>) -> Option<String> {
    let consumer = between.len() as u32 + 2;
    let mut features = vec![feature(1, "Base", extrude(1, Some(blind(5.0)), new_body()))];
    features.extend(between);
    features.push(feature(
        consumer,
        "Hole",
        extrude(2, Some(blind(2.0)), cut()),
    ));
    let ir = design_only(
        features,
        vec![square_sketch(1, 1), square_sketch(2, consumer)],
        None,
    );
    let earlier = elsewhere(&ir);
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["evaluations"] = json!([state(1, 1, &earlier)]);
    let ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
    let input = input_topology(&ir, &feature_id(consumer)).unwrap();
    input["input_after"].as_str().map(str::to_owned)
}

fn sketch_feature(n: u32) -> Value {
    feature(
        n,
        "Section",
        json!({"kind": "sketch", "value": sketch_id(2)}),
    )
}

fn plane_feature(n: u32) -> Value {
    let plane = construction(
        json!({"origin": xyz([0.0; 3]), "normal": xyz([0.0, 0.0, 1.0]),
        "x_axis": xyz([1.0, 0.0, 0.0])}),
    );
    datum(n, "Plane", "plane", plane)
}

#[test]
fn input_after_names_the_feature_right_before_the_consumer() {
    assert_eq!(input_after_of_cut_after(Vec::new()), Some(feature_id(1)));
}

#[test]
fn input_after_skips_a_sketch_between_the_feature_and_the_consumer() {
    assert_eq!(
        input_after_of_cut_after(vec![sketch_feature(2)]),
        Some(feature_id(1))
    );
}

/// A sketch stores no state: the bodies before the feature after it are those the feature
/// before it leaves, and not none.
#[test]
fn a_feature_after_a_sketch_makes_and_consumes_only_what_differs_from_before_the_sketch() {
    let ir = design_only(
        vec![
            feature(1, "Base", extrude(1, Some(blind(5.0)), new_body())),
            sketch_feature(2),
            feature(3, "Boss", extrude(2, Some(blind(2.0)), new_body())),
        ],
        vec![square_sketch(1, 1), square_sketch(2, 2)],
        None,
    );
    let earlier = elsewhere(&ir);
    let text = earlier.to_string();
    let second: Value =
        serde_json::from_str(&text.replace("synthetic:earlier:", "synthetic:second:")).unwrap();
    let mut both = earlier.clone();
    for (arena, rows) in both.as_object_mut().unwrap() {
        let rows = rows.as_array_mut().unwrap();
        rows.extend(second[arena].as_array().unwrap().iter().cloned());
    }
    for (before, after, made, consumed) in [
        (&earlier, &both, vec!["synthetic:second:body#0"], vec![]),
        (&both, &earlier, vec![], vec!["synthetic:second:body#0"]),
    ] {
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        wire["design"]["evaluations"] = json!([state(1, 1, before), state(2, 3, after)]);
        let ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        let ids = |bodies: Vec<super::StateBody>| -> Vec<String> {
            bodies.into_iter().map(|body| body.id).collect()
        };
        assert_eq!(ids(made_by(&ir, &feature_id(3))), made);
        assert_eq!(ids(consumed_by(&ir, &feature_id(3))), consumed);
    }
}

#[test]
fn input_after_skips_planes_and_sketches_between_the_feature_and_the_consumer() {
    assert_eq!(
        input_after_of_cut_after(vec![plane_feature(2), sketch_feature(3)]),
        Some(feature_id(1))
    );
}

#[test]
fn input_after_is_unset_when_only_sketches_come_before_the_consumer() {
    // The state stored after the cube is not this feature's input: nothing precedes it.
    let ir = design_only(
        vec![
            sketch_feature(1),
            feature(2, "Hole", extrude(2, Some(blind(2.0)), cut())),
        ],
        vec![square_sketch(2, 1)],
        None,
    );
    let earlier = elsewhere(&ir);
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["evaluations"] = json!([state(1, 1, &earlier)]);
    let ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
    let input = input_topology(&ir, &feature_id(2)).unwrap();
    assert!(input.get("input_after").is_none(), "{input}");
}

#[test]
fn datums_do_not_claim_bodies_or_resolve_output_snapshots() {
    let ir = history(|earlier, nothing| vec![state(1, 1, earlier), state(2, 2, nothing)]);
    let mut wire = serde_json::to_value(&ir).unwrap();
    wire["design"]["features"][0]["definition"]["operation"] =
        plane_feature(1)["definition"]["operation"].clone();
    let ir = crate::ir_wire::from_value(wire).unwrap();
    let index = super::StateIndex::new(&ir);
    let id = feature_id(1);
    assert!(index.made_by(&id).is_empty());
    assert!(index.final_outputs(&id).is_empty());
    assert!(index.named_outputs(&id).is_empty());
    assert!(index.unique_join(&id).is_none());
    assert!(index.resolved.borrow().is_empty());
}

#[test]
fn design_history_empty_deltas_share_base_state() {
    let ir = history(|records, nothing| {
        let base = state(1, 1, records);
        let mut first = state(2, 2, nothing);
        first["content"]["base"] =
            json!({"kind": "evaluation", "value": "test:design:evaluation#1"});
        let mut second = state(3, 2, nothing);
        second["content"]["base"] =
            json!({"kind": "evaluation", "value": "test:design:evaluation#2"});
        vec![base, first, second]
    });
    let index = super::StateIndex::new(&ir);
    let last = index.resolve(&ir.design.evaluations[2]).unwrap();
    for evaluation in &ir.design.evaluations {
        let stored = index.resolve(evaluation).unwrap();
        assert!(std::rc::Rc::ptr_eq(&last, &stored));
        assert_eq!(last.state, stored.state);
        let original = ir
            .resolved_evaluation_state(
                &evaluation.id,
                &cadmpeg_core::decode::ResourceLimits::default(),
            )
            .unwrap();
        assert_eq!(*stored.state, original);
    }
    assert_eq!(index.resolver.borrow().stats().applied_deltas, 1);
}

#[test]
fn design_history_empty_delta_cycles_are_not_states() {
    let mut ir = history(|_, nothing| vec![state(1, 1, nothing), state(2, 2, nothing)]);
    let first = ir.design.evaluations[0].id.clone();
    let second = ir.design.evaluations[1].id.clone();
    ir.design.evaluations[0].content.as_mut().unwrap().base =
        cadmpeg_ir::design::evaluation::StateBase::Evaluation(second);
    ir.design.evaluations[1].content.as_mut().unwrap().base =
        cadmpeg_ir::design::evaluation::StateBase::Evaluation(first);
    let index = super::StateIndex::new(&ir);
    assert!(index.resolve(&ir.design.evaluations[0]).is_none());
}

#[test]
fn design_history_empty_delta_cache_is_bounded() {
    let ir = history(|records, nothing| {
        let mut evaluations = vec![state(1, 1, records)];
        for n in 2..=70 {
            let mut evaluation = state(n, 2, nothing);
            evaluation["content"]["base"] =
                json!({"kind": "evaluation", "value": format!("test:design:evaluation#{}", n - 1)});
            evaluations.push(evaluation);
        }
        evaluations
    });
    let index = super::StateIndex::new(&ir);
    for evaluation in &ir.design.evaluations {
        assert!(index.resolve(evaluation).is_some());
        assert!(index.resolved.borrow().len() <= 64);
    }
    assert_eq!(index.resolver.borrow().stats().applied_deltas, 1);
}

#[test]
fn design_history_duplicate_evaluation_ids_keep_first_record() {
    let mut ir = history(|records, nothing| vec![state(1, 1, records), state(2, 2, nothing)]);
    ir.design.evaluations[1].id = ir.design.evaluations[0].id.clone();
    let index = super::StateIndex::new(&ir);
    let duplicate = index.resolve(&ir.design.evaluations[1]).unwrap();
    let original = ir
        .resolved_evaluation_state(
            &ir.design.evaluations[0].id,
            &cadmpeg_core::decode::ResourceLimits::default(),
        )
        .unwrap();
    assert_eq!(*duplicate.state, original);
}

#[test]
fn non_join_history_does_not_resolve_large_states_for_join_proofs() {
    // Generated cubes with generic identities; no imported design or timing bound.
    let seed = history(|_, _| Vec::new());
    let mut records = elsewhere(&seed);
    let template = records.clone();
    for body in 1..32 {
        let cube: Value = serde_json::from_str(
            &template
                .to_string()
                .replace("synthetic:earlier:", &format!("synthetic:body{body}:")),
        )
        .unwrap();
        for (arena, rows) in cube.as_object().unwrap() {
            records[arena]
                .as_array_mut()
                .unwrap()
                .extend(rows.as_array().unwrap().clone());
        }
    }
    let count = 64;
    let ir = design_only(
        (1..=count)
            .map(|n| feature(n, "Cut", extrude(n, Some(blind(2.0)), cut())))
            .collect(),
        (1..=count).map(|n| square_sketch(n, n)).collect(),
        None,
    );
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["evaluations"] = json!((1..=count)
        .map(|n| state(n, n, &records))
        .collect::<Vec<_>>());
    let ir = crate::ir_wire::from_value(wire.clone()).unwrap();
    let mut plan = crate::design_history::Plan::new(&wire["design"]).unwrap();
    let index = super::StateIndex::new(&ir);
    plan.collect_join_proofs(&index);
    assert!(plan.proven_joins.is_empty());
    assert_eq!(index.resolve_calls.get(), 0);
    // The fixture really has resolvable adjacent states: the previous eager loop
    // would visit them even though no cut can read the resulting proof.
    assert!(index.unique_join(&feature_id(2)).is_none());
    assert!(index.resolve_calls.get() >= 2);
    let place = index.outputs.places.get(feature_id(2).as_str()).unwrap();
    assert!(super::bodies(&index, place.scope, &place.before).is_some());
}

/// The cube, then a second extrusion that `op` combines with the bodies `picks` name.
fn combined(op: &str, picks: &Value, evaluations: impl FnOnce(&Value) -> Vec<Value>) -> CadIr {
    let ir = history(|earlier, _| evaluations(earlier));
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["features"][1]["definition"]["operation"]["value"]["output"]["boolean"] = json!({
        "kind":"apply","op":{"kind":op},"targets":{"kind":"selected","at":{"kind":"input"},
        "picks":{"kind":"named","value":picks}}});
    crate::ir_wire::from_str(&wire.to_string()).unwrap()
}

fn twin(records: &Value) -> Value {
    serde_json::from_str(
        &records
            .to_string()
            .replace("synthetic:earlier:", "synthetic:twin:"),
    )
    .unwrap()
}

fn both(records: &Value) -> Value {
    let mut all = records.clone();
    for (arena, rows) in twin(records).as_object().unwrap() {
        let rows = rows.as_array().unwrap().clone();
        all[arena].as_array_mut().unwrap().extend(rows);
    }
    all
}

#[test]
fn a_boolean_target_named_by_its_feature_is_the_body_that_feature_made() {
    for op in ["join", "cut"] {
        let rows = |pick: Value| {
            let ir = combined(op, &json!([pick]), |earlier| vec![state(1, 1, earlier)]);
            crate::design_history::project(&ir, &mut crate::Report::default())
                .unwrap()
                .0
        };
        let by_feature = rows(
            json!({"target":{"kind":"feature_result","value":feature_id(1)},
            "native":{"codec":"inventor","value":{"kind":"text","value":"synthetic"}}}),
        );
        let by_body = rows(json!({"target":{"kind":"native","value":{}},
            "resolved":[{"kind":"body","value":"synthetic:earlier:body#0"}]}));
        assert_eq!(by_feature["features"], by_body["features"]);
        let made = by_feature["features"].as_array().unwrap();
        assert!(
            made.iter()
                .any(|row| row.pointer("/definition/value/value/op") == Some(&json!(op))),
            "{by_feature}"
        );
    }
}

#[test]
fn a_boolean_target_named_by_its_feature_is_refused_without_one_held_body() {
    let first = json!([{"target":{"kind":"feature_result","value":feature_id(1)}}]);
    let itself = json!([{"target":{"kind":"feature_result","value":feature_id(2)}}]);
    let refusal = |picks: &Value, records: fn(&Value) -> Value| {
        let ir = combined("join", picks, |earlier| {
            vec![state(1, 1, &records(earlier))]
        });
        let mut report = crate::Report::default();
        let (rows, _) = crate::design_history::project(&ir, &mut report).unwrap();
        format!("{rows}{report:?}")
    };
    let several = refusal(&first, both);
    assert!(several.contains("made 2 bodies"), "{several}");
    let own = refusal(&itself, Value::clone);
    assert!(own.contains("does not come earlier"), "{own}");
}

#[test]
fn results_read_ahead_match_direct_reads_and_resolve_no_state_again() {
    let ir = history(|earlier, nothing| {
        // A captured tool result that names a body without a face for it.
        let mut named = nothing.clone();
        named["bodies"] = json!([earlier["bodies"][0].clone()]);
        named["bodies"][0]["id"] = json!("synthetic:tool:body#0");
        let mut tool = state(3, 2, &named);
        tool["of"] = json!({"kind": "tool", "value": feature_id(2)});
        vec![state(1, 1, earlier), state(2, 2, nothing), tool]
    });
    let direct = super::StateIndex::new(&ir);
    let ahead = super::StateIndex::new(&ir);
    let features = [feature_id(1), feature_id(2)];
    for id in &features {
        ahead.read_results(id);
    }
    let resolved = ahead.resolve_calls.get();
    for id in &features {
        assert_eq!(ahead.identity_results(id), direct.identity_results(id));
        assert_eq!(ahead.made_by(id), direct.made_by(id));
        assert_eq!(ahead.final_outputs(id), direct.final_outputs(id));
    }
    assert_eq!(ahead.made_by(&features[0]).len(), 1);
    assert_eq!(
        ahead.identity_results(&features[1]),
        ["synthetic:tool:body#0"]
    );
    assert_eq!(ahead.resolve_calls.get(), resolved);
}

#[test]
fn an_emptied_body_is_gone_at_the_step_that_empties_it() {
    let ir = history(|earlier, _| {
        let mut left = earlier.clone();
        for (name, arena) in left.as_object_mut().unwrap() {
            if name != "bodies" {
                *arena = json!([]);
            }
        }
        vec![state(1, 1, earlier), state(2, 2, &left)]
    });
    let index = super::StateIndex::new(&ir);
    let recorded = index.recorded(&feature_id(2)).unwrap();
    assert_eq!((recorded.before.len(), recorded.after.len()), (1, 0));
    assert!(recorded.kept.is_empty());
}

#[test]
fn a_body_a_base_feature_moves_elsewhere_is_marked_as_moved() {
    let stored = json!({"kind": "stored", "value": {"bodies": ["synthetic:moved:body#0"],
        "tessellations": [], "origin": {"kind": "base"}, "native_options": {},
        "source_settings": {}}});
    let mut ir = history(|earlier, _| {
        let text = earlier.to_string();
        let copy = text.replace("synthetic:earlier:", "synthetic:moved:");
        let copy: Value = serde_json::from_str(&copy).unwrap();
        vec![state(1, 1, earlier), state(2, 2, &copy)]
    });
    ir.design.features[1].definition.operation = serde_json::from_value(stored).unwrap();
    let index = super::StateIndex::new(&ir);
    assert_eq!(
        index.moved_bodies(),
        ["synthetic:earlier:body#0".to_owned()].into()
    );
    let [(gone, new)] = &index.moves(&feature_id(2))[..] else {
        panic!("one moved body")
    };
    assert_eq!(gone, "synthetic:earlier:body#0");
    assert_eq!(new, "synthetic:moved:body#0");
    assert!(index.moves(&feature_id(1)).is_empty());
    // A component's slice carries the mark, without the feature that moves.
    let mut slice = history(|_, _| Vec::new());
    super::mark_moved(&mut slice, &index.moved_bodies());
    assert_eq!(super::StateIndex::new(&slice).moved_bodies().len(), 1);
}

#[test]
fn a_body_another_component_made_is_no_change_of_a_step() {
    let mut ir = history(|earlier, _| {
        let text = earlier.to_string();
        let other = text.replace("synthetic:earlier:", "synthetic:other:");
        let other: Value = serde_json::from_str(&other).unwrap();
        let mut both = earlier.clone();
        for (name, arena) in both.as_object_mut().unwrap() {
            let rows = arena.as_array_mut().unwrap();
            rows.extend(other[name].as_array().unwrap().iter().cloned());
        }
        vec![state(1, 1, earlier), state(2, 2, &both)]
    });
    let (own, theirs) = (SCOPE, "test:design:product-definition#2");
    for (feature, component) in ir.design.features.iter_mut().zip([own, theirs]) {
        feature.component = Some(serde_json::from_value(json!(component)).unwrap());
    }
    let index = super::StateIndex::new(&ir);
    assert_eq!(
        index.recorded(&feature_id(2)).unwrap().after[0].id,
        "synthetic:other:body#0"
    );
    let foreign = index.foreign_bodies(own);
    assert_eq!(foreign, ["synthetic:other:body#0".to_owned()].into());
    // Another index of the design that shares the makers resolves no state to find them.
    let second = super::StateIndex::new(&ir).sharing(&index.makers);
    assert_eq!(second.foreign_bodies(own), foreign);
    assert_eq!(second.resolve_calls.get(), 0);
    // A maker without a component may hand its body on to this one.
    let mut unnamed = ir.clone();
    unnamed.design.features[1].component = None;
    let mut definition = cadmpeg_ir::products::ProductDefinition::new(
        serde_json::from_value(json!(theirs)).unwrap(),
        serde_json::from_value(json!({"kind": "embedded"})).unwrap(),
    );
    definition
        .bodies
        .push(serde_json::from_value(json!("synthetic:other:body#0")).unwrap());
    unnamed.model.product_definitions.push(definition);
    let unnamed = super::StateIndex::new(&unnamed);
    assert!(unnamed.foreign_bodies(own).is_empty());
    // The body it makes there is told by the component that ends with it.
    let held = unnamed.held_elsewhere(own);
    assert!(held.is_superset(&foreign));
    assert!(unnamed.held_elsewhere(theirs).is_disjoint(&foreign));
    let mut slice = ir.clone();
    super::mark_held_elsewhere(&mut slice, &held);
    let slice = super::StateIndex::new(&slice);
    assert_eq!(slice.bodies_elsewhere(), held);
    assert!(slice.moved_bodies().is_empty());
    let mut slice = ir.clone();
    super::mark_foreign(&mut slice, &foreign);
    let recorded = super::StateIndex::new(&slice)
        .recorded(&feature_id(2))
        .unwrap();
    assert!(recorded.before.is_empty() && recorded.after.is_empty());

    // Named by the step itself as an operand, it is part of the step.
    let stored = json!({"kind": "stored", "value": {"bodies": ["synthetic:other:body#0"],
        "tessellations": [], "origin": {"kind": "base"}, "native_options": {},
        "source_settings": {}}});
    slice.design.features[1].definition.operation = serde_json::from_value(stored).unwrap();
    let recorded = super::StateIndex::new(&slice)
        .recorded(&feature_id(2))
        .unwrap();
    assert_eq!(recorded.after[0].id, "synthetic:other:body#0");
}

#[test]
fn a_change_another_components_step_made_is_no_change_of_the_step_after_it() {
    // Both bodies from the start; the other component moves its body at step 2.
    let ir = design_only(
        vec![
            feature(1, "Base", extrude(1, Some(blind(5.0)), new_body())),
            feature(2, "Other", extrude(2, Some(blind(2.0)), cut())),
            feature(3, "Hole", extrude(2, Some(blind(2.0)), cut())),
        ],
        vec![square_sketch(1, 1), square_sketch(2, 2)],
        None,
    );
    let earlier = &elsewhere(&ir);
    let evaluations = {
        let text = earlier.to_string();
        let other = text.replace("synthetic:earlier:", "synthetic:other:");
        let other: Value = serde_json::from_str(&other).unwrap();
        let joined = |other: &Value| {
            let mut both = earlier.clone();
            for (name, arena) in both.as_object_mut().unwrap() {
                let rows = arena.as_array_mut().unwrap();
                rows.extend(other[name].as_array().unwrap().iter().cloned());
            }
            both
        };
        let mut changed = other.clone();
        changed["points"][0]["position"]["x"] = json!(7.5);
        vec![
            state(1, 1, &joined(&other)),
            state(2, 2, &joined(&changed)),
            state(3, 3, &joined(&changed)),
        ]
    };
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["evaluations"] = Value::Array(evaluations);
    let mut ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
    let (own, theirs) = (SCOPE, "test:design:product-definition#2");
    for (feature, component) in ir.design.features.iter_mut().zip([own, theirs, own]) {
        feature.component = Some(serde_json::from_value(json!(component)).unwrap());
    }
    let mut definition = cadmpeg_ir::products::ProductDefinition::new(
        serde_json::from_value(json!(theirs)).unwrap(),
        serde_json::from_value(json!({"kind": "embedded"})).unwrap(),
    );
    definition
        .bodies
        .push(serde_json::from_value(json!("synthetic:other:body#0")).unwrap());
    ir.model.product_definitions.push(definition);
    let index = super::StateIndex::new(&ir);
    let elsewhere = index.changed_elsewhere(own);
    assert_eq!(
        elsewhere,
        [format!("{}\tsynthetic:other:body#0", feature_id(3))].into()
    );
    assert!(index.changed_elsewhere(theirs).is_empty());
}

/// Two components take turns: the first makes a body, the second another, and a step of the
/// first has an undecided pick that may mean the other's body, which it changes when `works`.
fn undecided_step(works: bool) -> CadIr {
    let ir = design_only(
        vec![
            feature(1, "Base", extrude(1, Some(blind(5.0)), new_body())),
            feature(2, "Other", extrude(2, Some(blind(2.0)), new_body())),
            feature(3, "Combine", extrude(2, Some(blind(2.0)), cut())),
        ],
        vec![square_sketch(1, 1), square_sketch(2, 2)],
        None,
    );
    let earlier = elsewhere(&ir);
    let text = earlier.to_string();
    let other = text.replace("synthetic:earlier:", "synthetic:other:");
    let other: Value = serde_json::from_str(&other).unwrap();
    let mut both = earlier.clone();
    for (name, arena) in both.as_object_mut().unwrap() {
        let rows = arena.as_array_mut().unwrap();
        rows.extend(other[name].as_array().unwrap().iter().cloned());
    }
    let last = if works { &earlier } else { &both };
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["evaluations"] =
        json!([state(1, 1, &earlier), state(2, 2, &both), state(3, 3, last)]);
    let mut ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
    let (own, theirs) = (SCOPE, "test:design:product-definition#2");
    for (feature, component) in ir.design.features.iter_mut().zip([own, theirs, own]) {
        feature.component = Some(serde_json::from_value(json!(component)).unwrap());
    }
    let pick = |id: &str| {
        json!({"at": {"kind": "input"}, "picks": {"kind": "named", "value": [{
            "target": {"kind": "native", "value": {}},
            "resolution": {"kind": "unresolved", "reason": "multiple_candidates", "candidates": [
                {"kind": "body", "value": "synthetic:earlier:body#0"},
                {"kind": "body", "value": id}]}}]}})
    };
    let combine = json!({"kind": "combine", "value": {"op": {"kind": "cut"},
        "target": pick("synthetic:other:body#0"), "tools": pick("synthetic:other:body#0"),
        "tools_after": "consumed", "native_options": {}, "source_settings": {}}});
    ir.design.features[2].definition.operation = serde_json::from_value(combine).unwrap();
    ir
}

#[test]
fn candidates_of_an_undecided_pick_count_only_where_the_step_changes_them() {
    for works in [false, true] {
        let ir = undecided_step(works);
        let index = super::StateIndex::new(&ir);
        let foreign = index.foreign_bodies(SCOPE);
        assert_eq!(foreign, ["synthetic:other:body#0".to_owned()].into());
        let settled = index.settled_features(SCOPE, &foreign);
        assert_eq!(settled.contains(&feature_id(3)), !works);
        // The component's own history knows no state after the other's step.
        let mut slice = ir.clone();
        slice.design.evaluations.remove(1);
        slice.design.features.remove(1);
        let mut wire = crate::ir_wire::to_value(&slice).unwrap();
        for container in wire["design"]["containers"].as_array_mut().unwrap() {
            let members = container["value"]["members"].as_array_mut().unwrap();
            members.retain(|member| member["value"] != json!(feature_id(2)));
        }
        let mut slice = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        super::mark_foreign(&mut slice, &foreign);
        let changed = |slice: &CadIr| {
            let recorded = super::StateIndex::new(slice).recorded(&feature_id(3))?;
            Some(recorded.before.len() + recorded.after.len())
        };
        let open = if works { None } else { Some(1) };
        assert_eq!(changed(&slice), open, "nothing settles the pick");
        super::mark_settled(&mut slice, &settled);
        assert_eq!(changed(&slice), (!works).then_some(0));
    }
}

#[test]
fn a_body_a_step_of_another_component_uses_up_is_told_to_its_maker() {
    let (own, theirs) = (SCOPE, "test:design:product-definition#2");
    let used_up = |consumed: bool, taker: &str| {
        let mut ir = undecided_step(consumed);
        let pick = json!({"at": {"kind": "input"}, "picks": {"kind": "named", "value": [{
            "target": {"kind": "native", "value": {}},
            "resolved": [{"kind": "body", "value": "synthetic:other:body#0"}]}]}});
        let combine = json!({"kind": "combine", "value": {"op": {"kind": "cut"},
            "target": pick, "tools": pick,
            "tools_after": "consumed", "native_options": {}, "source_settings": {}}});
        let step = &mut ir.design.features[2];
        step.definition.operation = serde_json::from_value(combine).unwrap();
        step.component = Some(serde_json::from_value(json!(taker)).unwrap());
        let index = super::StateIndex::new(&ir);
        (
            index.consumed_elsewhere(theirs),
            index.consumed_elsewhere(own),
        )
    };
    let body = std::collections::BTreeSet::from(["synthetic:other:body#0".to_owned()]);
    assert_eq!(
        used_up(true, own),
        (body, std::collections::BTreeSet::new())
    );
    // Kept, or used up by a step of its own component, it needs no telling.
    assert_eq!(used_up(false, own).0, std::collections::BTreeSet::new());
    assert_eq!(used_up(true, theirs).0, std::collections::BTreeSet::new());
}

#[test]
fn the_last_feature_of_states_that_stand_by_themselves_ends_at_the_design() {
    let mut ir = history(|earlier, _| vec![state(1, 1, earlier)]);
    // Nothing says where the design ends: its geometry is no one step's result.
    assert!(super::StateIndex::new(&ir)
        .recorded(&feature_id(2))
        .is_none());
    let ends = json!({"at": {"kind": "after",
        "value": {"kind": "feature", "value": feature_id(2)}},
        "bodies": [], "poses": [], "status": "current"});
    ir.design.scopes[0]
        .current
        .push(serde_json::from_value(ends).unwrap());
    let recorded = super::StateIndex::new(&ir)
        .recorded(&feature_id(2))
        .unwrap();
    assert_eq!(recorded.before.len(), 1);
    assert_eq!(recorded.after.len(), 1);
    assert_ne!(recorded.before[0].id, recorded.after[0].id);
}
