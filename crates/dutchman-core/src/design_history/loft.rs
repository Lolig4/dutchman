//! Design operands projected for the existing history mapper.
use super::json::{at_input, kind, literal, payload, text};
use super::{parameters::Binder, sketch::Sketches, Plan};
use serde_json::{json, Value};
use std::collections::BTreeMap;
pub(super) fn project(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    _sketches: &Sketches<'_>,
    _binder: &Binder<'_>,
) -> Result<(Value, Vec<String>), String> {
    super::json::readable_operation::<cadmpeg_ir::design::ops::swept::Loft>(operation)
        .map_err(|e| format!("the loft is not completely readable: {e}"))?;
    let sketches_rows: Vec<Value> = super::json::rows(&plan.design, "sketches")
        .chain(super::json::rows(&plan.design, "spatial_sketches"))
        .cloned()
        .collect();
    let entity_rows: Vec<Value> = super::json::rows(&plan.design, "sketch_entities")
        .chain(super::json::rows(&plan.design, "spatial_sketch_entities"))
        .cloned()
        .collect();
    let sketches = index(&sketches_rows)?;
    let entities = index(&entity_rows)?;
    let positions = plan
        .positions
        .iter()
        .map(|(k, v)| (k.as_str(), *v))
        .collect();
    let faces = |selection: &Value| super::body::historical(Some(selection), feature, plan);
    let profile = |selection: &Value| {
        let (sketch, _) = super::ops::profile(Some(selection), feature, plan, _sketches)?;
        let selection = _sketches.profile_selection(selection, sketch)?;
        Ok(_sketches.selected(&selection, sketch))
    };
    let selections = Selections {
        profile: &profile,
        faces: &faces,
        projected: _sketches,
        sketches: &sketches,
        entities: &entities,
        positions: &positions,
        consumer: *plan
            .positions
            .get(feature)
            .ok_or("a loft has no timeline position")?,
        input_after: plan.input_after(feature),
    };
    let row = normalize(operation, &selections, feature, plan)?;
    let dependencies = super::sweep::dependencies(&row, feature, plan, _sketches)?;
    Ok((json!({"kind":"loft","value":row}), dependencies))
}
/// The bodies a solid loft is limited to, proven against the input state of `feature`.
fn target_bodies(
    targets: &Value,
    output: &Value,
    feature: &str,
    plan: &Plan,
) -> Result<Value, String> {
    let refusal = || "named loft combination targets are not supported yet".to_owned();
    let mut selection = targets.clone();
    let fields = selection.as_object_mut().ok_or_else(refusal)?;
    if output.get("body").and_then(kind) != Some("solid")
        || fields.remove("kind") != Some(json!("selected"))
        || targets.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
    {
        return Err(refusal());
    }
    let bodies = super::body::input_bodies(&selection, feature, plan)?;
    Ok(json!({"kind":"bodies","value":bodies}))
}
fn index(rows: &[Value]) -> Result<BTreeMap<&str, &Value>, String> {
    let mut out = BTreeMap::new();
    for row in rows {
        let id = text(row, "id").ok_or("a loft operand has no identity")?;
        if out.insert(id, row).is_some() {
            return Err("loft operand identities are ambiguous".into());
        }
    }
    Ok(out)
}

struct Selections<'a> {
    /// Reuses the extrude reader's sketch, boundary, and timeline proofs.
    profile: &'a dyn Fn(&Value) -> Result<Value, String>,
    /// Proves a face section's picks against the loft's input topology.
    faces: &'a dyn Fn(&Value) -> Result<Value, String>,
    projected: &'a Sketches<'a>,
    sketches: &'a BTreeMap<&'a str, &'a Value>,
    entities: &'a BTreeMap<&'a str, &'a Value>,
    positions: &'a BTreeMap<&'a str, usize>,
    consumer: usize,
    /// The feature the consumer's stored input state follows.
    input_after: Option<&'a str>,
}

impl Selections<'_> {
    fn sketch(&self, id: &str) -> Result<(), String> {
        let row = self
            .sketches
            .get(id)
            .ok_or("a loft section or path sketch is missing")?;
        let owner = text(row, "owner").ok_or("a loft sketch owner is missing")?;
        let producer = self
            .positions
            .get(owner)
            .ok_or("a loft sketch belongs to another scope")?;
        if *producer >= self.consumer {
            return Err("a loft input sketch is not available before the loft".into());
        }
        Ok(())
    }

    fn selection(&self, selection: &Value, path: bool) -> Result<Value, String> {
        if path
            && selection
                .get("native")
                .and_then(Value::as_array)
                .is_some_and(|names| {
                    names
                        .iter()
                        .any(|name| name.as_str() == Some("topological-edge rail"))
                })
        {
            return Err("a guide rail of topological edges is not mapped yet".into());
        }
        if !selection
            .get("at")
            .is_some_and(|at| at_input(at, self.input_after))
        {
            return Err("a loft section or path is not selected in its input state".into());
        }
        let picks = selection
            .get("picks")
            .ok_or("a loft selection has no picks")?;
        match kind(picks) {
            Some("named") => {}
            Some("unread") => {
                return Err(
                    "a loft section or path has unread picks; its profile identity is not stated"
                        .into(),
                )
            }
            Some("rule") => {
                return Err("loft section or path selection rules are not supported yet".into())
            }
            _ => return Err("a loft section or path has no stated pick kind".into()),
        }
        if selection.get("native").is_some() {
            return Err("a loft section or path has a native selection record whose profile meaning is not supported yet".into());
        }
        let picks = payload(picks)
            .as_array()
            .filter(|p| !p.is_empty())
            .ok_or("a loft selection is empty")?;
        if !path && picks.iter().any(|pick| pick.get("resolved").is_some()) {
            // A face section keeps its input membership proof; the replay proves the face.
            let held = json!({"at": selection.get("at"), "picks": selection.get("picks")});
            let mut row = (self.faces)(&held)?;
            row.as_object_mut()
                .ok_or("a loft face section cannot be formed")?
                .insert("kind".into(), json!("historical_faces"));
            return Ok(row);
        }
        // A sketch plus named native regions is the same profile operand used by
        // extrude. Do not infer a sketch from a native name alone.
        if !path
            && picks.len() > 1
            && picks
                .iter()
                .any(|pick| pick.get("target").and_then(kind) == Some("native"))
        {
            return (self.profile)(selection);
        }
        let mut sketch = None;
        let mut curves = Vec::new();
        for pick in picks {
            if pick.as_object().is_none_or(|p| p.len() != 1) {
                return Err("loft selection contexts are not supported yet".into());
            }
            let target = pick.get("target").ok_or("a loft pick has no target")?;
            if !path && kind(target) == Some("sketch_loop_region") {
                return (self.profile)(selection);
            }
            if !path && kind(target) == Some("sketch_region") {
                let owner = text(payload(target), "sketch").ok_or("a loft region has no sketch")?;
                self.sketch(owner)?;
                if picks.iter().any(|p| {
                    p.pointer("/target/value/region/holes")
                        .and_then(Value::as_array)
                        .is_none_or(|holes| !holes.is_empty())
                }) {
                    return Err("loft regions with holes are not supported yet".into());
                }
                if picks.iter().any(|p| {
                    p.pointer("/target/kind").and_then(Value::as_str) != Some("sketch_region")
                        || p.pointer("/target/value/sketch").and_then(Value::as_str) != Some(owner)
                }) {
                    return Err("a loft section crosses sketches or mixes selection kinds".into());
                }
                let selected = self.projected.selected(selection, owner);
                // One stated boundary can turn out to be an outline with holes in it.
                if selected
                    .pointer("/value/regions")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.get("holes").or_else(|| r.get("hole_boundaries")))
                    .any(|holes| holes.as_array().is_some_and(|holes| !holes.is_empty()))
                {
                    return Err("loft regions with holes are not supported yet".into());
                }
                return Ok(super::sketch::whole_loops_as_profiles(selected));
            }
            if !path && kind(target) == Some("native") && picks.len() == 1 {
                return Ok(json!({"kind":"native","value":"design native section"}));
            }
            if !matches!(kind(target), Some("sketch" | "sketch_entity")) {
                return Err(format!(
                    "a loft section or path pick of kind {} is not supported yet; it does not identify one sketch profile",
                    kind(target).unwrap_or("unstated")
                ));
            }
            let id = payload(target)
                .as_str()
                .ok_or("a loft target has no identity")?;
            if kind(target) == Some("sketch") {
                if picks.len() != 1 {
                    return Err("several loft sketch picks do not identify one profile".into());
                }
                self.sketch(id)?;
                return Ok(json!({"kind":"sketch","value":id}));
            }
            let entity = self
                .entities
                .get(id)
                .ok_or("a loft path entity is missing")?;
            let owner = text(entity, "sketch").ok_or("a loft path entity has no sketch")?;
            self.sketch(owner)?;
            if sketch.is_some_and(|s| s != owner) {
                return Err("a loft path crosses sketches".into());
            }
            sketch = Some(owner);
            curves.push(id);
        }
        if !path {
            let owner = sketch.ok_or("a loft section has no sketch")?;
            return Ok(
                json!({"kind":"sketch_entities","value":{"sketch":owner,"entities":curves}}),
            );
        }
        Ok(json!({"kind":"sketch_curves","value":{"sketch":sketch,"curves":curves}}))
    }
}

fn absent(value: &Value, keys: &[&str]) -> Result<(), String> {
    if keys.iter().any(|k| value.get(k).is_some()) {
        return Err("these loft shape or section controls are not supported yet".into());
    }
    Ok(())
}

/// Refuses a section of a loft whose surface has to leave it in a stated way. `plain` is the kind
/// that asks for nothing, which a source may also leave unstated.
fn plain_end(section: &Value, plain: &str) -> Result<(), String> {
    let Some(condition) = section.get("condition") else {
        return Ok(());
    };
    match kind(condition) {
        Some(stated) if stated == plain && payload(condition).get("support").is_none() => Ok(()),
        Some(stated @ ("tangent" | "curvature" | "normal_to_profile" | "tangent_to_plane")) => {
            Err(format!(
                "a loft section with the condition \"{}\" is not supported yet",
                stated.replace('_', " ")
            ))
        }
        _ => absent(section, &["condition"]),
    }
}

fn normalize(
    value: &Value,
    selections: &Selections<'_>,
    feature: &str,
    plan: &Plan,
) -> Result<Value, String> {
    for key in ["native_options", "source_settings"] {
        if value.get(key).and_then(Value::as_object).is_none() {
            return Err("loft native options are not supported yet".into());
        }
    }
    if value
        .get("cross")
        .and_then(Value::as_array)
        .is_none_or(|v| !v.is_empty())
    {
        return Err("cross loft sections are not supported yet".into());
    }
    absent(value, &["correspondence"])?;
    let mut sections = Vec::new();
    let point = |p: &Value| -> Result<Value, String> {
        plain_end(p, "sharp")?;
        let p = p.get("point").ok_or("a loft point is missing")?;
        if p.get("resolved_in")
            .and_then(Value::as_object)
            .is_none_or(|m| !m.is_empty())
        {
            return Err("loft point configurations are not supported yet".into());
        }
        // A point the source names without a position is refused by the writer by name.
        let Some(position) = p.get("resolved") else {
            return Ok(json!({"kind":"point","value":{"kind":"native_point",
                "value":"unresolved design point"}}));
        };
        let v =
            super::json::vector(position).ok_or("a loft point section has no resolved position")?;
        Ok(json!({"kind":"point","value":{"kind":"point","value":super::json::xyz(v)}}))
    };
    if let Some(start) = value.get("start") {
        sections.push(point(start)?);
    }
    for section in value
        .get("sections")
        .and_then(Value::as_array)
        .ok_or("loft sections are missing")?
    {
        absent(section, &["flip", "seam", "trim_support", "spine_point"])?;
        plain_end(section, "free")?;
        let form = section
            .get("form")
            .ok_or("a loft section form is missing")?;
        if kind(form) != Some("profile") {
            return Err("placed loft sections are not supported yet".into());
        }
        sections.push(json!({"kind":"profile","value":selections.selection(form, false)?}));
    }
    if let Some(end) = value.get("end") {
        sections.push(point(end)?);
    }
    let mut out = json!({"sections":sections});
    if let Some(options) = value
        .get("native_options")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())
    {
        let names = json!(options.keys().collect::<Vec<_>>());
        out.as_object_mut()
            .ok_or("a loft row cannot be formed")?
            .insert("native_option_names".into(), names);
    }
    if value
        .get("source_settings")
        .and_then(Value::as_object)
        .is_some_and(|m| !m.is_empty())
    {
        return Err("loft native options are not supported yet".into());
    }
    let object = out.as_object_mut().ok_or("a loft row cannot be formed")?;
    let shape = value
        .get("shape")
        .ok_or("loft shape controls are missing")?;
    absent(
        shape,
        &["style", "rebuild", "relimit", "smoothing", "section_law"],
    )?;
    for key in ["closed", "ruled", "max_degree"] {
        if let Some(d) = shape.get(key) {
            object.insert(
                key.into(),
                literal(d)
                    .ok_or("a loft shape control is unresolved")?
                    .clone(),
            );
        }
    }
    let output = value.get("output").ok_or("loft output is missing")?;
    // Surface features write no Boolean operation; keep their existing target refusal.
    let output = if output.get("body").and_then(kind) == Some("solid") {
        super::ops::unscoped_output(output, feature, plan).unwrap_or_else(|_| output.clone())
    } else {
        output.clone()
    };
    object.insert(
        "solid".into(),
        match output.get("body").and_then(kind) {
            Some("solid") => json!(true),
            Some("sheet") => json!(false),
            _ => return Err("the loft output form is unresolved".into()),
        },
    );
    let boolean = output.get("boolean");
    let op = match boolean.and_then(kind) {
        Some("new_body") => "new_body",
        Some("apply") => {
            let b = boolean.ok_or("loft combination is missing")?;
            if let Some(targets) = b.get("targets") {
                object.insert(
                    "targets".into(),
                    target_bodies(targets, &output, feature, plan)?,
                );
            }
            b.get("op")
                .and_then(kind)
                .filter(|op| matches!(*op, "join" | "cut" | "intersect"))
                .unwrap_or("unresolved")
        }
        _ => "unresolved",
    };
    object.insert("op".into(), json!(op));
    let guides = value
        .get("guides")
        .and_then(Value::as_array)
        .ok_or("loft guides are missing")?;
    let mut rails = Vec::new();
    for guide in guides {
        absent(guide, &["tangency", "influence"])?;
        rails.push(selections.selection(guide.get("path").ok_or("a loft path is missing")?, true)?);
    }
    if value.get("spine").is_some() {
        return Err("lofts along a centerline are not mapped yet".into());
    }
    if !rails.is_empty() {
        object.insert("guidance".into(), json!({"kind":"guides","value":rails}));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
