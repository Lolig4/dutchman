//! Store explicitly declared synthetic feature outputs as design states.
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn strings(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(s) => {
            out.insert(s.clone());
        }
        Value::Array(rows) => {
            for row in rows {
                strings(row, out);
            }
        }
        Value::Object(fields) => {
            for field in fields.values() {
                strings(field, out);
            }
        }
        _ => {}
    }
}

pub(super) fn translate(wire: &mut Value, legacy: &Value) {
    let features = legacy
        .pointer("/model/features")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // Explicit fixture outputs are producer bindings even when a later input
    // snapshot replaces their checkpoint. Carry that fact in the design name table.
    let mut names = wire["design"]["names"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    names.retain(|entry| {
        !features.iter().any(|feature| {
            entry.pointer("/1/name/value/feature") == feature.get("id")
                && entry.pointer("/1/name/value/kind").and_then(Value::as_str) == Some("body")
        })
    });
    for feature in &features {
        for (index, body) in feature["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let entity = json!({"kind":"body","value":body});
            names.retain(|entry| entry[0] != entity);
            names.push(json!([entity, {"name":{"kind":"generated","value":{
                "kind":"body","feature":feature["id"],"role":{"kind":"body"},"index":index
            }}}]));
        }
    }
    names.sort_by_key(|entry| entry[0]["value"].as_str().unwrap_or_default().to_owned());
    wire["design"]["names"] = json!(names);
    let containers = wire["design"]["containers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let scopes = wire["design"]["scopes"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let original = super::original_document(legacy.clone())
        .ok()
        .and_then(|ir| dutchman_core::ir_wire::to_value(&ir).ok());
    let changed_outputs: BTreeSet<_> = features
        .iter()
        .filter(|feature| {
            original
                .as_ref()
                .and_then(|original| original.pointer("/model/features"))
                .and_then(Value::as_array)
                .and_then(|rows| rows.iter().find(|row| row["id"] == feature["id"]))
                .is_some_and(|row| {
                    row.get("outputs") != feature.get("outputs")
                        || row.pointer("/source_properties/body_centers")
                            != feature.pointer("/source_properties/body_centers")
                })
        })
        .filter_map(|feature| feature["id"].as_str())
        .collect();
    let mut evaluations = wire["design"]["evaluations"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // Rebuild our own snapshots after fixture edits. Captured design evaluations
    // are authoritative and must survive, including deliberately empty states.
    evaluations.retain(|e| {
        let generated = e["id"].as_str().unwrap_or_default();
        if generated.starts_with("test:legacy-output-") {
            // A captured historical tool is a complete retained B-rep, independent
            // of the sampled input checkpoint a fixture may replace.
            return e["of"]["kind"] == "tool" && e.get("native_ref").is_none();
        }
        // A final-body shorthand is not historical proof after that body is
        // removed from the fixture. Keep only independently captured topology.
        if generated.starts_with("test:design:evaluation#")
            && e.get("native_ref").is_some_and(|body| {
                !wire["geometry"]["bodies"]
                    .as_array()
                    .is_some_and(|bodies| bodies.iter().any(|row| row["id"] == *body))
            })
        {
            return false;
        }
        // A fixture may deliberately remove an output binding. Refresh only the
        // adapter-owned output cache; independently captured input states survive.
        !(generated.starts_with("test:design:evaluation#")
            && e.pointer("/of/value/value/value")
                .and_then(Value::as_str)
                .is_some_and(|feature| changed_outputs.contains(feature)))
    });
    let features_by_id: std::collections::BTreeMap<_, _> = features
        .iter()
        .filter_map(|feature| feature["id"].as_str().map(|id| (id, feature)))
        .collect();
    let geometry = wire["geometry"].clone();
    for (index, container) in containers.iter().enumerate() {
        let Some(scope) = scopes.iter().find(|s| {
            s["roots"]
                .as_array()
                .is_some_and(|r| r.contains(&container["value"]["id"]))
        }) else {
            continue;
        };
        let mut held = BTreeSet::new();
        for (ordinal, member) in container["value"]["members"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(feature) = member["value"]
                .as_str()
                .and_then(|id| features_by_id.get(id))
            else {
                continue;
            };
            let mut outputs = feature["outputs"].as_array().cloned().unwrap_or_default();
            // A base feature declares its held bodies as operands, rather than
            // as newly generated outputs. Preserve even an explicitly empty set.
            let base = feature.pointer("/definition/value");
            let declared = base
                .filter(|op| op["kind"] == "base_feature")
                .and_then(|op| op.pointer("/value/bodies/value/bodies"))
                .and_then(Value::as_array);
            if let Some(bodies) = declared {
                outputs = bodies.clone();
            }
            let generated: Vec<_> = legacy
                .pointer("/model/feature_result_topologies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|r| r["output_of"] == feature["id"])
                .flat_map(|r| r["members"].as_array().into_iter().flatten())
                .filter(|m| m["kind"] == "body")
                .map(|m| m["id"].clone())
                .collect();
            if outputs.is_empty() {
                outputs = generated;
            }
            if outputs.is_empty() && declared.is_none() {
                continue;
            }
            if let Some(op) =
                base.filter(|op| op["kind"] == "combine" && op["value"]["keep_tools"] == false)
            {
                let tools = &op["value"]["operands"]["tools"];
                if tools["kind"] == "generated" {
                    for tool in tools["value"]["bodies"].as_array().into_iter().flatten() {
                        if let Some(id) = tool["local_id"].as_str() {
                            held.remove(id);
                        }
                    }
                }
            }
            for output in outputs.iter().filter_map(Value::as_str) {
                held.insert(output.to_owned());
            }
            // A checkpoint with one body and one declared output identifies the
            // survivor of a join; the earlier held tools are no longer in the state.
            if outputs.len() == 1
                && feature
                    .pointer("/source_properties/body_centers")
                    .and_then(Value::as_str)
                    .is_some_and(|text| {
                        text.split(';').filter(|entry| !entry.is_empty()).count() == 1
                    })
            {
                held.retain(|id| outputs.iter().any(|body| body.as_str() == Some(id)));
            }
            let position = json!({"kind":"state","value":{"kind":"after","value":member}});
            // Explicit captured states are authoritative, including negative fixtures.
            let captured = evaluations
                .iter()
                .find(|e| e["scope"] == scope["definition"] && e["of"] == position)
                .cloned();
            let mut selected = held.clone();
            loop {
                let before = selected.len();
                for rows in geometry
                    .as_object()
                    .into_iter()
                    .flat_map(|o| o.values())
                    .filter_map(Value::as_array)
                {
                    for row in rows {
                        let owned = ["body", "region", "shell"].iter().any(|key| {
                            row.get(key)
                                .and_then(Value::as_str)
                                .is_some_and(|id| selected.contains(id))
                        });
                        if owned || row["id"].as_str().is_some_and(|id| selected.contains(id)) {
                            strings(row, &mut selected);
                        }
                    }
                }
                if before == selected.len() {
                    break;
                }
            }
            let mut records =
                serde_json::to_value(cadmpeg_ir::document::Topology::default()).unwrap();
            for (arena, rows) in records.as_object_mut().unwrap() {
                if let Some(source) = geometry.get(arena).and_then(Value::as_array) {
                    *rows = json!(source
                        .iter()
                        .filter(|r| r["id"].as_str().is_some_and(|id| selected.contains(id)))
                        .collect::<Vec<_>>());
                }
            }
            for body in &held {
                if !records["bodies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["id"] == *body)
                {
                    records["bodies"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"id":body,"kind":"solid"}));
                }
            }
            capture_checkpoint(feature, &mut records);
            let owners: serde_json::Map<String, Value> = held
                .iter()
                .map(|id| (id.clone(), scope["definition"].clone()))
                .collect();
            let mut evaluation = json!({"id":format!("test:legacy-output-{index}:evaluation#{ordinal}"),
                "scope":scope["definition"],"status":"current","of":position,
                "content":{"base":{"kind":"empty"},"delta":{"records":records,"removed":[],"names":[],"owners":owners,"members":{},"instance_bodies":[],"poses":[]}}});
            if feature.pointer("/source_properties/body_centers").is_none() {
                if let Some(body) = held.iter().next() {
                    evaluation["native_ref"] = json!(body);
                }
            }
            let transition = feature
                .pointer("/source_properties/transition_geometry")
                .and_then(Value::as_str);
            if declared.is_some_and(|bodies| !bodies.is_empty())
                || matches!(transition, Some("unchanged" | "changed"))
            {
                // A base's held output is separate from a sampled input at the same
                // timeline position. Retain the output identity and topology as a tool cache.
                let mut tool = evaluation.clone();
                tool["id"] = json!(format!("test:legacy-output-{index}:tool#{ordinal}"));
                tool["of"] = json!({"kind":"tool","value":feature["id"]});
                if declared.is_some() {
                    if let Some(output) = captured.as_ref().filter(|output| {
                        !output["id"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("test:input-"))
                    }) {
                        tool["content"] = output["content"].clone();
                        for key in ["status", "configuration"] {
                            if let Some(value) = output.get(key) {
                                tool[key] = value.clone();
                            }
                        }
                    }
                }
                if transition == Some("changed") {
                    translate_records(&mut tool["content"]["delta"]["records"], [0.0, 0.0, 1.0]);
                }
                if !evaluations
                    .iter()
                    .any(|e| e["scope"] == tool["scope"] && e["of"] == tool["of"])
                {
                    evaluations.push(tool);
                }
            }
            let mut binding_names = Vec::new();
            for (index, body) in outputs.iter().enumerate() {
                binding_names.push(
                    json!([{"kind":"body","value":body}, {"name":{"kind":"generated","value":{
                        "kind":"body","feature":feature["id"],"role":{"kind":"body"},"index":index
                    }}}]),
                );
            }
            binding_names
                .sort_by_key(|entry| entry[0]["value"].as_str().unwrap_or_default().to_owned());
            if let Some(captured) = evaluations
                .iter_mut()
                .find(|e| e["scope"] == scope["definition"] && e["of"] == position)
            {
                // Explicit checkpoint edits apply to the retained capture too.
                capture_checkpoint(feature, &mut captured["content"]["delta"]["records"]);
                captured["content"]["delta"]["names"] = json!(binding_names);
            } else {
                evaluation["content"]["delta"]["names"] = json!(binding_names);
                evaluations.push(evaluation);
            }
        }
    }
    // Identity-only result fixtures state the producer's tool result, independently
    // of the full model checkpoint after that feature.
    for (index, result) in legacy
        .pointer("/model/feature_result_topologies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let mut records = serde_json::to_value(cadmpeg_ir::document::Topology::default()).unwrap();
        records["bodies"] = json!(result["members"].as_array().into_iter().flatten()
            .filter(|member| member["kind"] == "body")
            .map(|member| {
                let id = member["id"].as_str().unwrap();
                json!({"id":if id.contains('#') { id.to_owned() } else { format!("test:historical:body#{id}") },"kind":"solid"})
            }).collect::<Vec<_>>());
        let Some(scope) = scopes.first() else {
            continue;
        };
        let owners: serde_json::Map<String, Value> = records["bodies"]
            .as_array()
            .unwrap()
            .iter()
            .map(|body| {
                (
                    body["id"].as_str().unwrap().to_owned(),
                    scope["definition"].clone(),
                )
            })
            .collect();
        let tool_of = json!({"kind":"tool","value":result["output_of"]});
        // A projected identity cache cannot replace an independently captured B-rep.
        if evaluations.iter().any(|e| {
            e["of"] == tool_of
                && e.pointer("/content/delta/records/faces")
                    .and_then(Value::as_array)
                    .is_some_and(|faces| !faces.is_empty())
        }) {
            continue;
        }
        let declared: BTreeSet<_> = records["bodies"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|body| body["id"].as_str())
            .collect();
        if evaluations.iter().any(|e| {
            e["of"] == tool_of && {
                let held: BTreeSet<_> = e["content"]["delta"]["records"]["bodies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|body| body["id"].as_str())
                    .collect();
                held == declared
            }
        }) {
            continue;
        }
        evaluations.retain(|e| e["of"] != tool_of);
        evaluations.push(json!({"id":format!("test:legacy-result:evaluation#{index}"),"scope":scope["definition"],"status":"current",
            "of":{"kind":"tool","value":result["output_of"]},
            "content":{"base":{"kind":"empty"},"delta":{"records":records,"removed":[],"names":[],"owners":owners,"members":{},"instance_bodies":[],"poses":[]}}}));
    }
    super::store_evaluations(wire, evaluations);
}

/// The old synthetic checkpoint shorthand names box centers rather than storing
/// another copy of the topology. Materialize that copy in the captured state.
pub(super) fn capture_checkpoint(feature: &Value, records: &mut Value) {
    let Some(text) = feature
        .pointer("/source_properties/body_centers")
        .and_then(Value::as_str)
    else {
        return;
    };
    let entries: Vec<_> = text.split(';').filter(|v| !v.is_empty()).collect();
    if entries.len() != 1 || records["bodies"].as_array().is_none_or(|b| b.len() != 1) {
        return;
    }
    let Some((_, coords)) = entries[0].rsplit_once(':') else {
        return;
    };
    let Some(target) = coords
        .split(',')
        .map(|v| v.parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    if target.len() != 3 {
        return;
    }
    let points = records["points"].as_array().cloned().unwrap_or_default();
    if points.is_empty() {
        return;
    }
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for point in &points {
        for (i, key) in ["x", "y", "z"].iter().enumerate() {
            let Some(n) = point["position"][key].as_f64().filter(|v| v.is_finite()) else {
                return;
            };
            lo[i] = lo[i].min(n);
            hi[i] = hi[i].max(n);
        }
    }
    let delta: [f64; 3] = std::array::from_fn(|i| target[i] - (lo[i] * 0.5 + hi[i] * 0.5));
    translate_records(records, delta);
}

fn translate_records(records: &mut Value, delta: [f64; 3]) {
    for (arena, path) in [
        ("points", "/position"),
        ("curves", "/geometry/value/origin"),
        ("surfaces", "/geometry/value/origin"),
    ] {
        for row in records[arena].as_array_mut().into_iter().flatten() {
            if let Some(point) = row.pointer_mut(path) {
                for (i, key) in ["x", "y", "z"].iter().enumerate() {
                    if let Some(n) = point[key].as_f64() {
                        point[key] = json!(n + delta[i]);
                    }
                }
            }
        }
    }
}

/// Input snapshots replace a checkpoint's geometry, but retain its declared output names.
pub(super) fn bind_names(wire: &mut Value, legacy: &Value) {
    let features = legacy["model"]["features"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // Look features up by id: a search per evaluation was quadratic on fixtures with
    // thousands of positions.
    let mut by_id = std::collections::HashMap::new();
    for feature in &features {
        if let Some(id) = feature.get("id").and_then(Value::as_str) {
            by_id.entry(id).or_insert(feature);
        }
    }
    for evaluation in wire["design"]["evaluations"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        let Some(&feature) = evaluation
            .pointer("/of/value/value/value")
            .and_then(Value::as_str)
            .and_then(|id| by_id.get(id))
        else {
            continue;
        };
        // The fixture's center inventory describes the whole checkpoint, even
        // when its sampled input view contains only the operated body. Carry
        // the other declared bodies as identities, without inventing topology.
        let count = feature
            .pointer("/source_properties/body_centers")
            .and_then(Value::as_str)
            .map(|text| text.split(';').filter(|entry| !entry.is_empty()).count());
        let geometry = legacy["geometry"]["bodies"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if count == Some(geometry.len()) {
            let scope = evaluation["scope"].clone();
            for body in geometry {
                let held = evaluation["content"]["delta"]["records"]["bodies"]
                    .as_array_mut()
                    .unwrap();
                if !held.iter().any(|known| known["id"] == body["id"]) {
                    held.push(json!({"id":body["id"],"kind":body["kind"]}));
                }
                evaluation["content"]["delta"]["owners"][body["id"].as_str().unwrap()] =
                    scope.clone();
            }
            evaluation["content"]["delta"]["records"]["bodies"]
                .as_array_mut()
                .unwrap()
                .sort_by_key(|body| body["id"].as_str().unwrap().to_owned());
        }
        let mut names = evaluation["content"]["delta"]["names"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (index, body) in feature["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            // A consumed result may have no final B-rep, but its producer still
            // declares this identity at its historical checkpoint.
            // Input captures have their own identities; output names may only bind
            // bodies actually present in that capture.
            if evaluation["id"]
                .as_str()
                .is_some_and(|id| !id.starts_with("test:legacy-output-"))
                && !evaluation["content"]["delta"]["records"]["bodies"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["id"] == *body)
            {
                continue;
            }
            let records = &mut evaluation["content"]["delta"]["records"]["bodies"];
            if !records
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["id"] == *body)
            {
                records
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"id":body,"kind":"solid"}));
                records
                    .as_array_mut()
                    .unwrap()
                    .sort_by_key(|row| row["id"].as_str().unwrap().to_owned());
            }
            evaluation["content"]["delta"]["owners"][body.as_str().unwrap()] =
                evaluation["scope"].clone();
            let entity = json!({"kind":"body","value":body});
            names.retain(|entry| entry[0] != entity);
            names.push(json!([entity, {"name":{"kind":"generated","value":{
                "kind":"body","feature":feature["id"],"role":{"kind":"body"},"index":index
            }}}]));
        }
        names.sort_by_key(|entry| {
            serde_json::from_value::<cadmpeg_ir::design::refs::EntityRef>(entry[0].clone()).unwrap()
        });
        evaluation["content"]["delta"]["names"] = json!(names);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_final_body_shorthand_is_not_a_captured_history_state() {
        let mut wire = json!({"geometry":{"bodies":[]},"design":{"scopes":[],"containers":[],
        "evaluations":[
            {"id":"test:design:evaluation#implicit","native_ref":"removed"},
            {"id":"test:design:evaluation#captured","content":{"kept":true}}
        ]}});
        translate(&mut wire, &json!({"model":{"features":[]}}));
        assert_eq!(
            wire["design"]["evaluations"],
            json!([
                {"id":"test:design:evaluation#captured","content":{"kept":true}}
            ])
        );
    }

    #[test]
    fn outputs_introduce_only_the_declared_body_at_each_position() {
        let mut wire = json!({"geometry":{"bodies":[{"id":"a","kind":"solid"},{"id":"b","kind":"solid"}],
            "regions":[{"id":"ra","body":"a","shells":[]},{"id":"rb","body":"b","shells":[]}]},
            "design":{"scopes":[{"definition":"part","roots":["timeline"]}],
            "containers":[{"value":{"id":"timeline","members":[{"kind":"feature","value":"first"},{"kind":"feature","value":"second"}]}}]}});
        let legacy = json!({"model":{"features":[{"id":"first","outputs":["a"]},{"id":"second","outputs":["b"]}]}});
        translate(&mut wire, &legacy);
        let evaluations = wire["design"]["evaluations"].as_array().unwrap();
        assert_eq!(
            evaluations[0]["content"]["delta"]["records"]["bodies"],
            json!([{"id":"a","kind":"solid"}])
        );
        assert_eq!(
            evaluations[0]["content"]["delta"]["records"]["regions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            evaluations[1]["content"]["delta"]["records"]["bodies"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let original = wire["design"]["evaluations"].clone();
        translate(&mut wire, &legacy);
        assert_eq!(wire["design"]["evaluations"], original);
    }
    #[test]
    fn fixture_edits_refresh_generated_states_but_keep_captured_states() {
        let mut wire = json!({"geometry":{"bodies":[{"id":"a","kind":"solid"}]},
            "design":{"scopes":[{"definition":"part","roots":["timeline"]}],
            "containers":[{"value":{"id":"timeline","members":[{"kind":"feature","value":"first"}]}}]}});
        let legacy = json!({"model":{"features":[{"id":"first","outputs":["a"]}]}});
        translate(&mut wire, &legacy);
        wire["geometry"]["bodies"][0]["name"] = json!("edited");
        translate(&mut wire, &legacy);
        assert_eq!(
            wire["design"]["evaluations"][0]["content"]["delta"]["records"]["bodies"][0]["name"],
            "edited"
        );
        wire["design"]["evaluations"][0]["id"] = json!("captured:evaluation#1");
        let captured = wire["design"]["evaluations"].clone();
        wire["geometry"]["bodies"][0]["name"] = json!("another edit");
        translate(&mut wire, &legacy);
        assert_eq!(wire["design"]["evaluations"], captured);
    }

    #[test]
    fn empty_base_operands_store_a_proven_empty_state() {
        let mut wire = json!({"geometry":{"bodies":[]},
            "design":{"scopes":[{"definition":"part","roots":["timeline"]}],
            "containers":[{"value":{"id":"timeline","members":[{"kind":"feature","value":"base"}]}}]}});
        translate(
            &mut wire,
            &json!({"model":{"features":[{"id":"base","outputs":[],
            "definition":{"kind":"operation","value":{"kind":"base_feature","value":{
                "bodies":{"kind":"resolved","value":{"bodies":[]}}}}}}]}}),
        );
        assert_eq!(wire["design"]["evaluations"].as_array().unwrap().len(), 1);
        assert_eq!(
            wire["design"]["evaluations"][0]["content"]["delta"]["records"]["bodies"],
            json!([])
        );
    }
}
