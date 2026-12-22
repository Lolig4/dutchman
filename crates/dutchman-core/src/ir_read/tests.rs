#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use super::*;
use serde_json::json;

const A: &str = "synthetic:model:definition#a";
const B: &str = "synthetic:model:definition#b";

// Synthetic decoded documents only. The cube is cadmpeg's public in-code example.
fn document() -> CadIr {
    cadmpeg_ir::examples::unit_cube().unwrap()
}

// Wire-shaped rows let the boundary tests exercise duplicate IDs and incomplete
// scopes without adding unrelated operation encoders or native file decoding.
fn view() -> ReadView {
    let mut view = ReadView::new(&document()).unwrap();
    view.document["model"]["features"] = json!([
        {"id": "legacy-a", "product_definition": A, "name": "Legacy A"},
        {"id": "legacy-b", "product_definition": B, "name": "Legacy B"}
    ]);
    view.document["design"]["scopes"] = json!([
        {"definition": A, "roots": ["timeline-a"]},
        {"definition": B, "roots": []}
    ]);
    view.document["design"]["features"] = json!([
        {"id": "design-a", "name": "Design A"}
    ]);
    view
}

#[test]
fn both_layers_cannot_double_count() {
    let view = view();
    let read = view.read_design_first(A, |scope, _| {
        Ok::<Vec<Value>, String>(scope.design.rows("features").to_vec())
    });
    assert_eq!(read.source, Source::Design);
    assert_eq!(read.rows.len(), 1);
    assert_eq!(read.rows[0]["id"], "design-a");
}

#[test]
fn empty_design_falls_back_for_only_that_scope() {
    let view = view();
    let a = view.read_design_first(A, |scope, _| {
        Ok::<Vec<Value>, String>(scope.design.rows("features").to_vec())
    });
    let b = view.read_design_first(B, |_, _| Ok::<Vec<Value>, String>(vec![]));
    assert_eq!(a.source, Source::Design);
    assert_eq!(b.source, Source::Declined);
    assert!(b.rows.is_empty());
    assert_eq!(b.fallback, Some(Fallback::EmptyDesign));
}

#[test]
fn a_failed_prefix_is_discarded_as_a_whole() {
    let view = view();
    let read = view.read_design_first(A, |scope, _| {
        let mut prefix = scope.design.rows("features").to_vec();
        prefix.push(json!({"id": "partial"}));
        // A later operand is not supported yet: none of this prefix is usable.
        assert_eq!(prefix.len(), 2);
        Err::<Vec<Value>, _>("operand not supported yet")
    });
    assert!(read.rows.is_empty());
    assert_eq!(
        read.fallback,
        Some(Fallback::Incomplete("operand not supported yet"))
    );
}

#[test]
fn missing_scope_does_not_call_the_design_reader() {
    let mut view = view();
    view.document["design"]["scopes"] = json!([]);
    let read = view.read_design_first(A, |_, _| -> Result<Vec<Value>, String> {
        panic!("missing scope must not be read")
    });
    assert!(read.rows.is_empty());
    assert_eq!(read.fallback, Some(Fallback::MissingScope));
}

#[test]
fn colliding_scopes_fall_back_without_choosing_one() {
    let mut view = view();
    view.document["design"]["scopes"] = json!([
        {"definition": A, "roots": ["first"]},
        {"definition": A, "roots": ["second"]}
    ]);
    let read = view.read_design_first(A, |_, _| -> Result<Vec<Value>, String> {
        panic!("ambiguous scope must not be read")
    });
    assert_eq!(read.fallback, Some(Fallback::AmbiguousScope));
    assert!(read.rows.is_empty());
}

#[test]
fn reading_does_not_change_ir_wire_round_trips() {
    let ir = document();
    let before = crate::ir_wire::to_value(&ir).unwrap();
    let view = ReadView::new(&ir).unwrap();
    let _ = view.read_design_first(A, |_, _| Ok::<Vec<Value>, String>(vec![]));
    assert_eq!(crate::ir_wire::to_value(&ir).unwrap(), before);
    let again = crate::ir_wire::from_value(before.clone()).unwrap();
    assert_eq!(crate::ir_wire::to_value(&again).unwrap(), before);
    let again = crate::ir_wire::from_str(&crate::ir_wire::to_string(&ir).unwrap()).unwrap();
    assert_eq!(crate::ir_wire::to_value(&again).unwrap(), before);
}

#[test]
fn a_design_only_scope_never_needs_legacy_rows() {
    let mut view = view();
    view.document["model"]["features"] = json!([]);
    let read = view.read_design_first(A, |scope, _| {
        Ok::<Vec<Value>, String>(scope.design.rows("features").to_vec())
    });
    assert_eq!(read.source, Source::Design);
    assert_eq!(read.rows.len(), 1);
}

#[test]
fn decoded_design_records_survive_the_read_boundary_and_wire() {
    let ir = document();
    let mut wire = crate::ir_wire::to_value(&ir).unwrap();
    // Same synthetic design record shapes used by design_history's fixtures.
    let definition = "synthetic:model:definition#1";
    let feature = "synthetic:design:feature#1";
    wire["design"]["scopes"] = json!([{
        "definition": definition, "roots": [], "active_arrangements": [],
        "occurrences": {}, "current": [], "unproduced": []
    }]);
    wire["design"]["features"] = json!([{
        "id": feature, "name": "Synthetic operation",
        "definition": {"operation": {"kind": "native", "value": {
            "kind": "test:synthetic", "native_options": {}, "source_settings": {}
        }}}
    }]);
    let decoded = crate::ir_wire::from_value(wire).unwrap();
    let before = crate::ir_wire::to_value(&decoded).unwrap();
    let view = ReadView::new(&decoded).unwrap();
    let read = view.read_design_first(definition, |scope, record| {
        assert_eq!(record["definition"], definition);
        Ok::<Vec<Value>, String>(scope.design.rows("features").to_vec())
    });
    assert_eq!(read.source, Source::Design);
    assert_eq!(read.rows[0]["id"], feature);
    let restored = crate::ir_wire::from_str(&crate::ir_wire::to_string(&decoded).unwrap()).unwrap();
    assert_eq!(crate::ir_wire::to_value(&restored).unwrap(), before);
    assert_eq!(crate::ir_wire::to_value(&decoded).unwrap(), before);
}

#[test]
fn collecting_a_scope_refuses_every_row_when_a_later_row_fails() {
    let mut view = view();
    view.document["design"]["features"] = json!([
        {"id": "supported", "supported": true},
        {"id": "missing-operand", "supported": false}
    ]);
    let read = view.read_design_first(A, |scope, _| {
        scope
            .design
            .rows("features")
            .iter()
            .map(|row| {
                if row.get("supported").and_then(Value::as_bool) == Some(true) {
                    Ok(row.clone())
                } else {
                    Err("missing operand")
                }
            })
            .collect()
    });
    assert_eq!(read.source, Source::Declined);
    assert!(read.rows.is_empty());
    assert_eq!(read.fallback, Some(Fallback::Incomplete("missing operand")));
}

#[test]
fn selecting_a_scope_does_not_select_another_definitions_record() {
    let view = view();
    let read = view.read_design_first(B, |scope, record| {
        assert_eq!(scope.definition, B);
        assert_eq!(record["definition"], B);
        // A reader cannot use scope A's features to claim scope B is complete.
        // Ownership is the operation reader's responsibility, not arena order.
        Ok::<Vec<Value>, String>(vec![])
    });
    assert!(read.rows.is_empty());
    assert_eq!(read.source, Source::Declined);
}
