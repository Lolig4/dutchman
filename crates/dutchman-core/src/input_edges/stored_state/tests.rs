use super::*;
use crate::ir_read::{Fallback, Source};
use serde_json::json;

fn delta(records: Value) -> Value {
    json!({"records":records,"removed":[],"names":[],"owners":{},
        "members":{},"instance_bodies":[],"poses":[]})
}
fn position(id: &str) -> Value {
    json!({"kind":"state","value":{"kind":"after","value":{"kind":"feature","value":id}}})
}
fn evaluation(id: &str, feature: &str, base: Value, delta: Value) -> Value {
    json!({"id":id,"scope":"part","status":"current","of":position(feature),
        "content":{"base":base,"delta":delta}})
}
fn empty() -> Value {
    json!({"kind":"empty"})
}
fn base(id: &str) -> Value {
    json!({"kind":"evaluation","value":id})
}
fn view(rows: Vec<Value>) -> ReadView {
    ReadView::from_test_document(json!({"design":{"scopes":[{"definition":"part"}],
        "evaluations":rows}}))
}
fn request(input: &str, result: &str) -> Vec<Request> {
    vec![Request {
        feature: result.to_owned(),
        input: position(input),
        result: position(result),
    }]
}
fn baseline() -> Vec<FeatureState> {
    vec![FeatureState {
        feature: "legacy".to_owned(),
        input: State::default(),
        result: State::default(),
    }]
}

#[test]
fn persistent_body_ids_keep_the_record_at_each_position() {
    let mut first = delta(
        json!({"bodies":[{"id":"body","visible":false,"transform":"before"}],
        "edges":[{"id":"edge"}]}),
    );
    first["names"] = json!([[{"kind":"body","value":"body"},{"name":"First"}]]);
    first["owners"] = json!({"body":"part"});
    let mut second = delta(json!({"bodies":[{"id":"body","visible":true,"transform":"after"}]}));
    second["names"] = json!([[{"kind":"body","value":"body"},{"name":"Second"}]]);
    let view = view(vec![
        evaluation("a", "pad", empty(), first),
        evaluation("b", "pocket", base("a"), second),
    ]);
    let result = read(&view, "part", None, &request("pad", "pocket"), baseline);
    assert_eq!(result.source, Source::Design);
    let row = &result.rows[0];
    assert_eq!(row.input.records["bodies"]["body"]["transform"], "before");
    assert_eq!(row.result.records["bodies"]["body"]["transform"], "after");
    assert_eq!(row.input.maps["owners"], row.result.maps["owners"]);
    assert_ne!(row.input.maps["names"], row.result.maps["names"]);
    assert_eq!(row.input.records["edges"], row.result.records["edges"]);
}

#[test]
fn removal_and_null_map_entries_do_not_survive_composition() {
    let mut first = delta(json!({"edges":[{"id":"old"}]}));
    first["owners"] = json!({"body":"part"});
    let mut next = delta(json!({"edges":[{"id":"new"}]}));
    next["removed"] = json!([{"kind":"edge","value":"old"}]);
    next["owners"] = json!({"body":null});
    let view = view(vec![
        evaluation("a", "pad", empty(), first),
        evaluation("b", "cut", base("a"), next),
    ]);
    let result = read(&view, "part", None, &request("pad", "cut"), baseline);
    assert_eq!(result.source, Source::Design);
    assert!(!result.rows[0].result.records["edges"].contains_key("old"));
    assert!(result.rows[0].result.records["edges"].contains_key("new"));
    assert!(result.rows[0].result.maps["owners"].is_empty());
}

fn falls_back(rows: Vec<Value>, input: &str, result: &str, reason: &str) {
    let result = read(&view(rows), "part", None, &request(input, result), baseline);
    assert_eq!(result.source, Source::Legacy);
    assert_eq!(result.rows, baseline());
    assert!(
        matches!(result.fallback,Some(Fallback::Incomplete(ref message)) if message.contains(reason)),
        "{:?}",
        result.fallback
    );
}

#[test]
fn cyclic_chain_discards_the_complete_design_prefix() {
    falls_back(
        vec![
            evaluation("ok", "ok", empty(), delta(json!({}))),
            evaluation("a", "a", base("b"), delta(json!({}))),
            evaluation("b", "b", base("a"), delta(json!({}))),
        ],
        "ok",
        "a",
        "cyclic",
    );
}

#[test]
fn over_depth_chain_falls_back() {
    let rows = (0..=MAX_DEPTH)
        .map(|i| {
            evaluation(
                &format!("e{i}"),
                &format!("f{i}"),
                if i == 0 {
                    empty()
                } else {
                    base(&format!("e{}", i - 1))
                },
                delta(json!({})),
            )
        })
        .collect();
    falls_back(rows, "f0", &format!("f{MAX_DEPTH}"), "depth cap");
}

#[test]
fn absent_links_content_and_stale_states_keep_named_reasons() {
    falls_back(
        vec![evaluation("a", "a", base("missing"), delta(json!({})))],
        "a",
        "a",
        "base is absent",
    );
    let mut row = evaluation("a", "a", empty(), delta(json!({})));
    row["status"] = json!("stale");
    falls_back(vec![row.clone()], "a", "a", "stale");
    row["status"] = json!("current");
    row.as_object_mut().unwrap().remove("content");
    falls_back(vec![row], "a", "a", "no stored content");
}

#[test]
fn configuration_scope_and_duplicate_states_are_never_guessed() {
    let mut row = evaluation("a", "a", empty(), delta(json!({})));
    row["configuration"] = json!("other");
    falls_back(vec![row], "a", "a", "absent");
    let row = evaluation("a", "a", empty(), delta(json!({})));
    falls_back(vec![row.clone(), row], "a", "a", "repeated");
    let mut other = evaluation("b", "b", empty(), delta(json!({})));
    other["scope"] = json!("other");
    falls_back(
        vec![evaluation("a", "a", base("b"), delta(json!({}))), other],
        "a",
        "a",
        "another scope",
    );
}

#[test]
fn missing_and_ambiguous_scopes_keep_the_legacy_rows() {
    for scopes in [
        json!([]),
        json!([{"definition":"part"},{"definition":"part"}]),
    ] {
        let view = ReadView::from_test_document(json!({"design":{"scopes":scopes}}));
        let result = read(&view, "part", None, &[], baseline);
        assert_eq!(result.rows, baseline());
        assert_eq!(result.source, Source::Legacy);
        assert!(result.fallback.is_some());
    }
}

#[test]
fn current_extents_are_refused_instead_of_using_final_geometry() {
    falls_back(
        vec![evaluation(
            "a",
            "a",
            json!({"kind":"current","value":position("a")}),
            delta(json!({})),
        )],
        "a",
        "a",
        "not supported yet",
    );
}

#[test]
fn work_and_record_caps_are_checked() {
    let rows = vec![Value::Null; MAX_RECORDS + 1];
    assert!(Forest::new(&rows).is_err());
    let mut forest = Forest::new(&[]).unwrap();
    forest.remaining = 0;
    assert!(forest.charge(1).is_err());
    let duplicate = delta(json!({"edges":[{"id":"x"},{"id":"x"}]}));
    assert!(forest.apply(&mut State::default(), &duplicate).is_err());
}

/// Compare the entire legacy edge rows and rewritten selections, including
/// samples and provenance, after reconstructing the same stored topology.
#[test]
fn stored_topology_matches_legacy_edge_rows_for_blends_and_sweep_paths() {
    use crate::input_edges::{
        apply_json, plan,
        tests::{cube, selection},
    };
    let ir = cube();
    let original = selection(&ir);
    for case in 0..8 {
        let mut legacy = original.clone();
        let edge = legacy["geometry"]["edges"][0]["id"].clone();
        match case {
            1 => legacy["geometry"]["bodies"][0]["visible"] = json!(true),
            2 => legacy["model"]["features"][0]["ordinal"] = json!(2),
            3 => legacy["model"]["features"][1]["dependencies"] = json!([]),
            4 => {
                legacy["model"]["features"][1]["definition"]["value"]["value"]["groups"][0]
                    ["edges"]["value"]["edges"] = json!(["missing"])
            }
            5 => {
                legacy["model"]["features"][1]["definition"]["value"]["value"]["groups"][0]
                    ["edges"]["value"]["edges"] = json!([edge, edge])
            }
            6 => {
                legacy["model"]["features"][1]["definition"] = json!({"kind":"operation","value":{"kind":"sweep","value":{"path":{"kind":"edges","value":[edge]}}}})
            }
            7 => {
                let operation = legacy["model"]["features"][1]["definition"]["value"].clone();
                legacy["model"]["features"][1]["definition"] =
                    json!({"kind":"post_process","value":{"operation":operation}});
            }
            _ => {}
        }
        let geometry = legacy["geometry"].clone();
        let view = view(vec![
            evaluation("a", "base", empty(), delta(geometry)),
            evaluation("b", "blend", base("a"), delta(json!({}))),
        ]);
        let resolved = read(&view, "part", None, &request("base", "blend"), baseline);
        assert_eq!(resolved.source, Source::Design);
        let mut projected = legacy.clone();
        projected["geometry"] = json!({});
        for (arena, records) in &resolved.rows[0].input.records {
            projected["geometry"][arena] = Value::Array(records.values().cloned().collect());
        }
        // Geometry arena order is not a semantic ordering. Both paths still
        // compare every generated input row and feature selection verbatim.
        let changes = plan(&legacy, &ir);
        let reconstructed = plan(&projected, &ir);
        apply_json(&mut legacy, &changes);
        apply_json(&mut projected, &reconstructed);
        assert_eq!(legacy["model"], projected["model"], "case {case}");
        assert_eq!(changes.len(), usize::from(matches!(case, 0 | 6 | 7)));
    }
}

#[test]
fn blend_input_resolves_the_before_state_and_rejects_stale_or_ambiguous_evaluations() {
    let mut before = evaluation(
        "before",
        "f",
        empty(),
        delta(json!({"edges":[{"id":"seed"}]})),
    );
    before["of"]["value"]["kind"] = json!("before");
    let after = evaluation(
        "after",
        "f",
        empty(),
        delta(json!({"edges":[{"id":"later"}]})),
    );
    let design = json!({"evaluations":[before.clone(), after]});
    assert_eq!(
        blend_input(&design, "f").unwrap()["edges"],
        json!([{"id":"seed"}])
    );
    let mut stale = before.clone();
    stale["status"] = json!("stale");
    assert!(blend_input(&json!({"evaluations":[stale]}), "f").is_err());
    assert!(blend_input(&json!({"evaluations":[before.clone(),before]}), "f").is_err());
}
