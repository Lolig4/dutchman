//! Design operands projected for the existing history mapper.
use super::json::{kind, number, payload, text, vector, xyz};
use super::{parameters::Binder, sketch::Sketches, Plan};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
pub(super) fn project(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    _sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Result<(Value, Vec<String>), String> {
    super::json::readable_operation::<cadmpeg_ir::design::ops::swept::Sweep>(operation)
        .map_err(|e| format!("the sweep is not completely readable: {e}"))?;
    native_options(operation)?;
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
    let selections = Selections {
        sketches: &sketches,
        entities: &entities,
        positions: &positions,
        consumer: feature,
        topologies: &plan.input_topologies,
    };
    // Use the same profile projection as extrude and revolve: a section can name
    // regions (including trimmed boundaries), not only a whole sketch.
    let mut normalized = operation.clone();
    for key in ["controls", "extent", "guides"] {
        if let Some(field) = normalized.get_mut(key) {
            bind(field, binder)?;
        }
    }
    let section = if operation.get("section").and_then(kind) == Some("profile")
        && operation
            .pointer("/section/picks/kind")
            .and_then(Value::as_str)
            == Some("named")
        // Curves of a 3D sketch bound their regions by themselves; `normalize` reads them.
        && !operation
            .get("section")
            .is_some_and(super::spatial_pieces::names_curves)
    {
        // The kind of the section is not part of its selection.
        let mut selection = operation.get("section").cloned().unwrap_or_default();
        if let Some(fields) = selection.as_object_mut() {
            fields.remove("kind");
        }
        let (mut selected, _) =
            super::ops::swept_profile(Some(&selection), feature, plan, _sketches, true)?;
        if kind(&selected) == Some("historical") {
            // Faces keep their input membership proof; the replay proves them.
            if let Some(row) = selected.as_object_mut() {
                row.insert("kind".into(), json!("historical_faces"));
            }
        }
        if let Some(map) = normalized.as_object_mut() {
            map.insert("section".into(), json!({"kind":"generated"}));
        }
        Some(json!({"kind":"profile","value":{"kind":"planar","value":selected}}))
    } else {
        None
    };
    let mut row = normalize(&normalized, &selections, plan)?;
    if let Some(section) = section {
        if let Some(shape) = row.get_mut("shape").and_then(Value::as_object_mut) {
            shape.insert("section".into(), section);
        }
    }
    let mut dependencies = super::sweep::dependencies(&row, feature, plan, _sketches)?;
    // Normalizing a generated edge pick to its resolved historical edge must
    // not discard the sketch producer explicitly named by the source pick.
    let stated = plan
        .features
        .get(feature)
        .and_then(|row| row.pointer("/definition/operation/value"))
        .unwrap_or(operation);
    for pick in stated
        .pointer("/path/picks/value")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if pick.pointer("/target/kind").and_then(Value::as_str) != Some("entity")
            || pick.pointer("/target/value/kind").and_then(Value::as_str) != Some("generated")
            || pick
                .pointer("/target/value/value/kind")
                .and_then(Value::as_str)
                != Some("edge")
        {
            continue;
        }
        let Some(owner) = pick
            .pointer("/target/value/value/feature")
            .and_then(Value::as_str)
        else {
            continue;
        };
        if plan
            .positions
            .get(owner)
            .zip(plan.positions.get(feature))
            .is_none_or(|(producer, consumer)| producer >= consumer)
        {
            return Err("its input edge producer is not available at input".into());
        }
        if let Some(sketch) = plan
            .features
            .get(owner)
            .filter(|feature| {
                feature
                    .pointer("/definition/operation/kind")
                    .and_then(Value::as_str)
                    == Some("sketch")
            })
            .and_then(|feature| feature.pointer("/definition/operation/value"))
            .and_then(Value::as_str)
        {
            _sketches.build(sketch)?;
            dependencies.push(owner.to_owned());
        }
    }
    dependencies.sort();
    dependencies.dedup();
    Ok((
        json!({"kind":"sweep","value":row.get("kind").map_or_else(|| row.clone(), |_| { let mut r = row.clone(); if let Some(o) = r.as_object_mut() { o.remove("kind"); } r })}),
        dependencies,
    ))
}

/// Puts the value of the parameter it binds in the place of each bound dimension.
fn bind(value: &mut Value, binder: &Binder<'_>) -> Result<(), String> {
    if matches!(kind(value), Some("parameter" | "negated")) {
        *value = json!({"kind": "literal", "value": binder.number(value)?});
        return Ok(());
    }
    match value {
        Value::Object(fields) => fields.values_mut().try_for_each(|v| bind(v, binder)),
        Value::Array(rows) => rows.iter_mut().try_for_each(|v| bind(v, binder)),
        _ => Ok(()),
    }
}

fn index(rows: &[Value]) -> Result<BTreeMap<&str, &Value>, String> {
    let mut out = BTreeMap::new();
    for row in rows {
        let id = text(row, "id").ok_or("a sweep operand has no id")?;
        if out.insert(id, row).is_some() {
            return Err("sweep operand identities are ambiguous".into());
        }
    }
    Ok(out)
}

struct Selections<'a> {
    sketches: &'a BTreeMap<&'a str, &'a Value>,
    entities: &'a BTreeMap<&'a str, &'a Value>,
    positions: &'a BTreeMap<&'a str, usize>,
    consumer: &'a str,
    /// The input states of the design's features, for a path picked among input edges.
    topologies: &'a [Value],
}

/// The most input edges one path names, and the most input states searched for it.
const MAX_EDGES: usize = 256;
const MAX_STATES: usize = 10_000;

impl Selections<'_> {
    /// A path of whole named edges of the sweep's own input state, as the history row states
    /// it: the state and the edges, resolved against nothing else.
    fn input_edges(&self, picks: &[Value]) -> Result<Value, String> {
        if picks.len() > MAX_EDGES {
            return Err("its path names more input edges than are projected".to_owned());
        }
        let mut edges = Vec::new();
        for pick in picks {
            let target = pick.get("target").unwrap_or(&Value::Null);
            let edge = if kind(target) == Some("edge")
                && pick.as_object().is_some_and(|p| {
                    p.len() == 1 || (p.len() == 2 && p.get("resolved") == Some(&json!([target])))
                }) {
                payload(target)
                    .as_str()
                    .ok_or("its input edge name is missing")?
            } else if (kind(target) == Some("native")
                || (kind(target) == Some("entity")
                    && target.pointer("/value/kind").and_then(Value::as_str) == Some("generated")
                    && target.pointer("/value/value/kind").and_then(Value::as_str) == Some("edge")))
                && pick.as_object().is_some_and(|p| {
                    p.keys()
                        .all(|key| matches!(key.as_str(), "target" | "resolved" | "native"))
                        && (p.get("native").is_none()
                            || (kind(target) == Some("native")
                                && super::json::native_pick_text(pick).is_some()))
                })
            {
                let resolved = pick
                    .get("resolved")
                    .and_then(Value::as_array)
                    .filter(|rows| rows.len() == 1)
                    .and_then(|rows| rows.first())
                    .ok_or("its input edge is not uniquely resolved")?;
                if kind(resolved) != Some("edge") {
                    return Err("its input edge is not resolved to an edge".to_owned());
                }
                payload(resolved)
                    .as_str()
                    .ok_or("its input edge name is missing")?
            } else {
                return Err("its path is not whole named edges of the input state".to_owned());
            };
            edges.push(edge);
        }
        if self.topologies.len() > MAX_STATES {
            return Err("its input topology exceeds the resolution limit".to_owned());
        }
        let mut states = self
            .topologies
            .iter()
            .filter(|state| state.get("input_of").and_then(Value::as_str) == Some(self.consumer));
        let state = states
            .next()
            .ok_or("its resolved historical input topology is missing")?;
        if states.next().is_some() {
            return Err("its historical input topology is ambiguous".to_owned());
        }
        let members = state
            .get("edges")
            .and_then(Value::as_array)
            .ok_or("its input edges are missing")?;
        if !edges
            .iter()
            .all(|edge| members.iter().any(|member| member.as_str() == Some(edge)))
        {
            return Err("its selected edges are not in its historical input topology".to_owned());
        }
        Ok(json!({"kind":"historical_edges","value":{
            "state":state.get("id").ok_or("its input topology has no id")?,
            "edges":edges,"native":"design input edges"}}))
    }

    /// Whether the sketch `id` is built by a feature before the sweep that reads it.
    fn available(&self, id: &str, what: &str) -> Result<(), String> {
        let sketch = self
            .sketches
            .get(id)
            .ok_or_else(|| format!("its {what} sketch is missing"))?;
        let owner = text(sketch, "owner").ok_or("a sweep sketch has no owner")?;
        let producer = self
            .positions
            .get(owner)
            .ok_or("a sweep sketch owner is outside the scope")?;
        let consumer = self
            .positions
            .get(self.consumer)
            .ok_or("a sweep is outside the scope")?;
        if producer >= consumer {
            return Err(format!("its {what} sketch is not available at input"));
        }
        Ok(())
    }

    fn read(&self, selection: &Value, what: &str) -> Result<Value, String> {
        if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
            || selection.get("native").is_some()
        {
            return Err(format!("its {what} has no resolved input selection"));
        }
        let picks = selection
            .get("picks")
            .ok_or_else(|| format!("its {what} is not resolved"))?;
        let picks = match kind(picks) {
            Some("named") => payload(picks).as_array(),
            _ => None,
        }
        .filter(|p| !p.is_empty())
        .ok_or_else(|| format!("its {what} is not resolved"))?;
        if picks.iter().any(|pick| {
            (pick.pointer("/target/kind").and_then(Value::as_str) == Some("native")
                && pick.pointer("/resolved/0/kind").and_then(Value::as_str) == Some("edge"))
                || pick.get("target").and_then(kind) == Some("edge")
                || pick
                    .pointer("/target/value/value/kind")
                    .and_then(Value::as_str)
                    == Some("edge")
        }) {
            return self.input_edges(picks);
        }
        if picks
            .iter()
            .any(|pick| pick.get("target").and_then(kind) == Some("native"))
        {
            return Err(format!("its {what} uses native selection records, which are not supported yet; select resolved sketch curves"));
        }
        // Each picked curve with the sketch it is drawn in, in the source's order.
        let mut carriers: Vec<&str> = Vec::new();
        let mut entries: Vec<(&str, &str)> = Vec::new();
        let mut spatial = true;
        for pick in picks {
            let target = pick
                .get("target")
                .ok_or_else(|| format!("its {what} is not resolved"))?;
            // The source's own record of a curve the pick names adds nothing to it.
            let curve = matches!(
                kind(target),
                Some("sketch_entity" | "spatial_sketch_entity")
            );
            if pick.as_object().is_none_or(|p| {
                p.keys()
                    .any(|key| key != "target" && !(curve && key == "native"))
            }) {
                return Err(format!(
                    "its {what} occurrence or orientation is not supported yet"
                ));
            }
            if what == "path" && kind(target) == Some("native") {
                return Err("a path given by a native reference is not mapped yet".into());
            }
            let id = payload(target)
                .as_str()
                .ok_or_else(|| format!("its {what} target is missing"))?;
            let sketch = match kind(target) {
                Some("sketch") if picks.len() == 1 => id,
                Some("sketch_entity" | "spatial_sketch_entity") => {
                    spatial &= kind(target) == Some("spatial_sketch_entity");
                    let entity = self
                        .entities
                        .get(id)
                        .ok_or_else(|| format!("its {what} curve is missing"))?;
                    let sketch = text(entity, "sketch").ok_or("a sweep curve has no sketch")?;
                    entries.push((sketch, id));
                    sketch
                }
                _ => return Err(format!("its {what} selection is not supported yet")),
            };
            if !carriers.contains(&sketch) {
                carriers.push(sketch);
            }
        }
        let id = carriers
            .first()
            .copied()
            .ok_or_else(|| format!("its {what} is not resolved"))?;
        for carrier in &carriers {
            self.available(carrier, what)?;
        }
        if carriers.len() > 1 {
            // A SolidCraft path may join the curves of several sketches. Only the curves of 3D
            // sketches are drawn in one position space, where the mapper proves they meet.
            if what != "path" {
                return Err(format!(
                    "its {what} spans several sketches, which is not mapped yet"
                ));
            }
            if entries.len() != picks.len() || !spatial {
                return Err(
                    "its path spans several sketches, which is mapped only for 3D sketch curves"
                        .into(),
                );
            }
            return Ok(
                json!({"kind":"spatial_sketch_curves_across_sketches","value":{
                "curves":entries.iter().map(|(sketch, entity)| json!({"sketch":sketch,"entity":entity})).collect::<Vec<_>>()}}),
            );
        }
        if entries.is_empty() {
            return Ok(json!({"kind":"sketch","value":id}));
        }
        let curves: Vec<&str> = entries.iter().map(|(_, entity)| *entity).collect();
        Ok(
            json!({"kind":if spatial {"spatial_sketch_curves"} else {"sketch_curves"},
            "value":{"sketch":id,"curves":curves}}),
        )
    }
}

fn native_options(op: &Value) -> Result<(), String> {
    for arena in ["native_options", "source_settings"] {
        let options = op
            .get(arena)
            .and_then(Value::as_object)
            .ok_or("its sweep options are unreadable")?;
        for (key, option) in options {
            let value = option
                .get("value")
                .and_then(super::json::literal)
                .ok_or_else(|| format!("its sweep option {key} is not resolved"))?;
            let refusal = match key.as_str() {
                "dutchman:path_tangent" if value == &json!(false) => None,
                "dutchman:path_tangent" => Some("sweeps that extend the path through tangent-connected edges are not mapped yet"),
                "dutchman:linearize" if value == &json!(false) => None,
                "dutchman:linearize" => Some("sweeps that simplify linear edges and planar faces are not mapped yet"),
                "dutchman:extra_sections" if value == &json!(false) => None,
                "dutchman:extra_sections" => Some("sweeps through several sections are not mapped yet"),
                "dutchman:transformation" => match value.as_str() {
                    Some("constant") => None,
                    Some("linear") => Some("sweeps with linear section interpolation are not mapped yet"),
                    Some("multi_section") => Some("sweeps with multiple section interpolation are not mapped yet"),
                    Some("s_shape") => Some("sweeps with S-shaped section interpolation are not mapped yet"),
                    Some("interpolation") => Some("sweeps with native smooth section interpolation are not mapped yet"),
                    _ => return Err("its sweep section interpolation is not supported yet".into()),
                },
                _ => return Err(format!("its sweep option {key} is not supported yet")),
            };
            if let Some(reason) = refusal {
                return Err(reason.into());
            }
        }
    }
    Ok(())
}

/// Project explicit, unoriented bodies at the feature input. "All" omits the
/// list because an unscoped SolidCraft sweep acts on every body at that step.
fn targets(value: &Value) -> Result<Option<Value>, String> {
    let refusal = "its sweep target form is not supported yet";
    if kind(value) == Some("all") {
        return Ok(None);
    }
    if kind(value) != Some("selected") {
        return Err(refusal.into());
    }
    match value.pointer("/at/kind").and_then(Value::as_str) {
        Some("input") => {}
        Some("pinned") => {
            return Err("its sweep targets at a pinned position are not supported yet".into());
        }
        Some("current") => {
            return Err("its sweep targets at the current state are not supported yet".into());
        }
        Some("native") => {
            return Err("its sweep targets at a native state are not supported yet".into());
        }
        _ => return Err("its sweep target state is not resolved".into()),
    }
    if value.get("native").is_some() {
        return Err(
            "its sweep targets with a native selection record are not supported yet".into(),
        );
    }
    match value.get("picks").and_then(kind) {
        Some("named") => {}
        Some("unread") => return Err("its sweep target members are not read yet".into()),
        Some("rule") => return Err("its sweep target selection rule is not supported yet".into()),
        _ => return Err("its sweep target members are not resolved".into()),
    }
    let picks = value
        .get("picks")
        .filter(|p| kind(p) == Some("named"))
        .and_then(|p| payload(p).as_array())
        .filter(|p| !p.is_empty())
        .ok_or("its sweep target body list is empty or unreadable")?;
    let mut bodies = Vec::new();
    let mut seen = BTreeSet::new();
    for pick in picks {
        if pick.as_object().is_none_or(|p| {
            p.keys()
                .any(|key| !matches!(key.as_str(), "target" | "resolved"))
        }) {
            return Err("its sweep target pick qualifiers are not supported yet".into());
        }
        let target = pick
            .get("target")
            .ok_or("its sweep target pick is not an explicit body")?;
        let id = if super::body::picks_topology(pick, "body") {
            let resolved = pick
                .get("resolved")
                .and_then(Value::as_array)
                .filter(|rows| rows.len() == 1)
                .and_then(|rows| rows.first())
                .filter(|row| kind(row) == Some("body"))
                .ok_or("its sweep target body identity is not readable")?;
            payload(resolved).as_str()
        } else if kind(target) == Some("body") {
            // Retain the legacy projection form for existing callers.
            if pick.get("resolved").is_some() {
                return Err("its sweep target pick qualifiers are not supported yet".into());
            }
            payload(target).as_str()
        } else {
            return Err("its sweep target pick is not an explicit body".into());
        }
        .filter(|id| !id.is_empty())
        .ok_or("its sweep target body identity is not readable")?;
        if seen.insert(id) {
            bodies.push(id);
        }
    }
    Ok(Some(json!({"kind":"bodies","value":bodies})))
}

fn normalize(op: &Value, selections: &Selections<'_>, plan: &Plan) -> Result<Value, String> {
    let section = op
        .get("section")
        .ok_or("its sweep section is not resolved")?;
    let section = match kind(section) {
        // Regions between the curves of a 3D sketch: the curves around them, in their plane.
        Some("profile") if super::spatial_pieces::names_curves(section) => {
            let (sketch, profile) = super::spatial_pieces::bounded(&plan.design, section)?;
            selections.available(&sketch, "section")?;
            json!({"kind":"profile","value":profile})
        }
        Some("profile") => {
            let profile = selections.read(section, "section").map_err(|reason| {
                if reason.contains("is not resolved") {
                    "its sweep section is not resolved".to_owned()
                } else {
                    reason
                }
            })?;
            json!({"kind":"profile","value":{"kind":"planar","value":profile}})
        }
        Some("generated") => json!({"kind":"generated"}),
        _ => return Err("its sweep section is not resolved".into()),
    };
    let output = op.get("output").ok_or("its swept shape is not resolved")?;
    // Surface features write no Boolean operation; keep their existing target refusal.
    let output = if output.get("body").and_then(kind) == Some("solid") {
        super::ops::unscoped_output(output, selections.consumer, plan)
            .unwrap_or_else(|_| output.clone())
    } else {
        output.clone()
    };
    let shape = match output.get("body").and_then(kind) {
        Some("solid") => "solid",
        Some("sheet") => "surface",
        _ => return Err("its swept shape is not resolved".into()),
    };
    let boolean = output
        .get("boolean")
        .ok_or("its sweep combination is not resolved")?;
    let targets = boolean.get("targets").map(targets).transpose()?;
    let boolean = match kind(boolean) {
        Some("new_body") => "new_body",
        Some("apply") => match boolean.get("op").and_then(kind) {
            Some(k @ ("join" | "cut" | "intersect")) => k,
            _ => return Err("its sweep combination is not supported yet".into()),
        },
        _ => return Err("its sweep combination form is not supported yet".into()),
    };
    let path = selections.read(op.get("path").ok_or("it has no path")?, "path")?;
    let mut row =
        json!({"kind":"sweep","shape":{"kind":shape,"section":section,"op":boolean},"path":path});
    let fields = row
        .as_object_mut()
        .ok_or("a sweep row could not be built")?;
    if let Some(Some(targets)) = targets {
        fields.insert("targets".into(), targets);
    }
    if let Some(extent) = op.get("extent") {
        fields.insert("path_extent".into(), extent_row(extent)?);
    }
    if op
        .get("placement")
        .is_some_and(|p| kind(p) != Some("in_place"))
        || op
            .get("limits")
            .and_then(Value::as_object)
            .is_none_or(|v| !v.is_empty())
    {
        return Err("sweep positioning or relimiting is not supported yet".into());
    }
    if let Some(transition) = op.get("transition") {
        let name = match kind(transition) {
            Some("carried") => "transformed",
            Some("mitre") => "right_corner",
            Some("round") => "round_corner",
            _ => return Err("its sweep corner transition is not supported yet".into()),
        };
        fields.insert("transition".into(), json!(name));
    }
    let controls = op.get("controls").ok_or("its sweep controls are missing")?;
    if let Some(orientation) = controls.get("orientation") {
        let value = match kind(orientation) {
            Some("minimum_twist") => json!({"kind":"corrected_frenet"}),
            Some("fixed") => json!({"kind":"fixed"}),
            Some("direction") => {
                let construction = payload(orientation);
                if construction
                    .get("resolved_in")
                    .and_then(Value::as_object)
                    .is_none_or(|v| !v.is_empty())
                {
                    return Err("its sweep binormal configurations are not supported yet".into());
                }
                let direction = construction
                    .get("resolved")
                    .and_then(vector)
                    .ok_or("its sweep binormal direction is not resolved")?;
                json!({"kind":"binormal","direction":xyz(direction)})
            }
            Some("curve") => json!({"kind":"auxiliary"}),
            Some("surface") => json!({"kind":"guide_surface"}),
            Some(k @ ("frenet" | "follow_path")) => json!({"kind":k}),
            _ => return Err("its sweep orientation is not supported yet".into()),
        };
        fields.insert("orientation".into(), value);
    }
    if let Some(twist) = controls.get("twist") {
        if kind(twist) != Some("angle") {
            return Err("sweep twist laws are not supported yet".into());
        }
        fields.insert("twist".into(), json!(number(payload(twist))?));
    }
    if let Some(scaling) = controls.get("scaling") {
        match kind(scaling) {
            Some("taper") => {
                fields.insert("taper".into(), json!(number(payload(scaling))?));
            }
            Some("law") if kind(payload(scaling)) == Some("linear") => {
                let law = payload(payload(scaling));
                let start = number(
                    law.get("start")
                        .ok_or("its sweep start scale is not resolved")?,
                )?;
                if start != 1.0 {
                    return Err("sweeps with a scaled start section are not supported yet".into());
                }
                let end = number(
                    law.get("end")
                        .ok_or("its sweep end scale is not resolved")?,
                )?;
                fields.insert("scale".into(), json!(end));
            }
            _ => return Err("sweep scale laws are not supported yet".into()),
        }
    }
    let guides = op
        .get("guides")
        .and_then(Value::as_array)
        .ok_or("its sweep guides are missing")?;
    if guides.len() > 1 {
        return Err("several sweep guides are not supported yet".into());
    }
    if let Some(guide) = guides.first() {
        let mut rail = json!({"path":selections.read(guide.get("path").ok_or("its guide rail is missing")?, "guide rail")?});
        if let Some(extent) = guide.get("extent") {
            if let Some(fields) = rail.as_object_mut() {
                fields.insert("extent".into(), extent_row(extent)?);
            }
        }
        fields.insert("guide_rail".into(), rail);
    }
    Ok(row)
}

fn extent_row(extent: &Value) -> Result<Value, String> {
    let mut row = serde_json::Map::new();
    for (source, target) in [("along", "along_fraction"), ("against", "against_fraction")] {
        if let Some(value) = extent.get(source) {
            // A share of more than all of the path ends where the path ends.
            row.insert(target.into(), json!(number(value)?.min(1.0)));
        }
    }
    Ok(Value::Object(row))
}

/// Name every sketch carrier read by the normalized operand and verify its rows.
pub(super) fn dependencies(
    row: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
) -> Result<Vec<String>, String> {
    let mut refs = Vec::new();
    crate::assembly::strings(row, &mut refs);
    let mut dependencies = std::collections::BTreeSet::new();
    for id in refs {
        if let Some(carrier) = plan.sketch_features.get(id) {
            sketches.build(id)?;
            dependencies.insert(carrier.clone());
        } else if let Some(record) =
            super::json::rows(&plan.design, "spatial_sketches").find(|r| text(r, "id") == Some(id))
        {
            let owner = text(record, "owner").ok_or("a spatial sketch has no owner")?;
            let producer = plan
                .positions
                .get(owner)
                .ok_or("a spatial sketch owner is outside the scope")?;
            let consumer = plan
                .positions
                .get(feature)
                .ok_or("its feature is not in the timeline")?;
            if producer >= consumer {
                return Err("its path sketch is not available at input".into());
            }
            super::spatial::project(&plan.design, id)?;
            dependencies.insert(owner.to_owned());
        }
    }
    Ok(dependencies.into_iter().collect())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod native_edge_regressions {
    use super::*;

    #[test]
    fn distinct_native_names_still_require_captured_input_membership() {
        let pick = |edge: &str| {
            json!({"target":{"kind":"native","value":{}},
            "native":{"codec":"test","value":{"kind":"text","value":edge}},
            "resolved":[{"kind":"edge","value":edge}]})
        };
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named",
            "value":[pick("test:geometry:edge#1"),pick("test:geometry:edge#2")]}});
        let _: cadmpeg_ir::design::selection::OrderedSelection =
            serde_json::from_value(selection.clone()).unwrap();
        let states = vec![json!({"id":"input", "input_of":"consumer",
            "edges":["test:geometry:edge#1","test:geometry:edge#2"]})];
        let rows = BTreeMap::new();
        let positions = BTreeMap::new();
        let selections = Selections {
            sketches: &rows,
            entities: &rows,
            positions: &positions,
            consumer: "consumer",
            topologies: &states,
        };
        let result = selections.read(&selection, "path").unwrap();
        // The same picks once they are proven against the input state.
        let mut operation = json!({"path": selection});
        operation = super::super::native_picks::normalize(&operation, "consumer", &states);
        assert_eq!(
            operation["path"]["picks"]["value"][0]["target"]["kind"],
            "edge"
        );
        super::super::json::readable::<cadmpeg_ir::design::selection::OrderedSelection>(
            &operation["path"],
        )
        .unwrap();
        assert_eq!(selections.read(&operation["path"], "path").unwrap(), result);
        assert_eq!(
            result["value"]["edges"],
            json!(["test:geometry:edge#1", "test:geometry:edge#2"])
        );
        let mut foreign = selection.clone();
        foreign["picks"]["value"][1]["resolved"][0]["value"] = json!("test:geometry:edge#3");
        assert!(selections
            .read(&foreign, "path")
            .unwrap_err()
            .contains("not in its historical input"));
        let mut unread = selection.clone();
        unread["picks"]["value"] = json!([{"target":{"kind":"native","value":{}}}]);
        assert!(selections
            .read(&unread, "path")
            .unwrap_err()
            .contains("native selection"));
        let absent = Selections {
            sketches: &rows,
            entities: &rows,
            positions: &positions,
            consumer: "consumer",
            topologies: &[],
        };
        assert!(absent
            .read(&selection, "path")
            .unwrap_err()
            .contains("missing"));
        let ambiguous = vec![states[0].clone(), states[0].clone()];
        let ambiguous = Selections {
            sketches: &rows,
            entities: &rows,
            positions: &positions,
            consumer: "consumer",
            topologies: &ambiguous,
        };
        assert!(ambiguous
            .read(&selection, "path")
            .unwrap_err()
            .contains("ambiguous"));
    }
}

#[cfg(test)]
mod all_target_tests {
    use super::*;

    #[test]
    fn all_sweep_targets_use_the_unscoped_boolean() {
        assert_eq!(targets(&json!({"kind":"all"})).unwrap(), None);
    }

    #[test]
    fn unsupported_sweep_target_form_keeps_named_refusal() {
        assert_eq!(
            targets(&json!({"kind":"native"})).unwrap_err(),
            "its sweep target form is not supported yet"
        );
    }
}
