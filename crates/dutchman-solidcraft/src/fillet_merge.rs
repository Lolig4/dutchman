//! Fillet groups of one size, read as one blend, for a SolidCraft that refuses them one by one.
//!
//! A source blend with several edge groups of the same size is one operation. Mapped one
//! SolidCraft blend per group, the first group's round meets the second's edges at a shared corner
//! and the corner is refused. The merged reading is only a candidate: the caller keeps it when the
//! complete replay matches the source shape, and never otherwise.
use dutchman_core::Model;
use serde_json::Value;

/// The fillets of `model` with more than one group of one size and one input state, each as the
/// definition with those groups merged into the first of them. Empty when no fillet has any.
pub(crate) fn candidates(model: &Model) -> Vec<(usize, cadmpeg_ir::features::FeatureDefinition)> {
    let mut out = Vec::new();
    for (index, feature) in model.ir.model.features.iter().enumerate() {
        let Ok(row) = serde_json::to_value(feature) else {
            continue;
        };
        let Some(definition) = row.get("definition") else {
            continue;
        };
        let Some(merged) = merged(definition) else {
            continue;
        };
        if let Ok(definition) = serde_json::from_value(merged) {
            out.push((index, definition));
        }
    }
    out
}

fn merged(definition: &Value) -> Option<Value> {
    if definition.pointer("/value/kind")?.as_str()? != "fillet" {
        return None;
    }
    let groups = definition.pointer("/value/value/groups")?.as_array()?;
    let mut out: Vec<Value> = Vec::new();
    let mut changed = false;
    for group in groups {
        let Some(own) = historical(group) else {
            out.push(group.clone());
            continue;
        };
        let target = out.iter_mut().find(|earlier| {
            historical(earlier).is_some_and(|held| {
                held.0 == own.0 && without_edges(earlier) == without_edges(group)
            })
        });
        let Some(target) = target else {
            out.push(group.clone());
            continue;
        };
        let list = target
            .pointer_mut("/edges/value/edges")
            .and_then(Value::as_array_mut)?;
        for id in own.1 {
            if !list.contains(&id) {
                list.push(id);
            }
        }
        changed = true;
    }
    if !changed {
        return None;
    }
    let mut definition = definition.clone();
    *definition.pointer_mut("/value/value/groups")? = Value::Array(out);
    Some(definition)
}

/// A group's input state and its edge ids, when it selects historical edges.
fn historical(group: &Value) -> Option<(Value, Vec<Value>)> {
    let edges = group.get("edges")?;
    if edges.get("kind")?.as_str()? != "historical" {
        return None;
    }
    Some((
        edges.pointer("/value/state")?.clone(),
        edges.pointer("/value/edges")?.as_array()?.clone(),
    ))
}

fn without_edges(group: &Value) -> Value {
    let mut group = group.clone();
    if let Some(fields) = group.as_object_mut() {
        fields.remove("edges");
    }
    group
}

#[cfg(test)]
mod tests {
    use super::merged;
    use serde_json::{json, Value};

    fn group(state: &str, edges: &[&str], radius: f64) -> Value {
        json!({"edges": {"kind": "historical",
            "value": {"state": state, "edges": edges, "native": edges[0]}},
            "radius": {"kind": "constant", "radius": radius}, "tangency_weight": 1.0})
    }

    fn fillet(groups: Vec<Value>) -> Value {
        json!({"kind": "operation", "value": {"kind": "fillet", "value": {"groups": groups}}})
    }

    fn edges_of(definition: &Value) -> Vec<Vec<String>> {
        definition
            .pointer("/value/value/groups")
            .and_then(Value::as_array)
            .map(|groups| {
                groups
                    .iter()
                    .map(|g| {
                        g.pointer("/edges/value/edges")
                            .and_then(Value::as_array)
                            .map(|e| {
                                e.iter()
                                    .filter_map(|id| id.as_str().map(str::to_owned))
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn groups_of_one_size_and_state_merge_into_the_first() {
        let definition = fillet(vec![
            group("s", &["a", "b"], 0.6),
            group("s", &["c", "b"], 0.6),
        ]);
        let merged = merged(&definition).unwrap();
        assert_eq!(edges_of(&merged), [["a", "b", "c"]]);
    }

    #[test]
    fn other_sizes_and_other_states_stay_apart() {
        for groups in [
            vec![group("s", &["a"], 0.6), group("s", &["b"], 0.7)],
            vec![group("s", &["a"], 0.6), group("t", &["b"], 0.6)],
            vec![group("s", &["a"], 0.6)],
        ] {
            assert!(merged(&fillet(groups)).is_none());
        }
    }

    #[test]
    fn a_size_between_keeps_its_group_and_the_later_equal_group_joins_the_first() {
        let definition = fillet(vec![
            group("s", &["a"], 0.6),
            group("s", &["b"], 1.0),
            group("s", &["c"], 0.6),
        ]);
        let merged = merged(&definition).unwrap();
        assert_eq!(edges_of(&merged), [vec!["a", "c"], vec!["b"]]);
    }

    #[test]
    fn only_fillets_merge() {
        let mut definition = fillet(vec![group("s", &["a"], 1.0), group("s", &["b"], 1.0)]);
        definition["value"]["kind"] = json!("chamfer");
        assert!(merged(&definition).is_none());
    }
}
