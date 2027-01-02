//! Sweeps, as SolidCraft sweep features.
//!
//! A solid or surface sweep of one sketch profile along planar sketch curves maps with
//! rotation-minimizing, fixed or fixed-binormal orientation, optional twist and end scale,
//! or one guide rail. A whole-sketch path or rail maps when it has one curve. Taper, explicit
//! corner transitions, several sections, partial paths, tangent extension, simplification
//! and other orientation or profile interpolation laws are not mapped.

use serde_json::{json, Map, Value};

use super::extrude::{body_names, operation};
use super::profile::profile;
use super::sketch::{cross, number, unit, v3, COINCIDENT, V3};
use super::{name, Context};

/// How far from the whole path (as a fraction of it) a sweep's extent may be and still be it.
const WHOLE: f64 = 1e-9;

/// Maps a sweep feature whose operation is `definition`.
pub(crate) fn map(feature: &Value, definition: &Value, ctx: &mut Context) -> Result<Value, String> {
    let shape = definition.get("shape").unwrap_or(&Value::Null);
    let surface = match shape.get("kind").and_then(Value::as_str) {
        Some("solid") => false,
        Some("surface") => true,
        _ => return Err("its swept shape is not resolved".to_owned()),
    };
    if shape
        .get("sections")
        .and_then(Value::as_array)
        .is_some_and(|sections| !sections.is_empty())
    {
        return Err("sweeps through several sections are not mapped yet".to_owned());
    }
    let section = shape.get("section").unwrap_or(&Value::Null);
    match section.get("kind").and_then(Value::as_str) {
        Some("profile") => {}
        Some("generated") => {
            return Err("sweeps with generated circular sections are not mapped yet".to_owned())
        }
        _ => return Err("its sweep section is not resolved".to_owned()),
    }
    if definition.get("path_tangent").and_then(Value::as_bool) == Some(true) {
        return Err(
            "sweeps that extend the path through tangent-connected edges are not mapped yet"
                .to_owned(),
        );
    }
    if definition.get("linearize").and_then(Value::as_bool) == Some(true) {
        return Err(
            "sweeps that simplify linear edges and planar faces are not mapped yet".to_owned(),
        );
    }
    // A face of the body as it was is swept as the sketch of its boundary, as in a loft.
    let reference = super::profile::planar(section.get("value").unwrap_or(&Value::Null));
    let (sketch_id, profiles) =
        if reference.get("kind").and_then(Value::as_str) == Some("historical_faces") {
            super::face_profile::map(
                feature,
                reference.get("value").unwrap_or(&Value::Null),
                ctx,
                None,
            )?
        } else if reference
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(super::spatial::profile::takes)
        {
            super::spatial::profile::map(reference, ctx)?
        } else {
            profile(section.get("value"), ctx)?
        };
    let sketch = ctx
        .sketches
        .get(&sketch_id)
        .ok_or("its sketch is not an earlier mapped sketch")?
        .feature;

    let topological =
        definition.pointer("/path/kind").and_then(Value::as_str) == Some("historical_edges");
    let (path_sketch, path, edges) = if topological {
        if !crate::VersionGate::TopologicalEdges.supported(ctx.target_version) {
            return Err("sweep paths of input edges need SolidCraft 0.44 or newer; choose a newer target to keep this feature editable".to_owned());
        }
        let selection = definition.get("path").ok_or("it has no path")?;
        let (inputs, points) = super::blend::historical(feature, selection, ctx)?;
        super::blend::connected(&inputs)?;
        if let Some((sketch, path)) = super::edge_path::sketch(feature, selection, &inputs, ctx)? {
            (
                Some(sketch),
                path.into_iter().map(Value::from).collect(),
                None,
            )
        } else {
            (None, Vec::new(), Some((inputs, points)))
        }
    } else {
        let (sketch, path) = curves(definition.get("path"), ctx, "path")?;
        (Some(sketch), path, None)
    };
    whole(definition.get("path_extent"), "path")?;

    let mut extra = Map::new();
    match definition
        .pointer("/orientation/kind")
        .and_then(Value::as_str)
    {
        None | Some("corrected_frenet" | "follow_path") => {}
        Some("fixed") => {
            extra.insert("orientation".to_owned(), json!("parallel"));
        }
        Some("binormal") => {
            let direction = definition.pointer("/orientation/direction");
            let coordinates = ["x", "y", "z"]
                .map(|axis| number(direction.and_then(|direction| direction.get(axis))));
            let [Some(x), Some(y), Some(z)] = coordinates else {
                return Err("its sweep binormal direction is not resolved".to_owned());
            };
            extra.insert("orientation".to_owned(), json!({"direction": [x, y, z]}));
        }
        Some("auxiliary") => {
            return Err("sweeps oriented by an auxiliary path are not mapped yet".to_owned())
        }
        Some("guide_surface") => {
            return Err("sweeps oriented by guide faces are not mapped yet".to_owned())
        }
        Some(other) => {
            return Err(format!(
                "sweeps oriented by {} are not mapped yet",
                other.replace('_', " ")
            ))
        }
    }
    match definition.get("transition").and_then(Value::as_str) {
        None | Some("transformed") => {}
        Some(transition) => {
            return Err(format!(
                "sweeps with {} corner transitions are not mapped yet",
                transition.trim_end_matches("_corner").replace('_', " ")
            ))
        }
    }
    match definition.get("transformation").and_then(Value::as_str) {
        None | Some("constant") => {}
        Some(transformation) => {
            let law = match transformation {
                "multi_section" => "multiple",
                "s_shape" => "S-shaped",
                "interpolation" => "native smooth",
                other => other,
            };
            return Err(format!(
                "sweeps with {law} section interpolation are not mapped yet"
            ));
        }
    }
    if number(definition.get("taper")).is_some_and(|taper| taper != 0.0) {
        return Err("tapered sweeps are not mapped yet".to_owned());
    }
    if let Some(scale) = number(definition.get("scale")).filter(|scale| *scale != 1.0) {
        if !(0.01..=100.0).contains(&scale) {
            return Err("sweep end scales outside 0.01 to 100 are not mapped yet".to_owned());
        }
        extra.insert("scale".to_owned(), json!(scale.to_string()));
    }
    if let Some(twist) = number(definition.get("twist")).filter(|twist| *twist != 0.0) {
        if twist.abs() > 4.0 * std::f64::consts::TAU {
            return Err("sweep twists beyond four turns are not mapped yet".to_owned());
        }
        extra.insert(
            "twist".to_owned(),
            json!(format!("{} deg", twist.to_degrees())),
        );
    }
    if let Some(rail) = definition.get("guide_rail").filter(|rail| !rail.is_null()) {
        if ["orientation", "twist", "scale"]
            .iter()
            .any(|key| extra.contains_key(*key))
        {
            return Err(
                "sweeps combining a guide rail with orientation, twist, or scale are not mapped yet"
                    .to_owned(),
            );
        }
        let (rail_sketch, rail_curves) = curves(rail.get("path"), ctx, "guide rail")?;
        whole_rail(rail.get("extent"))?;
        extra.insert(
            "rails".to_owned(),
            json!([{"sketch": rail_sketch, "curves": rail_curves}]),
        );
    }
    let operation = if surface {
        "new_body"
    } else {
        operation(shape.get("op"))?
    };
    if let Some(selection) = definition.get("targets") {
        if surface {
            return Err("its surface sweep targets are not supported yet".into());
        }
        if ctx.target_version < crate::SolidCraftVersion::V0_60_0 {
            return Err("its sweep targets need SolidCraft 0.60 or newer; choose a newer target to keep this feature editable".into());
        }
        extra.insert(
            "targets".into(),
            json!(
                super::modify::body_names(feature, selection, ctx).map_err(|reason| {
                    format!("its sweep target bodies could not be mapped: {reason}")
                })?
            ),
        );
    }
    let body_names = body_names(feature, ctx, operation);

    ctx.topological_replay_required |= topological;
    let id = ctx.id();
    ctx.builds = true;
    let mut out = json!({
        "id": id,
        "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("Sweep{id}")),
        "type": if surface { "surface_sweep" } else { "sweep" },
        "suppressed": false,
        "sketch": sketch,
        "profiles": profiles,
        "operation": operation,
    });
    if let Some(fields) = out.as_object_mut() {
        if let Some((inputs, points)) = edges {
            // Body-edge paths leave the sketch-path fields empty in the saved feature.
            fields.insert("path_sketch".to_owned(), json!(0));
            fields.insert("path".to_owned(), json!([]));
            fields.insert("path_edges".to_owned(), json!(points));
            // The replay of the whole history settles the body. Until then a replay of the
            // steps so far needs one too, or it stops here.
            if let Some(body) = path_owner(feature, definition.get("path"), ctx) {
                fields.insert("path_body".to_owned(), json!(body));
            }
            ctx.blends.push(super::blend::Pending {
                feature: 0,
                outcome: 0,
                subject: String::new(),
                edges: inputs,
                named_edges: Vec::new(),
                carriers: Vec::new(),
                angle_chamfer: false,
                curvature: false,
                square_faces: false,
                unequal: None,
                face: None,
                extra: None,
                trimmed: false,
                path: true,
                chain: false,
                radius: None,
            });
        } else {
            fields.insert("path_sketch".to_owned(), json!(path_sketch));
            fields.insert("path".to_owned(), json!(path));
        }
        if surface {
            fields.remove("operation");
        }
        fields.extend(extra);
        if let Some(names) = body_names {
            fields.insert("body_names".to_owned(), json!(names));
        }
    }
    Ok(out)
}

/// The name of the one body whose record before `feature` holds every edge of `path`.
fn path_owner(feature: &Value, path: Option<&Value>, ctx: &Context) -> Option<String> {
    let edges = path?.pointer("/value/edges")?.as_array()?;
    let holds = |body: &Value| {
        let held = body.pointer("/topology/edges").and_then(Value::as_array);
        !edges.is_empty()
            && held.is_some_and(|held| {
                edges
                    .iter()
                    .all(|edge| held.iter().any(|row| row.get("id") == Some(edge)))
            })
    };
    let mut owners = ctx.named_bodies.iter().filter(|(id, name)| {
        ctx.named_bodies.iter().filter(|(_, n)| n == name).count() == 1
            && super::recovered_pool::last_maker(ctx, feature, id).is_some_and(holds)
    });
    let ((_, name), None) = (owners.next()?, owners.next()) else {
        return None;
    };
    Some(name.clone())
}

/// The SolidCraft sketch feature and path entries a path of sketch curves uses; `what` names it
/// in the reason when it cannot be mapped. An entry is a curve id alone, or the curve with its
/// own sketch where the path joins the curves of several sketches.
pub(super) fn curves(
    path: Option<&Value>,
    ctx: &Context,
    what: &str,
) -> Result<(u64, Vec<Value>), String> {
    let path = path.ok_or_else(|| format!("it has no {what}"))?;
    // A whole sketch with one non-construction curve has an unambiguous path. For
    // several curves, the sketch's entity table does not establish traversal order.
    if path.get("kind").and_then(Value::as_str) == Some("sketch") {
        let sketch = path
            .get("value")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("its {what} sketch is not resolved"))?;
        let mapped = ctx
            .sketches
            .get(sketch)
            .ok_or_else(|| format!("its {what} sketch is not an earlier mapped sketch"))?;
        let mut entities = ctx.arena("sketch_entities").iter().filter(|entity| {
            entity.get("sketch").and_then(Value::as_str) == Some(sketch)
                && entity.get("construction").and_then(Value::as_bool) != Some(true)
                && entity.pointer("/geometry/kind").and_then(Value::as_str) != Some("point")
        });
        let entity = entities
            .next()
            .ok_or_else(|| format!("its {what} sketch has no path curves"))?;
        if entities.next().is_some() {
            return Err(format!(
                "a whole-sketch {what} with several curves has no resolved traversal order"
            ));
        }
        let id = entity.get("id").and_then(Value::as_str);
        let curve = id.and_then(|id| mapped.curve(id)).ok_or_else(|| {
            id.and_then(|id| mapped.cannot_pick(id))
                .unwrap_or_else(|| format!("its {what} uses a curve the sketch does not carry"))
        })?;
        return Ok((
            mapped.feature,
            curve.ids().into_iter().map(Value::from).collect(),
        ));
    }
    match path.get("kind").and_then(Value::as_str) {
        Some("sketch_curves") => {}
        Some("spatial_sketch_curves") => return spatial_curves(path.get("value"), ctx, what),
        Some("spatial_sketch_curves_across_sketches") => {
            return across_sketches(path.get("value"), ctx, what)
        }
        Some("spatial_sketch_selection") => {
            return Err(format!(
                "a {what} in a 3D sketch given by native selection records is not mapped yet"
            ))
        }
        Some("unresolved") => return Err(format!("its {what} is not resolved")),
        Some("native") => {
            return Err(format!(
                "a {what} given by a native reference is not mapped yet"
            ))
        }
        Some("edges" | "historical_edges") => {
            return Err(format!("a {what} of topological edges is not mapped yet"))
        }
        Some("curves") => {
            return Err(format!(
                "a {what} of geometric curves outside a sketch is not mapped yet"
            ))
        }
        _ => return Err(format!("its {what} is not a set of sketch curves")),
    }
    let value = path.get("value").unwrap_or(&Value::Null);
    let sketch = value
        .get("sketch")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("its {what} is malformed"))?;
    let mapped = ctx
        .sketches
        .get(sketch)
        .ok_or_else(|| format!("its {what} sketch is not an earlier mapped sketch"))?;
    let ids = value
        .get("curves")
        .and_then(Value::as_array)
        .filter(|curves| !curves.is_empty())
        .ok_or_else(|| format!("its {what} is malformed"))?
        .iter()
        .map(|entity| {
            let id = entity.as_str();
            id.and_then(|entity| mapped.curve(entity))
                .map(|curve| curve.ids())
                .ok_or_else(|| {
                    id.and_then(|id| mapped.cannot_pick(id)).unwrap_or_else(|| {
                        format!("its {what} uses a curve the sketch does not carry")
                    })
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        mapped.feature,
        ids.into_iter()
            .flatten()
            .map(Value::from)
            .collect::<Vec<_>>(),
    ))
}

/// The SolidCraft sketch feature and wire ids of curves picked in a 3D sketch.
fn spatial_curves(
    value: Option<&Value>,
    ctx: &Context,
    what: &str,
) -> Result<(u64, Vec<Value>), String> {
    let value = value.unwrap_or(&Value::Null);
    let sketch = value
        .get("sketch")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("its {what} is malformed"))?;
    let mapped = ctx
        .spatial
        .get(sketch)
        .ok_or_else(|| format!("its {what} sketch is not an earlier mapped 3D sketch"))?;
    let selected = value
        .get("curves")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("its {what} is malformed"))?;
    let unstated = ctx
        .row("spatial_sketches", sketch)
        .and_then(|row| row.get("construction_stated"))
        .and_then(Value::as_bool)
        == Some(false);
    let mut rows = Vec::new();
    for entity in selected {
        let row = entity
            .as_str()
            .and_then(|id| ctx.row("spatial_sketch_entities", id))
            .ok_or_else(|| format!("its {what} uses a missing 3D sketch curve"))?;
        rows.push(row);
    }
    if unstated {
        unstated_chain(&rows, what)?;
    }
    let mut ids = Vec::new();
    for entity in value
        .get("curves")
        .and_then(Value::as_array)
        .filter(|curves| !curves.is_empty())
        .ok_or_else(|| format!("its {what} is malformed"))?
    {
        let wires = entity
            .as_str()
            .and_then(|entity| mapped.wires.get(entity))
            .ok_or_else(|| format!("its {what} uses a curve the 3D sketch does not carry"))?;
        ids.extend(wires.iter().cloned());
    }
    Ok((
        mapped.feature,
        ids.into_iter().map(Value::from).collect::<Vec<_>>(),
    ))
}

/// The most curves a path may join, as SolidCraft's own path accepts them.
const MAX_PATH: usize = 1000;

/// A path of curves from several 3D sketches: each curve saved with its own sketch, in the
/// source's order, proven to meet the curve before it end to start.
fn across_sketches(
    value: Option<&Value>,
    ctx: &Context,
    what: &str,
) -> Result<(u64, Vec<Value>), String> {
    let value = value.unwrap_or(&Value::Null);
    let entries = value
        .get("curves")
        .and_then(Value::as_array)
        .filter(|entries| entries.len() >= 2 && entries.len() <= MAX_PATH)
        .ok_or_else(|| format!("its {what} is malformed"))?;
    if !crate::VersionGate::SweepPathAcrossSketches.supported(ctx.target_version) {
        return Err(format!(
            "a {what} across several sketches needs SolidCraft 0.64 or newer; choose a newer target to keep this feature editable"
        ));
    }
    let mut features = Vec::new();
    let mut ids = Vec::new();
    let mut rows = Vec::new();
    for entry in entries {
        let sketch = entry
            .get("sketch")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("its {what} is malformed"))?;
        let entity = entry
            .get("entity")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("its {what} is malformed"))?;
        let mapped = ctx
            .spatial
            .get(sketch)
            .ok_or_else(|| format!("its {what} sketch is not an earlier mapped 3D sketch"))?;
        let row = ctx
            .row("spatial_sketch_entities", entity)
            .filter(|row| row.get("sketch").and_then(Value::as_str) == Some(sketch))
            .ok_or_else(|| format!("its {what} uses a missing 3D sketch curve"))?;
        let wires = mapped
            .wires
            .get(entity)
            .ok_or_else(|| format!("its {what} uses a curve the 3D sketch does not carry"))?;
        if !features.contains(&mapped.feature) {
            features.push(mapped.feature);
        }
        // A curve of the first sketch keeps the plain form the path has always used.
        let first = features.first().copied() == Some(mapped.feature);
        for wire in wires {
            ids.push(if first {
                Value::from(wire.as_str())
            } else {
                json!({"sketch": mapped.feature, "curve": wire})
            });
        }
        rows.push(row);
    }
    if rows.iter().any(|row| {
        ctx.row(
            "spatial_sketches",
            row.get("sketch").and_then(Value::as_str).unwrap_or(""),
        )
        .and_then(|sketch| sketch.get("construction_stated"))
        .and_then(Value::as_bool)
            == Some(false)
    }) {
        unstated_chain(&rows, what)?;
    }
    joins(&rows, what)?;
    // A curve written as several wires, a circle as two half arcs, counts each of them.
    if ids.len() > MAX_PATH {
        return Err(format!(
            "its {what} has more curves than SolidCraft follows"
        ));
    }
    let feature = features
        .first()
        .copied()
        .ok_or_else(|| format!("its {what} is malformed"))?;
    Ok((feature, ids))
}

/// Proves that each curve of the path begins where the curve before it ends.
fn joins(rows: &[&Value], what: &str) -> Result<(), String> {
    let mut previous = None;
    for row in rows {
        let geometry = row
            .get("geometry")
            .ok_or_else(|| format!("its {what} curve has no geometry"))?;
        let (start, end) = ends(geometry)?;
        if let Some(at) = previous {
            if apart(at, start) > COINCIDENT {
                return Err(format!(
                    "its {what} curves do not meet end to start in the order the source picks them"
                ));
            }
        }
        previous = Some(end);
    }
    Ok(())
}

/// How far apart two points in model space are.
fn apart(a: V3, b: V3) -> f64 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f64>()
        .sqrt()
}

/// Where a 3D sketch curve begins and ends, from its projected geometry. A curve whose ends
/// are not its stored ends (an unclamped spline) has no stated end to join.
fn ends(geometry: &Value) -> Result<(V3, V3), String> {
    let missing = |what: &str| format!("its path curve has no {what}");
    let kind = geometry.get("kind").and_then(Value::as_str);
    match kind {
        Some("line") => Ok((
            v3(geometry.get("start")).ok_or_else(|| missing("start"))?,
            v3(geometry.get("end")).ok_or_else(|| missing("end"))?,
        )),
        Some("circle" | "arc") => {
            let center = v3(geometry.get("center")).ok_or_else(|| missing("center"))?;
            let normal = v3(geometry.get("normal"))
                .and_then(unit)
                .ok_or_else(|| missing("normal"))?;
            let x = v3(geometry.get("reference_direction"))
                .and_then(unit)
                .ok_or_else(|| missing("reference direction"))?;
            let y = unit(cross(normal, x)).ok_or_else(|| missing("plane"))?;
            let radius = number(geometry.get("radius"))
                .filter(|radius| *radius > 0.0)
                .ok_or_else(|| missing("radius"))?;
            let at = |angle: f64| -> V3 {
                let (sin, cos) = angle.sin_cos();
                [0, 1, 2].map(|i| {
                    center.get(i).copied().unwrap_or(0.0)
                        + radius
                            * (cos * x.get(i).copied().unwrap_or(0.0)
                                + sin * y.get(i).copied().unwrap_or(0.0))
                })
            };
            // A whole circle begins and ends at its reference direction.
            let interval = |axis: &str| number(geometry.get(axis)).ok_or_else(|| missing(axis));
            let (start, end) = if kind == Some("circle") {
                (0.0, std::f64::consts::TAU)
            } else {
                (interval("start_angle")?, interval("end_angle")?)
            };
            Ok((at(start), at(end)))
        }
        Some("nurbs") => {
            let curve = geometry.get("curve").ok_or_else(|| missing("curve"))?;
            let degree = curve
                .get("degree")
                .and_then(Value::as_u64)
                .and_then(|degree| usize::try_from(degree).ok())
                .filter(|degree| *degree >= 1)
                .ok_or_else(|| missing("degree"))?;
            let knots = curve
                .get("knots")
                .and_then(Value::as_array)
                .ok_or_else(|| missing("knots"))?;
            let poles = curve
                .pointer("/poles/points")
                .and_then(Value::as_array)
                .filter(|poles| poles.len() > degree)
                .ok_or_else(|| missing("poles"))?;
            // Only an unclamped spline draws past them, so its ends are not its poles.
            let clamped = |row: &[Value]| {
                row.len() > degree
                    && row
                        .first()
                        .is_some_and(|first| row.iter().take(degree + 1).all(|k| k == first))
            };
            if knots.len() != poles.len() + degree + 1
                || !clamped(knots)
                || !knots
                    .len()
                    .checked_sub(degree + 1)
                    .and_then(|last| knots.get(last..))
                    .is_some_and(clamped)
            {
                return Err("its path runs along a spline whose ends are inside it, which is not mapped yet".into());
            }
            let at = |pole: &Value| {
                v3(if pole.get("point").is_some() {
                    pole.get("point")
                } else {
                    Some(pole)
                })
                .ok_or_else(|| missing("pole"))
            };
            let (Some(first), Some(last)) = (poles.first(), poles.last()) else {
                return Err(missing("poles"));
            };
            Ok((at(first)?, at(last)?))
        }
        Some(other) => Err(format!("a {other} 3D sketch curve is not mapped as a path")),
        None => Err("its path curve has no kind".into()),
    }
}

/// Without construction provenance, never choose a branch or omit extra curves.
/// Multi-curve carriers other than lines need a proven traversal before admission.
fn unstated_chain(rows: &[&Value], what: &str) -> Result<(), String> {
    if rows.len() <= 1 {
        return Ok(());
    }
    let reason =
        || format!("its {what} is not proven to be one chain with construction geometry unstated");
    if rows.len() > 2048 {
        return Err(reason());
    }
    let mut ends = Vec::new();
    for row in rows {
        let geometry = row.get("geometry").ok_or_else(reason)?;
        if geometry.get("kind").and_then(Value::as_str) != Some("line") {
            return Err(reason());
        }
        let a = geometry.get("start").ok_or_else(reason)?;
        let b = geometry.get("end").ok_or_else(reason)?;
        if a == b {
            return Err(reason());
        }
        if ends
            .iter()
            .any(|(x, y)| (x == &a && y == &b) || (x == &b && y == &a))
        {
            return Err(reason());
        }
        ends.push((a, b));
    }
    // Exact solved endpoints only; no snapping or inferred traversal.
    for (a, b) in &ends {
        for point in [a, b] {
            if ends
                .iter()
                .filter(|(x, y)| x == point || y == point)
                .count()
                > 2
            {
                return Err(reason());
            }
        }
    }
    for reverse in [false, true] {
        let Some((a, b)) = ends.first() else {
            return Err(reason());
        };
        let mut previous = if reverse { a } else { b };
        let mut connected = true;
        for (a, b) in ends.iter().skip(1) {
            if previous == a {
                previous = b;
            } else if previous == b {
                previous = a;
            } else {
                connected = false;
                break;
            }
        }
        if connected {
            return Ok(());
        }
    }
    Err(reason())
}

/// A rail counts as whole when the part on the other side of the section is stated whole too.
fn whole_rail(extent: Option<&Value>) -> Result<(), String> {
    let mut extent = extent.cloned().unwrap_or_default();
    if number(extent.get("against_fraction")).is_some_and(|f| (f - 1.0).abs() <= WHOLE) {
        extent.as_object_mut().map(|f| f.remove("against_fraction"));
    }
    whole(Some(&extent), "guide rail")
}

/// Refuses an extent that is not the whole of a path or rail.
fn whole(extent: Option<&Value>, what: &str) -> Result<(), String> {
    let Some(extent) = extent.filter(|extent| !extent.is_null()) else {
        return Ok(());
    };
    let along = number(extent.get("along_fraction")).unwrap_or(1.0);
    let against = number(extent.get("against_fraction")).unwrap_or(0.0);
    if (along - 1.0).abs() > WHOLE || against.abs() > WHOLE {
        return Err(format!(
            "sweeps along part of their {what} are not mapped yet"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod construction_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn spatial_unknown_extra_curves_cannot_choose_a_path() {
        let line = |a, b| json!({"geometry":{"kind":"line","start":a,"end":b}});
        let a = line(0, 1);
        let b = line(1, 2);
        let branch = line(1, 3);
        let extra = line(4, 5);
        assert!(unstated_chain(&[&a], "path").is_ok());
        assert!(unstated_chain(&[&a, &b], "path").is_ok());
        for rows in [vec![&a, &b, &branch], vec![&a, &b, &extra], vec![&a, &a]] {
            assert!(unstated_chain(&rows, "path")
                .unwrap_err()
                .contains("one chain"));
            assert!(unstated_chain(&rows, "guide rail").is_err());
        }
    }

    #[test]
    fn a_picked_construction_line_still_serves_as_a_path() {
        for construction in [false, true] {
            let source = json!({"spatial_sketches":[{"id":"s"}],
                "spatial_sketch_entities":[{"id":"e","sketch":"s","construction":construction}]});
            let mut ctx = Context::testing(&source);
            ctx.spatial.insert(
                "s".into(),
                super::super::spatial::Mapped {
                    feature: 1,
                    wires: std::collections::BTreeMap::from([("e".into(), vec!["w1".into()])]),
                },
            );
            let selection = json!({"sketch":"s","curves":["e"]});
            let result = spatial_curves(Some(&selection), &ctx, "path");
            assert_eq!(result.unwrap().1, vec![json!("w1")]);
        }
    }

    #[test]
    fn the_body_of_a_path_is_the_one_whose_record_holds_its_edges() {
        let body = |id: &str, edges: &[&str]| {
            let edges: Vec<Value> = edges.iter().map(|id| json!({"id": id})).collect();
            json!({"produced_by": "box", "topology": {"body": {"id": id}, "edges": edges}})
        };
        let source = json!({
            "features": [{"id": "box"}, {"id": "sweep"}],
            "history_bodies": [body("a", &["e1", "e2"]), body("b", &["e3"])],
        });
        let mut ctx = Context::testing(&source);
        ctx.named_bodies = vec![("a".into(), "A".into()), ("b".into(), "B".into())];
        let owner = |edges: Value, ctx: &Context| {
            let path = json!({"kind": "historical_edges", "value": {"edges": edges}});
            super::path_owner(&json!({"id": "sweep"}), Some(&path), ctx)
        };
        assert_eq!(owner(json!(["e1", "e2"]), &ctx).as_deref(), Some("A"));
        assert_eq!(owner(json!(["e3"]), &ctx).as_deref(), Some("B"));
        // Edges of two bodies, of none, and no edges at all name no body.
        assert_eq!(owner(json!(["e1", "e3"]), &ctx), None);
        assert_eq!(owner(json!(["e4"]), &ctx), None);
        assert_eq!(owner(json!([]), &ctx), None);
        // Nor does a name two bodies share.
        ctx.named_bodies[1].1 = "A".into();
        assert_eq!(owner(json!(["e1"]), &ctx), None);
    }

    /// Two 3D sketches whose curves meet at `join`: a line up Z in the first, then a line
    /// along X in the second.
    fn two_sketches(join: f64) -> Value {
        json!({"spatial_sketches":[{"id":"a"},{"id":"b"}],
            "spatial_sketch_entities":[
                {"id":"a1","sketch":"a","geometry":{"kind":"line",
                    "start":{"x":0.0,"y":0.0,"z":0.0},"end":{"x":0.0,"y":0.0,"z":10.0}}},
                {"id":"b1","sketch":"b","geometry":{"kind":"line",
                    "start":{"x":0.0,"y":0.0,"z":join},"end":{"x":10.0,"y":0.0,"z":join}}}]})
    }

    fn two_sketch_context<'a>(source: &'a Value, version: &str) -> Context<'a> {
        let mut ctx = Context::testing(source);
        ctx.target_version = version.parse().unwrap();
        for (sketch, feature, entity, wire) in [("a", 1, "a1", "w1"), ("b", 2, "b1", "w2")] {
            ctx.spatial.insert(
                sketch.into(),
                super::super::spatial::Mapped {
                    feature,
                    wires: std::collections::BTreeMap::from([(
                        entity.to_owned(),
                        vec![wire.to_owned()],
                    )]),
                },
            );
        }
        ctx
    }

    #[test]
    fn a_path_across_two_3d_sketches_saves_each_curve_with_its_sketch() {
        let source = two_sketches(10.0);
        let ctx = two_sketch_context(&source, "0.69.0");
        let value = json!({"curves":[
            {"sketch":"a","entity":"a1"},{"sketch":"b","entity":"b1"}]});
        let (sketch, path) = across_sketches(Some(&value), &ctx, "path").unwrap();
        assert_eq!(sketch, 1);
        assert_eq!(path, vec![json!("w1"), json!({"sketch":2,"curve":"w2"})]);
        // A gap between the curves is no chain to follow.
        let apart = two_sketches(11.0);
        let ctx = two_sketch_context(&apart, "0.69.0");
        assert!(across_sketches(Some(&value), &ctx, "path")
            .unwrap_err()
            .contains("do not meet end to start"));
    }

    #[test]
    fn a_path_across_sketches_needs_a_release_that_saves_it() {
        let source = two_sketches(10.0);
        let ctx = two_sketch_context(&source, "0.60.0");
        let value = json!({"curves":[
            {"sketch":"a","entity":"a1"},{"sketch":"b","entity":"b1"}]});
        assert!(across_sketches(Some(&value), &ctx, "path")
            .unwrap_err()
            .contains("needs SolidCraft 0.64 or newer"));
    }

    #[test]
    fn a_section_of_3d_sketch_curves_is_swept_as_a_planar_copy() {
        let point = |[x, y, z]: [f64; 3]| json!({"x":x,"y":y,"z":z});
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let side = |i: usize| {
            let at = |i: usize| point([corners[i % 4][0], corners[i % 4][1], 0.0]);
            json!({"kind":"line","start":at(i),"end":at(i + 1)})
        };
        let mut entities: Vec<Value> = (0..4)
            .map(|i| json!({"id":format!("e{i}"),"sketch":"b","geometry":side(i)}))
            .collect();
        entities.push(json!({"id":"a1","sketch":"a","geometry":{"kind":"line",
            "start":point([0.0, 0.0, 0.0]),"end":point([0.0, 0.0, 30.0])}}));
        let source = json!({"spatial_sketches":[{"id":"a"},{"id":"b","profiles":[]}],
            "spatial_sketch_entities":entities});
        let mut ctx = two_sketch_context(&source, "0.69.0");
        let pieces: Vec<Value> = (0..4)
            .map(|i| json!({"entity":format!("e{i}"),"loop":0,"reversed":false,"geometry":side(i)}))
            .collect();
        let section = json!({"kind":"profile","value":{"kind":"spatial_sketch_pieces","value":{
            "sketch":"b","plane":{"origin":point([0.0, 0.0, 0.0]),
                "normal":point([0.0, 0.0, 1.0]),"u_axis":point([1.0, 0.0, 0.0])},
            "pieces":pieces}}});
        let definition = json!({"kind":"sweep",
            "shape":{"kind":"solid","section":section,"op":"new_body"},
            "path":{"kind":"spatial_sketch_curves","value":{"sketch":"a","curves":["a1"]}}});
        let row = map(&json!({"id":"f","name":"Rod"}), &definition, &mut ctx).unwrap();
        // The copy of the boundary is the section; the path keeps its own 3D sketch.
        let copy = &ctx.extra[0];
        assert_eq!(row["sketch"], copy["id"], "{row}");
        assert_eq!(row["profiles"]["loops"].as_array().map(Vec::len), Some(1));
        assert_eq!(row["path_sketch"], 1);
        assert_eq!(row["path"], json!(["w1"]));
    }
}
