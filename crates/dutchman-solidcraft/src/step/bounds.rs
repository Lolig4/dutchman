//! Read-only diagnostics for decoded face bounds; never reorder export topology.
use serde_json::Value;
use std::collections::BTreeMap;

/// Count multi-coedge loops whose edges do not state end vertices.
pub(super) fn endpoints_unstated(wire: &Value) -> Option<usize> {
    let geometry = wire.get("geometry")?;
    let rows = |key: &str| -> Option<BTreeMap<&str, &Value>> {
        Some(
            geometry
                .get(key)?
                .as_array()?
                .iter()
                .filter_map(|row| Some((row.get("id")?.as_str()?, row)))
                .collect(),
        )
    };
    let edges = rows("edges")?;
    let coedges = rows("coedges")?;
    Some(
        geometry
            .get("loops")?
            .as_array()?
            .iter()
            .filter(|lp| {
                let Some(ids) = lp.pointer("/boundary/coedges").and_then(Value::as_array) else {
                    return false;
                };
                (2..=4096).contains(&ids.len())
                    && ids.iter().any(|id| {
                        id.as_str()
                            .and_then(|id| coedges.get(id))
                            .and_then(|coedge| edges.get(coedge.get("edge")?.as_str()?))
                            .is_some_and(|edge| edge.pointer("/ends/start").is_none())
                    })
            })
            .count(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_loop_with_an_edge_that_states_no_vertices_is_counted_and_left_alone() {
        let wire = json!({"geometry": {
            "edges": [
                {"id":"a","ends":{"start":"0","end":"1"}},
                {"id":"b"},
                {"id":"c","ends":{"start":"2","end":"0"}}],
            "coedges": [
                {"id":"a","edge":"a","sense":"forward"},
                {"id":"b","edge":"b","sense":"forward"},
                {"id":"c","edge":"c","sense":"forward"}],
            "loops":[{"boundary":{"coedges":["a","c","b"]}},
                     {"boundary":{"coedges":["b"]}}]}});
        let before = wire.clone();
        let done = endpoints_unstated(&wire).unwrap();
        assert_eq!(done, 1);
        assert_eq!(wire, before);
    }
}
