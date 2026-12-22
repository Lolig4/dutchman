//! Planar sketches: the placement frame and the free curves a sketch states.

use std::collections::BTreeMap;

use serde_json::{json, Value};

#[path = "fragments.rs"]
mod fragments;

#[path = "sketch_loci.rs"]
mod loci;

use super::json::{kind, payload, rows, text, vector, xyz};

/// The planar sketches of a design, projected on demand.
pub(super) struct Sketches<'a> {
    planes: BTreeMap<&'a str, Value>,
    sketches: BTreeMap<&'a str, &'a Value>,
    regions: BTreeMap<&'a str, Vec<&'a Value>>,
    entities: BTreeMap<&'a str, Vec<&'a Value>>,
    entity_by_id: BTreeMap<&'a str, &'a Value>,
}

/// The sketch row, its entity rows, and whether the design left construction unstated for
/// any entity.
type Built = (Value, Vec<Value>, bool);

impl<'a> Sketches<'a> {
    pub(super) fn new(design: &'a Value) -> Self {
        let sketches = rows(design, "sketches")
            .filter_map(|sketch| Some((text(sketch, "id")?, sketch)))
            .collect();
        let mut entities: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
        let mut entity_by_id = BTreeMap::new();
        for entity in rows(design, "sketch_entities") {
            if let Some(id) = text(entity, "id") {
                entity_by_id.insert(id, entity);
            }
            if let Some(sketch) = text(entity, "sketch") {
                entities.entry(sketch).or_default().push(entity);
            }
        }
        let mut regions: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
        for feature in rows(design, "features") {
            let operation = feature
                .pointer("/definition/operation/value")
                .unwrap_or(&Value::Null);
            let selections = operation
                .get("profile")
                .into_iter()
                .chain(operation.pointer("/kind/value/profile"))
                .chain(rows(operation, "sections").filter_map(|section| section.get("form")));
            for selection in selections {
                for pick in rows(selection.get("picks").unwrap_or(&Value::Null), "value") {
                    let target = pick.get("target").unwrap_or(&Value::Null);
                    if kind(target) == Some("sketch_region") {
                        if let (Some(sketch), Some(region)) = (
                            text(payload(target), "sketch"),
                            payload(target).get("region"),
                        ) {
                            let list = regions.entry(sketch).or_default();
                            if !list.contains(&region) {
                                list.push(region);
                            }
                        }
                    }
                }
            }
        }
        let planes = rows(design, "features")
            .filter_map(|feature| {
                let construction = feature.pointer("/definition/operation/value/element")?;
                if kind(construction)? != "plane" {
                    return None;
                }
                // Only principal datums take this fallback; arbitrary plane coincidence
                // does not establish a sketch's in-plane origin and axes.
                super::datum::principal_frame(payload(construction))?;
                let projected = super::datum::project(feature).ok()?;
                Some((
                    text(feature, "id")?,
                    projected.pointer("/value/frame")?.clone(),
                ))
            })
            .collect();
        Self {
            planes,
            sketches,
            entities,
            regions,
            entity_by_id,
        }
    }

    fn placement(&self, sketch: &Value) -> Value {
        let placed = placement(sketch);
        if placed.get("kind").and_then(Value::as_str) == Some("resolved") {
            return placed;
        }
        let fallback = || {
            let plane = sketch.get("plane")?;
            if kind(plane)? != "placed" || plane.get("resolved").is_some_and(|v| !v.is_null()) {
                return None;
            }
            let target = super::datum::coincident_target(plane)?;
            if kind(target)? != "datum" {
                return None;
            }
            let target = payload(target);
            if target.get("part").is_some_and(|v| !v.is_null()) {
                return None;
            }
            self.planes.get(text(target, "feature")?).cloned()
        };
        match fallback() {
            Some(frame) => json!({"kind":"resolved", "frame":frame}),
            None => placed,
        }
    }

    /// The same resolved normal used by the projected sketch placement.
    pub(super) fn normal(&self, id: &str) -> Option<[f64; 3]> {
        let sketch = self.sketches.get(id)?;
        vector(self.placement(sketch).pointer("/frame/normal")?)
    }

    /// The sketch a sketch entity belongs to.
    pub(super) fn sketch_of(&self, entity: &str) -> Option<&'a str> {
        let row = self.entity(entity)?;
        text(row, "sketch")
    }

    /// Exact identities win; a member qualifier may be omitted only for a unique match.
    fn entity(&self, id: &str) -> Option<&'a Value> {
        let all = || self.entities.values().flatten().copied();
        let mut exact = all().filter(|row| text(row, "id") == Some(id));
        if let Some(row) = exact.next() {
            return exact.next().is_none().then_some(row);
        }
        let wanted = super::parameters::unqualified(id);
        let mut near = all().filter(|row| {
            text(row, "id")
                .is_some_and(|candidate| super::parameters::unqualified(candidate) == wanted)
        });
        let row = near.next()?;
        near.next().is_none().then_some(row)
    }

    /// Points bound no region, regardless of their position or endpoint roles.
    /// Preserve curve operands so the existing region proof checks them unchanged.
    fn curve_boundary(&self, sketch: &str, boundary: &Value) -> Result<Value, String> {
        let edges = boundary
            .as_array()
            .ok_or("the selected boundary is not stated")?;
        let is_point = |edge: &Value| {
            text(edge, "entity")
                .and_then(|id| self.entity(id))
                .filter(|entity| text(entity, "sketch") == Some(sketch))
                .and_then(|entity| entity.get("definition"))
                .is_some_and(|definition| match kind(definition) {
                    Some("free") => kind(payload(definition)) == Some("point"),
                    Some("defined") => {
                        payload(definition).get("solved").and_then(kind) == Some("point")
                    }
                    _ => false,
                })
        };
        // Do not add a new gate to profiles that contain only curves.
        if !edges.iter().any(is_point) {
            return Ok(boundary.clone());
        }
        Ok(json!(edges
            .iter()
            .filter(|edge| !is_point(edge))
            .collect::<Vec<_>>()))
    }

    fn loop_region(&self, target: &Value) -> Result<Value, String> {
        let value = payload(target);
        let sketch = text(value, "sketch").ok_or("a loop region has no sketch")?;
        let source = self
            .sketches
            .get(sketch)
            .ok_or("a loop region's sketch is absent")?;
        let ring = |index: &Value| -> Result<Value, String> {
            let index = index
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .ok_or("a loop region index is not stated")?;
            let entry = source
                .get("loops")
                .and_then(|loops| loops.get(index))
                .ok_or("it selects a sketch profile that does not exist")?;
            if kind(entry) != Some("boundary") {
                return Err("its selected sketch loop boundary is not read yet".into());
            }
            Ok(payload(entry).clone())
        };
        let outer = ring(value.get("outer").unwrap_or(&Value::Null))?;
        let holes = rows(value, "holes")
            .map(ring)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({"outer":outer,"holes":holes}))
    }

    pub(super) fn profile_selection(
        &self,
        selection: &Value,
        sketch: &str,
    ) -> Result<Value, String> {
        let mut selected = selection.clone();
        let Some(picks) = selected
            .pointer_mut("/picks/value")
            .and_then(Value::as_array_mut)
        else {
            return Ok(selected);
        };
        let entity_picks = picks
            .iter()
            .all(|p| p.pointer("/target/kind").and_then(Value::as_str) == Some("sketch_entity"));
        if entity_picks && !picks.is_empty() {
            let boundary = json!(picks
                .iter()
                .map(|p| json!({"entity":p.pointer("/target/value")}))
                .collect::<Vec<_>>());
            let filtered = self.curve_boundary(sketch, &boundary)?;
            if filtered.as_array().map(Vec::len) != Some(picks.len()) {
                self.prove_curve_boundary(sketch, &filtered)?;
                picks.retain(|pick| {
                    filtered
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|edge| edge.get("entity") == pick.pointer("/target/value"))
                });
            }
        }
        for pick in picks {
            if pick.pointer("/target/kind").and_then(Value::as_str) == Some("sketch_loop_region") {
                let target = pick.get("target").ok_or("a loop region has no target")?;
                let region = self.loop_region(target)?;
                *pick = json!({"target":{"kind":"sketch_region","value":{"sketch":sketch,"region":region}}});
            }
            if let Some(region) = pick.pointer_mut("/target/value/region") {
                self.clean_region(sketch, region)?;
            } else if pick.pointer("/target/kind").and_then(Value::as_str) == Some("sketch") {
                let boundary = self.solid_boundary(sketch);
                let filtered = self.curve_boundary(sketch, &boundary)?;
                if filtered.as_array().map(Vec::len) != boundary.as_array().map(Vec::len) {
                    self.prove_curve_boundary(sketch, &filtered)?;
                    *pick = json!({"target":{"kind":"sketch_region","value":{"sketch":sketch,
                        "region":{"outer":filtered,"holes":[]}}}});
                }
            }
        }
        Ok(selected)
    }

    fn prove_curve_boundary(&self, sketch: &str, boundary: &Value) -> Result<Value, String> {
        let mut geometries = BTreeMap::new();
        for edge in boundary.as_array().into_iter().flatten() {
            let id = text(edge, "entity").ok_or("a boundary entity is not stated")?;
            let row = entity_row(
                self.entity(id).ok_or("a boundary curve is missing")?,
                sketch,
            )?
            .ok_or("a boundary curve has no solved geometry")?;
            geometries.insert(
                id.to_owned(),
                row.get("geometry")
                    .cloned()
                    .ok_or("a boundary curve has no geometry")?,
            );
        }
        fragments::whole_ring(boundary, &geometries, false)
    }

    fn solid_boundary(&self, sketch: &str) -> Value {
        json!(self
            .entities
            .get(sketch)
            .into_iter()
            .flatten()
            .filter(|e| e.get("construction").and_then(Value::as_bool) != Some(true))
            .take(4097)
            .map(|e| json!({"entity":e.get("id")}))
            .collect::<Vec<_>>())
    }

    fn clean_region(&self, sketch: &str, region: &mut Value) -> Result<(), String> {
        if let Some(outer) = region.get_mut("outer") {
            *outer = self.curve_boundary(sketch, outer)?;
        }
        if let Some(holes) = region.get_mut("holes").and_then(Value::as_array_mut) {
            for hole in holes {
                *hole = self.curve_boundary(sketch, hole)?;
            }
        }
        Ok(())
    }

    /// The name the design gives a sketch.
    pub(super) fn name(&self, sketch: &str) -> Option<&'a str> {
        text(self.sketches.get(sketch)?, "name")
    }

    /// The `model.sketches` row and `model.sketch_entities` rows of a sketch.
    pub(super) fn build(&self, sketch: &str) -> Result<Built, String> {
        let record = self
            .sketches
            .get(sketch)
            .ok_or_else(|| format!("the sketch {sketch} is not stated"))?;
        let mut rows = Vec::new();
        let mut unstated = false;
        for entity in self.entities.get(sketch).into_iter().flatten() {
            unstated |= entity
                .get("construction")
                .and_then(Value::as_bool)
                .is_none();
            if let Some(row) = entity_row(entity, sketch)? {
                rows.push(row);
            }
        }
        loci::bindings(
            self.entities.get(sketch).map_or(&[][..], Vec::as_slice),
            &mut rows,
        );
        let mut row = json!({"id": sketch, "placement": self.placement(record), "profiles": self.boundaries(sketch)});
        if let (Some(name), Some(object)) = (text(record, "name"), row.as_object_mut()) {
            object.insert("name".to_owned(), json!(name));
        }
        Ok((row, rows, unstated))
    }
}

/// The resolved frame of a placed sketch. A plane the design does not resolve stays
/// unresolved, and the mapper refuses it with its own reason.
fn placement(sketch: &Value) -> Value {
    let unresolved = json!({"kind": "unresolved"});
    let Some(plane) = sketch.get("plane").filter(|p| kind(p) == Some("placed")) else {
        return unresolved;
    };
    let Some(frame) = plane.get("resolved") else {
        return unresolved;
    };
    let axes = (
        frame.get("origin").and_then(vector),
        frame.get("x_axis").and_then(vector),
        frame.get("z_axis").and_then(vector),
    );
    let (Some(origin), Some(u_axis), Some(normal)) = axes else {
        return unresolved;
    };
    json!({"kind": "resolved", "frame": {
        "origin": xyz(origin), "normal": xyz(normal), "u_axis": xyz(u_axis),
    }})
}

/// What a defined entity's form is, for the reason it carries no row.
fn form_name(definition: &Value) -> &str {
    let form = payload(definition).get("form").unwrap_or(&Value::Null);
    match kind(form) {
        Some("native") => payload(form).as_str().unwrap_or("native"),
        Some(other) => other,
        None => "unstated",
    }
}

/// Whether an entity is defined by a form that states no solved curve. Such an entity (a
/// datum or saved entity of a native form, as the Creo decoder states them) carries no
/// geometry a later feature could read: it has no model row, and the mappers see only what
/// stays.
fn unsolved(entity: &Value) -> bool {
    let definition = entity.get("definition").unwrap_or(&Value::Null);
    kind(definition) == Some("defined")
        && payload(definition).get("solved").is_none_or(Value::is_null)
}

/// The entities of a sketch that carry no geometry, with the form that defines each.
pub(super) fn unsolved_entities<'a>(sketches: &Sketches<'a>, sketch: &str) -> Vec<String> {
    sketches
        .entities
        .get(sketch)
        .into_iter()
        .flatten()
        .filter(|entity| unsolved(entity))
        .filter_map(|entity| {
            let definition = entity.get("definition")?;
            Some(format!(
                "{} ({})",
                text(entity, "id")?,
                form_name(definition)
            ))
        })
        .collect()
}

fn entity_row(entity: &Value, sketch: &str) -> Result<Option<Value>, String> {
    let id = text(entity, "id").ok_or("a sketch entity has no id")?;
    let definition = entity.get("definition").unwrap_or(&Value::Null);
    let geometry = match kind(definition) {
        Some("free") => curve(payload(definition)),
        Some("defined") => {
            let body = payload(definition);
            let form = body.get("form").unwrap_or(&Value::Null);
            // Text and block instances put more than a curve on the sketch.
            if matches!(kind(form), Some("text" | "block_instance")) {
                return Err(format!(
                    "the entity {id} is defined by a {}, which is not projected yet",
                    kind(form).unwrap_or("form")
                ));
            }
            // A defined entity without a solved curve carries no geometry.
            if unsolved(entity) {
                return Ok(None);
            }
            // The solved curve is already in the sketch's coordinates.
            curve(body.get("solved").unwrap_or(&Value::Null))
        }
        _ => return Err(format!("the entity {id} has no definition")),
    };
    let mut row = json!({
        "id": id,
        "sketch": sketch,
        "endpoint_refs": [],
        "geometry": geometry.map_err(|reason| format!("the entity {id}: {reason}"))?,
    });
    // The model row cannot leave construction unstated; a design that does not state it
    // states an ordinary entity.
    let construction = entity
        .get("construction")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(object) = row.as_object_mut() {
        object.insert("construction".to_owned(), json!(construction));
    }
    Ok(Some(row))
}

fn point(value: &Value) -> Result<Value, String> {
    let u = value.get("u").and_then(Value::as_f64);
    let v = value.get("v").and_then(Value::as_f64);
    match (u, v) {
        (Some(u), Some(v)) => Ok(json!({"u": u, "v": v})),
        _ => Err("a point is malformed".to_owned()),
    }
}

fn pair(value: Option<&Value>) -> Option<[f64; 2]> {
    let list = value?.as_array()?;
    let [a, b] = list.as_slice() else {
        return None;
    };
    Some([a.as_f64()?, b.as_f64()?])
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    value
        .get(key)
        .ok_or_else(|| format!("a curve has no {key}"))
}

fn scalar(value: &Value, key: &str) -> Result<f64, String> {
    field(value, key)?
        .as_f64()
        .ok_or_else(|| format!("the curve's {key} is malformed"))
}

/// A source loop that names one carrier twice, as stated with its directions. `None` for a loop
/// that follows each carrier once.
fn retraced_loop(boundary: &Value) -> Option<Value> {
    let edges = boundary.as_array().filter(|edges| edges.len() <= 4096)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut retraced = false;
    for edge in edges {
        retraced |= !seen.insert(text(edge, "entity")?);
    }
    retraced.then(|| {
        json!(edges
            .iter()
            .map(|edge| json!({"entity": edge.get("entity"),
                "reversed": edge.get("reversed").and_then(Value::as_bool).unwrap_or(false)}))
            .collect::<Vec<_>>())
    })
}

/// Whether one projected curve closes on itself.
fn closed_carrier(geometry: &Value) -> bool {
    match kind(geometry) {
        Some("circle") => true,
        Some("nurbs") => {
            geometry.pointer("/curve/periodic").and_then(Value::as_bool) == Some(true)
                || geometry
                    .pointer("/curve/poles/points")
                    .and_then(Value::as_array)
                    .is_some_and(|poles| poles.len() > 2 && poles.first() == poles.last())
        }
        _ => false,
    }
}

fn curve(curve: &Value) -> Result<Value, String> {
    let body = payload(curve);
    match kind(curve) {
        Some("point") => Ok(json!({"kind": "point", "position": point(body)?})),
        Some("line") => Ok(json!({
            "kind": "line",
            "start": point(field(body, "start")?)?,
            "end": point(field(body, "end")?)?,
        })),
        Some("infinite_line") => {
            let [u, v] = pair(body.get("direction")).ok_or("the line's direction is malformed")?;
            Ok(json!({
                "kind": "reference_line",
                "origin": point(field(body, "through")?)?,
                "direction": {"u": u, "v": v},
            }))
        }
        Some("circle") => Ok(json!({
            "kind": "circle",
            "center": point(field(body, "center")?)?,
            "radius": scalar(body, "radius")?,
        })),
        Some("arc") => Ok(json!({
            "kind": "arc",
            "center": point(field(body, "center")?)?,
            "radius": scalar(body, "radius")?,
            "start_angle": scalar(body, "start")?,
            "end_angle": scalar(body, "end")?,
        })),
        Some("ellipse") => {
            let [x, y] = pair(body.get("major")).ok_or("the ellipse's major axis is malformed")?;
            let [major, minor] =
                pair(body.get("radii")).ok_or("the ellipse's radii are malformed")?;
            let mut row = json!({
                "kind": "ellipse",
                "center": point(field(body, "center")?)?,
                "major_angle": y.atan2(x),
                "major_radius": major,
                "minor_radius": minor,
            });
            if let (Some(bounds), Some(object)) = (body.get("range"), row.as_object_mut()) {
                let [start, end] = pair(Some(bounds)).ok_or("the ellipse's range is malformed")?;
                object.insert("bounds".to_owned(), json!([start, end]));
            }
            Ok(row)
        }
        Some("parabola") => {
            let [x, y] = pair(body.get("axis")).ok_or("the parabola's axis is malformed")?;
            let [start, end] =
                pair(body.get("range")).ok_or("the parabola's range is malformed")?;
            Ok(
                json!({"kind":"parabola", "vertex":point(field(body,"vertex")?)?,
                "axis_angle":y.atan2(x), "focal_length":scalar(body,"focal")?,
                "bounds":[start,end]}),
            )
        }
        Some("hyperbola") => {
            let [x, y] = pair(body.get("major")).ok_or("the hyperbola's axis is malformed")?;
            let [major, minor] =
                pair(body.get("radii")).ok_or("the hyperbola's radii are malformed")?;
            let [start, end] =
                pair(body.get("range")).ok_or("the hyperbola's range is malformed")?;
            Ok(
                json!({"kind":"hyperbola", "center":point(field(body,"center")?)?,
                "major_angle":y.atan2(x), "major_radius":major, "minor_radius":minor,
                "bounds":[start,end]}),
            )
        }
        Some("nurbs") => {
            let curve: cadmpeg_ir::geometry::pcurve::PcurveNurbs =
                serde_json::from_value(body.clone())
                    .map_err(|e| format!("the spline is not completely readable: {e}"))?;
            let curve = serde_json::to_value(curve).map_err(|e| e.to_string())?;
            Ok(json!({"kind":"nurbs","curve":curve}))
        }
        Some("spatial") => {
            let family = kind(body).unwrap_or("unstated");
            let carrier = if family == "bounded" {
                kind(body.pointer("/value/carrier").unwrap_or(&Value::Null)).unwrap_or("unstated")
            } else {
                family
            };
            Err(format!(
                "a spatial {carrier} curve in a planar sketch is not projected yet"
            ))
        }
        Some(other) => Err(format!("a {other} curve is not projected yet")),
        None => Err("a curve is malformed".to_owned()),
    }
}

impl Sketches<'_> {
    fn resolve_region(&self, sketch: &str, region: &Value) -> Result<Value, String> {
        let mut cleaned = region.clone();
        self.clean_region(sketch, &mut cleaned)?;
        let region = &cleaned;
        let fragmented = region
            .get("outer")
            .into_iter()
            .chain(rows(region, "holes"))
            .flat_map(|r| r.as_array().into_iter().flatten())
            .any(|e| e.get("fragment").is_some());
        let entities = self
            .entities
            .get(sketch)
            .ok_or("the region sketch has no curves")?;
        // Whole boundaries carry their complete operands. Only fragment numbering
        // depends on intersections with the rest of the sketch arrangement.
        let selected: std::collections::BTreeSet<&str> = region
            .get("outer")
            .into_iter()
            .chain(rows(region, "holes"))
            .flat_map(|ring| ring.as_array().into_iter().flatten())
            .filter_map(|edge| text(edge, "entity"))
            .collect();
        let mut curves = BTreeMap::new();
        for entity in entities {
            if !fragmented && !text(entity, "id").is_some_and(|id| selected.contains(id)) {
                continue;
            }
            // Construction geometry does not partition a sketch's profile arrangement.
            if entity.get("construction").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            if let Some(row) = entity_row(entity, sketch)? {
                if let (Some(id), Some(g)) = (text(entity, "id"), row.get("geometry")) {
                    // A point has no parameter interval and cannot partition a region.
                    if text(g, "kind") == Some("point") {
                        continue;
                    }
                    curves.insert(id.to_owned(), g.clone());
                }
            }
        }
        let mut result = region.clone();
        let object = result.as_object_mut().ok_or("the region is not stated")?;
        let resolve = |boundary: &Value, hole| {
            if fragmented {
                fragments::ring(boundary, &curves)
            } else if boundary
                .as_array()
                .is_some_and(|edges| edges.iter().any(|edge| edge.get("interval").is_some()))
            {
                Ok(boundary.clone())
            } else {
                fragments::whole_ring(boundary, &curves, hole)
            }
        };
        object.insert(
            "outer".into(),
            resolve(region.get("outer").unwrap_or(&Value::Null), false)?,
        );
        let holes = rows(region, "holes")
            .map(|r| resolve(r, true))
            .collect::<Result<Vec<_>, _>>()?;
        object.insert("holes".into(), json!(holes));
        Ok(result)
    }

    // A retraced straight cut inside a convex outline changes the arrangement,
    // but not the selected material. Match that outline to the original loop so
    // the history writer still splits it at the retained interior cuts.
    fn retraced_outline(&self, sketch: &str, ring: &Value) -> Option<Value> {
        let edges = ring.as_array().filter(|edges| edges.len() <= 128)?;
        let mut counts = BTreeMap::new();
        for edge in edges {
            *counts.entry(text(edge, "entity")?).or_insert(0usize) += 1;
        }
        if !counts.values().any(|count| *count == 2) || counts.values().any(|count| *count > 2) {
            return None;
        }
        let outline = json!(edges
            .iter()
            .filter(|edge| text(edge, "entity").and_then(|id| counts.get(id)) == Some(&1))
            .collect::<Vec<_>>());
        let outline = self.whole_boundary(sketch, &outline, false)?;
        let point = |v: &Value| Some((v.get("u")?.as_f64()?, v.get("v")?.as_f64()?));
        let line = |id: &str| {
            let row = entity_row(self.entity(id)?, sketch).ok()??;
            let g = row.get("geometry")?;
            (kind(g) == Some("line")).then_some((point(g.get("start")?)?, point(g.get("end")?)?))
        };
        let segments = outline
            .as_array()?
            .iter()
            .map(|edge| {
                let (a, b) = line(text(edge, "entity")?)?;
                Some(
                    if edge.get("reversed").and_then(Value::as_bool) == Some(true) {
                        (b, a)
                    } else {
                        (a, b)
                    },
                )
            })
            .collect::<Option<Vec<_>>>()?;
        if segments.len() < 3 {
            return None;
        }
        let cross = |a: (f64, f64), b: (f64, f64), p: (f64, f64)| {
            (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
        };
        let area: f64 = segments.iter().map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum();
        if !area.is_finite() || area == 0.0 {
            return None;
        }
        let inside = |p| {
            segments.iter().all(|(a, b)| {
                let side = cross(*a, *b, p);
                side.is_finite() && side * area.signum() >= 0.0
            })
        };
        if !segments.iter().all(|(a, _)| inside(*a)) {
            return None;
        }
        for (id, count) in counts {
            if count == 2 {
                let (a, b) = line(id)?;
                if !inside(a) || !inside(b) {
                    return None;
                }
            }
        }
        Some(outline)
    }

    // Design boundaries name carriers; traversal is recovered from connected
    // geometry rather than an unsupported direction field on the design record.
    fn whole_boundary(&self, sketch: &str, ring: &Value, hole: bool) -> Option<Value> {
        let edges = ring.as_array()?;
        if edges.is_empty() || edges.len() > 4096 {
            return None;
        }
        let requested: std::collections::BTreeSet<&str> = edges
            .iter()
            .filter_map(|edge| text(edge, "entity"))
            .collect();
        let mut curves = BTreeMap::new();
        for id in requested {
            let entity = self.entity_by_id.get(id)?;
            if text(entity, "sketch")? != sketch {
                return None;
            }
            let row = entity_row(entity, sketch).ok()??;
            let id = text(&row, "id")?;
            let geometry = row.get("geometry")?;
            if kind(geometry) != Some("point") {
                curves.insert(id.to_owned(), geometry.clone());
            }
        }
        // A closed spline is its own loop; the fragment reader only orders analytic curves.
        if let ([_], Some((id, geometry))) = (edges.as_slice(), curves.first_key_value()) {
            if kind(geometry) == Some("nurbs") && closed_carrier(geometry) {
                return Some(json!([{"entity":id,"reversed":hole}]));
            }
        }
        let ordered = fragments::whole_ring(ring, &curves, hole).ok()?;
        let edges = ordered.as_array()?;
        Some(json!(edges
            .iter()
            .map(|edge| json!({
                "entity":edge.get("entity"),
                "reversed":if hole && edges.len() == 1 { true } else {
                    edge.get("reversed").and_then(Value::as_bool).unwrap_or(false)
                }
            }))
            .collect::<Vec<_>>()))
    }

    fn boundaries(&self, sketch: &str) -> Vec<Value> {
        let mut boundaries = Vec::new();
        // Source loop positions are identities, including loops no consumer uses.
        // Keep unread entries in place rather than renumbering later selections.
        if let Some(source) = self.sketches.get(sketch) {
            for entry in rows(source, "loops").take(4096) {
                let boundary = (kind(entry) == Some("boundary"))
                    .then(|| {
                        // A loop that follows a carrier twice retraces it; chaining the
                        // carriers once would drop the retrace the loop is split by.
                        retraced_loop(payload(entry))
                            .or_else(|| self.whole_boundary(sketch, payload(entry), false))
                    })
                    .flatten()
                    .unwrap_or_else(|| json!([]));
                boundaries.push(boundary);
            }
        }
        for region in self.regions.get(sketch).into_iter().flatten() {
            let Ok(region) = self.resolve_region(sketch, region) else {
                continue;
            };
            for (index, ring) in region
                .get("outer")
                .into_iter()
                .chain(
                    region
                        .get("holes")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .enumerate()
            {
                // A trimmed ring is a boundary of an arrangement region, not a
                // loop of whole carrier curves. Keep it on the consumer only.
                if ring.as_array().is_some_and(|edges| {
                    edges.iter().any(|edge| {
                        edge.get("interval").is_some() || edge.get("fragment").is_some()
                    })
                }) {
                    continue;
                }
                let Some(boundary) = self.whole_boundary(sketch, ring, index > 0) else {
                    continue;
                };
                if !boundaries.contains(&boundary) {
                    boundaries.push(boundary);
                }
            }
        }
        if boundaries.is_empty()
            && self.entities.get(sketch).into_iter().flatten().any(|e| {
                e.get("construction").and_then(Value::as_bool) != Some(true)
                    && entity_row(e, sketch).ok().flatten().is_some_and(|row| {
                        row.pointer("/geometry/kind").and_then(Value::as_str) == Some("point")
                    })
            })
        {
            let boundary = self.solid_boundary(sketch);
            if let Ok(filtered) = self.curve_boundary(sketch, &boundary) {
                if self.prove_curve_boundary(sketch, &filtered).is_ok() {
                    if let Some(ring) = self.whole_boundary(sketch, &filtered, false) {
                        boundaries.push(ring);
                    }
                }
            }
            return boundaries;
        }
        // A closed curve supplies its own whole boundary even when no consumer
        // has a resolved region. The writer still proves nesting and uniqueness
        // before interpreting a native selection as an even-odd region.
        if boundaries.is_empty() {
            let entities = self.entities.get(sketch).map_or(&[][..], Vec::as_slice);
            if entities.len() > 2048 {
                return boundaries;
            }
            for entity in entities {
                if entity.get("construction").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                if entity_row(entity, sketch)
                    .ok()
                    .flatten()
                    .is_some_and(|row| row.get("geometry").is_some_and(closed_carrier))
                {
                    boundaries.push(json!([{"entity":entity.get("id"),"reversed":false}]));
                } else {
                    return Vec::new();
                }
            }
        }
        boundaries
    }

    /// A coil currently consumes a whole sketch, so a narrower operand must prove
    /// exactly the same loops. Never broaden a trimmed or partial selection.
    pub(super) fn require_complete_profile(
        &self,
        selected: &Value,
        sketch: &str,
    ) -> Result<(), String> {
        let boundaries = self.boundaries(sketch);
        let failure = "the pick does not identify exactly all loops of one mapped sketch";
        if boundaries.is_empty() {
            return Err(failure.into());
        }
        let mut indices = Vec::new();
        match kind(selected) {
            Some("sketch_profiles") => {
                for index in rows(payload(selected), "profiles") {
                    indices.push(index.as_u64().ok_or(failure)?);
                }
            }
            Some("sketch_regions") => {
                for region in rows(payload(selected), "regions") {
                    if kind(region) != Some("loops") {
                        return Err(failure.into());
                    }
                    indices.push(region.get("outer").and_then(Value::as_u64).ok_or(failure)?);
                    for hole in rows(region, "holes") {
                        indices.push(hole.as_u64().ok_or(failure)?);
                    }
                }
            }
            Some("sketch_entities") => {
                let entities: Vec<_> = rows(payload(selected), "entities").collect();
                if let (Some(entity), Some(boundary)) = (entities.first(), boundaries.first()) {
                    if entities.len() == 1
                        && boundaries.len() == 1
                        && boundary.as_array().is_some_and(|edges| edges.len() == 1)
                        && boundary.pointer("/0/entity") == Some(*entity)
                    {
                        return Ok(());
                    }
                }
                return Err(failure.into());
            }
            _ => return Err(failure.into()),
        }
        indices.sort_unstable();
        if indices.len() != boundaries.len()
            || indices.iter().copied().ne(0..boundaries.len() as u64)
        {
            return Err(failure.into());
        }
        Ok(())
    }

    pub(super) fn selected(&self, selection: &Value, sketch: &str) -> Value {
        let expanded;
        let selection = if selection
            .pointer("/picks/value")
            .and_then(Value::as_array)
            .is_some_and(|picks| {
                picks.iter().any(|p| {
                    p.pointer("/target/kind").and_then(Value::as_str) == Some("sketch_loop_region")
                })
            }) {
            match self.profile_selection(selection, sketch) {
                Ok(value) => {
                    expanded = value;
                    &expanded
                }
                Err(reason) => {
                    return json!({"kind":"sketch_regions","value":{"sketch":sketch,
                    "regions":[{"kind":"unresolved","reason":reason}]}})
                }
            }
        } else {
            selection
        };
        let native: Vec<&str> = selection
            .pointer("/picks/value")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(super::json::native_pick_text)
            .collect();
        if !native.is_empty() {
            return json!({"kind":"sketch_selection","value":{"sketch":sketch,"selections":native}});
        }
        let entities: Vec<&str> = selection
            .pointer("/picks/value")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|pick| {
                let target = pick.get("target")?;
                if kind(target) != Some("sketch_entity") {
                    return None;
                }
                text(self.entity(payload(target).as_str()?)?, "id")
            })
            .collect();
        if !entities.is_empty() {
            return json!({"kind":"sketch_entities","value":{"sketch":sketch,"entities":entities}});
        }
        let regions: Vec<Value> = selection
            .pointer("/picks/value")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|pick| pick.pointer("/target/value/region"))
            .enumerate()
            .map(|(region_index, region)| {
                let resolved = match self.resolve_region(sketch, region) {
                    Ok(region) => region,
                    Err(reason) => {
                        if std::env::var_os("DUTCHMAN_REGION_COUNTS").is_some() {
                            let curve_kind = ["point", "reference_line", "ellipse", "elliptical_arc", "nurbs"]
                                .into_iter().find(|kind| reason.contains(&format!("intersections with {kind} "))).unwrap_or("other");
                            let check = if reason.contains("cut count mismatch") { "cut_count" }
                                else if reason.contains("not uniquely closed") && !reason.contains("unmatched ends=0 ") { "open_chain" }
                                else if reason.contains("not uniquely closed") { "ambiguous_chain" }
                                else if reason.contains("intersections with") { "curve_kind" }
                                else if reason.contains("coincident") { "coincident_carriers" }
                                else { "missing_or_unsupported_data" };
                            let edges: Vec<_> = region.get("outer").into_iter().chain(rows(region, "holes"))
                                .flat_map(|r| r.as_array().into_iter().flatten()).collect();
                            eprintln!("REGION_COUNTS region={} rejected={} curve_kind={} edges={} fragments={}", region_index, check, curve_kind, edges.len(),
                                edges.iter().filter(|e| e.get("fragment").is_some()).count());
                        }
                        return json!({"kind":"unresolved", "reason":reason});
                    },
                };
                let region = &resolved;
                if std::env::var_os("DUTCHMAN_REGION_COUNTS").is_some() {
                    let edges: Vec<_> = region.get("outer").into_iter().chain(
                        region.get("holes").and_then(Value::as_array).into_iter().flatten())
                        .filter_map(Value::as_array).flatten().collect();
                    eprintln!("REGION_COUNTS region={} design_edges={} fragments={} intervals={} directions={}",
                        region_index, edges.len(), edges.iter().filter(|e| e.get("fragment").is_some()).count(),
                        edges.iter().filter(|e| e.get("interval").is_some()).count(),
                        edges.iter().filter(|e| e.get("reversed").is_some()).count());
                }
                // Keep each consumer's boundaries local to its selection. A different
                // consumer may select a trimmed portion of the same sketch.
                let ring = |boundary: &Value| {
                    json!(boundary.as_array().into_iter().flatten().map(|edge| {
                        let mut row = json!({"entity": edge.get("entity"),
                            "reversed": edge.get("reversed").and_then(Value::as_bool).unwrap_or(false)});
                        if let Some(range) = edge.get("interval") {
                            if let Some(fields) = row.as_object_mut() {
                                fields.insert("parameter_range".into(), range.clone());
                            }
                        }
                        row
                    }).collect::<Vec<_>>())
                };
                let whole = region.get("outer").into_iter().chain(
                    region.get("holes").and_then(Value::as_array).into_iter().flatten())
                    .flat_map(|ring| ring.as_array().into_iter().flatten())
                    .all(|edge| edge.get("interval").is_none());
                if whole {
                    let boundaries = self.boundaries(sketch);
                    let index = |ring: &Value, hole| {
                        let value = self.whole_boundary(sketch, ring, hole)?;
                        boundaries.iter().position(|candidate| {
                            *candidate == value || self.whole_boundary(sketch, candidate, hole)
                                .or_else(|| (!hole).then(|| self.retraced_outline(sketch, candidate)).flatten())
                                .is_some_and(|candidate| candidate == value)
                        })
                    };
                    return json!({"kind":"loops", "outer":region.get("outer").and_then(|ring| index(ring, false)),
                        "holes":region.get("holes").and_then(Value::as_array).into_iter().flatten()
                            .map(|ring| index(ring, true)).collect::<Vec<_>>()});
                }
                let outer = ring(region.get("outer").unwrap_or(&Value::Null));
                let holes: Vec<Value> = region.get("holes").and_then(Value::as_array)
                    .into_iter().flatten().map(ring).collect();
                json!({"kind":"trimmed", "outer_boundary":outer, "hole_boundaries":holes})
            })
            .collect();
        if regions.is_empty() {
            json!({"kind": "sketch", "value": sketch})
        } else {
            json!({"kind": "sketch_regions", "value": {"sketch": sketch, "regions": regions}})
        }
    }
}

/// Profile consumers keep the mapper's profile indices for whole, hole-free loops.
/// Shared selection projection retains regions, including holes and trimmed boundaries.
pub(super) fn whole_loops_as_profiles(selected: Value) -> Value {
    let Some(sketch) = selected.pointer("/value/sketch").cloned() else {
        return selected;
    };
    let profiles = selected
        .pointer("/value/regions")
        .and_then(Value::as_array)
        .filter(|regions| !regions.is_empty())
        .and_then(|regions| {
            regions
                .iter()
                .map(|region| {
                    (kind(region) == Some("loops")
                        && region
                            .get("holes")
                            .and_then(Value::as_array)
                            .is_some_and(Vec::is_empty))
                    .then(|| region.get("outer").and_then(Value::as_u64))
                    .flatten()
                })
                .collect::<Option<Vec<_>>>()
        });
    match profiles {
        Some(profiles)
            if selected.get("kind").and_then(Value::as_str) == Some("sketch_regions") =>
        {
            json!({"kind": "sketch_profiles", "value": {"sketch": sketch, "profiles": profiles}})
        }
        _ => selected,
    }
}

/// Relations whose operands have a direct counterpart in the mapper's planar rows.
pub(super) fn constraints(design: &Value, sketches: &[Value]) -> Vec<Value> {
    let roles = loci::Roles::new(design);
    let mut projected_rows: Vec<Value> = rows(design, "sketch_constraints").filter_map(|row| {
        let sketch = text(row, "sketch")?;
        if !sketches.iter().any(|s| text(s, "id") == Some(sketch)) { return None; }
        let relation = row.get("relation")?;
        let v = payload(relation);
        let entity = |key: &str| v.get(key).and_then(|o| payload(o).as_str());
        let parameter = || {
            let quantity = v.get("value")?;
            if kind(quantity) != Some("parameter") { return None; }
            let id = payload(quantity).as_str()?;
            let mut matches = rows(design, "parameters").filter(|p| text(p,"id") == Some(id));
            let parameter = matches.next()?;
            if matches.next().is_some() { return None; }
            let value = parameter.get("value")?;
            (kind(value) == Some("number") && payload(value).as_f64().is_some_and(f64::is_finite))
                .then_some(id)
        };
        let locus = |key: &str| {
            let operand = v.get(key)?;
            if kind(operand) != Some("entity") { return None; }
            roles.locus(sketch, payload(operand).as_str()?)
        };
        let dimension_locus = |key: &str| {
            let operand = v.get(key)?;
            if kind(operand) == Some("frame") && payload(operand).as_str() == Some("origin") {
                Some(json!({"kind":"origin"}))
            } else {
                locus(key)
            }
        };
        let is_line = |id: &str| {
            let curve = roles.entity(sketch, id).and_then(|entity| {
                match entity.pointer("/definition/kind").and_then(Value::as_str) {
                    Some("free") => entity.pointer("/definition/value"),
                    Some("defined") => entity.pointer("/definition/value/solved"),
                    _ => None,
                }
            });
            curve.and_then(kind) == Some("line")
        };
        let definition = match kind(relation)? {
            "length" | "distance" | "radial" | "angle" if parameter().is_none() =>
                json!({"kind":"native", "native_kind":"dimension with unresolved parameter",
                    "entities":[], "operands":[], "native_properties":{}}),
            "coincident" if v.get("contact").is_none_or(Value::is_null)
                && (locus("a").is_some() || locus("b").is_some())
                && ((v.pointer("/a/kind").and_then(Value::as_str) == Some("frame")
                    && v.pointer("/a/value").and_then(Value::as_str) == Some("origin"))
                    || (v.pointer("/b/kind").and_then(Value::as_str) == Some("frame")
                        && v.pointer("/b/value").and_then(Value::as_str) == Some("origin"))) => {
                let point = locus("a").or_else(|| locus("b"))?;
                json!({"kind":"point_coordinate_values", "point":point,
                    "values":[0.0,0.0]})
            }
            "coincident" if locus("a").is_some() && locus("b").is_some()
                && v.get("contact").is_none_or(Value::is_null) =>
                json!({"kind":"coincident_loci", "loci":[locus("a")?, locus("b")?]}),
            // Two points at one height or one above the other.
            k @ ("horizontal" | "vertical") if v.get("b").is_some_and(|b| !b.is_null()) => {
                let point = |key: &str| -> Option<Value> {
                    let operand = v.get(key)?;
                    match kind(operand)? {
                        "entity" => locus(key),
                        role @ ("start" | "end" | "center") => {
                            Some(json!({"kind": role, "value": payload(operand)}))
                        }
                        _ => None,
                    }
                };
                json!({"kind":"same_coordinate","relation":{
                    "axis": if k == "vertical" { "u" } else { "v" },
                    "first": point("a")?, "second": point("b")?}})
            }
            k @ ("horizontal" | "vertical") => json!({"kind": k, "entity": entity("a")?}),
            "tangent" if v.get("contact").is_some() => {
                match roles.contact(sketch, v) {
                    Some((first,second)) => json!({"kind":"tangent_loci","first":first,"second":second}),
                    None => json!({"kind":"native","native_kind":"tangent with unresolved contact",
                        "entities":[],"operands":[],"native_properties":{}}),
                }
            }
            k @ ("parallel" | "perpendicular" | "concentric" | "collinear" | "tangent" | "curvature") =>
                json!({"kind": k, "first": entity("a")?, "second": entity("b")?}),
            "midpoint" if entity("of").is_some() => {
                let point = v.get("point").and_then(Value::as_str)?;
                json!({"kind": "midpoint", "point": roles.locus(sketch, point)?, "entity": entity("of")?})
            }
            "fixed" => json!({"kind": "fixed", "entity": entity("of")?}),
            "equal" => {
                let members = v.get("members")?.as_array()?;
                let [a, b] = members.as_slice() else { return None };
                json!({"kind": "equal", "first": payload(a), "second": payload(b)})
            }
            "distance" if v.get("doubled").and_then(Value::as_bool) != Some(true) => {
                let first = dimension_locus("a")?;
                let second = dimension_locus("b")?;
                // Onshape's LENGTH reads as the distance between a line's ends. Keep it as the
                // line's length; an arc's ends are its chord, not its length.
                if sketch.starts_with("onshape:")
                    && v.get("along").is_none_or(Value::is_null)
                    && payload(&first).as_str().is_some_and(is_line)
                    && first.get("value") == second.get("value")
                    && matches!((kind(&first), kind(&second)),
                        (Some("start"), Some("end")) | (Some("end"), Some("start")))
                {
                    json!({"kind":"distance", "entities":[payload(&first)], "parameter":parameter()?})
                } else {
                let axis = match v.get("along").and_then(kind) {
                    None | Some("aligned") => "distance_loci",
                    Some("horizontal") => "horizontal_distance",
                    Some("vertical") => "vertical_distance",
                    _ => return None,
                };
                json!({"kind":axis, "first":first, "second":second,
                    "parameter":parameter()?})
                }
            }
            // A doubled distance is Inventor's dimension to an axis line: its parameter is twice
            // the distance between a point and the axis, or between two parallel lines. The
            // writer keeps it only when the solved sketch shows exactly half the value.
            "distance"
                if v.get("along").and_then(kind).is_none_or(|along| along == "aligned") =>
            {
                let operand = |key: &str| {
                    let operand = v.get(key)?;
                    (kind(operand) == Some("entity")).then(|| payload(operand).as_str()).flatten()
                };
                match (operand("a"), operand("b"), parameter()) {
                    (Some(a), Some(b), Some(parameter)) => {
                        json!({"kind":"native", "native_kind":"axis_distance_dimension",
                            "entities":[a, b], "operands":[], "native_properties":{},
                            "parameter":parameter})
                    }
                    _ => json!({"kind":"native", "native_kind":"design relation",
                        "entities":[], "operands":[], "native_properties":{}}),
                }
            }
            "length" => json!({"kind": "distance", "entities": v.get("of")?, "parameter": parameter()?}),
            "radial" => json!({"kind": text(v, "measure")?, "entity": v.get("of")?, "parameter": parameter()?}),
            "angle" => {
                let operands = v.pointer("/between/value")?.as_array()?;
                let [a, b] = operands.as_slice() else { return None };
                json!({"kind": "angle", "first": payload(a), "second": payload(b), "parameter": parameter()?})
            }
            "native" if text(v, "kind") == Some("polygon") => {
                let operands = v.get("operands")?.as_array().filter(|rows| rows.len() <= 10_000)?.iter()
                    .map(|operand| (kind(operand) == Some("entity")).then(|| payload(operand).as_str()).flatten())
                    .collect::<Option<Vec<_>>>()?;
                if operands.len() > 10_000 || !v.get("values")?.as_array()?.is_empty() { return None; }
                json!({"kind":"polygon","polygon":{"entities":operands}})
            }
            "native" if matches!(text(v, "kind"), Some("arc_angle" | "polar_distance" | "equal_distance" | "midpoint_coordinate" | "parallel_line_set_distance")) => {
                let operands = v.get("operands")?.as_array().filter(|rows| rows.len() <= 10_000)?;
                let values = v.get("values")?.as_array()?;
                let point = |index: usize| {
                    let operand = operands.get(index)?;
                    (kind(operand) == Some("entity")).then_some(())?;
                    roles.locus(sketch, payload(operand).as_str()?)
                };
                let number = |index: usize| {
                    let value = super::json::literal(payload(values.get(index)?))?.as_f64()?;
                    value.is_finite().then_some(value)
                };
                let parameter = |index: usize| {
                    let value = payload(values.get(index)?);
                    (kind(value) == Some("parameter")).then_some(())?;
                    payload(value).as_str()
                };
                match text(v, "kind")? {
                    "arc_angle" if operands.len() == 1 && values.len() == 1 => json!({"kind":"arc_angle","entity":payload(operands.first()?),"angle":number(0)?}),
                    "polar_distance" if operands.len() == 2 && values.len() == 3 => json!({"kind":"polar_distance","first":point(0)?,"second":point(1)?,"distance":number(0)?,"angle":number(1)?,"distance_parameter":parameter(2)?}),
                    "equal_distance" if operands.len() == 4 && values.is_empty() => json!({"kind":"equal_distance","first":{"first":point(0)?,"second":point(1)?},"second":{"first":point(2)?,"second":point(3)?}}),
                    "midpoint_coordinate" if operands.len() == 2 && values.len() == 2 => {
                        let axis = match number(0)? { 0.0 => "u", 1.0 => "v", _ => return None };
                        json!({"kind":"midpoint_coordinate","first":point(0)?,"second":point(1)?,"axis":axis,"value":number(1)?})
                    }
                    "parallel_line_set_distance" if values.len() == 2 => {
                        let split = number(0)?;
                        if split < 1.0 || split.fract() != 0.0 || split >= operands.len() as f64 { return None; }
                        let ids = operands.iter().map(|operand| {
                            (kind(operand) == Some("entity")).then(|| payload(operand).as_str()).flatten()
                        }).collect::<Option<Vec<_>>>()?;
                        let (first, second) = ids.split_at(split as usize);
                        json!({"kind":"parallel_line_set_distance","first":first,"second":second,"parameter":parameter(1)?})
                    }
                    _ => return None,
                }
            }
            "native" if text(v, "kind") == Some("disabled") => json!({"kind":"disabled"}),
            "native" => {
                // Preserve only a complete list of neutral entity identities. Dropping
                // an unresolved operand could turn a different relation into a pair.
                let entities = v.get("operands").and_then(Value::as_array)
                    .filter(|operands| operands.len() <= 10_000)
                    .and_then(|operands| operands.iter().map(|operand| {
                        (kind(operand) == Some("entity")).then(|| payload(operand).as_str()).flatten()
                    }).collect::<Option<Vec<_>>>())
                    .filter(|_| v.get("values").and_then(Value::as_array).is_some_and(Vec::is_empty))
                    .unwrap_or_default();
                json!({"kind":"native", "native_kind":text(v,"kind").unwrap_or("design relation"),
                    "entities":entities, "operands":[], "native_properties":{}})
            }
            _ => json!({"kind": "native", "native_kind": text(v, "kind").unwrap_or("design relation"),
                "entities": [], "operands": [], "native_properties": {}}),
        };
        let mut projected = json!({"id": row.get("id")?, "sketch": sketch, "definition": definition});
        // A dimension whose parameter geometry determines is a reference dimension: it reports
        // the value the sketch has and drives nothing.
        let reference = v
            .get("value")
            .filter(|quantity| kind(quantity) == Some("parameter"))
            .and_then(|quantity| payload(quantity).as_str())
            .and_then(|id| rows(design, "parameters").find(|p| text(p, "id") == Some(id)))
            .is_some_and(|parameter| {
                parameter.pointer("/definition/kind").and_then(Value::as_str) == Some("driven")
            });
        if let (true, Some(fields)) = (reference, projected.as_object_mut()) {
            fields.insert("driving".into(), json!(false));
        }
        // A retained virtual-space relation is counted as a refusal, never
        // interpreted as a relation on ordinary sketch coordinates.
        if kind(relation) == Some("native") && text(v, "kind") == Some("virtual_space") {
            if let Some(fields) = projected.as_object_mut() {
                fields.insert("virtual_space".into(), json!(true));
            }
        }
        if let Some(active) = row.get("active") {
            if kind(active) == Some("literal") && payload(active).is_boolean() {
                if let Some(fields) = projected.as_object_mut() {
                    fields.insert("active".into(), payload(active).clone());
                }
            } else {
                // Unresolved activity must not turn a constraint on by default.
                if let Some(fields) = projected.as_object_mut() {
                    fields.insert(
                        "definition".into(),
                        json!({"kind":"native",
                        "native_kind":"constraint with unresolved activity",
                        "entities":[], "operands":[], "native_properties":{}}),
                    );
                }
            }
        }
        Some(projected)
    }).collect();
    // A same-plane, whole-curve derivation whose exact solved geometry agrees
    // is the editable projected-copy relation the sketch writer can retain.
    for entity in rows(design, "sketch_entities") {
        let Some(sketch) = text(entity, "sketch") else {
            continue;
        };
        if !sketches.iter().any(|s| text(s, "id") == Some(sketch)) {
            continue;
        }
        let Some(body) = entity.pointer("/definition/value") else {
            continue;
        };
        let Some(form) = body
            .get("form")
            .filter(|form| kind(form) == Some("derived"))
        else {
            continue;
        };
        let derivation = payload(form);
        if !matches!(
            derivation.get("mode").and_then(kind),
            Some("project" | "include")
        ) || derivation.get("piece").is_some()
            || derivation.get("link").is_some()
            || derivation.pointer("/source/native").is_some()
            || derivation
                .pointer("/source/picks/kind")
                .and_then(Value::as_str)
                != Some("named")
            || derivation
                .pointer("/source/at/kind")
                .and_then(Value::as_str)
                != Some("input")
        {
            continue;
        }
        let Some(picks) = derivation
            .pointer("/source/picks/value")
            .and_then(Value::as_array)
        else {
            continue;
        };
        let [pick] = picks.as_slice() else { continue };
        if pick.as_object().is_none_or(|o| o.len() != 1)
            || pick.pointer("/target/kind").and_then(Value::as_str) != Some("sketch_entity")
        {
            continue;
        }
        let Some(source) = pick
            .pointer("/target/value")
            .and_then(Value::as_str)
            .and_then(|id| roles.entity(sketch, id))
        else {
            continue;
        };
        let source_curve = match source.pointer("/definition/kind").and_then(Value::as_str) {
            Some("free") => source.pointer("/definition/value"),
            Some("defined") => source.pointer("/definition/value/solved"),
            _ => None,
        };
        if source_curve.is_none() || source_curve != body.get("solved") {
            continue;
        }
        let Some(id) = text(entity, "id") else {
            continue;
        };
        projected_rows.push(json!({"id":format!("design:derived:sketch-constraint#{}",id.replace('#',"_")),
            "sketch":sketch,"definition":{"kind":"projected_copy","source":source.get("id"),"result":id}}));
    }
    projected_rows
}

#[cfg(test)]
mod curve_tests {
    use super::*;
    #[test]
    fn point_coincidences_use_the_writers_locus_list() {
        let design = json!({"sketch_constraints":[{"id":"c","sketch":"s",
            "relation":{"kind":"coincident","value":{
                "a":{"kind":"entity","value":"p"},"b":{"kind":"entity","value":"q"}}}}]});
        let projected = constraints(&design, &[json!({"id":"s"})]);
        assert_eq!(
            projected[0]["definition"],
            json!({"kind":"coincident_loci","loci":[
            {"kind":"entity","value":"p"},{"kind":"entity","value":"q"}]})
        );
    }

    #[test]
    fn unresolved_coincidence_operands_keep_the_native_fallback() {
        for operand in [
            json!({"kind":"datum","value":"outside"}),
            json!({"kind":"entity","value":{}}),
        ] {
            let design = json!({"sketch_constraints":[{"id":"c","sketch":"s",
                "relation":{"kind":"coincident","value":{
                    "a":{"kind":"entity","value":"point"},"b":operand}}}]});
            let projected = constraints(&design, &[json!({"id":"s"})]);
            assert_eq!(projected.len(), 1);
            assert_eq!(projected[0]["id"], "c");
            assert_eq!(projected[0]["definition"]["kind"], "native");
        }
    }
    #[test]
    fn point_distances_keep_the_axis_and_parameter() {
        for (axis, expected) in [
            ("aligned", "distance_loci"),
            ("horizontal", "horizontal_distance"),
            ("vertical", "vertical_distance"),
        ] {
            let design = json!({"parameters":[{"id":"d","value":{"kind":"number","value":1.0}}],
                "sketch_constraints":[{"id":"c", "sketch":"s",
                "relation":{"kind":"distance", "value":{
                    "a":{"kind":"entity","value":"p"},
                    "b":{"kind":"entity","value":"q"},
                    "along":{"kind":axis}, "value":{"kind":"parameter","value":"d"}}}}]});
            let projected = constraints(&design, &[json!({"id":"s"})]);
            assert_eq!(
                projected,
                vec![json!({"id":"c", "sketch":"s", "definition":{
                "kind":expected, "first":{"kind":"entity","value":"p"},
                "second":{"kind":"entity","value":"q"}, "parameter":"d"}})]
            );
        }
    }

    #[test]
    fn doubled_distances_become_axis_distance_dimensions() {
        let project = |along: Option<&str>, b: Value| {
            let mut relation = json!({"kind":"distance", "value":{"doubled":true,
                "a":{"kind":"entity","value":"p"}, "b":b,
                "value":{"kind":"parameter","value":"d"}}});
            if let Some(along) = along {
                relation["value"]["along"] = json!({"kind":along});
            }
            constraints(
                &json!({"parameters":[{"id":"d","value":{"kind":"number","value":4.0}}],
                    "sketch_constraints":[{"id":"c","sketch":"s","relation":relation}]}),
                &[json!({"id":"s"})],
            )
        };
        let axis = json!({"kind":"entity","value":"axis"});
        for along in [None, Some("aligned")] {
            assert_eq!(
                project(along, axis.clone()),
                vec![json!({"id":"c", "sketch":"s", "definition":{
                    "kind":"native", "native_kind":"axis_distance_dimension",
                    "entities":["p", "axis"], "operands":[], "native_properties":{},
                    "parameter":"d"}})]
            );
        }
        // A doubled distance along an axis, or to a curve's end, is not an axis dimension.
        let horizontal = project(Some("horizontal"), axis);
        assert_eq!(horizontal[0]["definition"]["kind"], "native");
        assert_ne!(
            horizontal[0]["definition"]["native_kind"],
            "axis_distance_dimension"
        );
        let to_an_end = project(None, json!({"kind":"end","value":"axis"}));
        assert_eq!(to_an_end.len(), 1);
        assert_eq!(to_an_end[0]["definition"]["native_kind"], "design relation");
    }

    #[test]
    fn native_relations_keep_complete_entity_pairs_only() {
        let relation = json!({"kind":"native","value":{"kind":"circle_center_alignment",
            "operands":[{"kind":"entity","value":"circle"},{"kind":"entity","value":"center"}],"values":[]}});
        let project = |relation: Value| {
            constraints(
                &json!({"sketch_constraints":[{
            "id":"c","sketch":"s","relation":relation}]}),
                &[json!({"id":"s"})],
            )
        };
        assert_eq!(
            project(relation.clone())[0]["definition"]["entities"],
            json!(["circle", "center"])
        );
        let mut unresolved = relation.clone();
        unresolved["value"]["operands"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"unread"}));
        assert_eq!(project(unresolved)[0]["definition"]["entities"], json!([]));
        let mut dimensioned = relation;
        dimensioned["value"]["values"] = json!([{"kind":"parameter","value":"d"}]);
        assert_eq!(project(dimensioned)[0]["definition"]["entities"], json!([]));
    }

    #[test]
    fn planar_constraints_preserve_activity_without_guessing_parameter_values() {
        let relation = json!({"kind":"horizontal","value":{"a":{"kind":"entity","value":"line"}}});
        let project = |active: Option<Value>| {
            let mut row = json!({"id":"c","sketch":"s","relation":relation});
            if let Some(active) = active {
                row["active"] = active;
            }
            constraints(&json!({"sketch_constraints":[row]}), &[json!({"id":"s"})])
        };
        for active in [false, true] {
            let projected = project(Some(json!({"kind":"literal","value":active})));
            assert_eq!(projected[0]["active"], active);
            assert_eq!(projected[0]["definition"]["kind"], "horizontal");
        }
        assert!(project(None)[0].get("active").is_none());
        let unresolved = project(Some(json!({"kind":"parameter","value":"enabled"})));
        assert_eq!(unresolved[0]["definition"]["kind"], "native");
        assert_eq!(
            unresolved[0]["definition"]["native_kind"],
            "constraint with unresolved activity"
        );
    }

    #[test]
    fn whole_spline_boundaries_keep_every_carrier() {
        let spline = json!({"degree":2,"knots":[0.,0.,0.,1.,1.,1.],
            "poles":{"kind":"polynomial","points":[
                {"u":0.,"v":0.},{"u":1.,"v":2.},{"u":2.,"v":0.}]},"periodic":false});
        let design = json!({"sketch_entities":[
            {"id":"a","sketch":"s","definition":{"kind":"free","value":{"kind":"nurbs","value":spline}}},
            {"id":"b","sketch":"s","definition":{"kind":"free","value":{"kind":"line","value":{
                "start":{"u":2.,"v":0.},"end":{"u":0.,"v":0.}}}}}
        ]});
        let sketches = Sketches::new(&design);
        let boundary = json!([{"entity":"a"},{"entity":"b"}]);
        assert_eq!(
            sketches.whole_boundary("s", &boundary, false),
            Some(json!([{"entity":"a","reversed":false},{"entity":"b","reversed":false}]))
        );
    }

    #[test]
    fn spline_projection_validates_and_preserves_the_curve() {
        let value = json!({"degree":2,"knots":[0.,0.,0.,1.,1.,1.],"poles":{"kind":"polynomial","points":[{"u":0.,"v":0.},{"u":1.,"v":2.},{"u":2.,"v":0.}]},"periodic":false});
        assert_eq!(
            curve(&json!({"kind":"nurbs","value":value})).unwrap()["curve"],
            value
        );
        assert!(curve(&json!({"kind":"nurbs","value":{}})).is_err());
    }
    #[test]
    fn bounded_conics_keep_their_axes_dimensions_and_parameter_ranges() {
        let parabola = curve(&json!({"kind":"parabola","value":{
            "vertex":{"u":1.,"v":2.},"axis":[0.,1.],"focal":3.,"range":[-2.,4.]}}))
        .unwrap();
        assert_eq!(parabola["axis_angle"], json!(std::f64::consts::FRAC_PI_2));
        assert_eq!(parabola["focal_length"], 3.);
        assert_eq!(parabola["bounds"], json!([-2., 4.]));
        let hyperbola = curve(&json!({"kind":"hyperbola","value":{
            "center":{"u":1.,"v":2.},"major":[1.,0.],"radii":[4.,2.],"range":[-0.5,0.5]}}))
        .unwrap();
        assert_eq!(hyperbola["major_radius"], 4.);
        assert_eq!(hyperbola["minor_radius"], 2.);
        assert_eq!(hyperbola["bounds"], json!([-0.5, 0.5]));
        assert!(curve(&json!({"kind":"parabola","value":{}})).is_err());
        assert!(curve(&json!({"kind":"hyperbola","value":{}})).is_err());
    }
}

#[cfg(test)]
mod selection_tests {
    #[test]
    fn entity_lookup_preserves_stream_and_path_identity() {
        for local in [
            "model:sketch-entity#52:f3d%3ASynthetic/Design1/BulkStream.dat123",
            "model:sketch-entity#52:f3d%3ASynthetic[path]@17",
        ] {
            let id = format!("f3d:{local}");
            let qualified = format!("f3d:member.f3d@{local}");
            let mut design = json!({"sketch_entities":[{"id":id,"sketch":"s"}]});
            let sketches = Sketches::new(&design);
            assert_eq!(sketches.sketch_of(&qualified), Some("s"));
            let selection =
                json!({"picks":{"value":[{"target":{"kind":"sketch_entity","value":qualified}}]}});
            assert_eq!(
                sketches.selected(&selection, "s")["value"]["entities"],
                json!([id])
            );
            design["sketch_entities"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":format!("f3d:other.f3d@{local}"),"sketch":"other"}));
            // Exact matches still win even when a second member has the same local identity.
            assert_eq!(Sketches::new(&design).sketch_of(&id), Some("s"));
            assert_eq!(Sketches::new(&design).sketch_of(&qualified), None);
            assert_eq!(Sketches::new(&design).sketch_of(&format!("{id}9")), None);
        }
    }

    use super::*;

    #[test]
    fn source_loop_inventory_keeps_unused_and_unread_positions() {
        let circle = |id: &str, radius: f64| {
            json!({"id":id,"sketch":"s",
            "definition":{"kind":"free","value":{"kind":"circle","value":{
                "center":{"u":0.,"v":0.},"radius":radius}}}})
        };
        let design = json!({"sketches":[{"id":"s","loops":[
            {"kind":"unread"},
            {"kind":"boundary","value":[{"entity":"a"}]},
            {"kind":"boundary","value":[{"entity":"b"}]}]}],
            "sketch_entities":[circle("a",10.),circle("b",2.)]});
        let sketches = Sketches::new(&design);
        assert_eq!(
            sketches.boundaries("s"),
            json!([
                [],[{"entity":"a","reversed":false}],[{"entity":"b","reversed":false}]
            ])
            .as_array()
            .unwrap()
            .clone()
        );
        let selection = |outer: u32, holes: Vec<u32>| {
            json!({"picks":{"kind":"named","value":[
            {"target":{"kind":"sketch_loop_region","value":{"sketch":"s","outer":outer,"holes":holes}}}]}})
        };
        let selected = sketches.selected(&selection(1, vec![2]), "s");
        assert_eq!(
            selected["value"]["regions"],
            json!([{"kind":"loops","outer":1,"holes":[2]}])
        );
        assert!(sketches
            .profile_selection(&selection(0, vec![]), "s")
            .unwrap_err()
            .contains("not read yet"));
        assert!(sketches
            .profile_selection(&selection(3, vec![]), "s")
            .unwrap_err()
            .contains("does not exist"));
    }

    #[test]
    fn whole_regions_do_not_read_unselected_unsupported_curves() {
        let mut design = json!({"sketch_entities":[
            {"id":"round","sketch":"s","construction":false,
             "definition":{"kind":"free","value":{"kind":"circle","value":{
                 "center":{"u":0.,"v":0.},"radius":2.}}}}
        ]});
        let region = json!({"outer":[{"entity":"round"}],"holes":[]});
        let expected = Sketches::new(&design).resolve_region("s", &region).unwrap();
        design["sketch_entities"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id":"other","sketch":"s","construction":false,
                "definition":{"kind":"free","value":{"kind":"unsupported_test_curve","value":{}}}
            }));
        let sketches = Sketches::new(&design);
        assert_eq!(sketches.resolve_region("s", &region).unwrap(), expected);
        // A named unsupported operand must still decline.
        assert!(sketches
            .resolve_region("s", &json!({"outer":[{"entity":"other"}],"holes":[]}))
            .is_err());
        // Fragments still need the entire arrangement to prove their cut count.
        assert!(sketches
            .resolve_region(
                "s",
                &json!({"outer":[{
            "entity":"round","fragment":{"index":0,"count":1}
        }],"holes":[]})
            )
            .is_err());
        assert!(sketches
            .resolve_region("s", &json!({"outer":[{"entity":"missing"}],"holes":[]}))
            .is_err());
    }

    #[test]
    fn construction_curves_do_not_split_profile_fragments() {
        let circle = |id: &str, x: f64, construction: bool| {
            json!({
            "id":id,"sketch":"s","construction":construction,
            "definition":{"kind":"free","value":{"kind":"circle","value":{
                "center":{"u":x,"v":0.},"radius":1.}}}})
        };
        let region = json!({"outer":[
            {"entity":"a","fragment":{"index":1,"count":2}},
            {"entity":"b","fragment":{"index":0,"count":2}}],"holes":[]});
        let mut design = json!({"sketch_entities":[circle("a",0.,false),circle("b",1.,false)]});
        let expected = Sketches::new(&design).resolve_region("s", &region).unwrap();
        design["sketch_entities"]
            .as_array_mut()
            .unwrap()
            .push(json!({
            "id":"point","sketch":"s","construction":false,
            "definition":{"kind":"free","value":{"kind":"point","value":{"u":0.,"v":0.}}}}));
        assert_eq!(
            Sketches::new(&design).resolve_region("s", &region).unwrap(),
            expected
        );
        design["sketch_entities"].as_array_mut().unwrap().pop();

        design["sketch_entities"]
            .as_array_mut()
            .unwrap()
            .push(circle("guide", -1., true));
        assert_eq!(
            Sketches::new(&design).resolve_region("s", &region).unwrap(),
            expected
        );
        design["sketch_entities"][2]["construction"] = json!(false);
        assert!(Sketches::new(&design).resolve_region("s", &region).is_err());
    }

    #[test]
    fn selected_regions_keep_holes_and_consumer_identity() {
        let region = json!({"outer":[{"entity":"test:design:sketch-entity#outer"}],"holes":[[{"entity":"test:design:sketch-entity#inner"}]]});
        let other = json!({"outer":[{"entity":"test:design:sketch-entity#other"}],"holes":[]});
        let selection = |region: Value| {
            json!({"picks":{"kind":"named","value":[
            {"target":{"kind":"sketch_region","value":{"sketch":"test:design:sketch#1","region":region}}}]}})
        };
        let carriers: Vec<_> = [("outer", 0., 10.), ("inner", 0., 5.), ("other", 30., 2.)]
            .into_iter()
            .map(|(name, x, r)| {
                crate::design_history::tests::typed_region_carrier(
                    "test:design:sketch#1",
                    &format!("test:design:sketch-entity#{name}"),
                    "circle",
                    json!({"center":{"u":x,"v":0.},"radius":r}),
                )
            })
            .collect();
        let design = json!({"sketch_entities":carriers,"features":[
            {"definition":{"operation":{"value":{"profile":selection(region.clone())}}}},
            {"definition":{"operation":{"value":{"profile":selection(other.clone())}}}}
        ]});
        let sketches = Sketches::new(&design);
        assert_eq!(
            sketches.selected(&selection(region), "test:design:sketch#1"),
            json!({"kind":"sketch_regions",
            "value":{"sketch":"test:design:sketch#1","regions":[{"kind":"loops","outer":0,"holes":[1]}]}})
        );
        assert_eq!(
            sketches.selected(&selection(other), "test:design:sketch#1")["value"]["regions"][0]
                ["outer"],
            2
        );
        assert_eq!(sketches.boundaries("test:design:sketch#1").len(), 3);
        assert_eq!(
            sketches.selected(
                &json!({"picks":{"kind":"named","value":[
            {"target":{"kind":"sketch","value":"test:design:sketch#1"}}]}}),
                "test:design:sketch#1"
            ),
            json!({"kind":"sketch","value":"test:design:sketch#1"})
        );
    }
}

#[cfg(test)]
mod trimmed_boundary_tests {
    use super::*;

    #[test]
    fn trimmed_region_carriers_are_not_whole_sketch_loops() {
        let region = json!({"outer":[{"entity":"test:design:sketch-entity#a","interval":[0.,0.5]},
            {"entity":"test:design:sketch-entity#b","interval":[0.5,1.]}],"holes":[]});
        let selection = json!({"picks":{"kind":"named","value":[{"target":{
            "kind":"sketch_region","value":{"sketch":"test:design:sketch#1","region":region}}}]}});
        let carriers: Vec<_> = [("a", 0., 10.), ("b", 10., 0.)]
            .into_iter()
            .map(|(name, start, end)| {
                crate::design_history::tests::typed_region_carrier(
                    "test:design:sketch#1",
                    &format!("test:design:sketch-entity#{name}"),
                    "line",
                    json!({"start":{"u":start,"v":0.},"end":{"u":end,"v":0.}}),
                )
            })
            .collect();
        let design = json!({"sketch_entities":carriers,"features":[{"definition":{"operation":{"value":{
            "profile":selection}}}}]});
        let sketches = Sketches::new(&design);
        assert!(sketches.boundaries("test:design:sketch#1").is_empty());
        assert_eq!(
            sketches
                .selected(&selection, "test:design:sketch#1")
                .pointer("/value/regions/0/kind"),
            Some(&json!("trimmed"))
        );
        let selected = sketches.selected(&selection, "test:design:sketch#1");
        let boundary = selected.pointer("/value/regions/0/outer_boundary").unwrap();
        assert_eq!(boundary[0]["parameter_range"], json!([0., 0.5]));
        assert_eq!(boundary[1]["parameter_range"], json!([0.5, 1.]));
    }
}

#[cfg(test)]
mod principal_placement_tests {
    use super::*;

    #[test]
    fn sketches_on_principal_datums_keep_the_datum_frame() {
        for entity in ["xy_plane", "xz_plane", "yz_plane"] {
            let datum = super::super::datum::tests::principal(entity);
            let expected = super::super::datum::project(&datum).unwrap()["value"]["frame"].clone();
            let design = json!({"features":[datum], "sketches":[{"id":"s", "plane":{
                "kind":"placed", "inputs":[{
                    "role":{"subject":"whole","relation":{"kind":"coincident"}},
                    "reference":{"kind":"picks","value":{"at":{"kind":"input"},
                        "picks":{"kind":"named","value":[{"target":{
                            "kind":"datum","value":{"feature":"p"}}}]}}}
                }], "after":[], "resolved_in":{}
            }}]});
            let (row, _, _) = Sketches::new(&design).build("s").unwrap();
            assert_eq!(
                row["placement"],
                json!({"kind":"resolved","frame":expected})
            );

            let mut unstated = design.clone();
            unstated["sketches"][0]["plane"]["inputs"] = json!([]);
            let (row, _, _) = Sketches::new(&unstated).build("s").unwrap();
            assert_eq!(row["placement"]["kind"], "unresolved");

            let mut transformed = design.clone();
            transformed["sketches"][0]["plane"]["resolved"] = json!({
                "origin":{"x":2.,"y":3.,"z":4.},
                "x_axis":{"x":1.,"y":0.,"z":0.},
                "y_axis":{"x":0.,"y":1.,"z":0.},
                "z_axis":{"x":0.,"y":0.,"z":1.}});
            let (row, _, _) = Sketches::new(&transformed).build("s").unwrap();
            assert_eq!(
                row["placement"]["frame"]["origin"],
                json!({"x":2.,"y":3.,"z":4.})
            );
        }
    }
}

#[cfg(test)]
mod legacy_loop_tests {
    use super::*;
    #[test]
    fn complete_loops_keep_indices_and_trimmed_or_holed_regions_stay_regions() {
        let selected = json!({"kind":"sketch_regions","value":{"sketch":"s","regions":[
            {"kind":"loops","outer":0,"holes":[]}, {"kind":"loops","outer":1,"holes":[]}]}});
        assert_eq!(
            whole_loops_as_profiles(selected.clone()),
            json!({"kind":"sketch_profiles","value":{"sketch":"s","profiles":[0,1]}})
        );
        let trimmed =
            json!({"kind":"sketch_regions","value":{"sketch":"s","regions":[{"kind":"trimmed"}]}});
        assert_eq!(whole_loops_as_profiles(trimmed.clone()), trimmed);
        let holed = json!({"kind":"sketch_regions","value":{"sketch":"s","regions":[{"kind":"loops","outer":0,"holes":[1]}]}});
        assert_eq!(whole_loops_as_profiles(holed.clone()), holed);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod endpoint_annotation_tests {
    use super::*;
    #[test]
    fn points_do_not_change_boundaries_regardless_of_position_or_roles() {
        let (sketch, entities) = super::super::tests::square_sketch(1, 1);
        let curve = entities.first().unwrap().get("id").unwrap().clone();
        let mut point = json!({"id":"test:design:sketch-entity#annotation",
            "sketch":super::super::tests::sketch_id(1),"construction":false,
            "definition":{"kind":"free","value":{"kind":"point","value":{"u":23.0,"v":19.0}}},"roles":[]});
        for linked in [false, true] {
            if linked {
                point["definition"]["value"]["value"] = json!({"u":41.0,"v":37.0});
                point["roles"] = json!([{"of":curve,"role":{"kind":"start"}}]);
            }
            let mut all = entities.clone();
            all.push(point.clone());
            let design = json!({"sketches":[sketch],"sketch_entities":all});
            let sketches = Sketches::new(&design);
            let boundary = sketches.solid_boundary(&super::super::tests::sketch_id(1));
            let expected = json!(entities
                .iter()
                .map(|e| json!({"entity":e["id"]}))
                .collect::<Vec<_>>());
            assert_eq!(
                sketches
                    .curve_boundary(&super::super::tests::sketch_id(1), &expected)
                    .unwrap(),
                expected
            );
            assert_eq!(
                sketches
                    .curve_boundary(&super::super::tests::sketch_id(1), &boundary)
                    .unwrap(),
                expected
            );

            assert_eq!(
                sketches
                    .curve_boundary(&super::super::tests::sketch_id(1), &boundary)
                    .unwrap()
                    .as_array()
                    .unwrap()
                    .len(),
                4
            );
        }
    }
}

#[cfg(test)]
mod curve_kind_audit_tests {
    use super::*;

    #[test]
    fn exact_planar_conics_keep_their_kind_and_interval() {
        for (family, body) in [
            (
                "ellipse",
                json!({"center":{"u":0.,"v":0.},"major":[1.,0.],"radii":[4.,2.],"range":[0.2,1.2]}),
            ),
            (
                "parabola",
                json!({"vertex":{"u":0.,"v":0.},"axis":[1.,0.],"focal":2.,"range":[0.2,1.2]}),
            ),
            (
                "hyperbola",
                json!({"center":{"u":0.,"v":0.},"major":[1.,0.],"radii":[4.,2.],"range":[0.2,1.2]}),
            ),
        ] {
            let entity = crate::design_history::tests::typed_region_carrier(
                "test:design:sketch#1",
                "test:design:sketch-entity#1",
                family,
                body,
            );
            let row = entity_row(&entity, "test:design:sketch#1")
                .unwrap()
                .unwrap();
            assert_eq!(row["geometry"]["kind"], family);
            assert_eq!(row["geometry"]["bounds"], json!([0.2, 1.2]));
        }
    }

    #[test]
    fn spatial_curves_in_planar_sketches_name_the_actual_carrier() {
        for family in ["ellipse", "nurbs", "parabola", "hyperbola"] {
            let source = json!({"kind":"spatial","value":{"kind":"bounded","value":{
                "carrier":{"kind":family},"range":[0.,1.]}}});
            let reason = curve(&source).unwrap_err();
            assert!(reason.contains(family), "{reason}");
        }
    }

    #[test]
    fn only_internal_straight_retraces_match_a_convex_outline() {
        for (end, accepted) in [([2., 2.], true), ([3., 2.], false)] {
            let segments = [
                ([0., 0.], [2., 0.]),
                ([2., 0.], [2., 2.]),
                ([2., 2.], [0., 2.]),
                ([0., 2.], [0., 0.]),
                ([0., 0.], end),
            ];
            let entities: Vec<_> = segments
                .iter()
                .enumerate()
                .map(|(i, (a, b))| {
                    json!({
                        "id":format!("e{i}"),"sketch":"s","construction":false,
                        "definition":{"kind":"free","value":{"kind":"line","value":{
                            "start":{"u":a[0],"v":a[1]},"end":{"u":b[0],"v":b[1]}}}}
                    })
                })
                .collect();
            let design = json!({"sketch_entities":entities});
            let sketches = Sketches::new(&design);
            let boundary = json!([{"entity":"e0"},{"entity":"e1"},{"entity":"e2"},
            {"entity":"e3"},{"entity":"e4"},{"entity":"e4"}]);
            assert_eq!(
                sketches.retraced_outline("s", &boundary).is_some(),
                accepted
            );
        }
    }
}
