//! Shared synthetic joint recipes; depends only on the JSON wire shape.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use serde_json::{json, Value};

/// A connector's frame as the design states it: the placement's axes and origin, picked on one
/// occurrence.
fn design_connector(connector: &Value) -> Value {
    let matrix = connector["frame"]
        .get("matrix")
        .unwrap_or(&connector["frame"]);
    let column = |c: usize| json!({"x": matrix[0][c], "y": matrix[1][c], "z": matrix[2][c]});
    // A connector in another design is stated as a native occurrence the design cannot place.
    let occurrence = match connector.pointer("/operand/container/occurrence") {
        Some(occurrence) => json!({"kind": "occurrence", "value": occurrence}),
        None => json!({"kind": "native", "value": {"codec": "f3d",
            "value": {"kind": "text", "value": "external"}}}),
    };
    let path = if connector
        .pointer("/operand/container/kind")
        .and_then(Value::as_str)
        == Some("root")
    {
        Vec::new()
    } else {
        let mut steps = vec![json!({"occurrence": occurrence})];
        if let Some(nested) = connector
            .pointer("/operand/container/occurrence_path")
            .and_then(Value::as_array)
        {
            steps.extend(
                nested
                    .iter()
                    .map(|id| json!({"occurrence": {"kind":"occurrence", "value":id}})),
            );
        }
        steps
    };
    json!({"kind": "frame", "after": [], "resolved_in": {},
        "resolved": {"x_axis": column(0), "y_axis": column(1), "z_axis": column(2), "origin": column(3)},
        "inputs": [{"reference": {"kind": "picks", "value": {"at": {"kind": "current"},
            "picks": {"kind": "named", "value": [{"target": {"kind": "principal", "value": {"entity": "frame"}},
                "context": {"kind": "occurrence", "value": path}}]}}}}]})
}

fn literal(value: &Value) -> Value {
    json!({"kind": "literal", "value": value})
}

/// One legacy-shaped joint row (`operands.pair`) as the design layer's joint feature.
fn design_joint(row: &Value) -> Value {
    let pair = &row["operands"]["value"];
    let kind = &pair["kind"];
    let family = kind["kind"].as_str().unwrap_or("fixed");
    let motion = match family {
        "fixed" => json!({"kind": "rigid"}),
        "ball" => json!({"kind": "ball"}),
        other => json!({"kind": other, "value": {"axis": "z"}}),
    };
    let translation = kind["translation_offset"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let at = |i: usize| translation.get(i).and_then(Value::as_f64).unwrap_or(0.0);
    let mut offset = serde_json::Map::new();
    for (name, value) in [("x", at(0)), ("y", at(1))] {
        if value != 0.0 {
            offset.insert(name.to_owned(), literal(&json!(value)));
        }
    }
    let z = if matches!(family, "slider" | "cylindrical") {
        kind["distance"].as_f64().unwrap_or(0.0)
    } else {
        at(2)
    };
    if z != 0.0 {
        offset.insert("z".to_owned(), literal(&json!(z)));
    }
    if let Some(angle) = kind["angle"].as_f64().filter(|angle| *angle != 0.0) {
        offset.insert("angle".to_owned(), literal(&json!(angle)));
    }
    let mut limits = Vec::new();
    for (key, dof) in [
        ("angular_limits", "rotation"),
        ("linear_limits", "translation"),
    ] {
        if let Some(range) = kind.get(key) {
            let mut bounds = serde_json::Map::new();
            if let Some(minimum) = range.get("minimum").filter(|value| !value.is_null()) {
                bounds.insert("min".to_owned(), literal(minimum));
            }
            if let Some(maximum) = range.get("maximum").filter(|value| !value.is_null()) {
                bounds.insert("max".to_owned(), literal(maximum));
            }
            limits.push(json!({"kind": dof, "axis": "z", "limits": bounds}));
        }
    }
    let alignment = match pair["frame_sense"].as_str() {
        Some("aligned") => "aligned",
        _ => "opposed",
    };
    let mut second = design_connector(&pair["connectors"][1]);
    // The current slider offset is its motion distance. Carry the independent
    // legacy axial translation in the second connector's local frame.
    if matches!(family, "slider" | "cylindrical") {
        for axis in ["x", "y", "z"] {
            let origin = second["resolved"]["origin"][axis].as_f64().unwrap_or(0.0);
            let direction = second["resolved"]["z_axis"][axis].as_f64().unwrap_or(0.0);
            second["resolved"]["origin"][axis] = json!(origin + direction * at(2));
        }
    }
    let mut first = design_connector(&pair["connectors"][0]);
    if let Some(frames) = pair.get("offset_frames").and_then(Value::as_array) {
        for (connector, offset) in [&mut first, &mut second].into_iter().zip(frames) {
            let mut frame = [[0.0; 4]; 3];
            let mut delta = [[0.0; 4]; 3];
            for (column, name) in ["x_axis", "y_axis", "z_axis", "origin"].iter().enumerate() {
                for (row, axis) in ["x", "y", "z"].iter().enumerate() {
                    frame[row][column] = connector["resolved"][name][axis].as_f64().unwrap();
                    delta[row][column] = offset[row][column].as_f64().unwrap();
                }
            }
            let composed = compose(&frame, &delta);
            for (column, name) in ["x_axis", "y_axis", "z_axis", "origin"].iter().enumerate() {
                for (row, axis) in ["x", "y", "z"].iter().enumerate() {
                    connector["resolved"][name][axis] = json!(composed[row][column]);
                }
            }
        }
    }
    let range = |key: &str| {
        let mut out = serde_json::Map::new();
        for (legacy, design) in [("minimum", "min"), ("maximum", "max")] {
            if let Some(value) = kind.get(key).and_then(|v| v.get(legacy)) {
                out.insert(design.to_owned(), literal(value));
            }
        }
        Value::Object(out)
    };
    let mut settings = json!({});
    if family == "fixed" {
        // Bounds on a rigid joint affect no degree of freedom. Preserve the
        // source setting so exporters can explain why they cannot apply it.
        for (key, unit) in [("angular_limits", "angle"), ("linear_limits", "length")] {
            for bound in ["minimum", "maximum"] {
                if let Some(value) = kind.get(key).and_then(|v| v.get(bound)) {
                    settings[format!("dutchman:{key}_{bound}")] =
                        json!({"kind":unit,"value":literal(value)});
                }
            }
        }
        limits.clear();
    }
    let relation = match family {
        "distance" | "angle" => {
            let mut value = json!({});
            let key = if family == "distance" {
                "distance"
            } else {
                "angle"
            };
            if let Some(number) = kind.get(key) {
                value[key] = literal(number);
            }
            let bounds = range(if family == "distance" {
                "linear_limits"
            } else {
                "angular_limits"
            });
            if !bounds.as_object().unwrap().is_empty() {
                value["limits"] = bounds;
            }
            json!({"kind":family,"value":value})
        }
        "parallel" | "perpendicular" => json!({"kind":family}),
        "axis_coincidence" => json!({"kind":"concentric"}),
        "plane_coincidence" => json!({"kind":"coincident","value":{}}),
        "point_on_axis" => {
            let mut value = json!({});
            if let Some(distance) = kind.get("distance") {
                value["distance"] = literal(distance);
            }
            json!({"kind":"point_on_axis","value":value})
        }
        "insert" => {
            json!({"kind":"insert","value":{"offset":literal(&json!(kind["offset"].as_f64().unwrap_or(0.0)))}})
        }
        "rack_pinion" | "screw" | "gears" | "belt" => {
            let coupling = match family {
                "gears" => json!({"kind":"gear","value":{"radii":[null,null]}}),
                "belt" => json!({"kind":"belt","value":{"radii":[null,null]}}),
                other => json!({"kind":other,"value":{}}),
            };
            json!({"kind":"coupling","value":{"coupling":coupling}})
        }
        // A legacy tangent row has frames but no picked contact surfaces.
        "tangent" => json!({"kind":"native","value":"tangent"}),
        "native" => json!({"kind":"native","value":kind["name"].as_str().unwrap_or("unknown")}),
        _ => {
            json!({"kind":"motion","value":{"motion":motion,"offset":offset,"limits":limits,"drives":[]}})
        }
    };
    let mut relation = relation;
    if matches!(family, "rack_pinion" | "screw" | "gears" | "belt") {
        for key in ["ratio", "pitch", "pitch_radius"] {
            if let Some(number) = kind.get(key) {
                relation["value"]["coupling"]["value"][key] = literal(number);
            }
        }
    }
    let mut native_options = json!({});
    if family == "tangent" {
        if let Some(contact) = kind.get("contact") {
            native_options["dutchman:legacy_tangent_contact"] =
                json!({"kind":"text","value":literal(contact)});
        }
    }
    let alignment = if family == "insert" {
        kind["sense"].as_str().unwrap_or(alignment)
    } else {
        alignment
    };
    json!({"connectors": [first, second], "alignment":{"kind":alignment},
        "native_options":native_options, "source_settings":settings, "kind":relation})
}

/// A fixture that states joints as legacy rows (`model.assembly_joints`) states them as the
/// design layer's joint features in one timeline, with grounded occurrences on the scope.
pub(crate) fn legacy_joints_to_design(wire: &mut Value, scope: &str, timeline: &str) {
    let Some(rows) = wire["model"]
        .as_object_mut()
        .and_then(|model| model.remove("assembly_joints"))
        .and_then(|rows| rows.as_array().cloned())
    else {
        return;
    };
    // These rows replace the projected joint view; appending them to its source
    // design would duplicate the same features on every fixture edit.
    let mut replaced = std::collections::BTreeSet::new();
    if let Some(features) = wire["design"]["features"].as_array_mut() {
        features.retain(|feature| {
            let joint = feature
                .pointer("/definition/operation/kind")
                .and_then(Value::as_str)
                == Some("joint");
            if joint {
                replaced.insert(feature["id"].clone().to_string());
            }
            !joint
        });
    }
    if let Some(containers) = wire["design"]["containers"].as_array_mut() {
        for container in containers {
            if let Some(members) = container["value"]["members"].as_array_mut() {
                members.retain(|member| !replaced.contains(&member["value"].to_string()));
            }
        }
    }
    let mut features = Vec::new();
    let mut grounded = serde_json::Map::new();
    for (index, row) in rows.iter().enumerate() {
        let id = row["id"].as_str().unwrap().to_owned();
        if row["operands"]["kind"] == "grounded" {
            let connector = &row["operands"]["value"]["connector"];
            let occurrence = connector
                .pointer("/operand/container/occurrence")
                .or_else(|| connector.pointer("/operand/occurrence"))
                .and_then(Value::as_str)
                .unwrap()
                .to_owned();
            grounded.insert(
                occurrence,
                json!({"arrangements": [], "grounded": true, "parameters": {}}),
            );
            continue;
        }
        features.push(json!({"id": format!("synthetic:design:feature#joint{index}"), "name": id,
            "suppressed": {"kind": "literal", "value": row["suppressed"].as_bool().unwrap_or(false)},
            "definition": {"operation": {"kind": "joint", "value": design_joint(row)}}}));
    }
    let members: Vec<Value> = features
        .iter()
        .map(|feature| json!({"kind": "feature", "value": feature["id"]}))
        .collect();
    let design = &mut wire["design"];
    let push = |design: &mut Value, arena: &str, rows: Vec<Value>| {
        let mut all = design[arena].as_array().cloned().unwrap_or_default();
        all.extend(rows);
        design[arena] = Value::Array(all);
    };
    if !design.is_object() {
        *design = json!({});
    }
    if let Some(existing) = design["scopes"]
        .as_array_mut()
        .and_then(|rows| rows.iter_mut().find(|row| row["definition"] == scope))
    {
        if !existing["occurrences"].is_object() {
            existing["occurrences"] = json!({});
        }
        existing["occurrences"]
            .as_object_mut()
            .unwrap()
            .extend(grounded);
    } else {
        push(
            design,
            "scopes",
            vec![json!({"definition": scope, "roots": [timeline],
            "active_arrangements": [], "occurrences": grounded, "current": [], "unproduced": []})],
        );
    }
    if let Some(existing) = design["containers"]
        .as_array_mut()
        .and_then(|rows| rows.iter_mut().find(|row| row["value"]["id"] == timeline))
    {
        existing["value"]["members"]
            .as_array_mut()
            .unwrap()
            .extend(members);
    } else {
        push(
            design,
            "containers",
            vec![json!({"kind": "ordered", "value": {
            "id": timeline, "kind": "timeline", "members": members, "folders": [],
            "rollback": {"kind": "end"}}})],
        );
    }
    push(design, "features", features);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_limit_bounds_are_not_null_literals() {
        let row = design_joint(&json!({"operands": {"value": {
            "kind": {"kind": "revolute", "angular_limits": {
                "minimum": null, "maximum": 1.0}},
            "connectors": [{}, {}]}}}));
        let bounds = &row["kind"]["value"]["limits"][0]["limits"];
        assert!(bounds.get("min").is_none());
        assert_eq!(bounds["max"], literal(&json!(1.0)));
    }

    #[test]
    fn joints_extend_the_existing_timeline_and_ground_its_scope() {
        let mut wire = json!({"model": {"assembly_joints": [
            {"id": "ground", "operands": {"kind": "grounded", "value": {
                "connector": {"operand": {"container": {"occurrence": "base"}}}}}},
            {"id": "hinge", "operands": {"kind": "pair", "value": {
                "kind": {"kind": "revolute"}, "connectors": [{}, {}]}}}
        ]}, "design": {
            "scopes": [{"definition": "scope", "roots": ["timeline"], "occurrences": {
                "other": {"grounded": false}}}],
            "containers": [{"kind": "ordered", "value": {"id": "timeline", "members": [
                {"kind": "feature", "value": "sketch"}]}}],
            "features": [{"id": "sketch"}]
        }});
        legacy_joints_to_design(&mut wire, "scope", "timeline");
        assert!(wire["model"].get("assembly_joints").is_none());
        assert_eq!(wire["design"]["scopes"].as_array().unwrap().len(), 1);
        assert_eq!(wire["design"]["containers"].as_array().unwrap().len(), 1);
        assert_eq!(
            wire["design"]["scopes"][0]["occurrences"]["base"]["grounded"],
            true
        );
        assert_eq!(
            wire["design"]["scopes"][0]["occurrences"]["other"]["grounded"],
            false
        );
        let members = &wire["design"]["containers"][0]["value"]["members"];
        assert_eq!(members.as_array().unwrap().len(), 2);
        assert_eq!(members[0]["value"], "sketch");
        assert_eq!(members[1]["value"], "synthetic:design:feature#joint1");
        assert_eq!(
            wire["design"]["features"][1]["definition"]["operation"]["kind"],
            "joint"
        );
        let once = wire.clone();
        legacy_joints_to_design(&mut wire, "scope", "timeline");
        assert_eq!(wire, once);
    }
}

#[cfg(test)]
mod replacement_tests {
    use super::*;

    #[test]
    fn editing_joint_rows_replaces_their_design_features() {
        let frame = json!([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]]);
        let connector = json!({"frame":frame,"operand":{"container":{"kind":"root"}}});
        let rows = json!([{"id":"joint", "operands":{"kind":"pair","value":{
            "kind":{"kind":"fixed"},"connectors":[connector.clone(),connector]}}}]);
        let mut wire = json!({"model":{"assembly_joints":rows.clone()}});
        legacy_joints_to_design(&mut wire, "scope", "timeline");
        let first = wire["design"].clone();
        wire["model"]["assembly_joints"] = rows;
        legacy_joints_to_design(&mut wire, "scope", "timeline");
        assert_eq!(wire["design"], first);
    }
}

/// `outer` after `inner` for 3x4 placements. Kept local because this file is also compiled into
/// other crates' tests, where `crate::placement` does not exist.
fn compose(outer: &[[f64; 4]; 3], inner: &[[f64; 4]; 3]) -> [[f64; 4]; 3] {
    let mut out = [[0.0; 4]; 3];
    for row in 0..3 {
        for col in 0..4 {
            out[row][col] = (0..3).map(|k| outer[row][k] * inner[k][col]).sum::<f64>()
                + if col == 3 { outer[row][3] } else { 0.0 };
        }
    }
    out
}
