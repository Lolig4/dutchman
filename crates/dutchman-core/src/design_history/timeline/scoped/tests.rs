//! Synthetic documents; no native CAD data is used.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use serde_json::{json, Value};

use super::*;
use crate::ir_read::{Fallback, Source};

fn feature(id: &str) -> Value {
    json!({"kind": "feature", "value": id})
}

fn child(id: &str) -> Value {
    json!({"kind": "container", "value": id})
}

fn container(id: &str, ordered: bool, members: Vec<Value>) -> Value {
    json!({"kind": if ordered { "ordered" } else { "unordered" },
        "value": {"id": id, "kind": "timeline", "members": members}})
}

fn document(containers: Vec<Value>, scopes: Value) -> ReadView {
    let ir = cadmpeg_ir::examples::unit_cube().unwrap();
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    wire["design"]["features"] = json!([
        {"id": "b"}, {"id": "a"}, {"id": "c"}
    ]);
    wire["design"]["containers"] = json!(containers);
    wire["design"]["scopes"] = scopes;
    // Exercise the serialized read boundary while leaving operation definitions
    // outside this membership-only reader's contract.
    // ReadView's snapshot is normally produced from CadIr; tests use the same JSON
    // shape to isolate ordering from operation decoding.
    crate::ir_read::ReadView::from_test_document(wire)
}

fn scopes() -> Value {
    json!([{"definition": "part", "roots": ["root"]}])
}

fn declined(view: &ReadView, reason: &str) {
    let result = read(view, "part");
    assert_eq!(result.source, Source::Declined);
    assert!(result.rows.is_empty(), "{:?}", result.rows);
    assert!(
        matches!(result.fallback, Some(Fallback::Incomplete(ref detail)) if detail.contains(reason)),
        "{:?}",
        result.fallback
    );
}

#[test]
fn membership_orders_rows_across_independent_scopes() {
    let view = document(
        vec![
            container("root", true, vec![feature("a"), feature("b")]),
            container("other", true, vec![feature("c")]),
        ],
        json!([
            {"definition": "part", "roots": ["root"]},
            {"definition": "assembly", "roots": ["other"]}
        ]),
    );
    let part = read(&view, "part");
    let assembly = read(&view, "assembly");
    assert_eq!(part.source, Source::Design);
    assert_eq!(part.rows[0].members, ["a", "b"]);
    assert_eq!(assembly.rows[0].members, ["c"]);
}

#[test]
fn nested_membership_and_rollback_are_data_only() {
    let mut root = container("root", true, vec![feature("a"), child("nested")]);
    root["value"]["rollback"] = json!({"kind": "before", "value": child("nested")});
    let mut nested = container("nested", true, vec![feature("c"), feature("b")]);
    nested["value"]["rollback"] = json!({"kind": "before", "value": feature("b")});
    let view = document(vec![nested, root], scopes());
    let result = read(&view, "part");
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows[0].members, ["a", "c", "b"]);
    assert_eq!(
        result.rows[0].positions,
        vec![
            ContainerPosition {
                container: "nested".to_owned(),
                rollback: Rollback::Before {
                    kind: "feature".to_owned(),
                    id: "b".to_owned(),
                    index: 1,
                }
            },
            ContainerPosition {
                container: "root".to_owned(),
                rollback: Rollback::Before {
                    kind: "container".to_owned(),
                    id: "nested".to_owned(),
                    index: 1,
                }
            },
        ]
    );
}

#[test]
fn unordered_singletons_and_empty_containers_need_no_order_guess() {
    let mut root = container("root", true, vec![child("empty"), child("single")]);
    root["value"]["rollback"] = json!({"kind": "end"});
    let view = document(
        vec![
            root,
            container("empty", false, vec![]),
            container("single", false, vec![feature("a")]),
        ],
        scopes(),
    );
    let result = read(&view, "part");
    assert_eq!(result.rows[0].members, ["a"]);
    assert_eq!(result.rows[0].positions[0].rollback, Rollback::Unstated);
    assert_eq!(result.rows[0].positions[2].rollback, Rollback::End);
}

#[test]
fn a_group_of_independent_members_needs_no_order() {
    let mut group = container("sketches", false, vec![feature("b"), feature("c")]);
    group["value"]["kind"] = json!("group");
    let view = document(
        vec![
            container("root", true, vec![child("sketches"), feature("a")]),
            group,
        ],
        scopes(),
    );
    let result = read(&view, "part");
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows[0].members, ["b", "c", "a"]);
}

#[test]
fn a_group_at_the_root_or_holding_containers_still_states_no_order() {
    let mut group = container("root", false, vec![feature("b"), feature("c")]);
    group["value"]["kind"] = json!("group");
    declined(&document(vec![group], scopes()), "order is not established");

    let mut group = container("held", false, vec![child("x"), child("y")]);
    group["value"]["kind"] = json!("group");
    let view = document(
        vec![
            container("root", true, vec![child("held")]),
            group,
            container("x", true, vec![feature("b")]),
            container("y", true, vec![feature("c")]),
        ],
        scopes(),
    );
    declined(&view, "order is not established");
}

#[test]
fn unordered_history_discards_even_a_successful_prefix() {
    let view = document(
        vec![
            container("root", true, vec![feature("a"), child("unordered")]),
            container("unordered", false, vec![feature("b"), feature("c")]),
        ],
        scopes(),
    );
    declined(&view, "order is not established");
}

#[test]
fn multiple_productive_roots_do_not_imply_a_sequence() {
    let view = document(
        vec![
            container("root", true, vec![feature("a")]),
            container("other", true, vec![feature("b")]),
        ],
        json!([{"definition": "part", "roots": ["root", "other"]}]),
    );
    declined(&view, "across scope roots");
}

#[test]
fn missing_members_cycles_and_repeated_members_decline_atomically() {
    for (members, reason) in [
        (vec![feature("missing")], "missing or ambiguous"),
        (vec![child("root")], "cyclic"),
        (vec![feature("a"), feature("a")], "repeated"),
        (vec![child("missing")], "not stated"),
    ] {
        declined(
            &document(vec![container("root", true, members)], scopes()),
            reason,
        );
    }
}

#[test]
fn rollback_must_name_a_direct_member() {
    let mut root = container("root", true, vec![feature("a")]);
    root["value"]["rollback"] = json!({"kind": "before", "value": feature("b")});
    declined(&document(vec![root], scopes()), "outside container");
}

#[test]
fn scope_collisions_are_handled_by_the_layered_boundary() {
    let view = document(
        vec![],
        json!([
            {"definition": "part", "roots": []}, {"definition": "part", "roots": []}
        ]),
    );
    assert_eq!(read(&view, "part").fallback, Some(Fallback::AmbiguousScope));
    assert_eq!(
        read(&view, "missing").fallback,
        Some(Fallback::MissingScope)
    );
}

#[test]
fn depth_is_bounded() {
    let containers = (0..=MAX_DEPTH + 1)
        .map(|n| {
            let members = if n == MAX_DEPTH + 1 {
                vec![feature("a")]
            } else {
                vec![child(&format!("n{}", n + 1))]
            };
            container(&format!("n{n}"), true, members)
        })
        .collect();
    let view = document(containers, json!([{"definition": "part", "roots": ["n0"]}]));
    declined(&view, "too deeply");
}

#[test]
fn one_ordered_branch_inside_an_unordered_container_retains_its_order() {
    let view = document(
        vec![
            container("root", false, vec![child("nested")]),
            container("nested", true, vec![feature("c"), feature("a")]),
        ],
        scopes(),
    );
    let result = read(&view, "part");
    assert_eq!(result.source, Source::Design);
    assert_eq!(result.rows[0].members, ["c", "a"]);
}

#[test]
fn record_count_is_bounded_before_indexing() {
    let view = document(
        vec![container("root", true, vec![]); MAX_RECORDS + 1],
        scopes(),
    );
    declined(&view, "too many records");
}

#[test]
fn duplicate_container_ids_never_choose_an_arena_winner() {
    let view = document(
        vec![
            container("root", true, vec![feature("a")]),
            container("root", true, vec![feature("b")]),
        ],
        scopes(),
    );
    declined(&view, "id root is repeated");
}
