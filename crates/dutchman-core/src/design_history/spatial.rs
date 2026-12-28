//! Spatial sketch rows, retaining solved host coordinates and ordered Include selections.
use super::json::{kind, payload, text, vector, xyz};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) fn project(design: &Value, id: &str) -> Result<(Value, Vec<Value>, Vec<Value>), String> {
    let matches: Vec<_> = super::json::rows(design, "spatial_sketches")
        .filter(|r| text(r, "id") == Some(id))
        .collect();
    let [sketch] = matches.as_slice() else {
        return Err("spatial sketch identities are ambiguous or missing".into());
    };
    if sketch
        .get("profiles")
        .is_some_and(|v| v.as_array().is_none_or(|v| !v.is_empty()))
    {
        return Err("spatial region winding and frame are not supported yet".into());
    }
    let entities: Vec<_> = super::json::rows(design, "spatial_sketch_entities")
        .filter(|r| text(r, "sketch") == Some(id))
        .collect();
    if entities.len() > 100_000 {
        return Err("too many spatial entities".into());
    }
    let ids: BTreeSet<_> = entities.iter().filter_map(|r| text(r, "id")).collect();
    if ids.len() != entities.len() {
        return Err("spatial entity identities are ambiguous".into());
    }
    let mut references = BTreeSet::new();
    let mut unresolved = false;
    for feature in super::json::rows(design, "features") {
        collect_references(feature, &mut references, &mut unresolved);
    }
    for entity in super::json::rows(design, "spatial_sketch_entities") {
        for field in ["definition", "roles"] {
            if let Some(value) = entity.get(field) {
                collect_references(value, &mut references, &mut unresolved);
            }
        }
    }
    let unused = |e: &&Value| {
        !unresolved
            && !references.contains(id)
            && text(e, "id").is_some_and(|id| !references.contains(id))
    };
    let rows = entities
        .iter()
        .map(|e| entity_row(e, id, &ids, unused(e)))
        .collect::<Result<Vec<_>, _>>()?;
    let constraints = super::json::rows(design, "spatial_sketch_constraints")
        .filter(|r| text(r, "sketch") == Some(id))
        .map(|r| constraint_row(r, id, &ids))
        .collect::<Result<Vec<_>, _>>()?;
    let notes: Vec<_> = entities.iter().filter(|e| unused(e)).filter(|e| e.get("construction").and_then(Value::as_bool).is_none()).filter_map(|e| text(e, "id")).map(|id| format!("spatial entity {id} has no stated construction state; carried as construction because no feature picks it")).collect();
    let mut row = json!({"id":id,"profiles":[],"construction_notes":notes});
    if entities
        .iter()
        .any(|e| !unused(e) && e.get("construction").and_then(Value::as_bool).is_none())
    {
        if let Some(fields) = row.as_object_mut() {
            fields.insert("construction_stated".into(), json!(false));
        }
    }
    if let (Some(name), Some(o)) = (text(sketch, "name"), row.as_object_mut()) {
        o.insert("name".into(), json!(name));
    }
    Ok((row, rows, constraints))
}
// A conservative reference inventory: strings outside picks may count an entity
// as selected, but can never incorrectly establish that it is unused.
fn collect_references<'a>(
    value: &'a Value,
    references: &mut BTreeSet<&'a str>,
    unresolved: &mut bool,
) {
    match value {
        Value::String(value) => {
            references.insert(value);
        }
        Value::Array(values) => {
            for value in values {
                collect_references(value, references, unresolved);
            }
        }
        Value::Object(fields) => {
            if let Some(picks) = fields.get("picks") {
                let members = match kind(picks) {
                    Some("named") => payload(picks).as_array(),
                    Some("rule") => payload(picks).get("resolved").and_then(Value::as_array),
                    _ => None,
                };
                let complete = members.is_some_and(|members| {
                    members.iter().all(|pick| {
                        pick.get("target").is_some_and(|target| {
                            kind(target).is_some() && payload(target).is_string()
                        })
                    })
                });
                *unresolved |= !complete;
            }
            for value in fields.values() {
                collect_references(value, references, unresolved);
            }
        }
        _ => {}
    }
}

fn entity_row(
    entity: &Value,
    sketch: &str,
    entities: &BTreeSet<&str>,
    unused: bool,
) -> Result<Value, String> {
    let id = text(entity, "id").ok_or("a spatial entity has no id")?;
    let construction = entity
        .get("construction")
        .and_then(Value::as_bool)
        .unwrap_or(unused);
    let roles = entity
        .get("roles")
        .and_then(Value::as_array)
        .ok_or("spatial entity roles are missing")?;
    for role in roles {
        let target = text(role, "of").ok_or("a spatial role has no target")?;
        if !entities.contains(target) {
            return Err("a spatial role target is missing".into());
        }
        if !matches!(
            role.get("role").and_then(kind),
            Some("start" | "end" | "center")
        ) {
            return Err("this spatial entity role is not supported yet".into());
        }
    }
    let definition = entity
        .get("definition")
        .ok_or("a spatial entity has no definition")?;
    let mut row = json!({"id":id,"sketch":sketch,"construction":construction});
    let geometry = match kind(definition) {
        Some("free") => curve(payload(definition))?,
        Some("defined") => {
            let body = payload(definition);
            let form = body
                .get("form")
                .ok_or("a spatial defining form is missing")?;
            // An unread native curve still has an identity. Retain that row so
            // the sketch writer can report its omission and a sweep selecting it
            // can stop for that curve, without discarding the other solved curves.
            if kind(form) == Some("native") && body.get("solved").is_none_or(Value::is_null) {
                let native_kind = payload(form)
                    .as_str()
                    .ok_or("a spatial native curve kind is missing")?;
                if let Some(fields) = row.as_object_mut() {
                    fields.insert(
                        "geometry".into(),
                        json!({"kind":"native","native_kind":native_kind}),
                    );
                }
                return Ok(row);
            }
            if kind(form) != Some("derived")
                || payload(form).get("mode").and_then(kind) != Some("include")
            {
                return Err("this spatial defining form is not supported yet".into());
            }
            let source = payload(form)
                .get("source")
                .ok_or("spatial Include source instances are missing")?;
            ordered_selection(source)?;
            // The solved curve is already in the host sketch's coordinates. Applying
            // the occurrence transform again would place an Include twice.
            let solved = body
                .get("solved")
                .ok_or("spatial Include solved geometry is missing")?;
            if let Some(fields) = row.as_object_mut() {
                fields.insert("design_derivation".into(), payload(form).clone());
            }
            curve(solved)?
        }
        _ => {
            return Err(
                "spatial Include geometry and source instances are not supported yet".into(),
            )
        }
    };
    if let Some(fields) = row.as_object_mut() {
        fields.insert("geometry".into(), geometry);
        if !roles.is_empty() {
            fields.insert("design_roles".into(), json!(roles));
        }
    }
    Ok(row)
}

/// Validate the public wire contract before retaining the complete selection. In
/// particular, occurrence paths are part of identity: two instances of one edge
/// must not collapse to one pick. Rules without a cached result are incomplete.
fn ordered_selection(source: &Value) -> Result<(), String> {
    super::json::readable::<cadmpeg_ir::design::selection::OrderedSelection>(source)
        .map_err(|e| format!("spatial Include source instances cannot be read: {e}"))?;
    let picks = source
        .get("picks")
        .ok_or("spatial Include picks are missing")?;
    let members = match kind(picks) {
        Some("named") => payload(picks).as_array(),
        Some("rule") => payload(picks).get("resolved").and_then(Value::as_array),
        _ => None,
    }
    .filter(|members| !members.is_empty())
    .ok_or("spatial Include source instances are unresolved")?;
    if members
        .iter()
        .any(|pick| pick.get("target").and_then(kind) == Some("sketch_region"))
    {
        return Err("spatial region winding and frame are not supported yet".into());
    }
    Ok(())
}

fn constraint_row(row: &Value, sketch: &str, entities: &BTreeSet<&str>) -> Result<Value, String> {
    let id = text(row, "id").ok_or("a spatial constraint has no id")?;
    for field in ["native_options", "source_settings"] {
        if row
            .get(field)
            .is_some_and(|v| v.as_object().is_none_or(|m| !m.is_empty()))
        {
            return Err(format!("spatial constraint {field} are not supported yet"));
        }
    }
    let relation = row
        .get("relation")
        .ok_or("a spatial constraint relation is missing")?;
    let family = kind(relation).ok_or("a spatial constraint family is missing")?;
    let body = payload(relation);
    let operand = |field| -> Result<&str, String> {
        let value = body
            .get(field)
            .ok_or_else(|| format!("spatial {family} operand {field} is missing"))?;
        if kind(value) != Some("entity") {
            return Err(format!("spatial {family} operand is not supported yet"));
        }
        let id = payload(value)
            .as_str()
            .ok_or("a spatial constraint entity id is missing")?;
        if !entities.contains(id) {
            return Err(format!("spatial {family} operand {id} is missing"));
        }
        Ok(id)
    };
    if body.get("contact").is_some() {
        return Err("spatial constraint contact operands are not supported yet".into());
    }
    let definition = match family {
        "length" => {
            let [entity] = body
                .get("of")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .ok_or("spatial length curves are missing")?
            else {
                return Err("spatial length of several curves is not supported yet".into());
            };
            let entity = entity
                .as_str()
                .filter(|id| entities.contains(id))
                .ok_or("a spatial constraint entity is missing")?;
            let dimension = body.get("value").ok_or("a spatial dimension is missing")?;
            if kind(dimension) != Some("parameter") {
                return Err("spatial length without a parameter is not supported yet".into());
            }
            json!({"kind":"line_length","entity":entity,"parameter":payload(dimension)})
        }
        "distance" => {
            if body.get("along").is_some() || body.get("doubled").is_some() {
                return Err("directed spatial distances are not supported yet".into());
            }
            let dimension = body.get("value").ok_or("a spatial dimension is missing")?;
            if kind(dimension) != Some("parameter") {
                return Err("spatial distance without a parameter is not supported yet".into());
            }
            json!({"kind":"point_distance","first":operand("a")?,"second":operand("b")?,"parameter":payload(dimension)})
        }
        "parallel" if body.pointer("/b/kind").and_then(Value::as_str) == Some("model") => {
            let selection = body
                .pointer("/b/value")
                .ok_or("its spatial axis is missing")?;
            if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
                || selection.as_object().is_none_or(|o| o.len() != 2)
                || selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
            {
                return Err("its spatial axis is not an input principal axis".into());
            }
            let picks = selection
                .pointer("/picks/value")
                .and_then(Value::as_array)
                .ok_or("its spatial axis pick is missing")?;
            let [pick] = picks.as_slice() else {
                return Err("its spatial axis pick is ambiguous".into());
            };
            let target = pick
                .get("target")
                .ok_or("its spatial axis target is missing")?;
            if pick.as_object().is_none_or(|o| o.len() != 1)
                || kind(target) != Some("principal")
                || payload(target).get("container").is_some()
            {
                return Err("its spatial axis is not a definition principal axis".into());
            }
            let direction = match text(payload(target), "entity") {
                Some("x_axis") => [1.0, 0.0, 0.0],
                Some("y_axis") => [0.0, 1.0, 0.0],
                Some("z_axis") => [0.0, 0.0, 1.0],
                _ => return Err("its spatial principal pick is not an axis".into()),
            };
            json!({"kind":"parallel_to_direction","entity":operand("a")?,"direction":xyz(direction)})
        }
        "coincident" | "parallel" | "perpendicular" | "collinear" | "tangent" => {
            json!({"kind":family,"first":operand("a")?,"second":operand("b")?})
        }
        _ => {
            return Err(format!(
                "spatial {family} constraints are not supported yet"
            ))
        }
    };
    let mut out = json!({"id":id,"sketch":sketch,"definition":definition});
    if let Some(fields) = out.as_object_mut() {
        if let Some(name) = row.get("name") {
            fields.insert("name".into(), name.clone());
        }
        if let Some(active) = row.get("active") {
            if kind(active) != Some("literal") || !payload(active).is_boolean() {
                return Err("spatial constraint activity is not supported yet".into());
            }
            fields.insert("active".into(), payload(active).clone());
        }
    }
    Ok(out)
}

fn point(body: &Value, field: &str) -> Result<Value, String> {
    body.get(field)
        .and_then(vector)
        .filter(|p| p.iter().all(|v| v.is_finite()))
        .map(xyz)
        .ok_or_else(|| format!("a spatial curve's {field} is missing"))
}

fn scalar(body: &Value, field: &str) -> Result<f64, String> {
    body.get(field)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("a spatial curve's {field} is missing"))
}

fn curve(curve: &Value) -> Result<Value, String> {
    let body = payload(curve);
    match kind(curve) {
        Some("point") => vector(body)
            .map(xyz)
            .map(|position| json!({"kind":"point","position":position}))
            .ok_or_else(|| "a spatial point is missing".into()),
        Some("line") => {
            Ok(json!({"kind":"line","start":point(body,"start")?,"end":point(body,"end")?}))
        }
        Some("circle") => Ok(json!({"kind":"circle","center":point(body,"center")?,
            "normal":point(body,"normal")?,"radius":scalar(body,"radius")?})),
        Some("bounded") => {
            let carrier = body.get("carrier").ok_or("a spatial carrier is missing")?;
            let range = body.get("range").and_then(Value::as_array);
            match kind(carrier) {
                Some("line") => {
                    let origin = carrier
                        .get("origin")
                        .and_then(vector)
                        .ok_or("a spatial line origin is missing")?;
                    let direction = carrier
                        .get("direction")
                        .and_then(vector)
                        .ok_or("a spatial line direction is missing")?;
                    let range = range.ok_or("a spatial line interval is missing")?;
                    let at = |i| -> Result<Value, String> {
                        let t = range
                            .get(i)
                            .and_then(Value::as_f64)
                            .ok_or("a spatial line bound is missing")?;
                        Ok(xyz([
                            origin[0] + t * direction[0],
                            origin[1] + t * direction[1],
                            origin[2] + t * direction[2],
                        ]))
                    };
                    Ok(json!({"kind":"line","start":at(0)?,"end":at(1)?}))
                }
                Some("circle") => {
                    let mut row = json!({"kind":"circle","center":point(carrier,"center")?,"normal":point(carrier,"axis")?,"radius":scalar(carrier,"radius")?,
                        "reference_direction":point(carrier,"ref_direction")?});
                    if let Some(range) = range {
                        let start = range
                            .first()
                            .cloned()
                            .ok_or("a spatial arc start is missing")?;
                        let end = range
                            .get(1)
                            .cloned()
                            .ok_or("a spatial arc end is missing")?;
                        row = json!({"kind":"arc","center":point(carrier,"center")?,"normal":point(carrier,"axis")?,"radius":scalar(carrier,"radius")?,
                            "reference_direction":point(carrier,"ref_direction")?,"start_angle":start,"end_angle":end});
                    }
                    Ok(row)
                }
                Some("ellipse") if carrier.get("center").is_some() => {
                    let bounds = match range.map(Vec::as_slice) {
                        None => [0.0, std::f64::consts::TAU],
                        Some([start, end]) => [start, end]
                            .map(|v| v.as_f64().filter(|v| v.is_finite()))
                            .into_iter()
                            .collect::<Option<Vec<_>>>()
                            .and_then(|v| v.try_into().ok())
                            .ok_or("a spatial elliptical arc bound is missing")?,
                        Some(_) => return Err("a spatial elliptical arc bound is missing".into()),
                    };
                    Ok(json!({"kind":"nurbs","curve":ellipse(carrier, bounds)?}))
                }
                Some("nurbs") if range.is_none() => {
                    let mut curve = carrier.clone();
                    if let Some(fields) = curve.as_object_mut() {
                        fields.remove("kind");
                    }
                    Ok(json!({"kind":"nurbs","curve":curve}))
                }
                _ => Err(format!(
                    "a spatial {} curve with {} interval is not supported yet",
                    kind(carrier).unwrap_or("unstated"),
                    if range.is_some() {
                        "a bounded"
                    } else {
                        "an unstated"
                    }
                )),
            }
        }
        // Other families require their full frame and parameterization, never samples.
        Some(family) => Err(format!("spatial {family} geometry is not supported yet")),
        None => Err("a spatial curve has no kind".into()),
    }
}

/// The part of an ellipse from one parameter to another as the rational curve that is exactly
/// it: no curve of a 3D sketch's own is an elliptical arc.
fn ellipse(carrier: &Value, [start, end]: [f64; 2]) -> Result<Value, String> {
    let read = |field: &str| {
        carrier
            .get(field)
            .and_then(vector)
            .filter(|p| p.iter().all(|v| v.is_finite()))
            .ok_or_else(|| format!("a spatial ellipse's {field} is missing"))
    };
    let (center, [a, b, c], major) = (read("center")?, read("axis")?, read("major_direction")?);
    let [x, y, z] = major;
    let minor = [b * z - c * y, c * x - a * z, a * y - b * x];
    let radii = [
        scalar(carrier, "major_radius")?,
        scalar(carrier, "minor_radius")?,
    ];
    let unit = |v: [f64; 3]| (v.iter().map(|n| n * n).sum::<f64>() - 1.0).abs() <= 1e-9;
    if !unit([a, b, c]) || !unit(major) || !unit(minor) || radii.iter().any(|r| *r <= 0.0) {
        return Err("a spatial ellipse's frame or radii are malformed".into());
    }
    let sweep = end - start;
    if sweep <= 0.0 || sweep > std::f64::consts::TAU + 1e-9 {
        return Err("a spatial elliptical arc's bounds are malformed".into());
    }
    // One quadratic piece spans at most a quarter turn; its middle pole stands where the
    // tangents of its ends meet.
    let pieces = [1u32, 2, 3]
        .into_iter()
        .find(|n| sweep <= f64::from(*n) * (std::f64::consts::FRAC_PI_2 + 1e-9))
        .unwrap_or(4);
    let half = sweep / f64::from(2 * pieces);
    let weight = half.cos();
    let pole = |step: u32| {
        let weight = if step % 2 == 1 { weight } else { 1.0 };
        let (sin, cos) = (start + half * f64::from(step)).sin_cos();
        let [along, across] = [cos / weight, sin / weight];
        let mut at = center;
        for ((at, u), v) in at.iter_mut().zip(major).zip(minor) {
            *at += radii[0] * along * u + radii[1] * across * v;
        }
        json!({"point":xyz(at),"weight":weight})
    };
    let mut knots = vec![start];
    for piece in 0..=pieces {
        let at = if piece == pieces {
            end
        } else {
            start + 2.0 * half * f64::from(piece)
        };
        knots.extend([at, at]);
    }
    knots.push(end);
    let points: Vec<_> = (0..=2 * pieces).map(pole).collect();
    Ok(
        json!({"degree":2,"knots":knots,"poles":{"kind":"rational","points":points},
        "periodic":false}),
    )
}

#[cfg(test)]
mod tests;
