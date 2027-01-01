//! Spans and limits of extrusions and revolutions as the extents the mappers read.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::json::{at_input, kind, payload, state_input_after};
use super::parameters::Binder;

/// One end of a span.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    AtOrigin,
    Amount(f64),
    ThroughAll,
    Next,
}

fn end(limit: &Value, binder: &Binder<'_>) -> Result<End, String> {
    match kind(limit) {
        Some("at_origin") => Ok(End::AtOrigin),
        Some("amount") => Ok(End::Amount(binder.number(payload(limit))?)),
        Some("through_all") => Ok(End::ThroughAll),
        Some("next") => Ok(End::Next),
        Some(other) => Err(format!("a {other} limit is not projected yet")),
        None => Err("a limit is malformed".to_owned()),
    }
}

/// How much a symmetric amount spans in all, from what the source says it measures.
fn total(span: &Value, binder: &Binder<'_>) -> Result<f64, String> {
    let amount = binder.number(span.get("amount").ok_or("the span has no amount")?)?;
    if amount <= 0.0 {
        return Err("a symmetric amount is not positive".to_owned());
    }
    match span.get("measure").and_then(Value::as_str) {
        Some("whole" | "total") => Ok(amount),
        Some("half" | "per_side") if (2.0 * amount).is_finite() => Ok(2.0 * amount),
        Some("half" | "per_side") => Err("the symmetric total is too large to project".to_owned()),
        _ => Err("the source does not state what a symmetric amount measures".to_owned()),
    }
}

fn blind(length: f64) -> Value {
    json!({"termination": {"kind": "blind", "length": length}})
}

fn through_all() -> Value {
    json!({"termination": {"kind": "through_all"}})
}

/// The extent of an extrusion, and whether it runs against the direction the design states.
pub(super) fn extrude(span: &Value, binder: &Binder<'_>) -> Result<(Value, bool), String> {
    if kind(span) == Some("symmetric") {
        return Ok((
            json!({"kind": "symmetric", "side": blind(total(span, binder)?)}),
            false,
        ));
    }
    if kind(span) != Some("between") {
        return Err("its span is malformed".to_owned());
    }
    let start = end(span.get("start").ok_or("the span has no start")?, binder)?;
    let stop = end(span.get("end").ok_or("the span has no end")?, binder)?;
    if matches!(start, End::Amount(a) if a == 0.0) || matches!(stop, End::Amount(a) if a == 0.0) {
        return Err("an extent of zero length is not projected".to_owned());
    }
    let one =
        |side: Value, against: bool| Ok((json!({"kind": "one_sided", "side": side}), against));
    match (start, stop) {
        (End::AtOrigin, End::Amount(length)) if length > 0.0 => one(blind(length), false),
        (End::AtOrigin, End::Amount(length)) if length < 0.0 => one(blind(-length), true),
        (End::Amount(length), End::AtOrigin) if length > 0.0 => one(blind(length), true),
        (End::Amount(length), End::AtOrigin) if length < 0.0 => one(blind(-length), false),
        (End::AtOrigin, End::Next) => one(json!({"termination":{"kind":"through_next"}}), false),
        (End::Next, End::AtOrigin) => one(json!({"termination":{"kind":"through_next"}}), true),
        (End::AtOrigin, End::ThroughAll) => one(through_all(), false),
        (End::ThroughAll, End::AtOrigin) => one(through_all(), true),
        // The first side runs along the direction and the second against it.
        (End::Amount(against), End::Amount(along)) if along > 0.0 => Ok((
            json!({"kind": "two_sided", "first": blind(along), "second": blind(against)}),
            false,
        )),
        (End::Amount(against), End::ThroughAll) => Ok((
            json!({"kind": "two_sided", "first": through_all(), "second": blind(against)}),
            false,
        )),
        (End::ThroughAll, End::Amount(along)) if along > 0.0 => Ok((
            json!({"kind": "two_sided", "first": blind(along), "second": through_all()}),
            false,
        )),
        (End::ThroughAll, End::ThroughAll) => Ok((
            // Both unbounded ends describe the same symmetric span. Keep that
            // meaning so the writer does not collapse it to a positive extent.
            json!({"kind": "symmetric", "side": through_all()}),
            false,
        )),
        _ => Err("this combination of span ends is not projected yet".to_owned()),
    }
}

/// A resolved constructed plane, with axes expressed in the mapper's frame names.
pub(super) fn plane(value: &Value) -> Result<Value, String> {
    super::ops::refuse_stated(value, &["inputs", "after", "resolved_in", "resolved"], &[])?;
    if ["inputs", "after", "resolved_in"].iter().any(|key| {
        value.get(key).is_some_and(|v| match v {
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            _ => true,
        })
    }) {
        return Err("a dependent extent plane is not supported yet".into());
    }
    let frame = value
        .get("resolved")
        .ok_or("its extent plane is unresolved")?;
    super::ops::refuse_stated(frame, &["origin", "normal", "x_axis"], &[])?;
    for key in ["origin", "normal", "x_axis"] {
        super::json::vector(
            frame
                .get(key)
                .ok_or("its extent plane frame is incomplete")?,
        )
        .ok_or("its extent plane frame is not a vector")?;
    }
    Ok(
        json!({"origin":frame.get("origin"),"normal":frame.get("normal"),"u_axis":frame.get("x_axis")}),
    )
}

/// The datum a construction plane is stated coincident with, where that is all it states.
pub(super) fn coincident_datum(construction: &Value) -> Option<&str> {
    let [input] = construction.get("inputs")?.as_array()?.as_slice() else {
        return None;
    };
    super::json::readable_operation::<
        cadmpeg_ir::design::construction::Construction<
            cadmpeg_ir::design::construction::kinds::Plane,
        >,
    >(construction)
    .ok()?;
    super::ops::refuse_stated(input, &["role", "reference"], &[]).ok()?;
    let selection = input.pointer("/reference/value")?;
    if input.get("role") != Some(&json!({"subject":"whole","relation":{"kind":"coincident"}}))
        || input.pointer("/reference/kind")?.as_str()? != "picks"
        || selection.get("at") != Some(&json!({"kind":"input"}))
        || selection.pointer("/picks/kind")?.as_str()? != "named"
    {
        return None;
    }
    super::ops::refuse_stated(selection, &["at", "picks"], &[]).ok()?;
    let [pick] = selection.pointer("/picks/value")?.as_array()?.as_slice() else {
        return None;
    };
    // The pick's source name sits beside its target as provenance.
    super::ops::refuse_stated(pick, &["target", "native"], &[]).ok()?;
    let target = pick.get("target").filter(|v| kind(v) == Some("datum"))?;
    super::ops::refuse_stated(payload(target), &["feature"], &[]).ok()?;
    payload(target).get("feature")?.as_str()
}

/// `construction` without the input that says it lies in an earlier datum plane of the
/// timeline, where the two are stated in one place: its own frame then says all there is.
/// Any other construction is returned as it is, for its reader to refuse.
pub(super) fn on_datum(construction: &Value, feature: &str, plan: &super::Plan) -> Value {
    let settled = || {
        let datum = coincident_datum(construction)?;
        if plan.positions.get(datum)? >= plan.positions.get(feature)? {
            return None;
        }
        let projected = super::datum::project_in(plan.features.get(datum)?, plan).ok()?;
        let frame = projected
            .pointer("/value/frame")
            .filter(|_| kind(&projected) == Some("datum_plane"))?;
        for (own, theirs) in [
            ("origin", "origin"),
            ("normal", "normal"),
            ("x_axis", "u_axis"),
        ] {
            let own = super::json::vector(construction.get("resolved")?.get(own)?)?;
            let theirs = super::json::vector(frame.get(theirs)?)?;
            if own.iter().zip(theirs).any(|(a, b)| (a - b).abs() > 1e-9) {
                return None;
            }
        }
        let mut settled = construction.clone();
        settled.as_object_mut()?.insert("inputs".into(), json!([]));
        Some(settled)
    };
    settled().unwrap_or_else(|| construction.clone())
}

/// How far apart two planes that count as one may lie, in millimetres.
const SAME_HEIGHT: f64 = 1e-6;

/// How far the flat faces `feature` made parallel to the face it starts on lie from that face,
/// where `feature` is a symmetric extrude whose source leaves its measure open. A plane that
/// held a face before is not counted.
pub(super) fn new_heights(
    feature: &Value,
    states: &super::states::StateIndex<'_>,
) -> Option<Vec<f64>> {
    let operation = feature.pointer("/definition/operation")?;
    let extrude = payload(operation);
    let span = extrude.get("span").filter(|span| {
        kind(span) == Some("symmetric")
            && span.get("measure").is_none_or(Value::is_null)
            && span.get("limit").is_none_or(Value::is_null)
    });
    let origin = extrude
        .get("origin")
        .filter(|origin| kind(origin) == Some("faces"));
    if kind(operation) != Some("extrude") || span.is_none() {
        return None;
    }
    let [pick] = origin?
        .pointer("/value/faces/picks/value")?
        .as_array()?
        .as_slice()
    else {
        return None;
    };
    let start = pick.pointer("/witness/surface")?;
    let start = (kind(start) == Some("plane")).then(|| flat(start))??;
    let recorded = states.recorded(feature.get("id")?.as_str()?)?;
    let heights = |bodies: &[super::states::RecordedBody], known: &BTreeSet<String>| {
        let mut heights = Vec::new();
        for body in bodies {
            let faces = body.records.faces.iter();
            for face in faces.filter(|face| !known.contains(face.id.as_str())) {
                let mut surfaces = body.records.surfaces.iter();
                let height = surfaces
                    .find(|surface| surface.id == face.surface)
                    .and_then(|surface| serde_json::to_value(&surface.geometry).ok())
                    .and_then(|geometry| {
                        let plane = geometry.get("value")?;
                        let plane = (kind(plane) == Some("plane")).then(|| flat(plane))??;
                        height(start, plane)
                    });
                heights.extend(height);
            }
        }
        heights
    };
    let before = heights(&recorded.before, &BTreeSet::new());
    let faces = recorded.before.iter().flat_map(|body| &body.records.faces);
    let known = faces.map(|face| face.id.as_str().to_owned()).collect();
    let mut made = heights(&recorded.after, &known);
    made.retain(|height| before.iter().all(|old| (old - height).abs() > SAME_HEIGHT));
    Some(made)
}

/// The origin and unit normal of a plane.
fn flat(plane: &Value) -> Option<([f64; 3], [f64; 3])> {
    let normal = super::json::vector(plane.get("normal")?)?;
    let length = normal.iter().map(|n| n * n).sum::<f64>().sqrt();
    let origin = super::json::vector(plane.get("origin")?)?;
    (length > 0.0).then(|| (origin, normal.map(|n| n / length)))
}

/// How far `plane` lies from `start` along its normal, where the two are parallel.
fn height(
    (start, normal): ([f64; 3], [f64; 3]),
    (origin, other): ([f64; 3], [f64; 3]),
) -> Option<f64> {
    let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let [x, y, z] = start;
    let [a, b, c] = origin;
    let parallel = dot(normal, other).abs() >= 1.0 - 1e-12;
    parallel.then(|| dot([a - x, b - y, c - z], normal))
}

/// `span` with what its symmetric amount measures, where only one of the two readings has a new
/// face at its end. One end is enough: a cut has none where it leaves the body.
pub(super) fn measured(span: &Value, heights: Option<&[f64]>, binder: &Binder<'_>) -> Value {
    let mut span = span.clone();
    let measure = heights.and_then(|heights| {
        let amount = binder.number(span.get("amount")?).ok()?;
        let ends_at = |half: f64| {
            let mut heights = heights.iter();
            heights.any(|height| (height.abs() - half).abs() <= SAME_HEIGHT)
        };
        match (ends_at(amount), ends_at(amount / 2.0)) {
            (true, false) => Some("per_side"),
            (false, true) => Some("total"),
            _ => None,
        }
    });
    if let (Some(measure), Some(fields)) = (measure, span.as_object_mut()) {
        fields.insert("measure".to_owned(), json!(measure));
    }
    span
}

/// `span` with the planes it ends at read by [`on_datum`].
pub(super) fn ending_on_datums(span: &Value, feature: &str, plan: &super::Plan) -> Value {
    let mut span = span.clone();
    for end in ["start", "end"] {
        let limit = span
            .get_mut(end)
            .filter(|limit| kind(limit) == Some("to_plane"))
            .and_then(|limit| limit.get_mut("value"));
        if let Some(plane) = limit {
            *plane = on_datum(plane, feature, plan);
        }
    }
    span
}

/// Current face picks are passed to the mapper, which proves their earlier-body
/// placement. Never substitute current geometry for a historical input selection.
pub(super) fn faces(
    selection: Option<&Value>,
    feature: &str,
    plan: &super::Plan,
) -> Result<Value, String> {
    let value = selection.ok_or("its extent face selection is missing")?;
    if value.pointer("/at/kind").and_then(Value::as_str) != Some("current") {
        return input_faces(value, feature, &plan.input_topologies);
    }
    super::json::readable::<cadmpeg_ir::design::selection::SetSelection>(value)
        .map_err(|e| format!("its extent selection is not completely readable: {e}"))?;
    super::ops::refuse_stated(value, &["at", "picks"], &[])?;
    if value.get("at") != Some(&json!({"kind":"current"})) {
        return Err("its extent anchor is not supported yet".into());
    }
    let picks = value.get("picks").ok_or("its extent picks are missing")?;
    if kind(picks) == Some("unread") {
        return Ok(json!({"kind":"unresolved"}));
    }
    let picks = payload(picks)
        .as_array()
        .filter(|p| p.len() <= 10_000)
        .ok_or("its extent picks are not a bounded named selection")?;
    let mut ids = Vec::new();
    for pick in picks {
        super::ops::refuse_stated(pick, &["target", "resolved", "native"], &[])?;
        if pick.pointer("/target/kind").and_then(Value::as_str) == Some("native")
            && picks.len() == 1
        {
            return Ok(
                json!({"kind":"native","value":pick.pointer("/target/value").or_else(|| pick.get("native"))}),
            );
        }
        if pick.get("native").is_some() || !super::body::picks_topology(pick, "face") {
            return Err("its extent pick is not a resolved face".into());
        }
        let resolved = pick
            .get("resolved")
            .and_then(Value::as_array)
            .ok_or("its extent face is unresolved")?;
        if resolved.is_empty() || resolved.len() > 10_000 {
            return Err("its extent pick has no bounded face resolution".into());
        }
        for face in resolved {
            if kind(face) != Some("face") {
                return Err("its extent pick is not a face".into());
            }
            if ids.len() >= 10_000 {
                return Err("its extent selects too many faces".into());
            }
            let id = payload(face)
                .as_str()
                .ok_or("its extent face identity is missing")?;
            if ids.contains(&id) {
                return Err("its extent repeats a face identity".into());
            }
            ids.push(id);
        }
    }
    Ok(json!({"kind":"faces","value":ids}))
}

// Like blend edges, extent faces must belong to the consumer's stored input state.
// Native labels are provenance, never topology identities.
pub(super) fn input_faces(value: &Value, feature: &str, states: &[Value]) -> Result<Value, String> {
    let (ids, state) = input_face_ids(value, feature, states)?;
    Ok(
        json!({"kind":"historical","value":{"state":state.get("id").ok_or("its input topology has no id")?,"faces":ids,"native":"design input faces"}}),
    )
}

/// The faces `value` names in the input state of `feature`, and that state.
pub(super) fn input_face_ids<'a>(
    value: &'a Value,
    feature: &str,
    states: &'a [Value],
) -> Result<(Vec<&'a str>, &'a Value), String> {
    super::ops::refuse_stated(value, &["at", "picks"], &[])?;
    if kind(value.get("picks").unwrap_or(&Value::Null)) != Some("named") {
        return Err("its extent faces are not named input picks".into());
    }
    let picks = value
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|rows| !rows.is_empty() && rows.len() <= 10_000)
        .ok_or("its extent face picks are missing or exceed the limit")?;
    let mut inputs = states
        .iter()
        .filter(|s| s.get("input_of").and_then(Value::as_str) == Some(feature));
    let state = inputs.next().ok_or("its input topology is missing")?;
    if inputs.next().is_some() {
        return Err("its input topology is ambiguous".into());
    }
    if !value
        .get("at")
        .is_some_and(|at| at_input(at, state_input_after(state)))
    {
        return Err("its extent faces are not named input picks".into());
    }
    let members = state
        .get("faces")
        .and_then(Value::as_array)
        .filter(|rows| rows.len() <= 10_000)
        .ok_or("its input faces are missing")?;
    let mut ids = Vec::new();
    for pick in picks {
        super::ops::refuse_stated(pick, &["target", "resolved", "witness", "native"], &[])?;
        let target = pick.get("target").ok_or("its extent pick has no target")?;
        if kind(target) != Some("native") && !super::body::picks_topology(pick, "face") {
            return Err("its extent pick is not a face".into());
        }
        let resolved = pick
            .get("resolved")
            .filter(|v| !v.is_null())
            .map(|v| {
                v.as_array()
                    .filter(|v| v.len() == 1)
                    .and_then(|v| v.first())
                    .filter(|v| kind(v) == Some("face"))
                    .and_then(|v| payload(v).as_str())
                    .ok_or("its extent pick must resolve to one face")
            })
            .transpose()?;
        let id = if let Some(id) =
            resolved.filter(|id| members.iter().any(|v| v.as_str() == Some(id)))
        {
            id
        } else {
            let witness = pick.get("witness").filter(|v| !v.is_null())
                .ok_or("its extent face pick has no resolved input face or witness; this is not supported yet")?;
            super::ops::refuse_stated(witness, &["surface"], &[])?;
            let surface = witness
                .get("surface")
                .filter(|v| v.is_object())
                .ok_or("its extent face witness has no surface")?;
            let geometry = state
                .get("face_geometry")
                .and_then(Value::as_array)
                .filter(|rows| rows.len() <= 10_000)
                .ok_or("its input face geometry is missing")?;
            let mut matches = geometry
                .iter()
                .filter(|row| row.get("surface") == Some(surface))
                .filter_map(|row| row.get("face").and_then(Value::as_str))
                .filter(|id| members.iter().any(|v| v.as_str() == Some(id)));
            let id = matches.next().ok_or("its extent face witness does not match the input geometry; this is not supported yet")?;
            if matches.next().is_some() {
                return Err("its extent face witness matches more than one input face".into());
            }
            id
        };
        if ids.contains(&id) {
            return Err("its extent repeats a face identity".into());
        }
        ids.push(id);
    }
    Ok((ids, state))
}

/// Recognize only a plane coincident with one face at the feature's input state.
/// Extra constraints or post steps must never silently become a face-surface pick.
fn face_surface_input(
    construction: &Value,
    resolve: &impl Fn(&Value) -> Result<Value, String>,
) -> Result<bool, String> {
    let Some(inputs) = construction.get("inputs").and_then(Value::as_array) else {
        return Ok(false);
    };
    let [input] = inputs.as_slice() else {
        return Ok(false);
    };
    let Some(selection) = input.pointer("/reference/value") else {
        return Ok(false);
    };
    if input.get("role") != Some(&json!({"subject":"whole","relation":{"kind":"coincident"}}))
        || input.pointer("/reference/kind").and_then(Value::as_str) != Some("picks")
        || selection.get("at") != Some(&json!({"kind":"input"}))
    {
        return Ok(false);
    }
    super::ops::refuse_stated(input, &["role", "reference"], &[])?;
    super::json::readable_operation::<
        cadmpeg_ir::design::construction::Construction<
            cadmpeg_ir::design::construction::kinds::Plane,
        >,
    >(construction)
    .map_err(|e| format!("its limit construction is not completely readable: {e}"))?;
    let picks = selection.pointer("/picks/value").and_then(Value::as_array);
    let Some([pick]) = picks.map(Vec::as_slice) else {
        return Ok(false);
    };
    super::ops::refuse_stated(selection, &["at", "picks"], &[])?;
    super::ops::refuse_stated(pick, &["target", "resolved"], &[])?;
    if !super::body::picks_topology(pick, "face")
        || !matches!(pick.get("resolved").and_then(Value::as_array).map(Vec::as_slice),
            Some([face]) if kind(face) == Some("face"))
    {
        return Ok(false);
    }
    resolve(selection)?;
    Ok(true)
}

/// Object limits retain historical face identities for the existing mapper's geometry proof.
pub(super) fn extrude_selected(
    span: &Value,
    binder: &Binder<'_>,
    resolve: impl Fn(&Value) -> Result<Value, String>,
) -> Result<(Value, bool), String> {
    let start = span.get("start").unwrap_or(&Value::Null);
    let stop = span.get("end").unwrap_or(&Value::Null);
    let object = |v: &Value| matches!(kind(v), Some("to_geometry" | "to_plane" | "to_point"));
    if !object(start) && !object(stop) {
        return extrude(span, binder);
    }
    if kind(span) != Some("between") {
        return Err("its object span is malformed".into());
    }
    let side = |limit: &Value| -> Result<Value, String> {
        if matches!(kind(limit), Some("to_plane" | "to_point")) {
            let construction = payload(limit);
            super::ops::refuse_stated(
                construction,
                &["inputs", "after", "resolved", "resolved_in"],
                &[],
            )?;
            // Only a single resolved construction is proven here. Never discard steps or
            // configuration-specific results when converting to a model-view endpoint.
            let face_surface =
                kind(limit) == Some("to_plane") && face_surface_input(construction, &resolve)?;
            for field in ["inputs", "after"] {
                if field == "inputs" && face_surface {
                    continue;
                }
                if construction
                    .get(field)
                    .and_then(Value::as_array)
                    .is_none_or(|v| !v.is_empty())
                {
                    return Err("its limit construction is not supported yet".into());
                }
            }
            if construction
                .get("resolved_in")
                .and_then(Value::as_object)
                .is_none_or(|v| !v.is_empty())
            {
                return Err("its configured limit is not supported yet".into());
            }
            let resolved = construction.get("resolved").unwrap_or(&Value::Null);
            let mut termination = if kind(limit) == Some("to_plane") {
                json!({"kind":"to_plane", "plane": {
                    "origin":resolved.get("origin"), "normal":resolved.get("normal"),
                    "u_axis":resolved.get("x_axis")}, "native":"design plane limit"})
            } else {
                let vertex = if super::json::vector(resolved).is_some() {
                    json!({"kind":"point","value":resolved})
                } else {
                    json!({"kind":"native","value":"unresolved design point"})
                };
                json!({"kind":"to_vertex", "vertex":vertex})
            };
            if face_surface {
                if let Some(object) = termination.as_object_mut() {
                    object.insert("source".into(), json!("face_surface"));
                }
            }
            return Ok(json!({"termination":termination}));
        }
        if kind(limit) != Some("to_geometry") {
            return match end(limit, binder)? {
                End::Amount(n) if n > 0.0 => Ok(blind(n)),
                End::ThroughAll => Ok(through_all()),
                End::Next => Ok(json!({"termination":{"kind":"through_next"}})),
                _ => Err("this object span end is not supported yet".into()),
            };
        }
        let body = payload(limit);
        super::ops::refuse_stated(body, &["target", "offset", "extend", "far"], &[])?;
        // The mapper's limit is the target's whole surface, where the profile meets it first.
        for (option, projected) in [("extend", true), ("far", false)] {
            if let Some(stated) = body.get(option).filter(|stated| !stated.is_null()) {
                if super::json::literal(stated).and_then(Value::as_bool) != Some(projected) {
                    return Err(format!(
                        "its object limit states another {option} than {projected}, which is not supported yet"
                    ));
                }
            }
        }
        let face = resolve(body.get("target").ok_or("its limit target is missing")?)?;
        // Along the normals of a plane square to the travel is along the travel; only the
        // target's geometry shows that, so the mapper checks it.
        let along_normals = body.get("offset").and_then(kind) == Some("distance");
        let offset = match body.get("offset") {
            None => 0.0,
            Some(offset) if along_normals || kind(offset) == Some("translated") => {
                binder.number(payload(offset))?
            }
            Some(_) => return Err("its object offset is not supported yet".into()),
        };
        if body.get("offset").is_none() {
            Ok(json!({"termination":{"kind":"to_shape","target":face}}))
        } else if along_normals {
            Ok(
                json!({"termination":{"kind":"to_face","face":face,"offset":offset,
                "offset_along":"face_normals"}}),
            )
        } else {
            Ok(json!({"termination":{"kind":"to_face","face":face,"offset":offset}}))
        }
    };
    if kind(start) == Some("at_origin") {
        Ok((json!({"kind":"one_sided","side":side(stop)?}), false))
    } else if kind(stop) == Some("at_origin") {
        Ok((json!({"kind":"one_sided","side":side(start)?}), true))
    } else {
        Ok((
            json!({"kind":"two_sided","first":side(stop)?,"second":side(start)?}),
            false,
        ))
    }
}

/// The extent of a revolution. A positive angle turns right-handed about the axis; the mapper
/// proves which side that is, so a negative angle is not projected.
pub(super) fn revolve(span: &Value, binder: &Binder<'_>) -> Result<Value, String> {
    let angle = |amount: f64| -> Result<Value, String> {
        if amount.is_finite() && amount != 0.0 {
            Ok(json!({"kind": "angle", "angle": amount}))
        } else {
            Err("a zero or non-finite angle is not projected".to_owned())
        }
    };
    if kind(span) == Some("symmetric") {
        return Ok(json!({"kind": "symmetric", "termination": angle(total(span, binder)?)?}));
    }
    if kind(span) != Some("between") {
        return Err("its span is malformed".to_owned());
    }
    let termination = |limit: &Value| -> Result<Value, String> {
        match kind(limit) {
            Some("amount") => {
                let value = payload(limit);
                let amount = binder.number(value)?;
                if amount < 0.0 && kind(value) != Some("literal") {
                    return Err("a parameter-bound negative revolve angle is not supported yet; kept the final geometry".to_owned());
                }
                angle(amount)
            }
            Some("through_all") => Ok(json!({"kind":"through_all"})),
            Some("unread") => Ok(json!({"kind":"unresolved"})),
            Some("next") => Ok(json!({"kind":"to_first"})),
            Some("last") => Ok(json!({"kind":"to_last"})),
            Some("native") => match payload(limit).as_str() {
                Some(
                    name @ ("through_next" | "to_first" | "to_last" | "to_vertex"
                    | "offset_from_face" | "to_shape"),
                ) => Ok(json!({"kind":name})),
                _ => Err(super::json::kind_reason(
                    "this native revolve limit is not supported yet",
                    payload(limit).as_str(),
                )),
            },
            Some("to_geometry") => {
                super::ops::refuse_stated(payload(limit), &["target", "offset"], &[])?;
                let offset = match payload(limit).get("offset") {
                    None => 0.0,
                    Some(offset) if kind(offset) == Some("translated") => {
                        binder.number(payload(offset))?
                    }
                    Some(_) => return Err("this revolve offset is not supported yet".into()),
                };
                Ok(json!({"kind":"to_face","offset":offset}))
            }
            _ => Err("this revolve limit is not supported yet".into()),
        }
    };
    let start = span.get("start").ok_or("the span has no start")?;
    let stop = span.get("end").ok_or("the span has no end")?;
    if kind(start) == Some("at_origin") {
        Ok(json!({"kind":"one_sided","termination":termination(stop)?}))
    } else {
        Ok(json!({"kind":"two_sided","first":termination(stop)?,"second":termination(start)?}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_unbounded_ends_keep_a_symmetric_extrude() {
        let design = json!({});
        let binder = Binder::new(&design);
        let all = json!({"kind": "through_all"});
        let span = json!({"kind": "between", "start": all, "end": all});
        assert_eq!(
            extrude(&span, &binder).unwrap(),
            (json!({"kind": "symmetric", "side": through_all()}), false)
        );
        for (start, end, against) in [
            (json!({"kind": "at_origin"}), all.clone(), false),
            (all, json!({"kind": "at_origin"}), true),
        ] {
            let span = json!({"kind": "between", "start": start, "end": end});
            assert_eq!(
                extrude(&span, &binder).unwrap(),
                (json!({"kind": "one_sided", "side": through_all()}), against)
            );
        }
    }

    #[test]
    fn first_face_limits_keep_the_sweep_direction() {
        let design = json!({});
        let binder = Binder::new(&design);
        for (start, end, reversed) in [
            (json!({"kind":"at_origin"}), json!({"kind":"next"}), false),
            (json!({"kind":"next"}), json!({"kind":"at_origin"}), true),
        ] {
            assert_eq!(
                extrude(&json!({"kind":"between","start":start,"end":end}), &binder).unwrap(),
                (
                    json!({"kind":"one_sided","side":{"termination":{"kind":"through_next"}}}),
                    reversed
                )
            );
        }
    }

    #[test]
    fn symmetric_measures_require_explicit_finite_positive_amounts() {
        let design = json!({});
        let binder = Binder::new(&design);
        for (measure, amount) in [
            ("whole", 8.0),
            ("half", 4.0),
            ("total", 8.0),
            ("per_side", 4.0),
        ] {
            let span = json!({"kind":"symmetric","measure":measure,
                              "amount":{"kind":"literal","value":amount}});
            assert_eq!(total(&span, &binder).unwrap(), 8.0);
            for value in [0.0, -1.0] {
                let mut bad = span.clone();
                bad["amount"]["value"] = json!(value);
                assert!(total(&bad, &binder).is_err());
            }
        }
        for measure in [Value::Null, json!("unknown")] {
            let span = json!({"kind":"symmetric","measure":measure,
                              "amount":{"kind":"literal","value":8.0}});
            assert!(total(&span, &binder).is_err());
        }
        let span = json!({"kind":"symmetric","measure":"half",
                          "amount":{"kind":"literal","value":f64::MAX}});
        assert!(total(&span, &binder).unwrap_err().contains("too large"));
    }

    #[test]
    fn one_new_end_face_settles_what_a_symmetric_amount_measures() {
        let design = json!({});
        let binder = Binder::new(&design);
        let span = json!({"kind":"symmetric","amount":{"kind":"literal","value":4.0}});
        let measure = |heights: Option<&[f64]>| {
            let span = measured(&span, heights, &binder);
            span.get("measure")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        assert_eq!(measure(Some(&[-4.0, 7.0])).as_deref(), Some("per_side"));
        assert_eq!(measure(Some(&[2.0])).as_deref(), Some("total"));
        // Faces at the end of both readings, or of none, leave it open.
        for heights in [&[4.0, -2.0][..], &[3.0], &[]] {
            assert_eq!(measure(Some(heights)), None);
        }
        assert_eq!(measure(None), None);
        let plane = |x: f64, normal: [f64; 3]| ([x, 5.0, -1.0], normal);
        assert_eq!(
            height(plane(1.0, [1.0, 0.0, 0.0]), plane(3.0, [-1.0, 0.0, 0.0])),
            Some(2.0)
        );
        assert_eq!(
            height(plane(1.0, [1.0, 0.0, 0.0]), plane(3.0, [0.0, 1.0, 0.0])),
            None
        );
    }

    #[test]
    fn symmetric_totals_must_remain_finite() {
        let span = json!({"kind": "symmetric", "measure": "per_side",
            "amount": {"kind": "literal", "value": f64::MAX}});
        let design = json!({});
        let binder = Binder::new(&design);
        assert!(extrude(&span, &binder).unwrap_err().contains("too large"));
        assert!(revolve(&span, &binder).unwrap_err().contains("too large"));
    }
}

#[cfg(test)]
mod datum_plane_tests {
    use super::*;

    #[test]
    fn a_plane_in_an_earlier_datum_plane_says_all_by_its_own_frame() {
        let frame = json!({"origin":{"x":1.0,"y":2.0,"z":3.0},
            "normal":{"x":0.0,"y":0.0,"z":1.0},"x_axis":{"x":1.0,"y":0.0,"z":0.0}});
        let datum = json!({"id":"test:design:feature#1","definition":{"operation":{"kind":"datum",
            "value":{"element":{"kind":"plane","value":{"inputs":[],"after":[],
                "resolved":frame,"resolved_in":{}}},
            "native_options":{},"source_settings":{}}}}});
        let step = |id: &str| json!({"kind":"feature","value":id});
        let plan = |members: [&str; 2]| {
            let design = json!({"features":[datum, {"id":"test:design:feature#2",
                "definition":{"operation":{"kind":"extrude","value":{}}}}],
                "scopes":[{"definition":"part","roots":["root"]}],
                "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline",
                    "members":members.map(step)}}]});
            super::super::Plan::new(&design).unwrap()
        };
        let (first, second) = ("test:design:feature#1", "test:design:feature#2");
        let after = plan([first, second]);
        let on = json!({"inputs":[{"role":{"subject":"whole","relation":{"kind":"coincident"}},
            "reference":{"kind":"picks","value":{"at":{"kind":"input"},"picks":{"kind":"named",
                "value":[{"target":{"kind":"datum","value":{"feature":first}},
                    "native":{"codec":"synthetic","value":{"kind":"integers","value":[7]}}}]}}}}],
            "after":[],"resolved":frame,"resolved_in":{}});
        let read = |value: &Value, plan: &super::super::Plan| plane(&on_datum(value, second, plan));
        assert_eq!(read(&on, &after).unwrap()["origin"], frame["origin"]);
        let span = json!({"kind":"between","start":{"kind":"at_origin"},
            "end":{"kind":"to_plane","value":on}});
        assert_eq!(
            ending_on_datums(&span, second, &after)["end"]["value"]["inputs"],
            json!([])
        );
        // A plane that comes later, lies elsewhere, or is only offset from it is refused.
        assert!(read(&on, &plan([second, first])).is_err());
        let mut other = on.clone();
        other["resolved"]["origin"]["z"] = json!(3.5);
        assert!(read(&other, &after).is_err());
        let mut offset = on.clone();
        offset["inputs"][0]["role"]["relation"] = json!({"kind":"parallel"});
        assert!(read(&offset, &after).is_err());
    }
}

#[cfg(test)]
mod object_tests {
    use super::*;
    #[test]
    fn object_limits_keep_side_direction_and_refuse_unhandled_options() {
        let d = json!({});
        let binder = Binder::new(&d);
        let object = json!({"kind":"to_geometry","value":{"target":{"face":"synthetic"}}});
        for reversed in [false, true] {
            let origin = json!({"kind":"at_origin"});
            let span = if reversed {
                json!({"kind":"between","start":object,"end":origin})
            } else {
                json!({"kind":"between","start":origin,"end":object})
            };
            let (row, against) = extrude_selected(&span, &binder, |v| Ok(v.clone())).unwrap();
            assert_eq!(against, reversed);
            assert_eq!(
                row["side"]["termination"]["target"],
                json!({"face":"synthetic"})
            );
        }
        let span = json!({"kind":"between","start":{"kind":"at_origin"},"end":{
            "kind":"to_geometry","value":{"target":{},"far":true}}});
        assert!(extrude_selected(&span, &binder, |v| Ok(v.clone()))
            .unwrap_err()
            .contains("far"));
        let with = |option: &str, stated: bool| {
            let mut span = span.clone();
            span["end"]["value"] = json!({"target":{}, option: {"kind":"literal","value":stated}});
            extrude_selected(&span, &binder, |v| Ok(v.clone()))
        };
        assert!(with("far", false).is_ok() && with("extend", true).is_ok());
        assert!(with("far", true).unwrap_err().contains("far"));
        assert!(with("extend", false).unwrap_err().contains("extend"));
    }
}

#[cfg(test)]
mod constructed_limit_tests {
    use super::*;

    #[test]
    fn constructed_planes_keep_both_sides_and_the_full_frame() {
        let design = json!({});
        let binder = Binder::new(&design);
        let plane = json!({"kind":"to_plane","value":{"inputs":[],"after":[],"resolved_in":{},
            "resolved":{"origin":{"x":37,"y":-23,"z":10},
            "normal":{"x":0,"y":0,"z":-2},"x_axis":{"x":1,"y":0,"z":0}}}});
        for reversed in [false, true] {
            let origin = json!({"kind":"at_origin"});
            let span = if reversed {
                json!({"kind":"between","start":plane,"end":origin})
            } else {
                json!({"kind":"between","start":origin,"end":plane})
            };
            let (row, against) =
                extrude_selected(&span, &binder, |_| Err("not a face".into())).unwrap();
            assert_eq!(against, reversed);
            assert_eq!(
                row["side"]["termination"]["plane"]["origin"],
                plane["value"]["resolved"]["origin"]
            );
            assert_eq!(
                row["side"]["termination"]["plane"]["normal"],
                plane["value"]["resolved"]["normal"]
            );
        }
        let span = json!({"kind":"between","start":plane,"end":plane});
        let (row, _) = extrude_selected(&span, &binder, |_| Err("not a face".into())).unwrap();
        assert_eq!(row["kind"], "two_sided");
        assert_eq!(row["first"], row["second"]);
        let mut stepped = span.clone();
        stepped["end"]["value"]["after"] = json!([{"kind":"unknown"}]);
        assert!(extrude_selected(&stepped, &binder, |_| Ok(Value::Null)).is_err());
    }

    #[test]
    fn face_surface_limits_preserve_provenance_and_refuse_extra_constraints() {
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"feature_result","value":"test:design:feature#1"},
            "resolved":[{"kind":"face","value":"test:shape:face#1"}]}]}});
        let construction = json!({"inputs":[{"role":{"subject":"whole","relation":{"kind":"coincident"}},
            "reference":{"kind":"picks","value":selection}}], "after":[],"resolved_in":{},
            "resolved":{"origin":{"x":0,"y":5,"z":10},
                "normal":{"x":0,"y":0,"z":1},"x_axis":{"x":1,"y":0,"z":0}}});
        let design = json!({});
        let binder = Binder::new(&design);
        let span = json!({"kind":"between","start":{"kind":"at_origin"},
            "end":{"kind":"to_plane","value":construction}});
        let (row, _) = extrude_selected(&span, &binder, |v| {
            assert_eq!(v, &selection);
            Ok(json!({"kind":"historical"}))
        })
        .unwrap();
        assert_eq!(row["side"]["termination"]["source"], "face_surface");
        assert_eq!(
            row["side"]["termination"]["plane"]["origin"],
            construction["resolved"]["origin"]
        );
        assert!(extrude_selected(&span, &binder, |_| Err("missing input face".into())).is_err());
        for field in ["after", "inputs"] {
            let mut unsupported = span.clone();
            unsupported["end"]["value"][field]
                .as_array_mut()
                .unwrap()
                .push(json!({}));
            assert!(extrude_selected(&unsupported, &binder, |_| Ok(Value::Null)).is_err());
        }
        let mut configured = span.clone();
        configured["end"]["value"]["resolved_in"] =
            json!({"test:design:configuration#1":construction["resolved"]});
        assert!(extrude_selected(&configured, &binder, |_| Ok(Value::Null)).is_err());
    }

    #[test]
    fn an_offset_along_the_normals_of_its_target_is_left_to_the_mapper() {
        let design = json!({});
        let binder = Binder::new(&design);
        for (kind, along) in [
            ("distance", json!("face_normals")),
            ("translated", Value::Null),
        ] {
            let span = json!({"kind":"between","start":{"kind":"at_origin"},"end":{
                "kind":"to_geometry","value":{"target":{},"offset":{"kind":kind,
                    "value":{"kind":"literal","value":-2.0}}}}});
            let (row, _) = extrude_selected(&span, &binder, |_| Ok(json!("face"))).unwrap();
            let end = &row["side"]["termination"];
            assert_eq!(end["kind"], "to_face");
            assert_eq!(end["offset"], -2.0);
            assert_eq!(end["offset_along"], along);
        }
    }

    #[test]
    fn unresolved_point_limits_reach_the_vertex_refusal() {
        let design = json!({});
        let binder = Binder::new(&design);
        let span = json!({"kind":"between","start":{"kind":"at_origin"},"end":{
            "kind":"to_point","value":{"inputs":[],"after":[],"resolved_in":{}}}});
        let (row, _) = extrude_selected(&span, &binder, |_| Err("not a face".into())).unwrap();
        assert_eq!(row["side"]["termination"]["kind"], "to_vertex");
        assert_eq!(row["side"]["termination"]["vertex"]["kind"], "native");
    }
}

#[cfg(test)]
mod revolve_limit_tests {
    use super::*;
    #[test]
    fn refusal_limits_keep_their_kind_on_either_end() {
        let design = json!({});
        let binder = Binder::new(&design);
        for (limit, expected) in [
            (json!({"kind":"unread"}), "unresolved"),
            (json!({"kind":"native","value":"to_vertex"}), "to_vertex"),
            (json!({"kind":"through_all"}), "through_all"),
            (
                json!({"kind":"to_geometry","value":{"target":{},"offset":{"kind":"translated","value":{"kind":"literal","value":2.0}}}}),
                "to_face",
            ),
        ] {
            let one = json!({"kind":"between","start":{"kind":"at_origin"},"end":limit});
            assert_eq!(
                revolve(&one, &binder).unwrap()["termination"]["kind"],
                expected
            );
            let two = json!({"kind":"between","start":limit,"end":{"kind":"amount","value":{"kind":"literal","value":1.0}}});
            assert_eq!(revolve(&two, &binder).unwrap()["second"]["kind"], expected);
        }
        assert!(revolve(&json!({"kind":"between","start":{"kind":"at_origin"},"end":{"kind":"native","value":"unknown"}}), &binder).is_err());
    }
}

#[cfg(test)]
mod face_operand_tests {
    use super::*;

    #[test]
    fn current_faces_do_not_require_or_replace_input_topology() {
        let plan = super::super::Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],"containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]})).unwrap();
        let mut selection = json!({"at":{"kind":"current"},"picks":{"kind":"named","value":[{
            "target":{"kind":"feature_result","value":"test:design:feature#1"},
            "resolved":[{"kind":"face","value":"test:brep:face#1"}]}]}});
        assert_eq!(
            faces(Some(&selection), "consumer", &plan).unwrap(),
            json!({"kind":"faces","value":["test:brep:face#1"]})
        );
        selection["picks"]["value"][0]["resolved"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"face","value":"test:brep:face#2"}));
        assert_eq!(
            faces(Some(&selection), "consumer", &plan).unwrap(),
            json!({"kind":"faces","value":["test:brep:face#1","test:brep:face#2"]})
        );
        selection["picks"]["value"][0]["resolved"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"face","value":"test:brep:face#2"}));
        assert!(faces(Some(&selection), "consumer", &plan)
            .unwrap_err()
            .contains("repeats"));
        selection["picks"]["value"][0]["resolved"]
            .as_array_mut()
            .unwrap()
            .pop();
        // Historical selections state one resolved identity per pick.
        let second = selection["picks"]["value"][0]["resolved"]
            .as_array_mut()
            .unwrap()
            .pop()
            .unwrap();
        let mut pick = selection["picks"]["value"][0].clone();
        pick["resolved"] = json!([second]);
        selection["picks"]["value"]
            .as_array_mut()
            .unwrap()
            .push(pick);
        selection["at"] = json!({"kind":"input"});
        assert!(faces(Some(&selection), "consumer", &plan)
            .unwrap_err()
            .contains("input topology"));
        selection["at"] = json!({"kind":"current"});
        selection["picks"]["value"][0]["context"] = json!({"unsupported":true});
        assert!(faces(Some(&selection), "consumer", &plan).is_err());
    }

    #[test]
    fn constructed_planes_keep_the_frame_and_refuse_dependencies() {
        let mut construction = json!({"inputs":[],"after":[],"resolved_in":{},"resolved":{
            "origin":{"x":0.0,"y":0.0,"z":12.0},"normal":{"x":0.0,"y":0.0,"z":1.0},"x_axis":{"x":1.0,"y":0.0,"z":0.0}}});
        assert_eq!(plane(&construction).unwrap()["origin"]["z"], 12.0);
        construction["after"] = json!(["test:design:feature#1"]);
        assert!(plane(&construction).is_err());
    }
}

#[cfg(test)]
mod input_proof_tests {
    use super::*;

    #[test]
    fn to_face_proves_input_ids_and_unique_witnesses() {
        let surface =
            json!({"kind":"plane","origin":{"x":0,"y":0,"z":7},"normal":{"x":0,"y":0,"z":1}});
        let states = vec![json!({"id":"input","input_of":"f","faces":["input-face"],
            "face_geometry":[{"face":"input-face","surface":surface}]})];
        let d = json!({});
        let binder = Binder::new(&d);
        let run = |pick: Value| {
            let target = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}});
            let span = json!({"kind":"between","start":{"kind":"at_origin"},
                "end":{"kind":"to_geometry","value":{"target":target}}});
            extrude_selected(&span, &binder, |v| input_faces(v, "f", &states))
        };
        for pick in [
            json!({"target":{"kind":"native"},"resolved":[{"kind":"face","value":"input-face"}]}),
            json!({"target":{"kind":"native"},"resolved":[{"kind":"face","value":"final-only"}],"witness":{"surface":surface}}),
            json!({"target":{"kind":"native"},"witness":{"surface":surface}}),
        ] {
            let (row, _) = run(pick).unwrap();
            assert_eq!(
                row["side"]["termination"]["target"]["value"]["faces"],
                json!(["input-face"])
            );
        }
        let mut mismatch = surface.clone();
        mismatch["origin"]["z"] = json!(99);
        assert!(
            run(json!({"target":{"kind":"native"},"witness":{"surface":mismatch}}))
                .unwrap_err()
                .contains("does not match")
        );
        assert!(run(json!({"target":{"kind":"native"}}))
            .unwrap_err()
            .contains("no resolved input face or witness"));
    }
}

#[cfg(test)]
mod anchor_tests {
    use super::*;

    fn pinned(feature: &str) -> Value {
        json!({"kind":"pinned","value":{"kind":"after","value":{"kind":"feature","value":feature}}})
    }

    fn faces_at(at: Value, input_after: Option<&str>) -> Result<Value, String> {
        let mut state =
            json!({"id":"input","input_of":"f","faces":["input-face"],"face_geometry":[]});
        if let Some(previous) = input_after {
            state["input_after"] = json!(previous);
        }
        let selection = json!({"at":at,"picks":{"kind":"named","value":[
            {"target":{"kind":"native"},"resolved":[{"kind":"face","value":"input-face"}]}]}});
        input_faces(&selection, "f", &[state])
    }

    #[test]
    fn input_and_the_state_after_the_preceding_feature_are_accepted() {
        for (at, after) in [
            (json!({"kind":"input"}), Some("prev")),
            (json!({"kind":"input"}), None),
            (pinned("prev"), Some("prev")),
        ] {
            let faces = faces_at(at, after).unwrap();
            assert_eq!(faces["value"]["faces"], json!(["input-face"]));
        }
    }

    #[test]
    fn any_other_anchor_is_refused() {
        let refused = "its extent faces are not named input picks";
        for (at, after) in [
            (pinned("earlier"), Some("prev")),
            (pinned("prev"), None),
            (json!({"kind":"current"}), Some("prev")),
            (
                json!({"kind":"pinned","value":{"kind":"start","value":"prev"}}),
                Some("prev"),
            ),
            (
                json!({"kind":"pinned","value":{"kind":"after","value":{"kind":"container","value":"prev"}}}),
                Some("prev"),
            ),
        ] {
            assert_eq!(faces_at(at, after).unwrap_err(), refused);
        }
    }
}

#[cfg(test)]
mod native_reason_tests {
    use super::*;

    #[test]
    fn native_kinds_still_stop() {
        let design = json!({});
        let binder = Binder::new(&design);
        for label in ["synthetic_limit", "bad/label"] {
            let span = json!({"kind":"between","start":{"kind":"at_origin"},"end":{"kind":"native","value":label}});
            let reason = revolve(&span, &binder).unwrap_err();
            assert_eq!(
                reason,
                super::super::json::kind_reason(
                    "this native revolve limit is not supported yet",
                    Some(label)
                )
            );
        }
    }
}
