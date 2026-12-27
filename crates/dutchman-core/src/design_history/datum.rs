//! Datum features for the history projection. Stored resolved values are authoritative; this
//! is not a construction solver. Unmodified principal-plane picks also state a placement.
use serde_json::{json, Value};

use super::json::{kind, payload};

const MAX_VALUES: usize = 100_000;

struct Datum {
    element: String,
    resolved: Vec<Value>,
}

/// Reads one datum feature completely from its own record: its typed operation, no overrides,
/// and every construction resolved.
fn row(feature: &Value) -> Result<Datum, String> {
    let operation = feature
        .pointer("/definition/operation")
        .ok_or("a datum operation is missing")?;
    bounded(feature)?;
    if feature.get("unstated").is_some()
        || feature.get("placement").is_some()
        || feature.get("driven_by").is_some()
        || feature.pointer("/definition/assembly").is_some()
    {
        return Err("datum overrides are not supported yet".into());
    }
    let datum = payload(operation);
    // A frame's native options name the records of its picks (`f3d:reference:N` record
    // indexes): provenance only, its placement is fully resolved.
    let frame = datum
        .get("element")
        .and_then(kind)
        .is_some_and(|name| name == "frame");
    if let Some(link) = datum.get("link") {
        if datum.pointer("/element/kind").and_then(Value::as_str) != Some("plane")
            || matches!(
                link.get("state").and_then(Value::as_str),
                Some("broken" | "out_of_date")
            )
        {
            return Err("datum link does not resolve to a current plane yet".into());
        }
    }
    let options = datum
        .get("native_options")
        .and_then(Value::as_object)
        .ok_or("datum native options are not completely readable")?;
    for (key, value) in options {
        // Creo record classes and parent references describe the source records, not
        // the construction's resolved geometry. Fusion frame picks are likewise provenance.
        let provenance = matches!(
            key.as_str(),
            "creo:row_classes" | "creo:parents" | "creo:parent_feature_ids" | "creo:schema_class"
        ) || (frame
            && key.starts_with("f3d:reference:")
            && value.get("kind").and_then(Value::as_str) == Some("integer"));
        let plane_link = datum.get("link").is_some()
            && key == "fcstd:TraceSupport"
            && value == &json!({"kind":"bool","value":{"kind":"literal","value":false}});
        let inventor_display = matches!(
            key.as_str(),
            "inventor:origin_folder" | "inventor:work_item_shown"
        ) && (value
            == &json!({"kind":"bool","value":{"kind":"literal","value":true}})
            || value == &json!({"kind":"bool","value":{"kind":"literal","value":false}}));
        if !provenance && !plane_link && !inventor_display {
            return Err(format!("datum native option {key} is not supported yet"));
        }
    }
    super::json::readable_operation::<cadmpeg_ir::design::ops::datum::Datum>(payload(operation))
        .map_err(|error| {
            if datum.get("link").is_some() {
                "datum link is not supported yet".to_owned()
            } else {
                format!("the datum is not completely readable: {error}")
            }
        })?;
    let element = datum.get("element").ok_or("a datum element is missing")?;
    let name = kind(element).ok_or("a datum kind is missing")?;
    let constructions: Vec<&Value> = if name == "points" {
        payload(element)
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or("its datum points are not resolved")?
            .iter()
            .collect()
    } else {
        vec![payload(element)]
    };
    let mut resolved = Vec::new();
    for construction in constructions {
        if construction
            .get("resolved_in")
            .and_then(Value::as_object)
            .is_none_or(|v| !v.is_empty())
        {
            return Err("datum configurations are not supported yet".into());
        }
        resolved.push(
            construction
                .get("resolved")
                .filter(|v| !v.is_null())
                .cloned()
                .or_else(|| match name {
                    "plane" => principal_frame(construction)
                        .or_else(|| super::plane::resolve(construction)),
                    "points" => principal_origin(construction),
                    _ => None,
                })
                .ok_or_else(|| {
                    match name {
                        "points" => "its datum point is not resolved",
                        "axis" => "its datum axis is not resolved",
                        _ => super::plane::unresolved_reason(construction),
                    }
                    .to_owned()
                })?,
        );
    }
    Ok(Datum {
        element: name.to_owned(),
        resolved,
    })
}

/// A single unmodified coincidence reference; extra constraints or placement steps
/// require a resolved value rather than a guessed construction result.
pub(super) fn coincident_target(construction: &Value) -> Option<&Value> {
    if !construction.get("after")?.as_array()?.is_empty()
        || !construction.get("resolved_in")?.as_object()?.is_empty()
        || ["solution", "mode"]
            .iter()
            .any(|key| construction.get(key).is_some_and(|v| !v.is_null()))
    {
        return None;
    }
    let [input] = construction.get("inputs")?.as_array()?.as_slice() else {
        return None;
    };
    if input.pointer("/role/subject")?.as_str()? != "whole"
        || input.pointer("/role/relation/kind")?.as_str()? != "coincident"
        || ["value", "reversed"]
            .iter()
            .any(|key| input.get(key).is_some_and(|v| !v.is_null()))
    {
        return None;
    }
    let reference = input.get("reference")?;
    if kind(reference)? != "picks" {
        return None;
    }
    let selection = payload(reference);
    if selection.pointer("/at/kind")?.as_str()? != "input"
        || selection.get("native").is_some_and(|v| !v.is_null())
    {
        return None;
    }
    let picks = selection.get("picks")?;
    if kind(picks)? != "named" {
        return None;
    }
    let [pick] = payload(picks).as_array()?.as_slice() else {
        return None;
    };
    if ["context", "native", "domain", "witness", "resolved"]
        .iter()
        .any(|key| pick.get(key).is_some_and(|v| !v.is_null()))
    {
        return None;
    }
    pick.get("target")
}

/// The built-in Origin is a point, not an unresolved plane. Its principal
/// reference states its position even when cadmpeg omits the resolved cache.
fn principal_origin(construction: &Value) -> Option<Value> {
    let target = coincident_target(construction)?;
    if kind(target)? != "principal" {
        return None;
    }
    let target = payload(target);
    if target.get("entity")?.as_str()? != "origin"
        || target.get("container").is_some_and(|v| !v.is_null())
    {
        return None;
    }
    Some(super::json::xyz([0.0; 3]))
}

/// Preserve the older SolidWorks principal datum frames, including their axis
/// directions: Front/XY, Top/XZ and Right/YZ in the design reader's vocabulary.
pub(super) fn principal_frame(construction: &Value) -> Option<Value> {
    let target = coincident_target(construction)?;
    if kind(target)? != "principal" {
        return None;
    }
    let target = payload(target);
    if target.get("container").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let (normal, x) = match target.get("entity")?.as_str()? {
        "xy_plane" => ([0.0, -1.0, 0.0], [0.0, 0.0, -1.0]),
        "xz_plane" => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        "yz_plane" => ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        _ => return None,
    };
    Some(json!({"origin": super::json::xyz([0.0; 3]),
        "normal": super::json::xyz(normal), "x_axis": super::json::xyz(x)}))
}

/// Resolve only an untransformed input plane that the design actually states.
/// Captured witnesses are usable only with a current preceding evaluation.
pub(super) fn project_in(feature: &Value, plan: &super::Plan) -> Result<Value, String> {
    bounded(feature)?;
    let Some(link) = feature.pointer("/definition/operation/value/link") else {
        return project(feature);
    };
    super::json::readable_operation::<cadmpeg_ir::design::ops::datum::Datum>(
        feature
            .pointer("/definition/operation/value")
            .unwrap_or(&Value::Null),
    )
    .map_err(|error| format!("the linked datum is not completely readable: {error}"))?;
    if feature
        .pointer("/definition/operation/value/element/value/resolved")
        .is_some()
    {
        return project(feature);
    }
    if link.get("transform").is_some() || link.get("scale").is_some() {
        return Err("the linked plane's transformed placement is not resolved yet".into());
    }
    let construction = feature.pointer("/definition/operation/value/element/value");
    let selection = link
        .get("source")
        .or_else(|| {
            let construction = construction?;
            coincident_target(construction)?;
            construction.pointer("/inputs/0/reference/value")
        })
        .ok_or("the linked plane source is not resolved yet")?;
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|picks| picks.len() == 1)
        .ok_or("the linked plane source is not unique yet")?;
    let pick = picks.first().ok_or("the linked plane source is missing")?;
    if ["context", "domain"]
        .iter()
        .any(|key| pick.get(key).is_some())
    {
        return Err("the linked plane occurrence is not resolved yet".into());
    }
    let id = feature
        .get("id")
        .and_then(Value::as_str)
        .ok_or("the linked plane has no identity")?;
    let source_id = pick
        .pointer("/target/value/feature")
        .and_then(Value::as_str)
        .filter(|_| pick.pointer("/target/kind").and_then(Value::as_str) == Some("datum"));
    let input = selection.pointer("/at/kind").and_then(Value::as_str) == Some("input");
    let pinned_source = selection.pointer("/at/kind").and_then(Value::as_str) == Some("pinned")
        && selection.pointer("/at/value/kind").and_then(Value::as_str) == Some("after")
        && selection
            .pointer("/at/value/value/kind")
            .and_then(Value::as_str)
            == Some("feature")
        && source_id.is_some()
        && selection
            .pointer("/at/value/value/value")
            .and_then(Value::as_str)
            == source_id;
    if !input && !pinned_source {
        return Err("the linked plane is not resolved in its preceding state yet".into());
    }
    let mut plane = None;
    if let Some(source) = source_id.and_then(|source| plan.features.get(source)) {
        if source_id
            .and_then(|source| plan.positions.get(source))
            .zip(plan.positions.get(id))
            .is_some_and(|(before, current)| before < current)
        {
            if let Ok(projected) = project(source) {
                if projected.get("kind").and_then(Value::as_str) == Some("datum_plane") {
                    if let Some(frame) = projected.pointer("/value/frame") {
                        plane = Some(
                            json!({"origin":frame.get("origin"), "normal":frame.get("normal"),
                            "x_axis":frame.get("u_axis")}),
                        );
                    }
                }
            }
        }
    }
    if plane.is_none() && input && plan.datum_inputs.contains(id) {
        if let Some(frame) = pick.pointer("/witness/frame") {
            plane = Some(
                json!({"origin":frame.get("origin"),"normal":frame.get("z_axis"),"x_axis":frame.get("x_axis")}),
            );
        } else if let Some(surface) = pick.pointer("/witness/surface") {
            let value = surface;
            if kind(surface) == Some("plane") {
                plane = Some(
                    json!({"origin":value.get("origin"),"normal":value.get("normal"),"x_axis":value.get("u_axis")}),
                );
            }
        }
        if plane.is_none() {
            if let Some(face) = pick
                .get("resolved")
                .and_then(Value::as_array)
                .filter(|ids| ids.len() == 1)
                .and_then(|ids| ids.first())
                .filter(|reference| kind(reference) == Some("face"))
                .and_then(|reference| payload(reference).as_str())
            {
                plane = plan
                    .input_topologies
                    .iter()
                    .filter(|state| state.get("input_of").and_then(Value::as_str) == Some(id))
                    .flat_map(|state| {
                        state
                            .get("face_geometry")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                    })
                    .find(|row| row.get("face").and_then(Value::as_str) == Some(face))
                    .and_then(|row| row.get("surface"))
                    .filter(|surface| kind(surface) == Some("plane"))
                    .map(|surface| { let value = surface; json!({"origin":value.get("origin"),"normal":value.get("normal"),"x_axis":value.get("u_axis")}) });
            }
        }
    }
    let plane = plane.ok_or("the datum link has no resolved plane in its preceding state yet")?;
    let _: cadmpeg_ir::design::construction::PlaneValue = serde_json::from_value(plane.clone())
        .map_err(|_| "the linked plane's origin and axes are not completely resolved yet")?;
    let mut resolved = feature.clone();
    if let Some(construction) = resolved
        .pointer_mut("/definition/operation/value/element/value")
        .and_then(Value::as_object_mut)
    {
        construction.insert("resolved".into(), plane);
    }
    project(&resolved)
}

/// The model-history operation of a datum feature: a plane, an axis or a point, as the
/// model layer states them, from what the design resolved. The construction that placed it
/// is not carried; the mapper reads the resolved placement.
pub(super) fn project(feature: &Value) -> Result<Value, String> {
    let datum = row(feature)?;
    let first = datum.resolved.first().unwrap_or(&Value::Null);
    match datum.element.as_str() {
        "plane" => Ok(json!({"kind": "datum_plane", "value": {"frame": {
            "origin": placed(first, "origin", "plane origin")?,
            "normal": placed(first, "normal", "plane normal")?,
            "u_axis": placed(first, "x_axis", "plane axis")?,
        }}})),
        // The model layer nests the axis under `axis` (`FeatureOperation::DatumAxis { axis }`).
        "axis" => Ok(json!({"kind": "datum_axis", "value": {"axis": {
            "origin": placed(first, "origin", "axis origin")?,
            "direction": placed(first, "direction", "axis direction")?,
            "inputs": [], "native_options": {}, "source_settings": {},
        }}})),
        "points" if datum.resolved.len() == 1 => Ok(json!({"kind": "datum_point", "value": {
            "position": point(first, "point")?,
        }})),
        "points" => Err("a datum of several points is not projected yet".to_owned()),
        // A coordinate frame (a Fusion joint origin) builds nothing; joints read their frames
        // from the design, so the history keeps it as the resolved frame only.
        "frame" => Ok(json!({"kind": "datum_frame", "value": {"frame": {
            "origin": placed(first, "origin", "frame origin")?,
            "x_axis": placed(first, "x_axis", "frame axis")?,
            "y_axis": placed(first, "y_axis", "frame axis")?,
            "z_axis": placed(first, "z_axis", "frame axis")?,
        }}})),
        other => Err(format!("a datum {other} is not projected yet")),
    }
}

/// A resolved coordinate triple as a model-history point or vector.
fn point(value: &Value, what: &str) -> Result<Value, String> {
    super::json::vector(value)
        .map(super::json::xyz)
        .ok_or_else(|| format!("its datum {what} is not resolved"))
}

fn placed(resolved: &Value, key: &str, what: &str) -> Result<Value, String> {
    point(resolved.get(key).unwrap_or(&Value::Null), what)
}

fn bounded(value: &Value) -> Result<(), String> {
    let mut pending = vec![(value, 0usize)];
    let mut remaining = MAX_VALUES;
    while let Some((value, depth)) = pending.pop() {
        remaining = remaining.checked_sub(1).ok_or("too many datum values")?;
        if depth > 64 {
            return Err("datum construction exceeds the depth cap".into());
        }
        match value {
            Value::Array(values) => {
                if values.len() > remaining {
                    return Err("too many datum values".into());
                }
                pending.extend(values.iter().map(|v| (v, depth + 1)));
            }
            Value::Object(values) => {
                if values.len() > remaining {
                    return Err("too many datum values".into());
                }
                pending.extend(values.values().map(|v| (v, depth + 1)));
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn feature(element: &str, resolved: Value) -> Value {
        let construction = json!({"inputs":[],"after":[],"resolved_in":{},"resolved":resolved});
        let value = if element == "points" {
            json!([construction])
        } else {
            construction
        };
        json!({"id":"p","name":"Offset","definition":{"operation":{"kind":"datum","value":{
            "element":{"kind":element,"value":value},"native_options":{},"source_settings":{}}}}})
    }

    fn plane() -> Value {
        json!({"origin":{"x":0.0,"y":0.0,"z":4.0},"normal":{"x":0.0,"y":0.0,"z":1.0},
            "x_axis":{"x":1.0,"y":0.0,"z":0.0}})
    }

    pub(crate) fn principal(entity: &str) -> Value {
        let mut wire = feature("plane", Value::Null);
        wire.pointer_mut("/definition/operation/value/element/value")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("resolved");
        wire["definition"]["operation"]["value"]["element"]["value"]["inputs"] = json!([{
            "role":{"subject":"whole","relation":{"kind":"coincident"}},
            "reference":{"kind":"picks","value":{"at":{"kind":"input"},
                "picks":{"kind":"named","value":[{"target":{"kind":"principal",
                    "value":{"entity":entity}}}]}}}
        }]);
        wire
    }

    #[test]
    fn stated_principal_origin_projects_as_a_point() {
        let mut wire = principal("origin");
        let construction = wire["definition"]["operation"]["value"]["element"]["value"].clone();
        wire["definition"]["operation"]["value"]["element"] =
            json!({"kind":"points","value":[construction]});
        assert_eq!(
            project(&wire).unwrap(),
            json!({"kind":"datum_point",
            "value":{"position":{"x":0.,"y":0.,"z":0.}}})
        );
        wire["definition"]["operation"]["value"]["element"]["value"][0]["resolved"] =
            json!({"x":2.,"y":3.,"z":4.});
        assert_eq!(
            project(&wire).unwrap()["value"]["position"],
            json!({"x":2.,"y":3.,"z":4.})
        );
        wire["definition"]["operation"]["value"]["element"]["value"][0]
            .as_object_mut()
            .unwrap()
            .remove("resolved");
        wire["definition"]["operation"]["value"]["element"]["value"][0]["inputs"] = json!([]);
        assert_eq!(
            project(&wire).unwrap_err(),
            "its datum point is not resolved"
        );
    }

    #[test]
    fn a_plane_pick_does_not_supply_a_point_origin() {
        let mut wire = principal("xy_plane");
        let construction = wire["definition"]["operation"]["value"]["element"]["value"].clone();
        wire["definition"]["operation"]["value"]["element"] =
            json!({"kind":"points","value":[construction]});
        assert!(project(&wire).is_err());
    }

    #[test]
    fn principal_planes_keep_the_older_main_axis_directions() {
        for (entity, normal, x) in [
            ("xy_plane", [0., -1., 0.], [0., 0., -1.]),
            ("xz_plane", [0., 0., 1.], [1., 0., 0.]),
            ("yz_plane", [1., 0., 0.], [0., 0., -1.]),
        ] {
            let projected = project(&principal(entity)).unwrap();
            assert_eq!(
                projected["value"]["frame"],
                json!({
                "origin":super::super::json::xyz([0.;3]),
                "normal":super::super::json::xyz(normal),
                "u_axis":super::super::json::xyz(x)})
            );
        }
    }

    #[test]
    fn principal_inputs_do_not_replace_a_resolved_frame() {
        let mut wire = principal("xy_plane");
        wire["definition"]["operation"]["value"]["element"]["value"]["resolved"] = plane();
        assert_eq!(row(&wire).unwrap().resolved, vec![plane()]);
    }

    #[test]
    fn modified_or_nonlocal_principal_constructions_need_a_resolved_frame() {
        let original = principal("xy_plane");
        for (path, value) in [
            ("/definition/operation/value/element/value/inputs/0/reversed", json!(true)),
            ("/definition/operation/value/element/value/inputs/0/reference/value/picks/value/0/target/value/container", json!("other")),
            ("/definition/operation/value/element/value/inputs/0/role/subject", json!("origin")),
        ] {
            let mut wire = original.clone();
            // Optional fields are absent on the wire; insert them on their parent.
            let (parent, key) = path.rsplit_once('/').unwrap();
            wire.pointer_mut(parent).unwrap().as_object_mut().unwrap().insert(key.into(), value);
            assert!(project(&wire).is_err());
        }
    }

    #[test]
    fn design_only_plane_keeps_complete_source_row_and_resolved_frame() {
        let wire = feature("plane", plane());
        let datum = row(&wire).unwrap();
        assert_eq!(datum.resolved[0]["origin"]["z"], 4.0);
        let projected = project(&wire).unwrap();
        assert_eq!(projected["kind"], "datum_plane");
    }

    #[test]
    fn a_plane_on_a_proven_face_keeps_its_resolved_frame() {
        let mut wire = feature("plane", plane());
        let mut on_face =
            principal("xy_plane")["definition"]["operation"]["value"]["element"]["value"].clone();
        let face = json!({"kind":"face","value":"test:geometry:face#1"});
        on_face["inputs"][0]["reference"]["value"]["picks"]["value"] =
            json!([{"target":face,"resolved":[face]}]);
        wire["definition"]["operation"]["value"]["element"]["value"]["inputs"] =
            on_face["inputs"].clone();
        assert_eq!(row(&wire).unwrap().resolved, vec![plane()]);
        assert_eq!(project(&wire).unwrap()["kind"], "datum_plane");
        // A proven pick is a face, an edge or a body: anything else stays unreadable.
        wire["definition"]["operation"]["value"]["element"]["value"]["inputs"][0]["reference"]
            ["value"]["picks"]["value"][0]["target"]["kind"] = json!("other");
        assert!(row(&wire).is_err());
    }

    #[test]
    fn a_frame_is_projected_from_its_resolved_axes() {
        let frame = json!({"origin":{"x":1.0,"y":2.0,"z":3.0},"x_axis":{"x":1.0,"y":0.0,"z":0.0},
            "y_axis":{"x":0.0,"y":1.0,"z":0.0},"z_axis":{"x":0.0,"y":0.0,"z":1.0}});
        let mut wire = feature("frame", frame);
        wire["definition"]["operation"]["value"]["native_options"] = json!({"f3d:reference:0": {"kind": "integer", "value": {"kind": "literal", "value": 12}}});
        let projected = project(&wire).unwrap();
        assert_eq!(projected["kind"], "datum_frame");
        wire["definition"]["operation"]["value"]["native_options"] =
            json!({"f3d:other": {"kind": "integer", "value": 12}});
        assert!(project(&wire).is_err());
        assert_eq!(projected["value"]["frame"]["origin"]["z"], 3.0);
        assert_eq!(projected["value"]["frame"]["z_axis"]["z"], 1.0);
    }

    #[test]
    fn axes_and_points_keep_resolved_values() {
        let point = json!({"x":2.0,"y":3.0,"z":5.0});
        let axis = json!({"origin":point,"direction":{"x":0.0,"y":0.0,"z":1.0}});
        assert_eq!(
            row(&feature("axis", axis.clone())).unwrap().resolved,
            vec![axis]
        );
        assert_eq!(
            project(&feature(
                "axis",
                json!({"origin":point,"direction":{"x":0.0,"y":0.0,"z":1.0}})
            ))
            .unwrap()["kind"],
            "datum_axis"
        );
        assert_eq!(
            row(&feature("points", point.clone())).unwrap().resolved,
            vec![point]
        );
    }

    #[test]
    fn a_datum_link_is_refused_by_name() {
        let mut wire = feature("plane", plane());
        wire["definition"]["operation"]["value"]["link"] = json!({"source": "synthetic"});
        assert_eq!(
            project(&wire).unwrap_err(),
            "datum link is not supported yet"
        );
    }

    #[test]
    fn an_unresolved_datum_is_declined() {
        let mut wire = feature("plane", plane());
        wire.pointer_mut("/definition/operation/value/element/value")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("resolved");
        assert_eq!(
            project(&wire).unwrap_err(),
            "its construction has no inputs or resolved value"
        );
    }
}
#[cfg(test)]
mod construction_tests {
    use super::*;

    fn literal(value: f64) -> Value {
        json!({"kind":"literal","value":value})
    }

    fn construction(origin: [f64; 3], after: Value) -> Value {
        let direction = |subject: &str, direction: [f64; 3]| {
            json!({"role":{"subject":subject,"relation":{"kind":"parallel"}},
                "reference":{"kind":"built","value":{"kind":"direction",
                    "inputs":[],"after":[],"resolved_in":{},
                    "resolved":super::super::json::xyz(direction)}}})
        };
        let [x, y, z] = origin;
        json!({"inputs":[
            {"role":{"subject":"origin","relation":{"kind":"coordinates"}},
                "value":{"kind":"position","value":{"x":literal(x),"y":literal(y),"z":literal(z)}}},
            direction("x_axis", [1.0,0.0,0.0]),
            direction("y_axis", [0.0,1.0,0.0])],
            "after":after,"resolved_in":{}})
    }

    fn feature(construction: Value) -> Value {
        json!({"id":"synthetic:plane","definition":{"operation":{"kind":"datum","value":{
            "element":{"kind":"plane","value":construction},
            "native_options":{},"source_settings":{}}}}})
    }

    #[test]
    fn complete_plane_frames_project_without_a_cached_placement() {
        // Entirely synthetic CADIR. The frame is explicit rather than inferred from a
        // source method name or the arbitrary parameter origin of a supporting face.
        for (origin, after, expected, normal) in [
            (
                [2.0, 3.0, 4.0],
                json!([
                    {"kind":"translate","value":{"axis":"z","distance":literal(-2.0)}}
                ]),
                [2.0, 3.0, 2.0],
                [0.0, 0.0, 1.0],
            ),
            (
                [2.0, 3.0, 4.0],
                json!([
                    {"kind":"rotate","value":{"axis":"x","angle":literal(std::f64::consts::FRAC_PI_2)}}
                ]),
                [2.0, 3.0, 4.0],
                [0.0, -1.0, 0.0],
            ),
            ([2.0, 3.0, 5.0], json!([]), [2.0, 3.0, 5.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 2.0], json!([]), [0.0, 0.0, 2.0], [0.0, 0.0, 1.0]),
        ] {
            let projected = project(&feature(construction(origin, after))).unwrap();
            let frame = &projected["value"]["frame"];
            assert_eq!(frame["origin"], super::super::json::xyz(expected));
            let actual = super::super::json::vector(&frame["normal"]).unwrap();
            for (actual, expected) in actual.into_iter().zip(normal) {
                assert!((actual - expected).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn a_built_point_can_explicitly_anchor_the_plane_frame() {
        let mut c = construction([0.0; 3], json!([]));
        c["inputs"][0] = json!({"role":{"subject":"origin","relation":{"kind":"coincident"}},
            "reference":{"kind":"built","value":{"kind":"point","inputs":[],
                "after":[],"resolved_in":{},"resolved":{"x":2.0,"y":3.0,"z":5.0}}}});
        assert_eq!(
            project(&feature(c)).unwrap()["value"]["frame"]["origin"]["z"],
            5.0
        );
    }

    #[test]
    fn incomplete_or_ambiguous_plane_constructions_keep_the_named_refusal() {
        // Each geometric relation alone leaves the local frame undetermined.
        for relation in ["offset", "angle", "coincident", "midway"] {
            let c = json!({"inputs":[{"role":{"subject":"whole","relation":{"kind":relation}}}],
                "after":[],"resolved_in":{}});
            assert_eq!(
                project(&feature(c)).unwrap_err(),
                "its construction does not fully state a supported origin and orientation"
            );
        }
        for mutation in ["parameter", "axes", "mode", "solution", "step", "duplicate"] {
            let mut c = construction([0.0; 3], json!([]));
            match mutation {
                "parameter" => {
                    c["inputs"][0]["value"]["value"]["x"] = json!({"kind":"parameter","value":"p"});
                }
                "axes" => c["inputs"][2] = c["inputs"][1].clone(),
                "mode" => c["mode"] = json!({}),
                "solution" => c["solution"] = json!(0),
                "step" => {
                    c["after"] = json!([{"kind":"flip","value":literal(1.0)}]);
                }
                _ => c["inputs"].as_array_mut().unwrap().push(json!({})),
            }
            // Some mutations are refused by the typed CADIR reader before evaluation.
            assert!(project(&feature(c)).is_err(), "{mutation}");
        }
    }

    #[test]
    fn cached_plane_placement_keeps_precedence_over_inputs_and_steps() {
        let mut c = construction([0.0; 3], json!([]));
        c["resolved"] = json!({"origin":{"x":7.0,"y":8.0,"z":9.0},
            "normal":{"x":0.0,"y":0.0,"z":1.0},"x_axis":{"x":1.0,"y":0.0,"z":0.0}});
        assert_eq!(
            project(&feature(c)).unwrap()["value"]["frame"]["origin"]["z"],
            9.0
        );
    }
}
