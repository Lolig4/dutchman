//! Spatial sketch rows, retaining solved host coordinates and ordered Include selections.
use super::json::{kind, payload, text, vector, xyz};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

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
    // The solved geometry is exact without any relation, so a form the neutral layer has no
    // definition for leaves that relation out and is counted for the report; only a row that
    // names geometry the sketch does not have stops the sketch.
    let mut constraints = Vec::new();
    let mut uncarried: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut total = 0usize;
    let stated = super::json::rows(design, "spatial_sketch_constraints")
        .filter(|r| text(r, "sketch") == Some(id))
        .enumerate();
    for (index, constraint) in stated {
        match constraint_row(constraint, id, &ids)? {
            Carried::Definition(constraint) => {
                total += 1;
                constraints.push(constraint);
            }
            Carried::Uncarried(why) => {
                total += 1;
                uncarried
                    .entry(why)
                    .or_default()
                    .push(constraint_label(index + 1, constraint));
            }
            Carried::Inactive => {}
        }
    }
    let notes: Vec<_> = entities.iter().filter(|e| unused(e)).filter(|e| e.get("construction").and_then(Value::as_bool).is_none()).filter_map(|e| text(e, "id")).map(|id| format!("spatial entity {id} has no stated construction state; carried as construction because no feature picks it")).collect();
    let mut row = json!({"id":id,"profiles":[],"construction_notes":notes});
    if !uncarried.is_empty() {
        let loss = constraint_loss(&uncarried, total);
        if let Some(fields) = row.as_object_mut() {
            fields.insert("constraint_loss".into(), json!(loss));
        }
    }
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

/// What became of one constraint row.
enum Carried {
    /// A neutral definition, as the writer reads it.
    Definition(Value),
    /// The source says the constraint is off: it states nothing and loses nothing.
    Inactive,
    /// A relation with no neutral definition, and the reason a report gives for leaving it out.
    Uncarried(String),
}

fn constraint_row(row: &Value, sketch: &str, entities: &BTreeSet<&str>) -> Result<Carried, String> {
    let id = text(row, "id").ok_or("a spatial constraint has no id")?;
    let relation = row
        .get("relation")
        .ok_or("a spatial constraint relation is missing")?;
    let family = kind(relation).ok_or("a spatial constraint family is missing")?;
    let body = payload(relation);
    // The form a report names this row by: a native relation by its source's own kind.
    let form = match family {
        "native" => match text(body, "kind") {
            Some(native) => format!("native \"{}\"", native.replace('"', "'")),
            None => "native".to_string(),
        },
        family => family.replace('_', " "),
    };
    let uncarried = |why: &str| Carried::Uncarried(format!("{form}: {why}"));
    let entity = |field| operand(body, field, &form, entities);
    let stated = |field| dimension(body, field);
    if family == "native" {
        // Its operands are the places it names, whatever its relation means.
        for place in body
            .get("operands")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter(|place| kind(place) == Some("entity"))
        {
            let id = payload(place)
                .as_str()
                .ok_or("a spatial constraint entity id is missing")?;
            if !entities.contains(id) {
                return Err(format!("spatial {form} operand {id} is missing"));
            }
        }
    }
    // A row can be left out whatever its relation says: its own options stand for meanings the
    // neutral layer has not established, and a constraint the source switched off states nothing.
    for field in ["native_options", "source_settings"] {
        if row
            .get(field)
            .is_some_and(|v| v.as_object().is_none_or(|m| !m.is_empty()))
        {
            return Ok(uncarried(match field {
                "native_options" => "its source options are not read",
                _ => "its source settings are not read",
            }));
        }
    }
    let active = match row.get("active") {
        None => None,
        Some(active) if kind(active) == Some("literal") && payload(active).is_boolean() => {
            Some(payload(active).clone())
        }
        Some(_) => return Ok(uncarried("its activity is not a stated on or off")),
    };
    if active == Some(Value::Bool(false)) {
        return Ok(Carried::Inactive);
    }
    let definition = match family {
        "length" => {
            let [entity] = body
                .get("of")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .ok_or("spatial length curves are missing")?
            else {
                return Ok(uncarried(
                    "the total length of several curves is not supported yet",
                ));
            };
            let entity = entity
                .as_str()
                .filter(|id| entities.contains(id))
                .ok_or("a spatial constraint entity is missing")?;
            let Some(parameter) = stated("value")? else {
                return Ok(uncarried(
                    "a dimension without a parameter is not supported yet",
                ));
            };
            json!({"kind":"line_length","entity":entity,"parameter":parameter})
        }
        "distance" => {
            // Aligned is the Euclidean distance between the points, which SolidCraft's wire
            // solver has; a distance along an axis is another relation.
            if body
                .get("along")
                .is_some_and(|along| kind(along) != Some("aligned"))
            {
                return Ok(uncarried("a distance along an axis is not supported yet"));
            }
            if body.get("doubled").is_some() {
                return Ok(uncarried(
                    "a distance measured across a centerline is not supported yet",
                ));
            }
            let (Some(first), Some(second)) = (entity("a")?, entity("b")?) else {
                return Ok(uncarried("its operands are not sketch entities"));
            };
            let Some(parameter) = stated("value")? else {
                return Ok(uncarried(
                    "a dimension without a parameter is not supported yet",
                ));
            };
            json!({"kind":"point_distance","first":first,"second":second,"parameter":parameter})
        }
        "midpoint" => {
            let (Some(point), Some(of)) = (entity("point")?, entity("of")?) else {
                return Ok(uncarried("its operands are not sketch entities"));
            };
            json!({"kind":"midpoint","point":point,"of":of})
        }
        "radial" => {
            let of = body
                .get("of")
                .and_then(Value::as_str)
                .ok_or("a spatial radial operand is missing")?;
            if !entities.contains(of) {
                return Err(format!("spatial {form} operand {of} is missing"));
            }
            let Some(measure) = text(body, "measure") else {
                return Ok(uncarried("its measure is not stated"));
            };
            if !matches!(measure, "radius" | "diameter") {
                return Ok(uncarried(
                    "an ellipse's major or minor radius is not supported yet",
                ));
            }
            let Some(parameter) = stated("value")? else {
                return Ok(uncarried(
                    "a dimension without a parameter is not supported yet",
                ));
            };
            json!({"kind":measure,"entity":of,"parameter":parameter})
        }
        "parallel" if body.pointer("/b/kind").and_then(Value::as_str) == Some("model") => {
            let Some(line) = entity("a")? else {
                return Ok(uncarried("its operands are not sketch entities"));
            };
            let Some(axis) = principal_axis(body)? else {
                return Ok(uncarried("its axis is not a principal axis of the design"));
            };
            json!({"kind":"parallel_to_direction","entity":line,"direction":xyz(axis)})
        }
        "coincident" | "parallel" | "perpendicular" | "collinear" | "tangent" => {
            if body.get("contact").is_some() {
                return Ok(uncarried("a stated contact point is not supported yet"));
            }
            let (Some(first), Some(second)) = (entity("a")?, entity("b")?) else {
                return Ok(uncarried("its operands are not sketch entities"));
            };
            json!({"kind":family,"first":first,"second":second})
        }
        _ => return Ok(uncarried("not supported yet")),
    };
    let mut out = json!({"id":id,"sketch":sketch,"definition":definition});
    if let Some(fields) = out.as_object_mut() {
        if let Some(name) = row.get("name") {
            fields.insert("name".into(), name.clone());
        }
        if let Some(active) = active {
            fields.insert("active".into(), active);
        }
    }
    Ok(Carried::Definition(out))
}

/// The sketch entity a relation's operand names, or `None` when it names something else: an axis
/// or host geometry, which this layer has no definition for. A relation that names an entity the
/// sketch does not have stops the sketch instead.
fn operand<'a>(
    body: &'a Value,
    field: &str,
    form: &str,
    entities: &BTreeSet<&str>,
) -> Result<Option<&'a str>, String> {
    let value = body
        .get(field)
        .ok_or_else(|| format!("spatial {form} operand {field} is missing"))?;
    if kind(value) != Some("entity") {
        return Ok(None);
    }
    let id = payload(value)
        .as_str()
        .ok_or("a spatial constraint entity id is missing")?;
    if !entities.contains(id) {
        return Err(format!("spatial {form} operand {id} is missing"));
    }
    Ok(Some(id))
}

/// The dimension a relation states, or `None` when no parameter holds it.
fn dimension<'a>(body: &'a Value, field: &str) -> Result<Option<&'a Value>, String> {
    let value = body.get(field).ok_or("a spatial dimension is missing")?;
    Ok(match kind(value) {
        Some("parameter") => Some(payload(value)),
        _ => None,
    })
}

/// The direction of the principal axis a `model` operand picks, when it picks one. Such an
/// operand names host geometry rather than a sketch entity, so it is not checked against them.
fn principal_axis(body: &Value) -> Result<Option<[f64; 3]>, String> {
    let selection = body
        .pointer("/b/value")
        .ok_or("its spatial axis is missing")?;
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
        || selection.as_object().is_none_or(|o| o.len() != 2)
        || selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
    {
        return Ok(None);
    }
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .ok_or("its spatial axis pick is missing")?;
    let [pick] = picks.as_slice() else {
        return Ok(None);
    };
    let target = pick
        .get("target")
        .ok_or("its spatial axis target is missing")?;
    if pick.as_object().is_none_or(|o| o.len() != 1)
        || kind(target) != Some("principal")
        || payload(target).get("container").is_some()
    {
        return Ok(None);
    }
    Ok(match text(payload(target), "entity") {
        Some("x_axis") => Some([1.0, 0.0, 0.0]),
        Some("y_axis") => Some([0.0, 1.0, 0.0]),
        Some("z_axis") => Some([0.0, 0.0, 1.0]),
        _ => None,
    })
}

/// Names a constraint for a person: its position among the sketch's constraints, then the
/// source's own name for it in double quotes when it has one.
fn constraint_label(position: usize, row: &Value) -> String {
    match text(row, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        Some(name) => format!("#{position} \"{}\"", name.replace('"', "'")),
        None => format!("#{position}"),
    }
}

/// How many dropped constraints a reason names before it says how many more there are.
const LISTED: usize = 8;

/// One message for a sketch: how many constraints it lost, of which kinds, and that the
/// geometry it keeps is the solved one.
fn constraint_loss(uncarried: &BTreeMap<String, Vec<String>>, total: usize) -> String {
    let count: usize = uncarried.values().map(Vec::len).sum();
    let kinds: Vec<String> = uncarried
        .iter()
        .map(|(why, labels)| {
            let shown = labels
                .iter()
                .take(LISTED)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let listed = match labels.len().saturating_sub(LISTED) {
                0 => shown,
                more => format!("{shown} and {more} more"),
            };
            match labels.len() {
                1 => format!("{why} [{listed}]"),
                n => format!("{why} ×{n} [{listed}]"),
            }
        })
        .collect();
    format!(
        "{count} of {total} constraints not carried ({}); its solved geometry is exact",
        kinds.join(", ")
    )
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
                    let bound = |i: usize| -> Result<f64, String> {
                        range
                            .get(i)
                            .and_then(Value::as_f64)
                            .filter(|t| t.is_finite())
                            .ok_or_else(|| "a spatial line bound is missing".to_owned())
                    };
                    let [from, to] = [bound(0)?, bound(1)?];
                    let at = |t: f64| {
                        xyz([
                            origin[0] + t * direction[0],
                            origin[1] + t * direction[1],
                            origin[2] + t * direction[2],
                        ])
                    };
                    // A piece picked inside the line is an interval of the parameter the
                    // carrier measures from its origin: the length along the line.
                    Ok(json!({"kind":"line","start":at(from),"end":at(to),
                        "range":[from,to]}))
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
