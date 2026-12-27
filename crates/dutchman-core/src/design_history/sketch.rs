//! Planar sketches: the placement frame and the free curves a sketch states.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};

#[path = "fragments.rs"]
mod fragments;

#[path = "sketch_loci.rs"]
mod loci;

use super::json::{kind, payload, rows, text, vector, xyz};
use fragments::Loops;

/// Two rings closer than this, in millimeters, may be joined into one when they are built.
const RING_GAP: f64 = 1e-3;

/// The planar sketches of a design, projected on demand.
#[derive(Clone)]
pub(super) struct Sketches<'a> {
    planes: BTreeMap<&'a str, Value>,
    sketches: BTreeMap<&'a str, &'a Value>,
    regions: BTreeMap<&'a str, Vec<&'a Value>>,
    entities: BTreeMap<&'a str, Vec<&'a Value>>,
    entity_by_id: BTreeMap<&'a str, &'a Value>,
    /// The only entity of an id, `None` for several, and the same without member qualifiers.
    only: Arc<BTreeMap<&'a str, Option<&'a Value>>>,
    near: Arc<BTreeMap<String, Option<&'a Value>>>,
    /// Whether a picked boundary may close over the rounding between its pieces.
    rounding: bool,
}

/// The sketch row, its entity rows, and whether the design left construction unstated for
/// any entity.
type Built = (Value, Vec<Value>, bool);

/// Every loop of a sketch as its table lists it, as an outline, and as a hole.
type LoopTable = Vec<(Value, Option<Value>, Option<Value>)>;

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
        let mut only = BTreeMap::new();
        let mut near = BTreeMap::new();
        for &entity in entities.values().flatten() {
            if let Some(id) = text(entity, "id") {
                let whole = super::parameters::unqualified(id).into_owned();
                only.entry(id)
                    .and_modify(|found| *found = None)
                    .or_insert(Some(entity));
                near.entry(whole)
                    .and_modify(|found| *found = None)
                    .or_insert(Some(entity));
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
            only: Arc::new(only),
            near: Arc::new(near),
            rounding: false,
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
        if let Some(row) = self.only.get(id) {
            return *row;
        }
        let wanted = super::parameters::unqualified(id);
        *self.near.get(wanted.as_ref())?
    }

    /// Points bound no region, regardless of their position or endpoint roles.
    /// Preserve curve operands so the existing region proof checks them unchanged.
    fn curve_boundary(&self, sketch: &str, boundary: &Value) -> Result<Value, String> {
        let edges = boundary
            .as_array()
            .ok_or("the selected boundary is not stated")?;
        if edges.iter().any(|edge| {
            text(edge, "entity")
                .and_then(|id| self.entity(id))
                .and_then(|entity| entity.get("definition"))
                .is_some_and(|definition| form_name(definition) == "sldprt:text")
        }) {
            return Err("the sketch contains text, which is not projected yet".into());
        }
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

    /// These sketches, with picked boundaries closing over the rounding between their pieces.
    /// Only for a feature whose result is compared with the bodies its source stores.
    pub(super) fn over_rounding(&self) -> Self {
        Self {
            rounding: true,
            ..self.clone()
        }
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
                // Only exact native helper forms may be omitted from a whole-sketch
                // pick. An explicit entity pick must retain its stated operand.
                let curves = self.without_helpers(sketch, &boundary);
                let filtered = self.curve_boundary(sketch, &curves)?;
                if filtered.as_array().into_iter().flatten().any(|edge| {
                    text(edge, "entity")
                        .and_then(|id| self.entity(id))
                        .is_some_and(unsolved)
                }) {
                    return Err("a boundary curve has no solved geometry".into());
                }
                if filtered.as_array().map(Vec::len) != boundary.as_array().map(Vec::len) {
                    // Before point filtering, whole-sketch picks reached the writer
                    // unchanged. That stays right for a divided outline and for
                    // separate rings, whose whole area the sketch shows.
                    match self.prove_curve_boundary(sketch, &filtered) {
                        Ok(Loops::Several(_))
                            if self
                                .require_rings_or_dividers(sketch, &filtered, String::new())
                                .is_ok() =>
                        {
                            continue;
                        }
                        Ok(_) => {}
                        Err(reason) => {
                            self.require_rings_or_dividers(sketch, &filtered, reason)?;
                            continue;
                        }
                    }
                    *pick = json!({"target":{"kind":"sketch_region","value":{"sketch":sketch,
                        "region":{"outer":filtered,"holes":[]}}}});
                }
            }
        }
        Ok(selected)
    }

    /// The regions a boundary of whole curves states. Whether a feature takes more than one is
    /// decided where its selection is resolved.
    fn prove_curve_boundary(&self, sketch: &str, boundary: &Value) -> Result<Loops, String> {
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
        fragments::meets_only_at_ends(&geometries)?;
        fragments::whole_loops(boundary, &geometries, false)
    }

    /// Remove only native helpers whose identity and roles prove they bound no area.
    fn without_helpers(&self, sketch: &str, boundary: &Value) -> Value {
        let keep = |edge: &&Value| {
            let Some(entity) = text(edge, "entity").and_then(|id| self.entity(id)) else {
                return true;
            };
            let Some(definition) = entity.get("definition") else {
                return true;
            };
            if !unsolved(entity) {
                return true;
            }
            match form_name(definition) {
                "creo:saved_dummy" => false,
                "creo:point" => {
                    let harmless = match entity.get("roles") {
                        None => true,
                        Some(Value::Array(roles)) => roles.iter().all(|role| {
                            matches!(role.get("role").and_then(kind), Some("start" | "end"))
                                && text(role, "of").and_then(|id| self.entity(id)).is_some_and(
                                    |owner| {
                                        text(owner, "sketch") == Some(sketch)
                                            && owner.get("construction").and_then(Value::as_bool)
                                                == Some(true)
                                    },
                                )
                        }),
                        _ => false,
                    };
                    !harmless
                }
                _ => true,
            }
        };
        json!(boundary
            .as_array()
            .into_iter()
            .flatten()
            .filter(keep)
            .collect::<Vec<_>>())
    }

    /// Whether whole lines and circles that are not one ring still enclose exactly what the
    /// whole sketch shows: separate rings, each proved alone and clear of the others, where a
    /// ring may also be a convex outline divided by lines between its own corners. Any other
    /// arrangement (crossed, doubled, touching, nested) keeps the `reason` of its refusal.
    fn require_rings_or_dividers(
        &self,
        sketch: &str,
        filtered: &Value,
        reason: String,
    ) -> Result<(), String> {
        let edges = filtered
            .as_array()
            .filter(|edges| (1..=1024).contains(&edges.len()));
        let Some(edges) = edges else {
            return Err(reason);
        };
        let uv = |point: Option<&Value>| -> Option<[f64; 2]> {
            Some([
                point?.get("u").and_then(Value::as_f64)?,
                point?.get("v").and_then(Value::as_f64)?,
            ])
        };
        // Lines that share an end point belong to one part. A circle is a part of its own.
        let mut corners: BTreeMap<[u64; 2], usize> = BTreeMap::new();
        let mut points: Vec<[f64; 2]> = Vec::new();
        let mut lines: Vec<(&Value, usize, usize)> = Vec::new();
        let mut boxes: Vec<[f64; 4]> = Vec::new();
        for edge in edges {
            let row = text(edge, "entity")
                .and_then(|id| self.entity(id))
                .ok_or("a boundary curve is missing")?;
            let row = entity_row(row, sketch)?.ok_or("a boundary curve has no solved geometry")?;
            let geometry = row.get("geometry").unwrap_or(&Value::Null);
            match text(geometry, "kind") {
                Some("circle") => {
                    let center = uv(geometry.get("center"));
                    let radius = geometry.get("radius").and_then(Value::as_f64);
                    let (Some([u, v]), Some(radius)) = (center, radius.filter(|r| *r > 0.0)) else {
                        return Err(reason);
                    };
                    boxes.push([u - radius, v - radius, u + radius, v + radius]);
                }
                Some("line") => {
                    let mut ends = [0; 2];
                    for (end, key) in ends.iter_mut().zip(["start", "end"]) {
                        let Some(point) = uv(geometry.get(key)) else {
                            return Err(reason);
                        };
                        // Adding zero makes both signs of zero the same corner.
                        let corner = point.map(|value| (value + 0.0).to_bits());
                        *end = *corners.entry(corner).or_insert_with(|| {
                            points.push(point);
                            points.len() - 1
                        });
                    }
                    lines.push((edge, ends[0].min(ends[1]), ends[0].max(ends[1])));
                }
                _ => return Err(reason),
            }
        }
        let mut stated = std::collections::BTreeSet::new();
        if lines
            .iter()
            .any(|(_, low, high)| low == high || !stated.insert((*low, *high)))
        {
            return Err(reason);
        }
        for part in connected_parts(points.len(), &lines) {
            let ring: Vec<&Value> = part.iter().map(|(edge, ..)| *edge).collect();
            if !divided_convex_outline(&points, &part)
                && !matches!(
                    self.prove_curve_boundary(sketch, &json!(ring)),
                    Ok(Loops::One(_))
                )
            {
                return Err(reason);
            }
            let mut bounds = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for point in part
                .iter()
                .flat_map(|(_, low, high)| [low, high])
                .filter_map(|corner| points.get(*corner))
            {
                bounds = [
                    bounds[0].min(point[0]),
                    bounds[1].min(point[1]),
                    bounds[2].max(point[0]),
                    bounds[3].max(point[1]),
                ];
            }
            boxes.push(bounds);
        }
        let clear = |a: &[f64; 4], b: &[f64; 4]| {
            b[0] - a[2] > RING_GAP
                || a[0] - b[2] > RING_GAP
                || b[1] - a[3] > RING_GAP
                || a[1] - b[3] > RING_GAP
        };
        let apart = boxes.iter().enumerate().all(|(index, a)| {
            a.iter().all(|value| value.is_finite())
                && boxes.iter().skip(index + 1).all(|b| clear(a, b))
        });
        if apart {
            Ok(())
        } else {
            Err(reason)
        }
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

/// The lines grouped by shared corners, each group in the order its lines are stored.
fn connected_parts<'e>(
    corners: usize,
    lines: &[(&'e Value, usize, usize)],
) -> Vec<Vec<(&'e Value, usize, usize)>> {
    let mut neighbors = vec![Vec::new(); corners];
    for (_, low, high) in lines {
        for (from, to) in [(low, high), (high, low)] {
            if let Some(row) = neighbors.get_mut(*from) {
                row.push(*to);
            }
        }
    }
    let mut part_of = vec![usize::MAX; corners];
    let mut parts = 0;
    for start in 0..corners {
        let mut open = vec![start];
        let mut grew = false;
        while let Some(corner) = open.pop() {
            let Some(part) = part_of.get_mut(corner).filter(|part| **part == usize::MAX) else {
                continue;
            };
            *part = parts;
            grew = true;
            open.extend(neighbors.get(corner).into_iter().flatten());
        }
        parts += usize::from(grew);
    }
    let mut grouped = vec![Vec::new(); parts];
    for line in lines {
        if let Some(group) = part_of.get(line.1).and_then(|part| grouped.get_mut(*part)) {
            group.push(*line);
        }
    }
    grouped
}

/// Whether the lines of one part are a strictly convex outline, every side of it one whole
/// line, plus lines between its corners. Those run inside it, so the areas they divide it into
/// make up the outline. Two crossed sides leave the outline without two of its sides.
fn divided_convex_outline(points: &[[f64; 2]], part: &[(&Value, usize, usize)]) -> bool {
    let corners: std::collections::BTreeSet<usize> = part
        .iter()
        .flat_map(|(_, low, high)| [*low, *high])
        .collect();
    let mut around: Vec<(usize, [f64; 2])> = corners
        .iter()
        .filter_map(|corner| Some((*corner, *points.get(*corner)?)))
        .collect();
    if around.len() < 4 {
        return false;
    }
    let count = around.len() as f64;
    let center = around.iter().fold([0.0, 0.0], |sum, (_, point)| {
        [sum[0] + point[0] / count, sum[1] + point[1] / count]
    });
    let angle = |point: &[f64; 2]| (point[1] - center[1]).atan2(point[0] - center[0]);
    around.sort_by(|a, b| angle(&a.1).total_cmp(&angle(&b.1)));
    let stated: std::collections::BTreeSet<(usize, usize)> =
        part.iter().map(|(_, low, high)| (*low, *high)).collect();
    let next = around.iter().cycle().skip(1);
    let after = around.iter().cycle().skip(2);
    around.iter().zip(next).zip(after).all(|((a, b), c)| {
        let first = [b.1[0] - a.1[0], b.1[1] - a.1[1]];
        let second = [c.1[0] - b.1[0], c.1[1] - b.1[1]];
        let turn = first[0] * second[1] - first[1] * second[0];
        let scale = first[0].hypot(first[1]) * second[0].hypot(second[1]);
        turn > scale * 1e-9 && stated.contains(&(a.0.min(b.0), a.0.max(b.0)))
    })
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
            // Text and block instances put more than a curve on the sketch; a text this far is
            // one `sketch_text` could not read.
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
        // Already the row the writer reads (`sketch_text`).
        Some("text") => {
            let mut row = body.clone();
            if let Some(object) = row.as_object_mut() {
                object.insert("kind".to_owned(), json!("text"));
            }
            Ok(row)
        }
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
    #[cfg(test)]
    fn resolve_region(&self, sketch: &str, region: &Value) -> Result<Value, String> {
        let mut regions = self.resolve_regions(sketch, region, false)?;
        regions.pop().ok_or_else(|| "no region".to_owned())
    }

    /// The regions a stated region means: one, unless its outer boundary is several loops side
    /// by side and the feature takes `several` regions.
    fn resolve_regions(
        &self,
        sketch: &str,
        region: &Value,
        several: bool,
    ) -> Result<Vec<Value>, String> {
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
        if !region.is_object() {
            return Err("the region is not stated".into());
        }
        let resolve = |boundary: &Value, hole| {
            if fragmented {
                fragments::loops(boundary, &curves, self.rounding)
            } else if boundary
                .as_array()
                .is_some_and(|edges| edges.iter().any(|edge| edge.get("interval").is_some()))
            {
                Ok(Loops::One(boundary.clone()))
            } else {
                fragments::whole_loops(boundary, &curves, hole)
            }
        };
        let outer = resolve(region.get("outer").unwrap_or(&Value::Null), false)?;
        let stated = rows(region, "holes")
            .map(|hole| match resolve(hole, true)? {
                Loops::One(ring) => Ok(ring),
                _ => Err(
                    "one of its stated holes is several separate closed loops; this is not supported yet"
                        .to_owned(),
                ),
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !stated.is_empty() && !matches!(outer, Loops::One(_)) {
            return Err("its outer boundary is several separate closed loops and it also states holes; this is not supported yet".into());
        }
        let with = |outer: Value, holes: Vec<Value>| {
            let mut result = region.clone();
            if let Some(fields) = result.as_object_mut() {
                fields.insert("outer".into(), outer);
                fields.insert("holes".into(), json!(holes));
            }
            result
        };
        Ok(match outer {
            Loops::One(ring) => vec![with(ring, stated)],
            Loops::Holed { outer, holes } => vec![with(outer, holes)],
            Loops::Several(rings) if several => {
                rings.into_iter().map(|ring| with(ring, vec![])).collect()
            }
            Loops::Several(rings) => {
                return Err(format!(
                    "its boundary is {} separate closed loops side by side, but this feature takes one region; this is not supported yet",
                    rings.len()
                ))
            }
        })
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
        // The table lists every loop; the consumer decides whether it takes several regions.
        let mut stated = Vec::new();
        for region in self.regions.get(sketch).into_iter().flatten() {
            stated.extend(
                self.resolve_regions(sketch, region, true)
                    .unwrap_or_default(),
            );
        }
        for region in &stated {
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
        if boundaries.is_empty() {
            let boundary = self.solid_boundary(sketch);
            let helpers_removed = self.without_helpers(sketch, &boundary);
            let Ok(filtered) = self.curve_boundary(sketch, &helpers_removed) else {
                return boundaries;
            };
            // Only a sketch that lost points or helpers here states its loops this way. For any
            // other sketch without a stated profile, the writer infers one and checks the body.
            if filtered.as_array().map(Vec::len) != boundary.as_array().map(Vec::len) {
                let rings = match self.prove_curve_boundary(sketch, &filtered) {
                    Ok(Loops::One(_)) => vec![(filtered, false)],
                    Ok(Loops::Holed { outer, holes }) => std::iter::once((outer, false))
                        .chain(holes.into_iter().map(|hole| (hole, true)))
                        .collect(),
                    Ok(Loops::Several(rings)) => {
                        rings.into_iter().map(|ring| (ring, false)).collect()
                    }
                    Err(_) => vec![],
                };
                boundaries.extend(
                    rings
                        .iter()
                        .filter_map(|(ring, hole)| self.whole_boundary(sketch, ring, *hole)),
                );
                return boundaries;
            }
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

    /// The sketch operands a selection names, for a feature that takes one region for each
    /// region it states.
    pub(super) fn selected(&self, selection: &Value, sketch: &str) -> Value {
        self.selected_regions(selection, sketch, false)
    }

    /// [`Self::selected`], where `several` says that the feature takes a stated region that
    /// turns out to be several regions side by side.
    pub(super) fn selected_regions(&self, selection: &Value, sketch: &str, several: bool) -> Value {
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
        // One stated region can be many, so the sketch's table is read once for all of them.
        let table = std::cell::OnceCell::new();
        let regions: Vec<Value> = selection
            .pointer("/picks/value")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|pick| pick.pointer("/target/value/region"))
            .enumerate()
            .flat_map(|(region_index, region)| {
                match self.resolve_regions(sketch, region, several) {
                    Ok(regions) => regions.iter().map(|region| self.region_row(sketch, region_index, region, &table)).collect(),
                    Err(reason) => {
                        if std::env::var_os("DUTCHMAN_REGION_COUNTS").is_some() {
                            let curve_kind = ["point", "reference_line", "ellipse", "elliptical_arc", "nurbs"]
                                .into_iter().find(|kind| reason.contains(&format!("intersections with {kind} "))).unwrap_or("other");
                            let check = if reason.contains("cut count mismatch") { "cut_count" }
                                else if reason.contains("not uniquely closed") && !reason.contains("unmatched ends=0 ") { "open_chain" }
                                else if reason.contains("not uniquely closed") { "ambiguous_chain" }
                                else if reason.contains("separate closed loops") { "separate_loops" }
                                else if reason.contains("intersections with") { "curve_kind" }
                                else if reason.contains("coincident") { "coincident_carriers" }
                                else { "missing_or_unsupported_data" };
                            let edges: Vec<_> = region.get("outer").into_iter().chain(rows(region, "holes"))
                                .flat_map(|r| r.as_array().into_iter().flatten()).collect();
                            eprintln!("REGION_COUNTS region={} rejected={} curve_kind={} edges={} fragments={}", region_index, check, curve_kind, edges.len(),
                                edges.iter().filter(|e| e.get("fragment").is_some()).count());
                        }
                        vec![json!({"kind":"unresolved", "reason":reason})]
                    }
                }
            })
            .collect();
        if regions.is_empty() {
            json!({"kind": "sketch", "value": sketch})
        } else {
            json!({"kind": "sketch_regions", "value": {"sketch": sketch, "regions": regions}})
        }
    }

    fn loop_table(&self, sketch: &str) -> LoopTable {
        self.boundaries(sketch)
            .into_iter()
            .map(|stated| {
                let outer = self
                    .whole_boundary(sketch, &stated, false)
                    .or_else(|| self.retraced_outline(sketch, &stated));
                let inner = self.whole_boundary(sketch, &stated, true);
                (stated, outer, inner)
            })
            .collect()
    }

    /// The row of one resolved region: its loops in the sketch's table, or its own trimmed
    /// boundaries.
    fn region_row(
        &self,
        sketch: &str,
        region_index: usize,
        region: &Value,
        table: &std::cell::OnceCell<LoopTable>,
    ) -> Value {
        if std::env::var_os("DUTCHMAN_REGION_COUNTS").is_some() {
            let edges: Vec<_> = region
                .get("outer")
                .into_iter()
                .chain(
                    region
                        .get("holes")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .filter_map(Value::as_array)
                .flatten()
                .collect();
            eprintln!(
                "REGION_COUNTS region={} design_edges={} fragments={} intervals={} directions={}",
                region_index,
                edges.len(),
                edges.iter().filter(|e| e.get("fragment").is_some()).count(),
                edges.iter().filter(|e| e.get("interval").is_some()).count(),
                edges.iter().filter(|e| e.get("reversed").is_some()).count()
            );
        }
        // Keep each consumer's boundaries local to its selection. A different
        // consumer may select a trimmed portion of the same sketch.
        let ring = |boundary: &Value| {
            json!(boundary
                .as_array()
                .into_iter()
                .flatten()
                .map(|edge| {
                    let mut row = json!({"entity": edge.get("entity"),
                    "reversed": edge.get("reversed").and_then(Value::as_bool).unwrap_or(false)});
                    if let Some(range) = edge.get("interval") {
                        if let Some(fields) = row.as_object_mut() {
                            fields.insert("parameter_range".into(), range.clone());
                        }
                    }
                    row
                })
                .collect::<Vec<_>>())
        };
        let whole = region
            .get("outer")
            .into_iter()
            .chain(
                region
                    .get("holes")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .flat_map(|ring| ring.as_array().into_iter().flatten())
            .all(|edge| edge.get("interval").is_none());
        if whole {
            let table = table.get_or_init(|| self.loop_table(sketch));
            let index = |ring: &Value, hole: bool| {
                let value = self.whole_boundary(sketch, ring, hole)?;
                table.iter().position(|(stated, outer, inner)| {
                    *stated == value || (if hole { inner } else { outer }).as_ref() == Some(&value)
                })
            };
            return json!({"kind":"loops", "outer":region.get("outer").and_then(|ring| index(ring, false)),
                "holes":region.get("holes").and_then(Value::as_array).into_iter().flatten()
                    .map(|ring| index(ring, true)).collect::<Vec<_>>()});
        }
        let outer = ring(region.get("outer").unwrap_or(&Value::Null));
        let holes: Vec<Value> = region
            .get("holes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(ring)
            .collect();
        json!({"kind":"trimmed", "outer_boundary":outer, "hole_boundaries":holes})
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

/// The pairs an equality `row` of more than two members states beside `projected`, its first
/// two: the first member with each further one.
fn more_equal(row: &Value, projected: &Value) -> Vec<Value> {
    if projected
        .pointer("/definition/kind")
        .and_then(Value::as_str)
        != Some("equal")
    {
        return Vec::new();
    }
    let members = row
        .pointer("/relation/value/members")
        .and_then(Value::as_array);
    members
        .into_iter()
        .flatten()
        .enumerate()
        .skip(2)
        .filter_map(|(n, member)| {
            let mut pair = projected.clone();
            let id = format!("{}:{n}", text(projected, "id")?);
            pair.as_object_mut()?.insert("id".into(), json!(id));
            let definition = pair.get_mut("definition")?.as_object_mut()?;
            definition.insert("second".into(), payload(member).clone());
            Some(pair)
        })
        .collect()
}

/// A linear sketch pattern as the mapper's grid of instances: one or two directions with their
/// counts and pitches, and the entities at each place, the seeds at the first. `None` when a
/// place of the grid has no instance, or an amount is neither a number nor a parameter's.
fn rectangular_pattern(design: &Value, pattern: &Value) -> Option<Value> {
    let layout = pattern.get("layout")?;
    if kind(layout) != Some("linear") {
        return None;
    }
    // An amount, the parameter that gives it, and whether it is taken the other way round.
    let amount = |value: &Value| -> Option<(f64, Option<String>, bool)> {
        if let Some(number) = super::json::literal(value).and_then(Value::as_f64) {
            return Some((number, None, false));
        }
        let negated = kind(value)? == "negated";
        if !negated && kind(value)? != "parameter" {
            return None;
        }
        let id = payload(value).as_str()?;
        let mut matches = rows(design, "parameters").filter(|p| text(p, "id") == Some(id));
        let number = payload(matches.next()?.get("value")?).as_f64()?;
        matches
            .next()
            .is_none()
            .then(|| (number, Some(id.to_owned()), negated))
    };
    let mut directions = Vec::new();
    let mut counts = Vec::new();
    for row in payload(layout).get("directions")?.as_array()? {
        let direction = row.get("direction")?;
        let spacing = row.get("spacing")?;
        if kind(direction) != Some("angle")
            || kind(spacing) != Some("pitch")
            || row.get("sides").is_some_and(|sides| !sides.is_null())
        {
            return None;
        }
        let angle = super::json::literal(payload(direction))?.as_f64()?;
        let (count, count_parameter, _) = amount(payload(spacing).get("count")?)?;
        if !(1.0..=500.0).contains(&count) || count.fract() != 0.0 {
            return None;
        }
        // A pitch taken the other way round runs against the direction.
        let (pitch, pitch_parameter, against) = amount(payload(spacing).get("pitch")?)?;
        let sign = if against { -1.0 } else { 1.0 };
        let part = |value: f64| {
            if value.abs() < 1e-12 {
                0.0
            } else {
                sign * value
            }
        };
        counts.push(count as usize);
        directions.push(json!({"direction": [part(angle.cos()), part(angle.sin())],
            "count": count as usize, "count_parameter": count_parameter,
            "spacing": pitch, "spacing_parameter": pitch_parameter}));
    }
    let (first, second) = match counts.as_slice() {
        [first] => (*first, 1),
        [first, second] => (*first, *second),
        _ => return None,
    };
    if first.checked_mul(second)? > 500 {
        return None;
    }
    let mut placed = std::collections::BTreeMap::new();
    placed.insert((0, 0), pattern.get("seeds")?.clone());
    for instance in pattern.get("instances")?.as_array()? {
        let index = instance.get("index")?.as_array()?;
        let at = |place: usize| -> Option<usize> {
            index
                .get(place)
                .map_or(Some(0), |at| usize::try_from(at.as_u64()?).ok())
        };
        if instance.get("suppressed").and_then(Value::as_bool) == Some(true)
            || placed
                .insert((at(0)?, at(1)?), instance.get("entities")?.clone())
                .is_some()
        {
            return None;
        }
    }
    let grid = (0..first)
        .map(|i| {
            (0..second)
                .map(|j| Some(json!({"entities": placed.remove(&(i, j))?})))
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    placed
        .is_empty()
        .then(|| json!({"directions": directions, "rows": grid}))
}

/// The curves of an offset group: the sources, then their copies. Fusion lists a group twice, first
/// in drawing order and then along the chain; the second list is the one kept here. Where every
/// source has a copy they are in the same order, but a source added later stands last, and a copy
/// that closed up is missing, so only the curves themselves say which belong together.
fn listed_offset_group(relation: &Value) -> Option<Vec<&str>> {
    let v = payload(relation);
    if kind(relation) != Some("native") || text(v, "kind") != Some("f3d:offset") {
        return None;
    }
    let members = v
        .get("operands")?
        .as_array()
        .filter(|operands| operands.len() <= 10_000)?
        .iter()
        .map(|operand| {
            (kind(operand) == Some("entity"))
                .then(|| payload(operand).as_str())
                .flatten()
        })
        .collect::<Option<Vec<_>>>()?;
    let count = members.len() / 2;
    if count < 2 || members.len() != count * 2 {
        return None;
    }
    let (drawn, chain) = members.split_at(count);
    let all = |half: &[&str]| -> std::collections::BTreeSet<String> {
        half.iter().map(|id| (*id).to_owned()).collect()
    };
    (all(drawn) == all(chain) && all(chain).len() == count).then(|| chain.to_vec())
}

/// The end of the id of the row that holds the pairs of an offset whose copies lie on the other
/// side of their sources, seen along the curves. The rest of the id is the row of the other pairs.
const OPPOSITE: &str = "/opposite-offset";

/// The row an offset row was split from by the side its copies lie on, or itself.
fn offset_base(row: &Value) -> Option<&str> {
    let id = text(row, "id")?;
    Some(id.strip_suffix(OPPOSITE).unwrap_or(id))
}

/// The curves of the offset group `row` states ([`listed_offset_group`]), or whose sources it pairs
/// with their copies, together with the pairs of the same offset on the other side.
fn offset_group<'a>(design: &'a Value, row: &'a Value) -> Option<Vec<&'a str>> {
    let relation = row.get("relation")?;
    if kind(relation) != Some("offset") {
        return listed_offset_group(relation);
    }
    let base = offset_base(row)?;
    let mut sources = Vec::new();
    let mut copies = Vec::new();
    for part in rows(design, "sketch_constraints").filter(|part| offset_base(part) == Some(base)) {
        let relation = part.get("relation")?;
        if kind(relation) != Some("offset") || text(part, "sketch") != text(row, "sketch") {
            return None;
        }
        for pair in payload(relation).get("pairs")?.as_array()? {
            let [source, copy] = pair.as_array()?.as_slice() else {
                return None;
            };
            sources.push(source.as_str()?);
            copies.push(copy.as_str()?);
        }
    }
    (2..=5_000).contains(&sources.len()).then(|| {
        sources.append(&mut copies);
        sources
    })
}

/// The curve an offset relation names, and its copy.
fn offset_pair(relation: &Value) -> Option<[&str; 2]> {
    if kind(relation) != Some("offset") {
        return None;
    }
    let [pair] = payload(relation).get("pairs")?.as_array()?.as_slice() else {
        return None;
    };
    let [source, copy] = pair.as_array()?.as_slice() else {
        return None;
    };
    Some([source.as_str()?, copy.as_str()?])
}

/// The parameter an offset relation is dimensioned by.
fn offset_parameter(relation: &Value) -> Option<&str> {
    let distance = payload(relation).get("distance")?;
    (kind(relation) == Some("offset") && matches!(kind(distance), Some("parameter" | "negated")))
        .then(|| payload(distance).as_str())
        .flatten()
}

/// The offset `row` states. A dimensioned offset names one curve and its copy; the group the two
/// belong to is offset with them. A relation that repeats what a dimensioned one says is `stated`
/// there and adds nothing.
fn offset(design: &Value, row: &Value) -> Option<Value> {
    let relation = row.get("relation")?;
    let others = || {
        rows(design, "sketch_constraints").filter(|other| {
            text(other, "sketch") == text(row, "sketch")
                && other.get("active").is_none_or(|active| {
                    kind(active) == Some("literal") && payload(active).as_bool() == Some(true)
                })
        })
    };
    let within = |pair: &[&str; 2], group: &[&str]| pair.iter().all(|curve| group.contains(curve));
    let dimensioned = || {
        others()
            .filter_map(|other| other.get("relation"))
            .filter(|other| offset_parameter(other).is_some())
            .filter_map(offset_pair)
    };
    let is_split_off = |row: &Value| {
        offset_base(row) != text(row, "id")
            && others().any(|other| text(other, "id") == offset_base(row))
    };
    let own = offset_parameter(relation);
    if let Some(group) = offset_group(design, row) {
        let stated = is_split_off(row) || dimensioned().any(|pair| within(&pair, &group));
        if let (Some(parameter), false) = (own, stated) {
            let pair = [group.first()?, group.get(group.len() / 2)?];
            return Some(
                json!({"kind":"offset", "pair":pair, "groups":[group], "stated":false,
                "parameter":parameter}),
            );
        }
        return Some(json!({"kind":"offset", "groups":[group], "stated":stated}));
    }
    let pair = offset_pair(relation)?;
    Some(match own {
        Some(parameter) => {
            let groups: Vec<Vec<&str>> = others()
                .filter(|other| !is_split_off(other))
                .filter_map(|other| offset_group(design, other))
                .filter(|group| within(&pair, group))
                .collect();
            json!({"kind":"offset", "pair":pair, "groups":groups, "stated":false,
                "parameter":parameter})
        }
        None => json!({"kind":"offset", "pair":pair, "groups":[],
            "stated":dimensioned().any(|other| other == pair)}),
    })
}

/// Relations whose operands have a direct counterpart in the mapper's planar rows.
pub(super) fn constraints(design: &Value, sketches: &[Value]) -> Vec<Value> {
    let roles = loci::Roles::new(design);
    let project = |row: &Value| -> Option<Value> {
        let sketch = text(row, "sketch")?;
        let relation = row.get("relation")?;
        let v = payload(relation);
        let entity = |key: &str| v.get(key).and_then(|o| payload(o).as_str());
        let parameter = || {
            let quantity = v.get("value")?;
            if kind(quantity) != Some("parameter") {
                return None;
            }
            let id = payload(quantity).as_str()?;
            let mut matches = rows(design, "parameters").filter(|p| text(p, "id") == Some(id));
            let parameter = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            // A binding does not require a cached number. The writer can use the
            // solved geometry while retaining the source expression's identity.
            parameter
                .get("value")
                .is_none_or(|value| {
                    kind(value) == Some("number")
                        && payload(value).as_f64().is_some_and(f64::is_finite)
                })
                .then_some(id)
        };
        let locus = |key: &str| {
            let operand = v.get(key)?;
            if kind(operand) != Some("entity") {
                return None;
            }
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
            "length" | "distance" | "radial" | "angle" if parameter().is_none() => {
                json!({"kind":"native", "native_kind":"dimension with unresolved parameter",
                    "entities":[], "operands":[], "native_properties":{}})
            }
            "coincident"
                if v.get("contact").is_none_or(Value::is_null)
                    && (locus("a").is_some() || locus("b").is_some())
                    && ((v.pointer("/a/kind").and_then(Value::as_str) == Some("frame")
                        && v.pointer("/a/value").and_then(Value::as_str) == Some("origin"))
                        || (v.pointer("/b/kind").and_then(Value::as_str) == Some("frame")
                            && v.pointer("/b/value").and_then(Value::as_str)
                                == Some("origin"))) =>
            {
                let point = locus("a").or_else(|| locus("b"))?;
                json!({"kind":"point_coordinate_values", "point":point,
                    "values":[0.0,0.0]})
            }
            "coincident"
                if locus("a").is_some()
                    && locus("b").is_some()
                    && v.get("contact").is_none_or(Value::is_null) =>
            {
                json!({"kind":"coincident_loci", "loci":[locus("a")?, locus("b")?]})
            }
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
            "tangent" if v.get("contact").is_some() => match roles.contact(sketch, v) {
                Some((first, second)) => {
                    json!({"kind":"tangent_loci","first":first,"second":second})
                }
                None => json!({"kind":"native","native_kind":"tangent with unresolved contact",
                        "entities":[],"operands":[],"native_properties":{}}),
            },
            k @ ("parallel" | "perpendicular" | "concentric" | "collinear" | "tangent"
            | "curvature") => json!({"kind": k, "first": entity("a")?, "second": entity("b")?}),
            "midpoint" if entity("of").is_some() => {
                let point = v.get("point").and_then(Value::as_str)?;
                json!({"kind": "midpoint", "point": roles.locus(sketch, point)?, "entity": entity("of")?})
            }
            "fixed" => json!({"kind": "fixed", "entity": entity("of")?}),
            "equal" => {
                // Every further member is paired with the first in `more_equal`.
                let members = v.get("members")?.as_array()?;
                let [a, b, ..] = members.as_slice() else {
                    return None;
                };
                json!({"kind": "equal", "first": payload(a), "second": payload(b)})
            }
            // Between two lines: neither has a point to measure from.
            "distance"
                if v.get("doubled").and_then(Value::as_bool) != Some(true)
                    && v.get("along")
                        .and_then(kind)
                        .is_none_or(|along| along == "aligned")
                    && entity("a").is_some_and(is_line)
                    && entity("b").is_some_and(is_line)
                    && entity("a") != entity("b") =>
            {
                json!({"kind":"distance", "entities":[entity("a")?, entity("b")?],
                    "parameter":parameter()?})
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
                    && matches!(
                        (kind(&first), kind(&second)),
                        (Some("start"), Some("end")) | (Some("end"), Some("start"))
                    )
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
                if v.get("along")
                    .and_then(kind)
                    .is_none_or(|along| along == "aligned") =>
            {
                let operand = |key: &str| {
                    let operand = v.get(key)?;
                    (kind(operand) == Some("entity"))
                        .then(|| payload(operand).as_str())
                        .flatten()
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
            "length" => {
                json!({"kind": "distance", "entities": v.get("of")?, "parameter": parameter()?})
            }
            "radial" => {
                json!({"kind": text(v, "measure")?, "entity": v.get("of")?, "parameter": parameter()?})
            }
            "angle" => {
                let operands = v.pointer("/between/value")?.as_array()?;
                let [a, b] = operands.as_slice() else {
                    return None;
                };
                json!({"kind": "angle", "first": payload(a), "second": payload(b), "parameter": parameter()?})
            }
            "native" if text(v, "kind") == Some("polygon") => {
                let operands = v
                    .get("operands")?
                    .as_array()
                    .filter(|rows| rows.len() <= 10_000)?
                    .iter()
                    .map(|operand| {
                        (kind(operand) == Some("entity"))
                            .then(|| payload(operand).as_str())
                            .flatten()
                    })
                    .collect::<Option<Vec<_>>>()?;
                if operands.len() > 10_000 || !v.get("values")?.as_array()?.is_empty() {
                    return None;
                }
                json!({"kind":"polygon","polygon":{"entities":operands}})
            }
            "native"
                if matches!(
                    text(v, "kind"),
                    Some(
                        "arc_angle"
                            | "polar_distance"
                            | "equal_distance"
                            | "midpoint_coordinate"
                            | "parallel_line_set_distance"
                    )
                ) =>
            {
                let operands = v
                    .get("operands")?
                    .as_array()
                    .filter(|rows| rows.len() <= 10_000)?;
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
                    "arc_angle" if operands.len() == 1 && values.len() == 1 => {
                        json!({"kind":"arc_angle","entity":payload(operands.first()?),"angle":number(0)?})
                    }
                    "polar_distance" if operands.len() == 2 && values.len() == 3 => {
                        json!({"kind":"polar_distance","first":point(0)?,"second":point(1)?,"distance":number(0)?,"angle":number(1)?,"distance_parameter":parameter(2)?})
                    }
                    "equal_distance" if operands.len() == 4 && values.is_empty() => {
                        json!({"kind":"equal_distance","first":{"first":point(0)?,"second":point(1)?},"second":{"first":point(2)?,"second":point(3)?}})
                    }
                    "midpoint_coordinate" if operands.len() == 2 && values.len() == 2 => {
                        let axis = match number(0)? {
                            0.0 => "u",
                            1.0 => "v",
                            _ => return None,
                        };
                        json!({"kind":"midpoint_coordinate","first":point(0)?,"second":point(1)?,"axis":axis,"value":number(1)?})
                    }
                    "parallel_line_set_distance" if values.len() == 2 => {
                        let split = number(0)?;
                        if split < 1.0 || split.fract() != 0.0 || split >= operands.len() as f64 {
                            return None;
                        }
                        let ids = operands
                            .iter()
                            .map(|operand| {
                                (kind(operand) == Some("entity"))
                                    .then(|| payload(operand).as_str())
                                    .flatten()
                            })
                            .collect::<Option<Vec<_>>>()?;
                        let (first, second) = ids.split_at(split as usize);
                        json!({"kind":"parallel_line_set_distance","first":first,"second":second,"parameter":parameter(1)?})
                    }
                    _ => return None,
                }
            }
            "native" if text(v, "kind") == Some("disabled") => json!({"kind":"disabled"}),
            "offset" | "native"
                if offset_pair(relation).is_some() || offset_group(design, row).is_some() =>
            {
                offset(design, row)?
            }
            "pattern" => match rectangular_pattern(design, v) {
                Some(pattern) => json!({"kind":"rectangular_pattern","pattern":pattern}),
                None => json!({"kind":"native","native_kind":"sketch pattern","entities":[],
                    "operands":[],"native_properties":{}}),
            },
            "native" => {
                // Preserve only a complete list of neutral entity identities. Dropping
                // an unresolved operand could turn a different relation into a pair.
                let entities = v
                    .get("operands")
                    .and_then(Value::as_array)
                    .filter(|operands| operands.len() <= 10_000)
                    .and_then(|operands| {
                        operands
                            .iter()
                            .map(|operand| {
                                (kind(operand) == Some("entity"))
                                    .then(|| payload(operand).as_str())
                                    .flatten()
                            })
                            .collect::<Option<Vec<_>>>()
                    })
                    .filter(|_| {
                        v.get("values")
                            .and_then(Value::as_array)
                            .is_some_and(Vec::is_empty)
                    })
                    .unwrap_or_default();
                json!({"kind":"native", "native_kind":text(v,"kind").unwrap_or("design relation"),
                    "entities":entities, "operands":[], "native_properties":{}})
            }
            _ => {
                json!({"kind": "native", "native_kind": text(v, "kind").unwrap_or("design relation"),
                "entities": [], "operands": [], "native_properties": {}})
            }
        };
        let mut projected =
            json!({"id": row.get("id")?, "sketch": sketch, "definition": definition});
        // A dimension whose parameter geometry determines is a reference dimension: it reports
        // the value the sketch has and drives nothing.
        let reference = v
            .get("value")
            .filter(|quantity| kind(quantity) == Some("parameter"))
            .and_then(|quantity| payload(quantity).as_str())
            .or_else(|| offset_parameter(relation))
            .and_then(|id| rows(design, "parameters").find(|p| text(p, "id") == Some(id)))
            .is_some_and(|parameter| {
                parameter
                    .pointer("/definition/kind")
                    .and_then(Value::as_str)
                    == Some("driven")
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
    };
    let mut projected_rows: Vec<Value> = rows(design, "sketch_constraints")
        .filter(|row| {
            text(row, "sketch")
                .is_some_and(|sketch| sketches.iter().any(|s| text(s, "id") == Some(sketch)))
        })
        .flat_map(|row| match project(row) {
            Some(projected) => {
                let mut out = more_equal(row, &projected);
                out.insert(0, projected);
                out
            }
            // Not read, which the writer counts as not carried.
            None => vec![json!({"id": row.get("id"), "sketch": row.get("sketch"),
                "definition": {"kind":"native", "native_kind": format!("{} relation",
                    row.get("relation").and_then(kind).unwrap_or("unknown")),
                    "entities":[], "operands":[], "native_properties":{}}})],
        })
        .collect();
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
    fn dimensions_keep_expression_bindings_without_numeric_caches() {
        for (relation, expected) in [
            (
                json!({"kind":"length","value":{"of":["line"],"value":{"kind":"parameter","value":"d"}}}),
                "distance",
            ),
            (
                json!({"kind":"radial","value":{"measure":"diameter","of":"circle","value":{"kind":"parameter","value":"d"}}}),
                "diameter",
            ),
        ] {
            let mut design = json!({"parameters":[{"id":"d","definition":{"kind":"expression","value":{"kind":"neutral","value":{"text":"6[mm]","refs":[],"measures":[]}}}}],
                "sketch_constraints":[{"id":"c","sketch":"s","relation":relation}]});
            let sketches = [json!({"id":"s"})];
            assert_eq!(
                constraints(&design, &sketches)[0]["definition"]["kind"],
                expected
            );
            design["parameters"][0]["value"] = json!({"kind":"number","value":null});
            assert_eq!(
                constraints(&design, &sketches)[0]["definition"]["kind"],
                "native"
            );
            design["parameters"] = json!([]);
            assert_eq!(
                constraints(&design, &sketches)[0]["definition"]["kind"],
                "native"
            );
        }
    }

    #[test]
    fn onshape_port_dimension_binding_requires_unique_parameter_and_finite_cache() {
        let mut design = json!({"parameters":[{"id":"d"}],
            "sketch_constraints":[{"id":"c","sketch":"s","relation":{
                "kind":"length","value":{"of":["line"],"value":{"kind":"parameter","value":"d"}}}}]});
        let sketches = [json!({"id":"s"})];
        for cache in [
            json!({"kind":"number","value":2.0}),
            json!({"kind":"text","value":"2"}),
            json!(null),
        ] {
            design["parameters"][0]["value"] = cache.clone();
            let expected = if cache["kind"] == "number" {
                "distance"
            } else {
                "native"
            };
            assert_eq!(
                constraints(&design, &sketches)[0]["definition"]["kind"],
                expected
            );
        }
        design["parameters"] = json!([{"id":"d"},{"id":"d"}]);
        assert_eq!(
            constraints(&design, &sketches)[0]["definition"]["kind"],
            "native"
        );
    }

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
    fn a_distance_between_two_lines_names_the_lines_themselves() {
        let line = |id: &str| json!({"id":id,"sketch":"s","definition":{"kind":"free","value":{"kind":"line"}}});
        let mut design = json!({"parameters":[{"id":"d","value":{"kind":"number","value":1.0}}],
            "sketch_entities":[line("a"),line("b")],
            "sketch_constraints":[{"id":"c","sketch":"s","relation":{"kind":"distance","value":{
                "a":{"kind":"entity","value":"a"},"b":{"kind":"entity","value":"b"},
                "along":{"kind":"aligned"},"value":{"kind":"parameter","value":"d"}}}}]});
        let definition =
            |design: &Value| constraints(design, &[json!({"id":"s"})])[0]["definition"].clone();
        assert_eq!(
            definition(&design),
            json!({"kind":"distance","entities":["a","b"],"parameter":"d"})
        );
        // One of them a point: measured from it, as before.
        design["sketch_entities"][1]["definition"]["value"]["kind"] = json!("point");
        assert_eq!(definition(&design)["kind"], "distance_loci");
    }

    #[test]
    fn an_equality_of_many_members_ties_each_to_the_first() {
        let member = |id: &str| json!({"kind":"entity","value":id});
        let design = json!({"sketch_constraints":[{"id":"c","sketch":"s","relation":{
            "kind":"equal","value":{"members":[member("a"),member("b"),member("d"),member("e")]}}}]});
        let projected = constraints(&design, &[json!({"id":"s"})]);
        let ties: Vec<_> = projected
            .iter()
            .map(|row| (&row["definition"]["first"], &row["definition"]["second"]))
            .collect();
        assert_eq!(json!(ties), json!([["a", "b"], ["a", "d"], ["a", "e"]]));
        let ids: std::collections::BTreeSet<_> =
            projected.iter().map(|row| row["id"].as_str()).collect();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn a_relation_that_is_not_read_stays_as_a_native_one() {
        let design = json!({"sketch_constraints":[
            {"id":"c","sketch":"s","relation":{"kind":"equal","value":{"members":[]}}},
            {"id":"other","sketch":"elsewhere","relation":{"kind":"equal","value":{"members":[]}}}]});
        let projected = constraints(&design, &[json!({"id":"s"})]);
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0]["id"], "c");
        assert_eq!(projected[0]["definition"]["native_kind"], "equal relation");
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
    fn a_dimensioned_offset_carries_its_group() {
        let entity = |id: &str| json!({"kind":"entity","value":id});
        let group = |ids: &[&str]| {
            json!({"kind":"native","value":{"kind":"f3d:offset", "values":[],
                "operands":ids.iter().map(|id| entity(id)).collect::<Vec<_>>()}})
        };
        let project = |relations: Vec<Value>| -> Vec<Value> {
            let rows: Vec<Value> = relations
                .into_iter()
                .enumerate()
                .map(|(i, relation)| json!({"id":format!("c{i}"),"sketch":"s","relation":relation}))
                .collect();
            constraints(&json!({"sketch_constraints":rows}), &[json!({"id":"s"})])
                .iter()
                .map(|row| row["definition"].clone())
                .collect()
        };
        let dimension = json!({"kind":"offset","value":{"pairs":[["b","y"]],
            "distance":{"kind":"negated","value":"d"}}});
        let literal = json!({"kind":"offset","value":{"pairs":[["b","y"]],
            "distance":{"kind":"literal","value":2.0}}});
        let chain = group(&["a", "b", "y", "x", "b", "a", "y", "x"]);
        assert_eq!(
            project(vec![chain.clone(), dimension.clone(), literal.clone()]),
            vec![
                json!({"kind":"offset","groups":[["b","a","y","x"]],"stated":true}),
                json!({"kind":"offset","pair":["b","y"],"groups":[["b","a","y","x"]],
                    "stated":false,"parameter":"d"}),
                json!({"kind":"offset","pair":["b","y"],"groups":[],"stated":true}),
            ]
        );
        // Without a dimension the group states its own offset.
        assert_eq!(project(vec![chain])[0]["stated"], false);
        // A group read as pairs of a source and its copy says the same.
        let pairs = |distance: Value| json!({"kind":"offset","value":{"pairs":[["b","y"],["a","x"]],"distance":distance}});
        let measured = pairs(json!({"kind":"literal","value":2.0}));
        assert_eq!(
            project(vec![measured.clone(), dimension.clone()]),
            vec![
                json!({"kind":"offset","groups":[["b","a","y","x"]],"stated":true}),
                json!({"kind":"offset","pair":["b","y"],"groups":[["b","a","y","x"]],
                    "stated":false,"parameter":"d"}),
            ]
        );
        assert_eq!(project(vec![measured])[0]["stated"], false);
        assert_eq!(
            project(vec![pairs(json!({"kind":"negated","value":"d"}))]),
            vec![
                json!({"kind":"offset","pair":["b","y"],"groups":[["b","a","y","x"]],
                "stated":false,"parameter":"d"})
            ]
        );
        // Lists that name different curves are no group.
        let unlike = group(&["a", "b", "y", "x", "b", "a", "y", "z"]);
        let projected = project(vec![dimension, unlike]);
        assert_eq!(projected[0]["groups"], json!([]));
        assert_eq!(projected[1]["kind"], "native");
    }

    /// A reader that signs an offset by its side splits a group with copies on both sides.
    #[test]
    fn the_two_sides_of_an_offset_are_one_group() {
        let row = |id: &str, pairs: Value, distance: Value| {
            json!({"id":id, "sketch":"s", "relation":{"kind":"offset",
                "value":{"pairs":pairs, "distance":distance}}})
        };
        let literal = |value: f64| json!({"kind":"literal", "value":value});
        let near = row("o", json!([["a", "x"], ["b", "y"]]), literal(2.0));
        let far = row("o/opposite-offset", json!([["c", "z"]]), literal(-2.0));
        let dimension = row(
            "d",
            json!([["b", "y"]]),
            json!({"kind":"parameter", "value":"p"}),
        );
        let project = |rows: Vec<Value>| -> Vec<Value> {
            constraints(&json!({"sketch_constraints":rows}), &[json!({"id":"s"})])
                .iter()
                .map(|row| row["definition"].clone())
                .collect()
        };
        let group = json!([["a", "b", "c", "x", "y", "z"]]);
        let stated = |stated: bool| json!({"kind":"offset", "groups":group, "stated":stated});
        assert_eq!(
            project(vec![near.clone(), far.clone(), dimension]),
            vec![
                stated(true),
                stated(true),
                json!({"kind":"offset", "pair":["b", "y"], "groups":group, "stated":false,
                    "parameter":"p"}),
            ]
        );
        assert_eq!(project(vec![near, far]), vec![stated(false), stated(true)]);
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
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod separate_loop_tests {
    use super::*;

    fn round(id: &str, u: f64, radius: f64) -> Value {
        json!({"id":id,"sketch":"s","construction":false,"definition":{"kind":"free","value":{
            "kind":"circle","value":{"center":{"u":u,"v":0.},"radius":radius}}}})
    }
    fn design(entities: Vec<Value>, region: Value) -> (Value, Value) {
        let selection = json!({"picks":{"kind":"named","value":[
            {"target":{"kind":"sketch_region","value":{"sketch":"s","region":region}}}]}});
        let design = json!({"sketches":[{"id":"s"}],"sketch_entities":entities,
            "features":[{"definition":{"operation":{"value":{"profile":selection}}}}]});
        (design, selection)
    }
    fn edges(ids: &[&str]) -> Value {
        json!(ids
            .iter()
            .map(|id| json!({"entity":id}))
            .collect::<Vec<_>>())
    }

    #[test]
    fn a_loop_inside_another_becomes_its_hole_for_every_feature() {
        let (design, selection) = design(
            vec![round("in", 0., 1.), round("out", 0., 5.)],
            json!({"outer":edges(&["in","out"]),"holes":[]}),
        );
        let sketches = Sketches::new(&design);
        for several in [false, true] {
            assert_eq!(
                sketches.selected_regions(&selection, "s", several)["value"]["regions"],
                json!([{"kind":"loops","outer":0,"holes":[1]}])
            );
        }
        assert_eq!(
            sketches.boundaries("s"),
            [
                json!([{"entity":"out","reversed":false}]),
                json!([{"entity":"in","reversed":true}])
            ]
        );
    }

    #[test]
    fn disjoint_loops_need_a_feature_that_takes_several_regions() {
        let (design, selection) = design(
            vec![round("a", 0., 1.), round("b", 4., 1.)],
            json!({"outer":edges(&["a","b"]),"holes":[]}),
        );
        let sketches = Sketches::new(&design);
        let several = sketches.selected_regions(&selection, "s", true);
        assert_eq!(
            whole_loops_as_profiles(several),
            json!({"kind":"sketch_profiles","value":{"sketch":"s","profiles":[0,1]}})
        );
        let one = sketches.selected(&selection, "s");
        assert_eq!(one["value"]["regions"].as_array().unwrap().len(), 1);
        assert_eq!(one["value"]["regions"][0]["kind"], "unresolved");
        assert!(one["value"]["regions"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("2 separate closed loops side by side, but this feature takes one region"));
    }

    #[test]
    fn fragment_loops_stay_with_their_consumer() {
        let whole = |id: &str| json!({"entity":id,"fragment":{"index":0,"count":1}});
        let (design, selection) = design(
            vec![round("in", 0., 1.), round("out", 0., 5.)],
            json!({"outer":[whole("in"),whole("out")],"holes":[]}),
        );
        let sketches = Sketches::new(&design);
        let selected = sketches.selected(&selection, "s");
        let region = &selected["value"]["regions"][0];
        assert_eq!(region["kind"], "trimmed");
        assert_eq!(region["outer_boundary"][0]["entity"], "out");
        assert_eq!(region["outer_boundary"][0]["reversed"], false);
        assert_eq!(region["hole_boundaries"][0][0]["entity"], "in");
        assert_eq!(region["hole_boundaries"][0][0]["reversed"], true);
    }

    /// One picked cell of an outline that four lines divide into five cells.
    #[test]
    fn one_picked_cell_of_five_selects_only_that_cell() {
        let line = |id: &str, start: [f64; 2], end: [f64; 2]| {
            json!({"id":id,"sketch":"s","construction":false,"definition":{"kind":"free","value":{
                "kind":"line","value":{"start":{"u":start[0],"v":start[1]},
                    "end":{"u":end[0],"v":end[1]}}}}})
        };
        let entities = || {
            vec![
                line("bottom", [0., 0.], [50., 0.]),
                line("right", [50., 0.], [50., 20.]),
                line("top", [50., 20.], [0., 20.]),
                line("left", [0., 20.], [0., 0.]),
                line("d1", [10., 0.], [10., 20.]),
                line("d2", [20., 0.], [20., 20.]),
                line("d3", [30., 0.], [30., 20.]),
                line("d4", [40., 0.], [40., 20.]),
            ]
        };
        let piece = |id: &str, count: u64, ends: Option<[[f64; 2]; 2]>| {
            let mut fragment = json!({"index":2,"count":count});
            if let Some([a, b]) = ends {
                fragment["ends"] = json!([{"u":a[0],"v":a[1]},{"u":b[0],"v":b[1]}]);
            }
            json!({"entity":id,"fragment":fragment})
        };
        let stated = |count| {
            [
                piece("bottom", count, Some([[20., 0.], [30., 0.]])),
                piece("top", count, Some([[30., 20.], [20., 20.]])),
            ]
        };
        let counted = |count| [piece("bottom", count, None), piece("top", count, None)];
        let regions = |[bottom, top]: [Value; 2]| {
            let region = json!({"outer":[bottom,{"entity":"d3"},top,{"entity":"d2"}],"holes":[]});
            let (design, selection) = design(entities(), region);
            let sketches = Sketches::new(&design);
            let selected =
                whole_loops_as_profiles(sketches.selected_regions(&selection, "s", true));
            selected["value"]["regions"].as_array().unwrap().clone()
        };
        // The stated ends decide the piece, also when the file counts pieces differently.
        for picks in [stated(5), stated(7), counted(5)] {
            let regions = regions(picks);
            assert_eq!(regions.len(), 1, "{regions:?}");
            assert_eq!(regions[0]["kind"], "trimmed");
            assert_eq!(regions[0]["hole_boundaries"], json!([]));
            let outer = regions[0]["outer_boundary"].as_array().unwrap();
            let expected = [
                ("bottom", [0.4, 0.6]),
                ("d3", [0., 1.]),
                ("top", [0.4, 0.6]),
                ("d2", [0., 1.]),
            ];
            assert_eq!(outer.len(), expected.len());
            for (edge, (id, range)) in outer.iter().zip(expected) {
                assert_eq!(edge["entity"], id);
                for (at, want) in range.into_iter().enumerate() {
                    let got = edge["parameter_range"][at].as_f64().unwrap();
                    assert!((got - want).abs() < 1e-9, "{id}: {got} is not {want}");
                }
            }
        }
        // Without ends, a count the sketch does not give is refused, never widened.
        let refused = regions(counted(7));
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0]["kind"], "unresolved");
        assert!(refused[0]["reason"]
            .as_str()
            .unwrap()
            .contains("cut count mismatch"));
    }

    #[test]
    fn stated_holes_are_not_mixed_with_loops_found_in_a_boundary() {
        let entities = || vec![round("a", 0., 9.), round("b", -4., 1.), round("c", 4., 1.)];
        for (region, why) in [
            (
                json!({"outer":edges(&["a","b"]),"holes":[edges(&["c"])]}),
                "it also states holes",
            ),
            (
                json!({"outer":edges(&["a"]),"holes":[edges(&["b","c"])]}),
                "one of its stated holes is several separate closed loops",
            ),
        ] {
            let (design, _) = design(entities(), region.clone());
            let error = Sketches::new(&design)
                .resolve_regions("s", &region, true)
                .unwrap_err();
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn a_whole_sketch_with_a_point_keeps_its_hole() {
        let mut entities = vec![round("out", 0., 5.), round("in", 0., 1.)];
        entities.push(
            json!({"id":"p","sketch":"s","construction":false,"definition":{"kind":"free",
            "value":{"kind":"point","value":{"u":2.,"v":0.}}}}),
        );
        let design = json!({"sketches":[{"id":"s"}],"sketch_entities":entities,"features":[]});
        let selection = json!({"picks":{"kind":"named","value":[
            {"target":{"kind":"sketch","value":"s"}}]}});
        let sketches = Sketches::new(&design);
        let selection = sketches.profile_selection(&selection, "s").unwrap();
        assert_eq!(
            sketches.selected(&selection, "s")["value"]["regions"],
            json!([{"kind":"loops","outer":0,"holes":[1]}])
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod native_helper_tests {
    use super::*;

    fn selected(mut entities: Vec<Value>, form: &str) -> Result<Value, String> {
        entities.push(
            json!({"id":"helper", "sketch":super::super::tests::sketch_id(1),
            "construction":false,"roles":[],"definition":{"kind":"defined","value":{
                "form":{"kind":"native","value":form},"solved":null}}}),
        );
        let design = json!({"sketch_entities":entities});
        Sketches::new(&design).profile_selection(
            &json!({"picks":{"kind":"named","value":[{"target":{"kind":"sketch",
                "value":super::super::tests::sketch_id(1)}}]}}),
            &super::super::tests::sketch_id(1),
        )
    }

    #[test]
    fn whole_sketch_helpers_require_a_closed_solved_outline() {
        let (_, rectangle) = super::super::tests::square_sketch(1, 1);
        let mut circle = rectangle[0].clone();
        circle["definition"] = json!({"kind":"free","value":{"kind":"circle","value":{
            "center":{"u":0.,"v":0.},"radius":3.}}});
        for helper in ["creo:saved_dummy", "creo:point"] {
            for outline in [rectangle.clone(), vec![circle.clone()]] {
                let selection = selected(outline, helper).unwrap();
                assert_eq!(
                    selection["picks"]["value"][0]["target"]["kind"],
                    "sketch_region"
                );
            }
            let mut unsolved = rectangle.clone();
            unsolved[0]["definition"] = json!({"kind":"defined","value":{
                "form":{"kind":"native","value":"creo:line"},"solved":null}});
            assert!(selected(unsolved, helper)
                .unwrap_err()
                .contains("no solved geometry"));
            assert!(selected(rectangle.iter().skip(1).cloned().collect(), helper).is_err());
        }
        assert!(selected(rectangle.clone(), "creo:unknown").is_err());
        // A point forces proof of the remaining unknown operand too.
        let mut with_point = rectangle.clone();
        let mut point = rectangle[0].clone();
        point["id"] = json!("point");
        point["definition"] = json!({"kind":"free","value":{
            "kind":"point","value":{"u":0.,"v":0.}}});
        with_point.push(point);
        assert!(selected(with_point.clone(), "creo:unknown")
            .unwrap_err()
            .contains("no solved geometry"));
        assert_eq!(
            selected(with_point, "sldprt:text").unwrap_err(),
            "the sketch contains text, which is not projected yet"
        );
    }
    #[test]
    fn dividing_lines_and_separate_rings_keep_whole_sketch_selection() {
        let (_, rectangle) = super::super::tests::square_sketch(1, 1);
        let mut divided = rectangle.clone();
        for (id, start, end) in [("d1", (0., 0.), (10., 10.)), ("d2", (10., 0.), (0., 10.))] {
            let mut line = rectangle[0].clone();
            line["id"] = json!(id);
            line["construction"] = json!(false);
            line["definition"]["value"]["value"] = json!({
                "start":{"u":start.0,"v":start.1},"end":{"u":end.0,"v":end.1}});
            divided.push(line);
        }
        let original = super::super::tests::whole_sketch(1)["picks"].clone();
        assert_eq!(
            selected(divided.clone(), "creo:point").unwrap()["picks"],
            original
        );
        divided[0]["definition"] = json!({"kind":"defined","value":{
            "form":{"kind":"native","value":"creo:line"},"solved":null}});
        assert!(selected(divided, "creo:point").is_err());
        let mut separate = rectangle.clone();
        for (i, mut line) in rectangle.into_iter().enumerate() {
            line["id"] = json!(format!("other{i}"));
            for endpoint in ["start", "end"] {
                let u = line["definition"]["value"]["value"][endpoint]["u"]
                    .as_f64()
                    .unwrap();
                line["definition"]["value"]["value"][endpoint]["u"] = json!(u + 30.);
            }
            separate.push(line);
        }
        assert_eq!(selected(separate, "creo:point").unwrap()["picks"], original);
    }

    #[test]
    fn arrangements_that_enclose_something_else_keep_their_refusal() {
        let (_, square) = super::super::tests::square_sketch(1, 1);
        let line = |id: &str, start: (f64, f64), end: (f64, f64)| {
            let mut line = square[0].clone();
            line["id"] = json!(id);
            line["construction"] = json!(false);
            line["definition"]["value"]["value"] = json!({
                "start":{"u":start.0,"v":start.1},"end":{"u":end.0,"v":end.1}});
            line
        };
        let ring = |name: &str, corners: &[(f64, f64)]| -> Vec<Value> {
            corners
                .iter()
                .zip(corners.iter().cycle().skip(1))
                .enumerate()
                .map(|(index, (start, end))| line(&format!("{name}{index}"), *start, *end))
                .collect()
        };
        let box_of = |name: &str, low: f64, high: f64| {
            ring(name, &[(low, low), (high, low), (high, high), (low, high)])
        };
        // Every end point of these is shared by two lines.
        let bow_tie = ring("t", &[(0., 0.), (10., 10.), (0., 10.), (10., 0.)]);
        let twice = vec![
            line("a", (0., 0.), (10., 0.)),
            line("b", (10., 0.), (0., 0.)),
        ];
        let point = vec![line("a", (1., 1.), (1., 1.))];
        let nested = [
            box_of("a", 0., 30.),
            box_of("b", 5., 25.),
            box_of("c", 10., 20.),
        ]
        .concat();
        let touching = [box_of("a", 0., 10.), box_of("b", 10., 20.)].concat();
        let mut doubled_side = box_of("a", 0., 10.);
        doubled_side.push(line("again", (10., 0.), (0., 0.)));
        let nearly_touching = [box_of("a", 0., 10.), box_of("b", 10. + 1e-9, 20.)].concat();
        // Its box would be inside out, and so clear of everything.
        let mut negative = square[0].clone();
        negative["id"] = json!("circle");
        negative["definition"] = json!({"kind":"free","value":{"kind":"circle","value":{
            "center":{"u":5.,"v":5.},"radius":-40.}}});
        let negative_circle = [box_of("a", 0., 10.), vec![negative]].concat();
        // Two dividers, but one side of the outline is missing.
        let mut open = box_of("a", 0., 10.);
        open.pop();
        open.push(line("d1", (0., 0.), (10., 10.)));
        open.push(line("d2", (10., 0.), (0., 10.)));
        for (outline, name) in [
            (bow_tie, "bow tie"),
            (twice, "one line twice"),
            (point, "no length"),
            (nested, "nested rings"),
            (touching, "touching rings"),
            (nearly_touching, "rings with no real gap"),
            (negative_circle, "negative radius"),
            (doubled_side, "doubled side"),
            (open, "missing side"),
        ] {
            assert!(selected(outline, "creo:point").is_err(), "{name}");
        }
        // A divided box beside a plain one: both are whole.
        let mut kept = [box_of("a", 0., 10.), box_of("b", 20., 30.)].concat();
        kept.push(line("d", (0., 0.), (10., 10.)));
        assert!(selected(kept, "creo:point").is_ok());
    }

    #[test]
    fn a_hole_and_separate_loops_stay_proved_beside_a_helper() {
        let (sketch, square) = super::super::tests::square_sketch(1, 1);
        let circle = |id: &str, u: f64, radius: f64| {
            let mut circle = square[0].clone();
            circle["id"] = json!(id);
            circle["definition"] = json!({"kind":"free","value":{"kind":"circle","value":{
                "center":{"u":u,"v":5.},"radius":radius}}});
            circle
        };
        let loops = |mut entities: Vec<Value>| {
            entities.push(
                json!({"id":"helper", "sketch":super::super::tests::sketch_id(1),
                "definition":{"kind":"defined","value":{
                    "form":{"kind":"native","value":"creo:point"}}},"roles":[]}),
            );
            let design = json!({"sketches":[sketch.clone()],"sketch_entities":entities});
            Sketches::new(&design)
                .boundaries(&super::super::tests::sketch_id(1))
                .len()
        };
        let holed = [square.clone(), vec![circle("hole", 5., 2.)]].concat();
        let picked = selected(holed.clone(), "creo:point").unwrap();
        assert_eq!(
            picked["picks"]["value"][0]["target"]["kind"],
            "sketch_region"
        );
        assert_eq!(loops(holed), 2);
        let apart = [square.clone(), vec![circle("beside", 30., 2.)]].concat();
        assert_eq!(
            selected(apart.clone(), "creo:point").unwrap()["picks"],
            super::super::tests::whole_sketch(1)["picks"]
        );
        assert_eq!(loops(apart), 2);
        // Two circles that cross prove no loop, and neither stands for the sketch alone.
        assert_eq!(loops(vec![circle("a", 0., 3.), circle("b", 4., 3.)]), 0);
    }

    #[test]
    fn native_points_must_only_reference_construction_endpoints() {
        let (_, mut entities) = super::super::tests::square_sketch(1, 1);
        let mut point = json!({"id":"point", "sketch":super::super::tests::sketch_id(1),
            "definition":{"kind":"defined","value":{"form":{"kind":"native",
                "value":"creo:point"},"solved":null}},
            "roles":[{"of":entities[0]["id"],"role":{"kind":"start"}}]});
        entities.push(point.clone());
        assert!(selected(entities.clone(), "creo:saved_dummy").is_err());
        let _ = entities.pop();
        let mut axis = entities[0].clone();
        axis["id"] = json!("axis");
        axis["construction"] = json!(true);
        axis["definition"] = json!({"kind":"defined","value":{
            "form":{"kind":"native","value":"creo:line"},"solved":null}});
        point["roles"][0]["of"] = json!("axis");
        entities.extend([axis, point]);
        assert!(selected(entities, "creo:saved_dummy").is_ok());
    }
    #[test]
    fn projected_loop_table_uses_the_same_helper_filter_as_selection() {
        let (sketch, rectangle) = super::super::tests::square_sketch(1, 1);
        let mut circle = rectangle[0].clone();
        circle["definition"] = json!({"kind":"free","value":{"kind":"circle","value":{
            "center":{"u":0.,"v":0.},"radius":3.}}});
        for mut entities in [rectangle, vec![circle]] {
            entities.push(
                json!({"id":"helper", "sketch":super::super::tests::sketch_id(1),
                "definition":{"kind":"defined","value":{
                    "form":{"kind":"native","value":"creo:point"}}},"roles":[]}),
            );
            let design = json!({"sketches":[sketch],"sketch_entities":entities});
            let sketches = Sketches::new(&design);
            assert_eq!(
                sketches
                    .boundaries(&super::super::tests::sketch_id(1))
                    .len(),
                1
            );
            let (row, _, _) = sketches.build(&super::super::tests::sketch_id(1)).unwrap();
            assert_eq!(row["profiles"].as_array().unwrap().len(), 1);
        }
    }
}
