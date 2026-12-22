//! The configuration a scope's current geometry holds.
//!
//! A scope names the configuration whose state its current geometry and its base values hold.
//! The base values are that configuration's values only while the configuration, and every
//! configuration it inherits from, states no value of its own that changes the history: a
//! parameter value, a feature state, an occurrence state or an arrangement. A configuration
//! that states only a material, or the identity of a definition, leaves the base values as they
//! are, which is how a part with several configurations reads: the active one is the base and
//! the others state what differs.

use serde_json::Value;

use super::json::text;

/// Why the base values of the scope do not hold for its active configuration, or `None` when
/// they do, or when the scope has no active configuration. `configurations` are the design's
/// configuration rows.
pub(crate) fn overridden(configurations: &[&Value], scope: &Value) -> Option<String> {
    let mut next = text(scope, "active_configuration")?;
    // A chain longer than the arena is a cycle.
    for _ in 0..=configurations.len() {
        let Some(row) = configurations
            .iter()
            .find(|row| text(row, "id") == Some(next))
        else {
            return Some(format!("the active configuration {next} is not stated"));
        };
        if let Some(what) = states(row) {
            return Some(format!(
                "the active configuration states its own {what}, which are not read yet"
            ));
        }
        next = text(row, "parent")?;
    }
    Some("the active configuration inherits from itself".to_owned())
}

/// The kind of value one configuration states of its own that changes the history.
fn states(configuration: &Value) -> Option<&'static str> {
    let overrides = configuration.get("overrides");
    for (key, what) in [
        ("parameters", "parameter values"),
        ("features", "feature states"),
        ("occurrences", "occurrence states"),
    ] {
        if overrides
            .and_then(|overrides| overrides.get(key))
            .is_some_and(nonempty)
        {
            return Some(what);
        }
    }
    configuration
        .get("active_arrangements")
        .is_some_and(nonempty)
        .then_some("arrangements")
}

fn nonempty(value: &Value) -> bool {
    match value {
        Value::Array(rows) => !rows.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Null => false,
        _ => true,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn configurations() -> Vec<Value> {
        vec![
            json!({"id": "a", "overrides": {"parameters": [], "features": [], "occurrences": [], "definitions": []},
                   "active_arrangements": [], "materials": []}),
            json!({"id": "b", "overrides": {"parameters": [], "features": [], "occurrences": [], "definitions": []},
                   "active_arrangements": [], "materials": [{"material": {"kind": "named", "value": "Steel"}}]}),
            json!({"id": "c", "parent": "a", "overrides": {"parameters": [["p", {"value": {"kind": "number", "value": 1.0}}]],
                   "features": [], "occurrences": [], "definitions": []}, "active_arrangements": []}),
            json!({"id": "d", "parent": "c", "overrides": {}, "active_arrangements": []}),
            json!({"id": "e", "parent": "e", "overrides": {}, "active_arrangements": []}),
        ]
    }

    fn reason(active: Option<&str>) -> Option<String> {
        let rows = configurations();
        let rows: Vec<&Value> = rows.iter().collect();
        let scope = match active {
            Some(id) => json!({"definition": "part", "active_configuration": id}),
            None => json!({"definition": "part"}),
        };
        overridden(&rows, &scope)
    }

    #[test]
    fn a_scope_without_a_configuration_or_with_a_plain_one_keeps_its_base_values() {
        assert_eq!(reason(None), None);
        assert_eq!(reason(Some("a")), None);
        assert_eq!(reason(Some("b")), None, "a material changes no history");
    }

    #[test]
    fn a_configuration_that_states_values_of_its_own_is_named() {
        let own = reason(Some("c")).unwrap();
        assert!(own.contains("parameter values"), "{own}");
        let inherited = reason(Some("d")).unwrap();
        assert!(inherited.contains("parameter values"), "{inherited}");
    }

    #[test]
    fn an_unstated_or_cyclic_chain_is_named() {
        assert!(reason(Some("missing")).unwrap().contains("not stated"));
        assert!(reason(Some("e")).unwrap().contains("inherits from itself"));
    }
}
