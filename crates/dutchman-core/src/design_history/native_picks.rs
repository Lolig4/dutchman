//! Shared input-state proof for native selection operands, before reader dispatch.
use super::json::{kind, payload, text};
use serde_json::{json, Value};

pub(super) const DISAGREEMENT: &str =
    "its resolved input identity and witness disagree or do not uniquely match its input state";

/// Normalize every selection in an operation before handing it to its reader.
/// Failed proofs retain the original typed operand and its reader's refusal.
pub(super) fn normalize(operation: &Value, feature: &str, states: &[Value]) -> Value {
    let mut result = operation.clone();
    visit(&mut result, feature, states, 0, None);
    result
}

fn visit(value: &mut Value, feature: &str, states: &[Value], depth: usize, expected: Option<&str>) {
    visit_operand(value, feature, states, depth, expected, false);
}

/// A profile or a splitting tool the source states as several faces through one record, which
/// bears no witness to tell them apart: each face is then a pick of its own, which
/// [`resolve`] proves like any other. Anything stated beside the faces keeps the pick whole.
fn one_pick_per_face(picks: &mut Vec<Value>) {
    let faces = |pick: &Value| -> Option<Vec<Value>> {
        let fields = pick.as_object()?;
        if fields
            .keys()
            .any(|key| !matches!(key.as_str(), "target" | "native" | "resolved"))
            || pick.get("target").and_then(kind) != Some("native")
        {
            return None;
        }
        let rows = pick.get("resolved")?.as_array()?;
        (rows.len() > 1 && rows.len() <= 256 && rows.iter().all(|row| kind(row) == Some("face")))
            .then(|| rows.clone())
    };
    let split = std::mem::take(picks);
    for pick in split {
        match faces(&pick) {
            Some(rows) => picks.extend(rows.into_iter().map(
                |face| json!({"target": {"kind": "native", "value": {}}, "resolved": [face]}),
            )),
            None => picks.push(pick),
        }
    }
}

fn visit_operand(
    value: &mut Value,
    feature: &str,
    states: &[Value],
    depth: usize,
    expected: Option<&str>,
    several: bool,
) {
    if depth > 64 {
        return;
    }
    if value.get("at").is_some() && value.get("picks").is_some() {
        let mut proven = false;
        let mut inputs = states
            .iter()
            .filter(|s| text(s, "input_of") == Some(feature));
        let state = inputs.next();
        if let Some(state) = state.filter(|_| inputs.next().is_none()) {
            if value
                .get("at")
                .is_some_and(|at| super::json::at_input(at, super::json::state_input_after(state)))
            {
                if let Some(picks) = value
                    .pointer_mut("/picks/value")
                    .and_then(Value::as_array_mut)
                {
                    if !picks.is_empty() && picks.len() <= 256 {
                        proven = true;
                        if several {
                            one_pick_per_face(picks);
                        }
                        for pick in picks {
                            if let Some(target) = resolve(pick, state, expected) {
                                *pick = json!({"target":target,"resolved":[target]});
                            } else if pick.get("resolved").is_some_and(|v| !v.is_null())
                                && pick.get("witness").is_some_and(|v| !v.is_null())
                                && pick.get("resolution").is_none_or(Value::is_null)
                            {
                                pick["resolution"] =
                                    json!({"kind":"unresolved","reason":DISAGREEMENT});
                                proven = false;
                            } else {
                                proven = false;
                            }
                        }
                    }
                }
            }
        }
        if proven {
            if let Some(fields) = value.as_object_mut() {
                fields.remove("native");
            }
        }
        if value.pointer("/picks/kind").and_then(Value::as_str) == Some("rule")
            && value.pointer("/at/kind").and_then(Value::as_str) == Some("input")
        {
            // Rule seeds and cached results retain the rule itself. Resolve only
            // individual members; propagation and exclusions remain reader checks.
            if let Some(rule) = value.pointer_mut("/picks/value") {
                visit_rule(rule, feature, states, depth + 1, expected);
            }
        }
        return;
    }
    match value {
        Value::Object(fields) => {
            // The tool of a split stands beside whether its surfaces are extended.
            let splits = fields.contains_key("extend");
            for (key, child) in fields.iter_mut() {
                let operand = match key.as_str() {
                    "faces" | "face" | "start_face" | "end_face" => Some("face"),
                    "edges" | "edge" => Some("edge"),
                    "bodies" | "body" => Some("body"),
                    _ => expected,
                };
                let several = key == "profile" || (splits && key == "tools");
                visit_operand(child, feature, states, depth + 1, operand, several);
            }
        }
        Value::Array(rows) => {
            for child in rows {
                visit(child, feature, states, depth + 1, expected);
            }
        }
        _ => {}
    }
}

fn visit_rule(
    value: &mut Value,
    feature: &str,
    states: &[Value],
    depth: usize,
    expected: Option<&str>,
) {
    if depth > 64 {
        return;
    }
    if value.get("target").and_then(kind) == Some("native") {
        let selection =
            json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[value.clone()]}});
        let mut normalized = selection;
        visit(&mut normalized, feature, states, depth + 1, expected);
        if let Some(pick) = normalized.pointer("/picks/value/0") {
            *value = pick.clone();
        }
        return;
    }
    match value {
        Value::Object(fields) => {
            // The seeds of a rule that reads other entities from them, such as the edges of a
            // face, are of any kind.
            let read = fields
                .get("rule")
                .and_then(kind)
                .is_some_and(|rule| rule != "explicit");
            for (key, child) in fields.iter_mut() {
                let expected = expected.filter(|_| !(read && key == "seeds"));
                visit_rule(child, feature, states, depth + 1, expected);
            }
        }
        Value::Array(rows) => {
            for child in rows {
                visit_rule(child, feature, states, depth + 1, expected);
            }
        }
        _ => {}
    }
}

/// Whether every stated curve carries an edge of `state` that borders the face.
fn around(face: &Value, curves: &Value, state: &Value) -> bool {
    curves.as_array().is_some_and(|curves| {
        curves.iter().all(|curve| {
            state
                .get("edge_geometry")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .any(|edge| {
                    edge.pointer("/carrier/curve") == Some(curve)
                        && edge
                            .get("faces")
                            .and_then(Value::as_array)
                            .is_some_and(|beside| beside.contains(payload(face)))
                })
        })
    })
}

pub(super) fn resolve(pick: &Value, state: &Value, expected: Option<&str>) -> Option<Value> {
    if !matches!(pick.get("target").and_then(kind), Some("native" | "entity"))
        || ["context", "domain", "resolution"]
            .iter()
            .any(|key| pick.get(*key).is_some_and(|v| !v.is_null()))
    {
        return None;
    }
    if pick.as_object().is_none_or(|fields| {
        fields.keys().any(|key| {
            !matches!(
                key.as_str(),
                "target" | "native" | "resolved" | "witness" | "context" | "domain" | "resolution"
            )
        })
    }) {
        return None;
    }
    let held = |target: &Value| {
        if expected.is_some_and(|expected| kind(target) != Some(expected)) {
            return None;
        }
        let key = match kind(target)? {
            "edge" => "edges",
            "face" => "faces",
            "body" => "bodies",
            _ => return None,
        };
        let members = state.get(key)?.as_array().filter(|v| v.len() <= 10_000)?;
        (members.iter().filter(|id| *id == payload(target)).count() == 1).then(|| target.clone())
    };
    if let Some(rows) = pick.get("resolved").filter(|v| !v.is_null()) {
        if let Some([target]) = rows.as_array().map(Vec::as_slice) {
            if let Some(target) = held(target) {
                let on_stated_surface = kind(&target) == Some("face")
                    && pick.pointer("/witness/surface").is_some_and(|surface| {
                        pick.pointer("/witness")
                            .and_then(Value::as_object)
                            .is_some_and(|witness| {
                                witness.iter().all(|(key, value)| match key.as_str() {
                                    "surface" => true,
                                    "curves" => around(&target, value, state),
                                    _ => value.as_array().is_some_and(Vec::is_empty),
                                })
                            })
                            && state
                                .get("face_geometry")
                                .and_then(Value::as_array)
                                .is_some_and(|rows| {
                                    rows.iter().any(|row| {
                                        row.get("face") == Some(payload(&target))
                                            && row.get("surface") == Some(surface)
                                    })
                                })
                    });
                if !on_stated_surface && pick.get("witness").is_some_and(|v| !v.is_null()) {
                    let mut witnessed = pick.clone();
                    if let Some(fields) = witnessed.as_object_mut() {
                        fields.remove("resolved");
                        fields.insert("target".into(), json!({"kind":"native","value":{}}));
                        fields.remove("native");
                    }
                    if resolve(&witnessed, state, expected).as_ref() != Some(&target) {
                        return None;
                    }
                }
                return Some(target);
            }
        }
    }
    if pick.get("target").and_then(kind) != Some("native") {
        return None;
    }
    let mut matches = Vec::new();
    if let Some(edges) = state
        .get("edges")
        .and_then(Value::as_array)
        .filter(|v| v.len() <= 10_000)
    {
        if let Ok(id) = super::ops::resolve_blend_edge(pick, state, edges) {
            if edges
                .iter()
                .filter(|edge| edge.as_str() == Some(id))
                .count()
                == 1
            {
                matches.push(json!({"kind":"edge","value":id}));
            }
        }
    }
    let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}});
    if let Some(feature) = text(state, "input_of") {
        if let Ok((faces, _)) =
            super::extent::input_face_ids(&selection, feature, std::slice::from_ref(state))
        {
            if let Some(id) = faces.first() {
                if state
                    .get("faces")
                    .and_then(Value::as_array)
                    .is_some_and(|members| {
                        members
                            .iter()
                            .filter(|member| member.as_str() == Some(id))
                            .count()
                            == 1
                    })
                {
                    matches.push(json!({"kind":"face","value":id}));
                }
            }
        }
    }
    if expected == Some("body") {
        let owners = state
            .get("face_owners")?
            .as_array()
            .filter(|v| v.len() <= 10_000)?;
        let mut bodies = Vec::new();
        for target in &matches {
            if kind(target) == Some("face") {
                let mut owned = owners
                    .iter()
                    .filter(|row| row.get("face") == Some(payload(target)));
                let row = owned.next()?;
                if owned.next().is_some() {
                    return None;
                }
                let body = json!({"kind":"body","value":row.get("body")?});
                let body = held(&body)?;
                if !bodies.contains(&body) {
                    bodies.push(body);
                }
            }
        }
        return match bodies.as_slice() {
            [body] => Some(body.clone()),
            _ => None,
        };
    }
    matches.retain(|target| expected.is_none_or(|expected| kind(target) == Some(expected)));
    match matches.as_slice() {
        [target] => Some(target.clone()),
        _ => None,
    }
}

/// The Inventor codec preserves its resolved sketch-generated names as feature-scoped
/// native text in design selections. Carry the released representation to the writer,
/// which proves the producer, sketch geometry, and edge on the replayed input body.
/// Opaque native names and other codecs do not establish a generated edge.
pub(super) fn generated_edges(picks: &[&Value]) -> Option<Vec<Value>> {
    inventor_sketch_generated_edges(picks)
}

fn inventor_sketch_generated_edges(picks: &[&Value]) -> Option<Vec<Value>> {
    picks
        .iter()
        .map(|pick| {
            if ["context", "domain", "resolved", "witness"]
                .iter()
                .any(|key| pick.get(*key).is_some_and(|v| !v.is_null()))
                || pick.pointer("/target/kind")?.as_str()? != "native"
                || pick.pointer("/target/value/within/kind")?.as_str()? != "feature"
                || pick.pointer("/native/codec")?.as_str()? != "inventor"
                || pick.pointer("/native/value/kind")?.as_str()? != "text"
            {
                return None;
            }
            let producer = pick.pointer("/target/value/within/value")?.as_str()?;
            let local = pick.pointer("/native/value/value")?.as_str()?;
            let rest = local.strip_prefix("inventor:nmx:")?;
            let (family, rest) = rest.split_once(":sketch-entity:")?;
            let (entity, role) = rest.rsplit_once(":role:")?;
            if producer.trim().is_empty()
                || family.is_empty()
                || entity.is_empty()
                || !matches!(role, "2" | "10" | "18")
            {
                return None;
            }
            Some(json!({"feature":producer,"local_id":local}))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_of_several_stated_faces_is_one_pick_per_face() {
        let faces = json!([{"kind":"face","value":"a"},{"kind":"face","value":"b"}]);
        let operation = json!({"kind":"extrude","value":{"profile":{
            "at":{"kind":"input"},"picks":{"kind":"named","value":[
                {"target":{"kind":"native"},"resolved":faces}]}}}});
        let state = json!({"input_of":"f","faces":["a","b"]});
        let out = normalize(&operation, "f", std::slice::from_ref(&state));
        assert_eq!(
            out.pointer("/value/profile/picks/value"),
            Some(&json!([
                {"target":{"kind":"face","value":"a"},"resolved":[{"kind":"face","value":"a"}]},
                {"target":{"kind":"face","value":"b"},"resolved":[{"kind":"face","value":"b"}]}]))
        );
        // A face the input does not hold leaves the profile unproven.
        let state = json!({"input_of":"f","faces":["a"]});
        let out = normalize(&operation, "f", std::slice::from_ref(&state));
        assert_ne!(
            out.pointer("/value/profile/picks/value/1/target/kind"),
            Some(&json!("face"))
        );
    }

    #[test]
    fn a_splitting_tool_of_several_stated_faces_is_one_pick_per_face() {
        let faces = json!([{"kind":"face","value":"a"},{"kind":"face","value":"b"}]);
        let state = json!({"input_of":"f","faces":["a","b"]});
        let tools = |kind: &str, beside: &str| {
            let operation = json!({"kind":kind,"value":{beside:{"kind":"off"},"tools":{
                "at":{"kind":"input"},"picks":{"kind":"named","value":[
                    {"target":{"kind":"native"},"resolved":faces}]}}}});
            normalize(&operation, "f", std::slice::from_ref(&state))
                .pointer("/value/tools/picks/value")
                .and_then(Value::as_array)
                .map_or(0, Vec::len)
        };
        assert_eq!(tools("split", "extend"), 2);
        assert_eq!(tools("combine", "op"), 1);
    }

    #[test]
    fn resolved_targets_require_unique_input_membership_for_each_kind() {
        for (kind, members) in [("edge", "edges"), ("face", "faces"), ("body", "bodies")] {
            let mut state = json!({"input_of":"f"});
            state[members] = json!(["member"]);
            let pick =
                json!({"target":{"kind":"native"},"resolved":[{"kind":kind,"value":"member"}]});
            assert_eq!(
                resolve(&pick, &state, None),
                Some(json!({"kind":kind,"value":"member"}))
            );
            state[members] = json!(["other"]);
            assert!(resolve(&pick, &state, None).is_none());
            state[members] = json!(["member", "member"]);
            assert!(resolve(&pick, &state, None).is_none());
        }
    }

    #[test]
    fn unresolved_native_operands_and_wrong_states_remain_typed() {
        let operation = json!({"kind":"shell","value":{"thickness":2.0,"faces":{
            "at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"native"},"resolved":[{"kind":"face","value":"member"}]}]}}}});
        let state = json!({"input_of":"other","faces":["member"]});
        assert_eq!(normalize(&operation, "f", &[state]), operation);
        let pick = json!({"target":{"kind":"native"}});
        assert!(resolve(&pick, &json!({}), None).is_none());
    }

    #[test]
    fn face_witness_must_match_exactly_one_input_member() {
        let surface = json!({"kind":"plane","value":{"origin":{"x":0.0,"y":0.0,"z":0.0},"normal":{"x":0.0,"y":0.0,"z":1.0}}});
        let pick = json!({"target":{"kind":"native"},"witness":{"surface":surface}});
        let mut state = json!({"input_of":"f","faces":["a", "b"],"face_geometry":[{"face":"a","surface":surface}]});
        assert_eq!(
            resolve(&pick, &state, None),
            Some(json!({"kind":"face","value":"a"}))
        );
        state["face_geometry"] =
            json!([{"face":"a","surface":surface},{"face":"b","surface":surface}]);
        assert!(resolve(&pick, &state, None).is_none());
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;

    #[test]
    fn witnessed_face_proves_only_its_unique_input_owner() {
        let surface = json!({"kind":"plane"});
        let pick = json!({"target":{"kind":"native"},"witness":{"surface":surface}});
        let mut state = json!({"input_of":"f","faces":["face"],"bodies":["body"],
            "face_geometry":[{"face":"face","surface":surface}],
            "face_owners":[{"face":"face","body":"body"}]});
        assert_eq!(
            resolve(&pick, &state, Some("body")),
            Some(json!({"kind":"body","value":"body"}))
        );
        state["face_owners"] =
            json!([{"face":"face","body":"body"},{"face":"face","body":"other"}]);
        assert!(resolve(&pick, &state, Some("body")).is_none());
        state["face_owners"] = json!([{"face":"face","body":"other"}]);
        assert!(resolve(&pick, &state, Some("body")).is_none());
    }

    #[test]
    fn edge_witness_requires_unique_input_geometry_and_the_expected_kind() {
        let start = json!({"x":0.0,"y":0.0,"z":0.0});
        let end = json!({"x":4.0,"y":0.0,"z":0.0});
        let point = json!({"x":2.0,"y":0.0,"z":0.0});
        let direction = json!({"x":1.0,"y":0.0,"z":0.0});
        let pick = json!({"target":{"kind":"native"},"witness":{
            "endpoints":[start,end],"point":point,"direction":direction,"curves":[{"kind":"line"}]}});
        let mut state = json!({"input_of":"f","edges":["a","b"],"edge_geometry":[{
            "edge":"a","start":start,"end":end,"interior":point,"tangent":direction,"curve_kind":"line"}]});
        assert_eq!(
            resolve(&pick, &state, Some("edge")),
            Some(json!({"kind":"edge","value":"a"}))
        );
        assert!(resolve(&pick, &state, Some("face")).is_none());
        let mut duplicate = state["edge_geometry"][0].clone();
        duplicate["edge"] = json!("b");
        state["edge_geometry"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(resolve(&pick, &state, Some("edge")).is_none());
    }
}

#[cfg(test)]
mod stored_path_tests {
    use super::*;

    #[test]
    fn stored_entity_paths_use_resolved_input_membership() {
        let pick = json!({"target":{"kind":"entity","value":{"kind":"native","value":{"codec":"synthetic","value":{"kind":"integers","value":[3,7]}}}},
            "resolved":[{"kind":"face","value":"face"}]});
        let state = json!({"input_of":"f","faces":["face"]});
        assert_eq!(
            resolve(&pick, &state, Some("face")),
            Some(json!({"kind":"face","value":"face"}))
        );
        assert!(resolve(&pick, &state, Some("edge")).is_none());
    }

    #[test]
    fn a_resolved_edge_cannot_override_a_disagreeing_witness() {
        let point = |x| json!({"x":x,"y":0.0,"z":0.0});
        let mut pick = json!({"target":{"kind":"native","value":{}},
            "resolved":[{"kind":"edge","value":"edge"}],"witness":{
                "endpoints":[point(0.0),point(4.0)],"point":point(2.0),
                "direction":{"x":1.0,"y":0.0,"z":0.0},"curves":[{"kind":"line"}]}});
        let state = json!({"input_of":"f","edges":["edge"],"edge_geometry":[{"edge":"edge",
            "start":point(0.0),"end":point(4.0),"interior":point(2.0),
            "tangent":{"x":1.0,"y":0.0,"z":0.0},"curve_kind":"line"}]});
        assert!(resolve(&pick, &state, Some("edge")).is_some());
        pick["witness"]["point"] = point(20.0);
        assert!(resolve(&pick, &state, Some("edge")).is_none());
        let operation = json!({"kind":"fillet","value":{"edges":{"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}}}});
        let normalized = normalize(&operation, "f", &[state]);
        assert_eq!(
            normalized.pointer("/value/edges/picks/value/0/resolution/reason"),
            Some(&json!(DISAGREEMENT))
        );
    }
}

#[cfg(test)]
mod operation_tests {
    use super::*;

    #[test]
    fn resolved_operands_reach_the_shared_proof_before_each_reader() {
        for (family, field, topology, members) in [
            ("extrude", "targets", "body", "bodies"),
            ("fillet", "edges", "edge", "edges"),
            ("chamfer", "edges", "edge", "edges"),
            ("delete_faces", "faces", "face", "faces"),
            ("extrude", "target", "face", "faces"),
            ("hole", "start", "face", "faces"),
            ("split", "tools", "face", "faces"),
            ("shell", "removed", "face", "faces"),
            ("draft", "faces", "face", "faces"),
            ("transform_bodies", "bodies", "body", "bodies"),
            ("pattern", "bodies", "body", "bodies"),
            ("loft", "form", "face", "faces"),
            ("sweep", "path", "edge", "edges"),
        ] {
            let pick = json!({"target":{"kind":"native","value":{}},"native":{"codec":"synthetic"},
                "resolved":[{"kind":topology,"value":"member"}]});
            let mut operation = json!({"kind":family,"value":{}});
            operation["value"][field] =
                json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}});
            let mut state = json!({"input_of":"f"});
            state[members] = json!(["member"]);
            let normalized = normalize(&operation, "f", &[state.clone()]);
            assert_eq!(
                normalized["value"][field]["picks"]["value"][0]["target"]["kind"], topology,
                "{family}/{field}"
            );
            state["input_of"] = json!("other");
            assert_eq!(normalize(&operation, "f", &[state]), operation);
        }
    }
}

#[cfg(test)]
mod shared_surface_tests {
    use super::*;

    #[test]
    fn a_resolved_face_is_proven_by_a_surface_it_shares_with_another() {
        let surface = json!({"kind":"plane"});
        let pick = json!({"target":{"kind":"native","value":{}},
            "resolved":[{"kind":"face","value":"a"}],"witness":{"curves":[],"surface":surface}});
        let mut state = json!({"input_of":"f","faces":["a","b"],"face_geometry":[
            {"face":"a","surface":surface},{"face":"b","surface":surface}]});
        assert_eq!(
            resolve(&pick, &state, Some("face")),
            Some(json!({"kind":"face","value":"a"}))
        );
        state["face_geometry"][0]["surface"] = json!({"kind":"cylinder"});
        assert!(resolve(&pick, &state, Some("face")).is_none());
    }

    #[test]
    fn a_witness_curve_must_carry_an_edge_of_the_resolved_face() {
        let surface = json!({"kind":"plane"});
        let rim = json!({"kind":"circle","radius":4.0});
        let pick = json!({"target":{"kind":"native","value":{}},
            "resolved":[{"kind":"face","value":"a"}],"witness":{"curves":[rim],"surface":surface}});
        let state = |beside: &str| {
            json!({"input_of":"f","faces":["a","b"],"face_geometry":[
                {"face":"a","surface":surface},{"face":"b","surface":surface}],
                "edge_geometry":[{"edge":"e","faces":[beside],"carrier":{"curve":rim}}]})
        };
        assert_eq!(
            resolve(&pick, &state("a"), Some("face")),
            Some(json!({"kind":"face","value":"a"}))
        );
        assert!(resolve(&pick, &state("b"), Some("face")).is_none());
    }
}
