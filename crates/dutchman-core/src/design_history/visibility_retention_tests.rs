use super::{hidden::read as read_hidden, retention::read as read_retention};
use crate::ir_read::{Fallback, ReadView, Source};
use serde_json::json;

fn document() -> serde_json::Value {
    json!({"model":{"product_definitions":[{"id":"part", "bodies":["body"]}]}, "geometry":{"bodies":[{"id":"body", "visible":false}]},
        "design":{"scopes":[{"definition":"part", "roots":["root"], "occurrences":{}}],
        "containers":[{"kind":"ordered", "value":{"id":"root", "kind":"timeline",
            "members":[{"kind":"feature","value":"feature"}], "folders":[], "rollback":{"kind":"end"}}}],
        "features":[{"id":"feature", "suppressed":{"kind":"literal","value":true}}]}})
}

#[test]
fn design_only_visibility_and_retention_keep_identities() {
    let view = ReadView::from_test_document(document());
    let hidden = read_hidden(&view, "part");
    assert_eq!(hidden.source, Source::Design, "{:?}", hidden.fallback);
    assert_eq!(hidden.rows[0].bodies, ["body".to_owned()].into());
    assert_eq!(
        hidden.rows[0].suppressed_features,
        ["feature".to_owned()].into()
    );
    let retained = read_retention(&view, "part", &[]);
    assert_eq!(retained.source, Source::Design);
    assert_eq!(
        retained.rows[0].ids,
        ["part", "root", "feature", "body"]
            .map(str::to_owned)
            .into()
    );
}

#[test]
fn incomplete_scope_rolls_back_the_whole_read() {
    let mut wire = document();
    wire["design"]["features"][0]
        .as_object_mut()
        .unwrap()
        .remove("suppressed");
    let view = ReadView::from_test_document(wire);
    let hidden = read_hidden(&view, "part");
    assert_eq!(hidden.source, Source::Declined);
    assert!(matches!(hidden.fallback, Some(Fallback::Incomplete(_))));
    assert!(hidden.rows.is_empty());
    let retained = read_retention(&view, "part", &["absent".into()]);
    assert_eq!(retained.source, Source::Declined);
    assert!(matches!(retained.fallback, Some(Fallback::Incomplete(_))));
}

#[test]
fn scope_collisions_are_not_combined() {
    let mut wire = document();
    let scope = wire["design"]["scopes"][0].clone();
    wire["design"]["scopes"].as_array_mut().unwrap().push(scope);
    let view = ReadView::from_test_document(wire);
    assert_eq!(
        read_hidden(&view, "part").fallback,
        Some(Fallback::AmbiguousScope)
    );
    assert_eq!(
        read_retention(&view, "part", &[]).fallback,
        Some(Fallback::AmbiguousScope)
    );
}

#[test]
fn hidden_and_suppressed_ancestors_conceal_nested_occurrences() {
    for state in [json!({"visible":false}), json!({"suppressed":true})] {
        let mut wire = document();
        wire["model"]["occurrences"] = json!([
            {"id":"a","parent":{"kind":"root"},"visible":true},
            {"id":"b","parent":{"occurrence":"a"},"visible":true},
            {"id":"c","parent":{"occurrence":"b"},"visible":true}]);
        wire["design"]["scopes"][0]["occurrences"] = json!({"a":state});
        let result = read_hidden(&ReadView::from_test_document(wire), "part");
        assert_eq!(result.source, Source::Design, "{:?}", result.fallback);
        assert_eq!(
            result.rows[0].concealed_occurrences,
            ["a", "b", "c"].map(str::to_owned).into()
        );
    }
}

#[test]
fn occurrence_cycles_and_missing_parents_decline_atomically() {
    for parent in ["a", "missing"] {
        let mut wire = document();
        wire["model"]["occurrences"] = json!([{"id":"a","parent":{"occurrence":parent}}]);
        let result = read_hidden(&ReadView::from_test_document(wire), "part");
        assert_eq!(result.source, Source::Declined);
        assert!(result.rows.is_empty());
        assert!(matches!(result.fallback, Some(Fallback::Incomplete(_))));
    }
}

#[test]
fn native_container_visibility_declines_as_a_whole_scope() {
    let mut wire = document();
    wire["native"] = json!({"fcstd":{"objects":[]}});
    let result = read_hidden(&ReadView::from_test_document(wire), "part");
    assert!(result.rows.is_empty());
    assert_eq!(
        result.fallback,
        Some(Fallback::Incomplete(
            "native container visibility is not supported yet".into()
        ))
    );
}

#[test]
fn missing_retention_roots_decline_atomically() {
    let mut wire = document();
    wire["design"]["scopes"][0]["roots"] = json!(["root", "absent"]);
    let result = read_retention(&ReadView::from_test_document(wire), "part", &[]);
    assert!(result.rows.is_empty());
    assert_eq!(
        result.fallback,
        Some(Fallback::Incomplete(
            "a retention scope root is missing".into()
        ))
    );
}

#[test]
fn unknown_occurrence_state_declines_atomically() {
    let mut wire = document();
    wire["model"]["occurrences"] = json!([{"id":"a","parent":{"kind":"root"}}]);
    wire["design"]["scopes"][0]["occurrences"] = json!({"a":{"configuration":"unknown"}});
    let result = read_hidden(&ReadView::from_test_document(wire), "part");
    assert!(result.rows.is_empty());
    assert_eq!(
        result.fallback,
        Some(Fallback::Incomplete(
            "occurrence state fields are not supported yet".into()
        ))
    );
}
