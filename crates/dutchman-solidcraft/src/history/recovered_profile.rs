//! Extrudes whose profile sketch the source no longer has.
//!
//! Fusion keeps the result of every feature even when the sketch it was made from was deleted
//! afterwards: the profile selection then names no sketch and the decoded profile stays native.
//! The recorded bodies still show the profile of a one-sided, blind, straight extrude that
//! starts on its profile plane.
//!
//! A new body is a straight prism:
//!
//! - Exactly two planar faces face away from each other, the blind length apart; every other
//!   face is a plane parallel to the extrude axis or a cylinder around that axis.
//! - The two caps have the same boundary, one translated by the length along the axis, and
//!   that boundary is the profile. Both caps give the same solid.
//!
//! A join or a cut is read from the faces the body after it has and the body before it does
//! not. They share one extrude axis, and the rim of their walls in the plane where the
//! extrude ends is the profile. The start is the plane where the body before it has a face,
//! or lies the blind length behind the one new end face.
//!
//! A cut that runs through the material shows neither its start nor, where it runs out of the
//! side of the body, all of its profile: both lay in the air. Its walls still show everything
//! it removed. The profile is then closed along the side it runs out of, and the extrude starts
//! at the first wall rim from which it reaches the last one without meeting other material.
//! That gives the recorded body, though the deleted sketch may have been larger in the air.
//!
//! Every profile edge is a straight line or a circular arc or circle, and the loops close.
//! One arc alone is completed to its circle: the rest of it lay inside material.
//!
//! None of this is taken on trust. [`volume`] measures the recorded body, and the writer keeps
//! the feature only when SolidCraft's replay up to it gives that body
//! (`SolidCraftWriter::confirm_recovered`). A body whose volume cannot be read is refused here.

use serde_json::{json, Value};

use super::sketch::{cross, dot, synthesized, unit, v3, V3};
use super::Context;

/// What `Context::measured` says of a profile recovered this way.
pub(crate) const KIND: &str = "profile recovered from the recorded result body";

const NEAR: f64 = crate::tolerances::FACE_POSITION_MM;
const ANGLE: f64 = crate::tolerances::FACE_DIRECTION;
const TAU: f64 = std::f64::consts::TAU;
const ROWS: usize = 20_000;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// One kind of rows of the body, by id.
fn rows<'a>(
    topology: &'a Value,
    kind: &str,
) -> Result<std::collections::HashMap<&'a str, &'a Value>, String> {
    let list = topology
        .get(kind)
        .and_then(Value::as_array)
        .filter(|list| list.len() <= ROWS)
        .ok_or("its recorded result body is malformed or too large")?;
    Ok(list
        .iter()
        .filter_map(|row| Some((row.get("id")?.as_str()?, row)))
        .collect())
}

/// A face as the profile search sees it.
struct Face<'a> {
    row: &'a Value,
    /// Outward unit normal and a point of the plane, when planar.
    plane: Option<(V3, V3)>,
    /// Axis, when a cylinder.
    cylinder: Option<V3>,
    /// A point of the cylinder's axis, and its radius.
    round: Option<(V3, f64)>,
}

impl Face<'_> {
    /// Whether both faces lie on one surface with their material on the same side: what is
    /// left of a face that a feature split keeps its surface under a new identity.
    fn continues(&self, other: &Face) -> bool {
        match (self.plane, other.plane, self.cylinder, other.cylinder) {
            (Some((n, o)), Some((m, p)), _, _) => {
                norm(sub(n, m)) <= ANGLE && dot(sub(o, p), n).abs() <= NEAR
            }
            (_, _, Some(a), Some(b)) => {
                let (Some((o, r)), Some((p, s))) = (self.round, other.round) else {
                    return false;
                };
                let off = sub(o, p);
                let reversed = |row: &Value| {
                    row.get("sense").and_then(Value::as_str) == Some("reversed")
                };
                norm(cross(a, b)) <= ANGLE
                    && (r - s).abs() <= NEAR
                    && norm(sub(off, scale(b, dot(off, b)))) <= NEAR
                    && reversed(self.row) == reversed(other.row)
            }
            _ => false,
        }
    }

    /// Whether the face runs along `axis`: a plane square to it or a cylinder around it.
    fn parallel_to(&self, axis: V3) -> bool {
        match (self.plane, self.cylinder) {
            (Some((normal, _)), _) => dot(normal, axis).abs() <= ANGLE,
            (_, Some(cylinder)) => norm(cross(cylinder, axis)) <= ANGLE,
            _ => false,
        }
    }
}

/// The blind length of a one-sided extrude from the profile plane.
fn length(definition: &Value) -> Result<f64, String> {
    let one_sided = definition.pointer("/extent/kind").and_then(Value::as_str) == Some("one_sided");
    let blind = definition
        .pointer("/extent/side/termination/kind")
        .and_then(Value::as_str)
        == Some("blind");
    let plain_start = matches!(
        definition.pointer("/start/kind").and_then(Value::as_str),
        None | Some("profile_plane")
    );
    let straight = definition
        .pointer("/extent/side/draft")
        .and_then(Value::as_f64)
        .is_none_or(|draft| draft == 0.0);
    let length = definition
        .pointer("/extent/side/termination/length")
        .and_then(Value::as_f64)
        .filter(|length| length.is_finite() && *length > 0.0);
    match length {
        Some(length) if one_sided && blind && plain_start && straight => Ok(length),
        _ => Err("recovering a deleted sketch's profile from the result body is not supported yet for an extrude that is not one-sided, blind, straight and from its profile plane".to_owned()),
    }
}

/// Whether cadmpeg stored a result body of `feature`, the one thing a recovery needs first.
pub(super) fn has_body(feature: &Value, ctx: &Context) -> bool {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return false;
    };
    ctx.arena("history_bodies")
        .iter()
        .any(|body| body.get("produced_by").and_then(Value::as_str) == Some(id))
}

/// Maps the profile of `feature` from its recorded result body: the sketch written for it,
/// left in `ctx`, its key in `ctx.sketches` and the selection of all its loops.
pub(super) fn map(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<(String, Value), String> {
    const WHY: &str = "its profile is native because the source sketch is gone, and the recorded result body does not prove it";
    if definition.get("solid").and_then(Value::as_bool) == Some(false) {
        return Err(
            "recovering a deleted sketch's profile from the result body is not supported yet for a sheet extrude"
                .to_owned(),
        );
    }
    let op = match definition.get("op").and_then(Value::as_str) {
        Some(op @ ("new_body" | "join" | "cut")) => op,
        _ => {
            return Err(
                "recovering a deleted sketch's profile from the result body is not supported yet for an intersect extrude"
                    .to_owned(),
            )
        }
    };
    let reversed = match definition
        .pointer("/direction/kind")
        .and_then(Value::as_str)
    {
        None | Some("profile_normal") => false,
        Some("reversed_profile_normal") => true,
        Some(_) => {
            return Err(
                "recovering a deleted sketch's profile from the result body is not supported yet for an extrude in a direction of its own"
                    .to_owned(),
            )
        }
    };
    let length = length(definition)?;
    let id = feature
        .get("id")
        .and_then(Value::as_str)
        .ok_or("it has no identity")?;
    let find = |consumed: bool| -> Result<Option<std::borrow::Cow<'_, Value>>, String> {
        let found = super::recovered_pool::bodies(ctx, id, consumed);
        match found.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(std::borrow::Cow::Borrowed(*one))),
            several if op != "new_body" => {
                super::recovered_pool::merged(several, WHY).map(|body| Some(std::borrow::Cow::Owned(body)))
            }
            _ => Err(format!(
                "{WHY}: the feature has several recorded bodies in the state {} it makes a new body from",
                if consumed { "before" } else { "after" }
            )),
        }
    };
    let result = find(false)?
        .ok_or("its profile sketch is gone and cadmpeg stored no result body of the feature to recover it from")?;
    if volume(&result).is_none() {
        return Err(format!(
            "{WHY}: the body has faces whose volume cannot be read, so the result could not be checked against it"
        ));
    }
    let tables = Tables::new(&result, WHY)?;
    let faces = tables.faces(WHY)?;
    // Where the profile lies, which way the extrude travels, and the cap whose boundary it is.
    let (boundary_cap, plane_origin, travel, shift) = if op == "new_body" {
        // The two end caps: opposite outward normals, the extrude length apart.
        let mut caps = Vec::new();
        for (i, a) in faces.iter().enumerate() {
            for b in faces.iter().skip(i.saturating_add(1)) {
                let (Some((na, oa)), Some((nb, ob))) = (a.plane, b.plane) else {
                    continue;
                };
                if norm(add(na, nb)) <= ANGLE && (dot(sub(ob, oa), na).abs() - length).abs() <= NEAR
                {
                    caps.push((a, b, na));
                }
            }
        }
        let [(a, b, na)] = caps.as_slice() else {
            return Err(format!(
                "{WHY}: {} pairs of opposite planar faces lie the extrude length apart, not one",
                caps.len()
            ));
        };
        for face in &faces {
            if !face.parallel_to(*na)
                && !std::ptr::eq(face.row, a.row)
                && !std::ptr::eq(face.row, b.row)
            {
                return Err(format!(
                    "{WHY}: a face of the recorded body is not parallel to the extrude axis"
                ));
            }
        }
        let travel = scale(*na, -1.0);
        let origin = a.plane.map(|(_, origin)| origin).ok_or(WHY)?;
        let (from, to) = (tables.boundary(a.row)?, tables.boundary(b.row)?);
        if !congruent(&from, &to, scale(travel, length)) {
            return Err(format!("{WHY}: the two end faces do not have the same boundary"));
        }
        (from, origin, travel, [0.0; 3])
    } else {
        // The faces the feature adds: those whose slot the body before it does not hold.
        let before_body = find(true)?.ok_or(
            "its profile sketch is gone and cadmpeg stored no body before the feature to recover it from",
        )?;
        let before = Tables::new(&before_body, WHY)?;
        let held = before.face_slots();
        let before_faces = before.faces(WHY)?;
        let added: Vec<&Face> = faces
            .iter()
            .filter(|face| slot(face.row).is_none_or(|slot| !held.contains(&slot)))
            // What a cut leaves of a face it splits is no wall of the cut.
            .filter(|face| op != "cut" || !before_faces.iter().any(|old| face.continues(old)))
            .collect();
        // The axis: the one direction every added face runs along (a wall) or is square to
        // (a face the end of the feature leaves in a plane).
        let mut axes: Vec<V3> = Vec::new();
        for face in &added {
            if let Some(axis) = face.cylinder {
                axes.push(axis);
            }
        }
        let planes: Vec<V3> = added
            .iter()
            .filter_map(|face| face.plane.map(|(normal, _)| normal))
            .collect();
        for (i, p) in planes.iter().enumerate() {
            for q in planes.iter().skip(i.saturating_add(1)) {
                if let Some(axis) = unit(cross(*p, *q)) {
                    axes.push(axis);
                }
            }
        }
        let fits_axis = |axis: V3| {
            added.iter().all(|face| {
                face.parallel_to(axis)
                    || face
                        .plane
                        .is_some_and(|(normal, _)| norm(cross(normal, axis)) <= ANGLE)
            })
        };
        let mut found: Vec<V3> = Vec::new();
        for axis in axes {
            let axis = if axis.iter().find(|c| c.abs() > ANGLE).is_some_and(|c| *c < 0.0) {
                scale(axis, -1.0)
            } else {
                axis
            };
            if fits_axis(axis) && !found.iter().any(|known| norm(sub(*known, axis)) <= ANGLE) {
                found.push(axis);
            }
        }
        let [axis] = found.as_slice() else {
            return Err(format!(
                "{WHY}: the {} faces the feature adds do not share exactly one extrude axis",
                added.len()
            ));
        };
        let axis = *axis;
        // The rims of the walls: their edges that are not along the axis, which lie in the
        // two planes the extrude spans.
        let mut rims: Vec<(f64, Edge)> = Vec::new();
        let mut walls = 0usize;
        for face in added.iter().filter(|face| face.parallel_to(axis)) {
            walls += 1;
            for edge in tables.boundary(face.row)? {
                let height = match &edge {
                    Edge::Line { start, end } => {
                        if norm(cross(sub(*end, *start), axis)) <= ANGLE * norm(sub(*end, *start)) {
                            // Along the axis: a side of the prism, no longer than it.
                            if dot(sub(*end, *start), axis).abs() > length + NEAR {
                                return Err(format!(
                                    "{WHY}: a wall edge along the axis is longer than the extrude"
                                ));
                            }
                            continue;
                        }
                        let (h, k) = (dot(*start, axis), dot(*end, axis));
                        if (h - k).abs() > NEAR {
                            return Err(format!("{WHY}: a wall edge slants across the axis"));
                        }
                        h
                    }
                    Edge::Circle { center, axis: a, .. } | Edge::Arc { center, axis: a, .. } => {
                        if norm(cross(*a, axis)) > ANGLE {
                            return Err(format!("{WHY}: a wall edge is a circle about another axis"));
                        }
                        dot(*center, axis)
                    }
                };
                if !rims.iter().any(|(h, known)| (h - height).abs() <= NEAR && same_edge(known, &edge)) {
                    rims.push((height, edge));
                }
            }
        }
        if walls == 0 {
            return Err(format!("{WHY}: the feature adds no wall along its axis"));
        }
        let mut heights: Vec<f64> = Vec::new();
        for (h, _) in &rims {
            if !heights.iter().any(|known| (known - h).abs() <= NEAR) {
                heights.push(*h);
            }
        }
        heights.sort_by(f64::total_cmp);
        let spanning = match heights.as_slice() {
            [low, high] if (high - low - length).abs() <= NEAR => Some((*low, *high)),
            _ => None,
        };
        let through = match heights.as_slice() {
            [low, .., high]
                if op == "cut"
                    && spanning.is_none()
                    && high - low < length
                    && !added.iter().any(|face| !face.parallel_to(axis)) =>
            {
                Some((*low, *high))
            }
            _ => None,
        };
        let (start, end) = if let Some((low, high)) = through {
            // Both ends of the cut lay in the air. It has to pass every rim of its walls and
            // must not reach other material, which the recorded body would show cut too.
            let profile: Vec<V3> = rims.iter().flat_map(|(_, edge)| edge.extremes()).collect();
            let clear = |from: f64, to: f64| !tables.reaches(&faces, &profile, axis, from, to);
            if clear(low - (length - (high - low)), low) || !clear(high, low + length) {
                (high, high - length)
            } else {
                (low, low + length)
            }
        } else if let Some((low, high)) = spanning {
            // The plane the extrude starts from has a face of the body before it that looks
            // into the extrude for a join (the new material stands on it) and away from it
            // for a cut (the extrude digs into its material); the other plane has none.
            let starts_at = |at: f64, other: f64| {
                before_faces.iter().any(|face| {
                    face.plane.is_some_and(|(normal, origin)| {
                        norm(cross(normal, axis)) <= ANGLE
                            && (dot(origin, axis) - at).abs() <= NEAR
                            && {
                                let toward = dot(normal, axis) * (other - at) > 0.0;
                                toward == (op == "join")
                            }
                    })
                })
            };
            match (starts_at(low, high), starts_at(high, low)) {
                (true, false) => (low, high),
                (false, true) => (high, low),
                // A cut as long as the material is thick, with no floor: it removes the same
                // from either side.
                (true, true) if op == "cut" && added.iter().all(|face| face.parallel_to(axis)) => {
                    (high, low)
                }
                _ => {
                    return Err(format!(
                        "{WHY}: the body before the feature does not show which of the two planes the extrude starts from"
                    ))
                }
            }
        } else {
            // The extrude began inside material that was already there, so its walls do not
            // span its length. Its one new end face still says where it ended and which way
            // it travelled: a join's end face looks along the travel, a cut's floor back.
            let ends: Vec<(V3, V3)> = added
                .iter()
                .filter_map(|face| face.plane)
                .filter(|(normal, _)| norm(cross(*normal, axis)) <= ANGLE)
                .collect();
            let [(outward, point)] = ends.as_slice() else {
                return Err(format!(
                    "{WHY}: the walls' rims lie in {} planes, not the two the extrude spans, and the feature adds {} end faces, not one",
                    heights.len(),
                    ends.len()
                ));
            };
            let end = dot(*point, axis);
            if !heights.iter().any(|h| (h - end).abs() <= NEAR) {
                return Err(format!("{WHY}: the end face is not on a rim of the walls"));
            }
            let along = if op == "join" { *outward } else { scale(*outward, -1.0) };
            let start = end - length * dot(along, axis).signum();
            (start, end)
        };
        let travel = scale(axis, if end > start { 1.0 } else { -1.0 });
        let shift = scale(travel, -length);
        let mut rim: Vec<Edge> = Vec::new();
        for (h, edge) in rims {
            if through.is_some() {
                // Every rim of every wall, seen along the axis.
                let edge = edge.moved(scale(axis, end - h));
                if !rim.iter().any(|known| same_edge(known, &edge)) {
                    rim.push(edge);
                }
            } else if (h - end).abs() <= NEAR {
                rim.push(edge);
            }
        }
        if op == "cut" && rim.len() > 1 && !closed(&rim) {
            let sides: Vec<(V3, V3)> = before_faces
                .iter()
                .filter(|face| face.parallel_to(axis))
                .filter_map(|face| face.plane)
                .collect();
            rim.extend(closing(&rim, &sides, axis).ok_or_else(|| {
                format!("{WHY}: the cut runs out of the body where its profile cannot be closed along one flat side")
            })?);
        }
        let corner = rim
            .first()
            .map(|edge| edge.ends().0)
            .ok_or("it has no profile edge")?;
        (rim, add(corner, shift), travel, shift)
    };
    // One circular arc alone is the visible part of a circle whose rest lay inside material
    // that was already there; the circle is the one profile that rest could be, and the
    // replay's comparison with the source decides whether it rebuilds the recorded body.
    let boundary_cap = match boundary_cap.as_slice() {
        [Edge::Arc {
            center,
            radius,
            axis,
            from,
            ..
        }] if op != "new_body" => vec![Edge::Circle {
            center: *center,
            radius: *radius,
            start: *from,
            axis: *axis,
        }],
        _ => boundary_cap,
    };
    if !closed(&boundary_cap) {
        return Err(format!(
            "{WHY}: the boundary found in the recorded body does not close into loops; part of the profile lay inside material that was already there"
        ));
    }
    let normal = if reversed { scale(travel, -1.0) } else { travel };
    let helper = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .into_iter()
        .min_by(|p, q| dot(*p, normal).abs().total_cmp(&dot(*q, normal).abs()))
        .ok_or(WHY)?;
    let x = unit(cross(helper, normal)).ok_or(WHY)?;
    let y = unit(cross(normal, x)).ok_or(WHY)?;
    let at = |p: V3| {
        let d = sub(add(p, shift), plane_origin);
        json!({"u": dot(d, x), "v": dot(d, y)})
    };
    let mut entities = Vec::new();
    for (k, edge) in boundary_cap.iter().enumerate() {
        let geometry = match edge {
            Edge::Line { start, end } => {
                json!({"kind": "line", "start": at(*start), "end": at(*end)})
            }
            Edge::Circle { center, radius, .. } => {
                json!({"kind": "circle", "center": at(*center), "radius": radius})
            }
            Edge::Arc {
                center,
                radius,
                axis,
                from,
                to,
                sweep,
            } => {
                let angle = |p: V3| {
                    let d = sub(add(p, shift), add(*center, shift));
                    dot(d, y).atan2(dot(d, x))
                };
                // Counter-clockwise about the curve's axis runs from `from` to `to`;
                // seen from this sketch's side that is the same way only when the axes agree.
                let start = if dot(*axis, normal) > 0.0 {
                    angle(*from)
                } else {
                    angle(*to)
                };
                json!({
                    "kind": "arc",
                    "center": at(*center),
                    "radius": radius,
                    "start_angle": start,
                    "end_angle": start + sweep,
                })
            }
        };
        entities.push(json!({
            "id": format!("recovered-edge-{k}"),
            "construction": false,
            "geometry": geometry,
        }));
    }
    let key = format!("recovered-profile:{id}");
    let sketch_id = ctx.id();
    let (sketch, mapped) = synthesized(
        sketch_id,
        &format!("Recovered Sketch{sketch_id}"),
        (plane_origin, x, y),
        &entities,
    )?;
    ctx.sketches.insert(key.clone(), mapped);
    ctx.extra.push(sketch);
    ctx.measured = Some(KIND);
    Ok((key, json!({"type": "all"})))
}

/// The straight edges that close a profile along the flat `sides` of the body it runs out of.
/// Along one side material and cut alternate, so its open ends belong together two by two.
/// `None` when an open end lies on no side, or on more than one.
fn closing(edges: &[Edge], sides: &[(V3, V3)], axis: V3) -> Option<Vec<Edge>> {
    let near = |p: V3, q: V3| norm(sub(p, q)) <= NEAR;
    let ends: Vec<V3> = edges
        .iter()
        .filter(|edge| !matches!(edge, Edge::Circle { .. }))
        .flat_map(|edge| [edge.ends().0, edge.ends().1])
        .collect();
    let open: Vec<V3> = ends
        .iter()
        .filter(|p| ends.iter().filter(|q| near(**p, **q)).count() == 1)
        .copied()
        .collect();
    let mut planes: Vec<(V3, V3)> = Vec::new();
    for (normal, origin) in sides {
        let known = planes.iter().any(|(n, o)| {
            norm(cross(*n, *normal)) <= ANGLE && dot(sub(*o, *origin), *normal).abs() <= NEAR
        });
        if !known {
            planes.push((*normal, *origin));
        }
    }
    let mut used = 0usize;
    let mut out = Vec::new();
    for (normal, origin) in planes {
        let along = unit(cross(normal, axis))?;
        let mut on: Vec<V3> = open
            .iter()
            .filter(|p| dot(sub(**p, origin), normal).abs() <= NEAR)
            .copied()
            .collect();
        on.sort_by(|p, q| dot(*p, along).total_cmp(&dot(*q, along)));
        let (pairs, rest) = on.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        for [start, end] in pairs {
            out.push(Edge::Line {
                start: *start,
                end: *end,
            });
        }
        used = used.checked_add(on.len())?;
    }
    let mut all = edges.to_vec();
    all.extend(out.iter().cloned());
    (used == open.len() && closed(&all)).then_some(out)
}

/// Whether the edges chain into closed loops: every end meets exactly one other end.
fn closed(edges: &[Edge]) -> bool {
    let mut ends: Vec<V3> = Vec::new();
    for edge in edges {
        if !matches!(edge, Edge::Circle { .. }) {
            let (a, b) = edge.ends();
            ends.push(a);
            ends.push(b);
        }
    }
    ends.iter().all(|p| {
        ends.iter().filter(|q| norm(sub(*p, **q)) <= NEAR).count() == 2
    })
}

/// Whether two edges are one: the same kind of curve between the same ends.
fn same_edge(a: &Edge, b: &Edge) -> bool {
    let near = |p: V3, q: V3| norm(sub(p, q)) <= NEAR;
    let (pa, pb) = (a.ends(), b.ends());
    let ends = (near(pa.0, pb.0) && near(pa.1, pb.1)) || (near(pa.0, pb.1) && near(pa.1, pb.0));
    match (a, b) {
        (Edge::Line { .. }, Edge::Line { .. }) => ends,
        (Edge::Circle { center: c, radius: r, .. }, Edge::Circle { center: d, radius: s, .. }) => {
            near(*c, *d) && (r - s).abs() <= NEAR
        }
        (Edge::Arc { center: c, radius: r, .. }, Edge::Arc { center: d, radius: s, .. }) => {
            ends && near(*c, *d) && (r - s).abs() <= NEAR
        }
        _ => false,
    }
}

/// The ASM slot of a face, the number after the last `-` of its identity.
fn slot(row: &Value) -> Option<i64> {
    row.get("id")?.as_str()?.rsplit_once('-')?.1.parse().ok()
}

/// The rows of one recorded body.
struct Tables<'a> {
    topology: &'a Value,
    surfaces: Rows<'a>,
    loops: Rows<'a>,
    coedges: Rows<'a>,
    edges: Rows<'a>,
    curves: Rows<'a>,
    vertices: Rows<'a>,
    points: Rows<'a>,
}

impl<'a> Tables<'a> {
    fn new(body: &'a Value, why: &str) -> Result<Self, String> {
        let topology = body.get("topology").ok_or(why.to_owned())?;
        let identity = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        // A body without a placement lies where its geometry says.
        let placed = topology.pointer("/body/transform").is_none_or(|rows| rows.is_null())
            || topology
            .pointer("/body/transform")
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                rows.iter().enumerate().all(|(i, row)| {
                    row.as_array().is_some_and(|row| {
                        row.iter().enumerate().all(|(j, v)| {
                            v.as_f64().is_some_and(|v| {
                                identity
                                    .get(i)
                                    .and_then(|r| r.get(j))
                                    .is_some_and(|w| (v - w).abs() <= NEAR)
                            })
                        })
                    })
                })
            });
        if !placed {
            return Err(format!("{why}: a recorded body is placed by a transform"));
        }
        Ok(Self {
            topology,
            surfaces: rows(topology, "surfaces")?,
            loops: rows(topology, "loops")?,
            coedges: rows(topology, "coedges")?,
            edges: rows(topology, "edges")?,
            curves: rows(topology, "curves")?,
            vertices: rows(topology, "vertices")?,
            points: rows(topology, "points")?,
        })
    }

    fn faces(&self, why: &str) -> Result<Vec<Face<'a>>, String> {
        self.topology
            .get("faces")
            .and_then(Value::as_array)
            .ok_or(why.to_owned())?
            .iter()
            .map(|row| {
                let surface = row
                    .get("surface")
                    .and_then(Value::as_str)
                    .and_then(|id| self.surfaces.get(id))
                    .and_then(|surface| surface.pointer("/geometry/value"))
                    .ok_or(why.to_owned())?;
                let sign = if row.get("sense").and_then(Value::as_str) == Some("reversed") {
                    -1.0
                } else {
                    1.0
                };
                match surface.get("kind").and_then(Value::as_str) {
                    Some("plane") => {
                        let normal = v3(surface.get("normal")).and_then(unit).ok_or(why.to_owned())?;
                        let origin = v3(surface.get("origin")).ok_or(why.to_owned())?;
                        Ok(Face {
                            row,
                            plane: Some((scale(normal, sign), origin)),
                            cylinder: None,
                            round: None,
                        })
                    }
                    Some("cylinder") => Ok(Face {
                        row,
                        plane: None,
                        cylinder: Some(v3(surface.get("axis")).and_then(unit).ok_or(why.to_owned())?),
                        round: v3(surface.get("origin"))
                            .zip(surface.get("radius").and_then(Value::as_f64)),
                    }),
                    _ => Ok(Face {
                        row,
                        plane: None,
                        cylinder: None,
                        round: None,
                    }),
                }
            })
            .collect()
    }

    fn face_slots(&self) -> std::collections::HashSet<i64> {
        self.topology
            .get("faces")
            .and_then(Value::as_array)
            .map(|faces| faces.iter().filter_map(slot).collect())
            .unwrap_or_default()
    }

    fn boundary(
        &self,
        face: &Value,
    ) -> Result<Vec<Edge>, String> {
        let edges = self.oriented(face)?;
        Ok(edges.into_iter().map(|(edge, _)| edge).collect())
    }

    /// Whether a face of the body lies in the box around `profile` swept along `axis` between
    /// the heights `from` and `to`. A box can only report too much, never too little.
    fn reaches(&self, faces: &[Face], profile: &[V3], axis: V3, from: f64, to: f64) -> bool {
        if to - from <= NEAR {
            return false;
        }
        let Some(u) = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            .into_iter()
            .find_map(|side| unit(cross(side, axis)).filter(|_| dot(side, axis).abs() < 0.9))
        else {
            return true;
        };
        let v = cross(axis, u);
        let range = |points: &[V3], way: V3| {
            points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), p| {
                (low.min(dot(*p, way)), high.max(dot(*p, way)))
            })
        };
        let meet = |a: (f64, f64), b: (f64, f64)| a.0 < b.1 - NEAR && b.0 < a.1 - NEAR;
        faces.iter().any(|face| {
            let Ok(edges) = self.boundary(face.row) else {
                return true;
            };
            let points: Vec<V3> = edges.iter().flat_map(Edge::extremes).collect();
            let (low, high) = range(&points, axis);
            // A face square to the axis has no height of its own: it counts when inside.
            low < to - NEAR
                && from < high - NEAR
                && [u, v].into_iter().all(|way| {
                    let (a, b) = (range(profile, way), range(&points, way));
                    // A face along the profile's side has no width of its own either.
                    meet(a, b) || (b.1 - b.0 <= NEAR && a.0 < b.0 - NEAR && b.0 < a.1 - NEAR)
                })
        })
    }

    fn oriented(&self, face: &Value) -> Result<Vec<(Edge, bool)>, String> {
        boundary(
            face,
            (
                &self.loops,
                &self.coedges,
                &self.edges,
                &self.curves,
                &self.vertices,
                &self.points,
            ),
        )
    }
}

/// One boundary edge of a cap, with its ends in space.
#[derive(Clone, Debug)]
enum Edge {
    Line {
        start: V3,
        end: V3,
    },
    Circle {
        center: V3,
        radius: f64,
        /// Where the circle closes.
        start: V3,
        axis: V3,
    },
    Arc {
        center: V3,
        radius: f64,
        axis: V3,
        from: V3,
        to: V3,
        sweep: f64,
    },
}

impl Edge {
    /// The edge moved by `by`.
    fn moved(self, by: V3) -> Self {
        match self {
            Edge::Line { start, end } => Edge::Line {
                start: add(start, by),
                end: add(end, by),
            },
            Edge::Circle { center, radius, start, axis } => Edge::Circle {
                center: add(center, by),
                radius,
                start: add(start, by),
                axis,
            },
            Edge::Arc { center, radius, axis, from, to, sweep } => Edge::Arc {
                center: add(center, by),
                radius,
                axis,
                from: add(from, by),
                to: add(to, by),
                sweep,
            },
        }
    }

    /// Points whose box holds the edge: its ends, and for a round one a box around its circle.
    fn extremes(&self) -> Vec<V3> {
        match self {
            Edge::Line { start, end } => vec![*start, *end],
            Edge::Circle { center, radius, axis, .. } | Edge::Arc { center, radius, axis, .. } => {
                // How far the circle goes along each world axis.
                let reach = axis.map(|a| radius * (1.0 - a * a).max(0.0).sqrt());
                (0..8)
                    .map(|corner| {
                        let side = |bit: usize, r: f64| if corner >> bit & 1 == 0 { -r } else { r };
                        let [x, y, z] = reach;
                        add(*center, [side(0, x), side(1, y), side(2, z)])
                    })
                    .collect()
            }
        }
    }

    /// The edge's two ends; a circle has the point where it closes for both.
    fn ends(&self) -> (V3, V3) {
        match self {
            Edge::Line { start, end } => (*start, *end),
            Edge::Circle { start, .. } => (*start, *start),
            Edge::Arc { from, to, .. } => (*from, *to),
        }
    }
}

type Rows<'a> = std::collections::HashMap<&'a str, &'a Value>;

/// The edges of every loop of `face`, each with whether the loop runs against it.
fn boundary(
    face: &Value,
    (loops, coedges, edges, curves, vertices, points): (
        &Rows,
        &Rows,
        &Rows,
        &Rows,
        &Rows,
        &Rows,
    ),
) -> Result<Vec<(Edge, bool)>, String> {
    const BAD: &str = "its recorded result body has a cap boundary cadmpeg cannot read as lines and circular arcs";
    let mut out = Vec::new();
    let ids = face
        .pointer("/loops/loops")
        .and_then(Value::as_array)
        .filter(|ids| !ids.is_empty())
        .ok_or(BAD)?;
    for loop_id in ids {
        let row = loops.get(loop_id.as_str().ok_or(BAD)?).ok_or(BAD)?;
        for coedge in row
            .pointer("/boundary/coedges")
            .and_then(Value::as_array)
            .ok_or(BAD)?
        {
            let coedge = coedges.get(coedge.as_str().ok_or(BAD)?).ok_or(BAD)?;
            let reversed = match coedge.get("sense").and_then(Value::as_str) {
                None | Some("forward") => false,
                Some("reversed") => true,
                Some(_) => return Err(BAD.to_owned()),
            };
            let edge_id = coedge.get("edge").and_then(Value::as_str).ok_or(BAD)?;
            let edge = edges.get(edge_id).ok_or(BAD)?;
            let curve = curves
                .get(
                    edge.pointer("/carrier/curve")
                        .and_then(Value::as_str)
                        .ok_or(BAD)?,
                )
                .and_then(|curve| curve.pointer("/geometry/value"))
                .ok_or(BAD)?;
            let end_point = |end: &str| -> Result<V3, String> {
                let vertex = vertices
                    .get(edge.pointer(&format!("/ends/{end}")).and_then(Value::as_str).ok_or(BAD)?)
                    .ok_or(BAD)?;
                let point = points
                    .get(vertex.get("point").and_then(Value::as_str).ok_or(BAD)?)
                    .ok_or(BAD)?;
                v3(point.get("position")).ok_or_else(|| BAD.to_owned())
            };
            let (start, end) = (end_point("start")?, end_point("end")?);
            let range = edge
                .pointer("/carrier/param_range")
                .and_then(Value::as_array)
                .and_then(|range| Some((range.first()?.as_f64()?, range.get(1)?.as_f64()?)))
                .ok_or(BAD)?;
            let edge = match curve.get("kind").and_then(Value::as_str) {
                Some("line") => Edge::Line { start, end },
                Some("circle") => {
                    let center = v3(curve.get("center")).ok_or(BAD)?;
                    let axis = v3(curve.get("axis")).and_then(unit).ok_or(BAD)?;
                    let radius = curve.get("radius").and_then(Value::as_f64).ok_or(BAD)?;
                    let sweep = range.1 - range.0;
                    if (sweep.abs() - TAU).abs() <= 1e-9 {
                        let axis = scale(axis, sweep.signum());
                        Edge::Circle { center, radius, start, axis }
                    } else if sweep > 0.0 && sweep < TAU {
                        Edge::Arc {
                            center,
                            radius,
                            axis,
                            from: start,
                            to: end,
                            sweep,
                        }
                    } else {
                        return Err(BAD.to_owned());
                    }
                }
                _ => return Err(BAD.to_owned()),
            };
            out.push((edge, reversed));
        }
    }
    if out.len() > 4096 {
        return Err(BAD.to_owned());
    }
    Ok(out)
}

/// The volume of a recorded body, from the boundary of its faces alone; `None` when it has a
/// face other than a plane or a cylinder bounded by lines along its axis and circles around it,
/// or when its faces do not close: the area vectors of a closed body add up to nothing.
pub(super) fn volume(body: &Value) -> Option<f64> {
    let tables = Tables::new(body, "").ok()?;
    let (mut flux, mut open, mut area) = (0.0, [0.0; 3], 0.0);
    // Near the body, so that its distance from the origin costs no precision.
    let base = v3(tables.points.values().next()?.get("position"))?;
    for face in body.pointer("/topology/faces")?.as_array()? {
        let surface = tables
            .surfaces
            .get(face.get("surface")?.as_str()?)?
            .pointer("/geometry/value")?;
        let cylinder = match surface.get("kind")?.as_str()? {
            "plane" => None,
            "cylinder" => Some((
                sub(v3(surface.get("origin"))?, base),
                v3(surface.get("axis")).and_then(unit)?,
                surface.get("radius")?.as_f64()?,
            )),
            _ => return None,
        };
        let mut vector = [0.0; 3];
        let mut part = 0.0;
        for (edge, reversed) in tables.oriented(face).ok()? {
            let way = if reversed { -1.0 } else { 1.0 };
            match (cylinder, edge) {
                (None, Edge::Line { start, end }) => {
                    let moment = cross(sub(start, base), sub(end, base));
                    vector = add(vector, scale(moment, 0.5 * way));
                }
                (None, Edge::Arc { center, radius, axis, from, to, sweep }) => {
                    let moment = cross(sub(center, base), sub(to, from));
                    let turn = scale(axis, radius * radius * sweep);
                    vector = add(vector, scale(add(moment, turn), 0.5 * way));
                }
                (None, Edge::Circle { radius, axis, .. }) => {
                    vector = add(vector, scale(axis, std::f64::consts::PI * radius * radius * way));
                }
                (Some((_, axis, _)), Edge::Line { start, end }) => {
                    let along = sub(end, start);
                    if norm(cross(along, axis)) > ANGLE * norm(along) {
                        return None;
                    }
                }
                (Some((origin, axis, radius)), round) => {
                    // Stokes over angle and height: the patch is minus the sum, over its
                    // circles, of the height times the integral over the angle.
                    let (center, about, r, turn) = match round {
                        Edge::Arc { center, radius, axis, from, to, sweep } => {
                            (center, axis, radius, Some((from, to, sweep)))
                        }
                        Edge::Circle { center, radius, axis, .. } => (center, axis, radius, None),
                        Edge::Line { .. } => return None,
                    };
                    let center = sub(center, base);
                    let off = sub(center, origin);
                    if norm(cross(about, axis)) > ANGLE
                        || (r - radius).abs() > NEAR
                        || norm(sub(off, scale(axis, dot(off, axis)))) > NEAR
                    {
                        return None;
                    }
                    let same = dot(about, axis).signum();
                    let height = dot(off, axis);
                    // The integral of the outward radial direction over the angle about `axis`.
                    let (angle, radial) = match turn {
                        None => (TAU * same, [0.0; 3]),
                        Some((from, to, sweep)) => {
                            (sweep * same, scale(cross(sub(to, from), axis), 1.0 / radius))
                        }
                    };
                    let foot = sub(origin, scale(axis, dot(origin, axis)));
                    let weight = -height * radius * way;
                    vector = add(vector, scale(radial, weight));
                    part += weight * (dot(foot, radial) + radius * angle);
                }
            }
        }
        if cylinder.is_none() {
            let origin = sub(v3(surface.get("origin"))?, base);
            part = dot(origin, vector);
        }
        flux += part;
        open = add(open, vector);
        area += norm(vector);
    }
    let volume = flux / 3.0;
    (volume.is_finite() && volume > 0.0 && norm(open) <= 1e-6 * area).then_some(volume)
}

/// Whether every edge of `b` is an edge of `a` moved by `by`, and the counts agree.
fn congruent(a: &[Edge], b: &[Edge], by: V3) -> bool {
    let close = |p: V3, q: V3| norm(sub(add(p, by), q)) <= NEAR;
    let ends = |p: (V3, V3), q: (V3, V3)| {
        (close(p.0, q.0) && close(p.1, q.1)) || (close(p.0, q.1) && close(p.1, q.0))
    };
    let shape = Edge::ends;
    let same_kind = |p: &Edge, q: &Edge| match (p, q) {
        (Edge::Line { .. }, Edge::Line { .. }) => true,
        (Edge::Circle { radius: r, .. }, Edge::Circle { radius: s, .. })
        | (Edge::Arc { radius: r, .. }, Edge::Arc { radius: s, .. }) => (r - s).abs() <= NEAR,
        _ => false,
    };
    a.len() == b.len()
        && a.iter().all(|p| {
            b.iter()
                .filter(|q| same_kind(p, q) && ends(shape(p), shape(q)))
                .count()
                == 1
        })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    mod pool_tests;

    /// The recorded body of a box `x` by `y` by `z` from the origin.
    fn block(feature: &str, x: f64, y: f64, z: f64) -> Value {
        let corner = |i: usize| {
            [
                if i & 1 == 0 { 0.0 } else { x },
                if i & 2 == 0 { 0.0 } else { y },
                if i & 4 == 0 { 0.0 } else { z },
            ]
        };
        let points: Vec<Value> = (0..8)
            .map(|i| {
                let p = corner(i);
                json!({"id": format!("p-{i}"), "position": {"x": p[0], "y": p[1], "z": p[2]}})
            })
            .collect();
        let vertices: Vec<Value> = (0..8)
            .map(|i| json!({"id": format!("v-{i}"), "point": format!("p-{i}")}))
            .collect();
        let pairs = [
            (0, 1),
            (2, 3),
            (4, 5),
            (6, 7),
            (0, 2),
            (1, 3),
            (4, 6),
            (5, 7),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];
        let mut curves = Vec::new();
        let mut edges = Vec::new();
        for (k, (a, b)) in pairs.iter().enumerate() {
            let (p, q) = (corner(*a), corner(*b));
            let d = unit(sub(q, p)).unwrap();
            curves.push(json!({"id": format!("c-{k}"), "geometry": {"kind": "solved", "value": {
                "kind": "line", "origin": {"x": p[0], "y": p[1], "z": p[2]},
                "direction": {"x": d[0], "y": d[1], "z": d[2]}}}}));
            edges.push(json!({"id": format!("e-{k}"),
                "carrier": {"curve": format!("c-{k}"), "param_range": [0.0, norm(sub(q, p))]},
                "ends": {"start": format!("v-{a}"), "end": format!("v-{b}")}}));
        }
        // Faces: -z, +z, -y, +y, -x, +x with the edges that bound them.
        let faces = [
            ([0.0, 0.0, -1.0], [0.0, 0.0, 0.0], [0, 1, 4, 5]),
            ([0.0, 0.0, 1.0], [0.0, 0.0, z], [2, 3, 6, 7]),
            ([0.0, -1.0, 0.0], [0.0, 0.0, 0.0], [0, 2, 8, 9]),
            ([0.0, 1.0, 0.0], [0.0, y, 0.0], [1, 3, 10, 11]),
            ([-1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [4, 6, 8, 10]),
            ([1.0, 0.0, 0.0], [x, 0.0, 0.0], [5, 7, 9, 11]),
        ];
        let (mut surfaces, mut rows, mut loops, mut coedges) = (vec![], vec![], vec![], vec![]);
        for (k, (n, o, bounds)) in faces.iter().enumerate() {
            surfaces.push(json!({"id": format!("s-{k}"), "geometry": {"kind": "solved", "value": {
                "kind": "plane", "normal": {"x": n[0], "y": n[1], "z": n[2]},
                "origin": {"x": o[0], "y": o[1], "z": o[2]}}}}));
            rows.push(json!({"id": format!("f-{}", k + 1), "sense": "forward",
                "surface": format!("s-{k}"), "loops": {"kind": "unspecified", "loops": [format!("l-{k}")]}}));
            let ids: Vec<String> = bounds.iter().map(|e| format!("ce-{k}-{e}")).collect();
            // The loop runs counter-clockwise about the face's outward normal.
            let middle = scale(
                bounds.iter().fold([0.0; 3], |sum, e| {
                    add(sum, add(corner(pairs[*e].0), corner(pairs[*e].1)))
                }),
                0.125,
            );
            for e in bounds {
                let (p, q) = (corner(pairs[*e].0), corner(pairs[*e].1));
                let with = dot(cross(sub(p, middle), sub(q, middle)), *n) > 0.0;
                coedges.push(json!({"id": format!("ce-{k}-{e}"), "edge": format!("e-{e}"),
                    "sense": if with { "forward" } else { "reversed" }}));
            }
            loops.push(json!({"id": format!("l-{k}"), "boundary": {"coedges": ids}}));
        }
        json!({"id": format!("body-{feature}"), "produced_by": feature, "topology": {
            "body": {"transform": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]},
            "surfaces": surfaces, "faces": rows, "loops": loops, "coedges": coedges,
            "edges": edges, "curves": curves, "vertices": vertices, "points": points}})
    }

    fn blind(length: f64, op: &str) -> Value {
        json!({"op": op, "extent": {"kind": "one_sided", "side": {"termination":
            {"kind": "blind", "length": length}}}, "start": {"kind": "profile_plane"},
            "direction": {"kind": "profile_normal"}})
    }

    #[test]
    fn a_new_body_prism_gives_its_end_face_as_the_profile() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&model);
        let feature = json!({"id": "extrude"});
        let (key, selection) = map(&feature, &blind(4.0, "new_body"), &mut ctx).unwrap();
        assert_eq!(selection, json!({"type": "all"}));
        let sketch = ctx.sketches.get(&key).unwrap();
        assert!((sketch.normal[2].abs() - 1.0).abs() < 1e-9);
        assert_eq!(ctx.extra.len(), 1);
        assert_eq!(ctx.extra[0]["sketch"]["curves"].as_array().unwrap().len(), 4);
        assert_eq!(ctx.measured, Some(KIND));
    }

    #[test]
    fn the_volume_of_a_recorded_body_is_read_from_its_faces() {
        let body = block("extrude", 10.0, 6.0, 4.0);
        assert!((volume(&body).unwrap() - 240.0).abs() < 1e-9);
        // A face that is missing leaves the body open.
        let mut open = body.clone();
        open["topology"]["faces"].as_array_mut().unwrap().pop();
        assert_eq!(volume(&open), None);
        // So does a loop that runs the wrong way around.
        let mut turned = body;
        turned["topology"]["coedges"][0]["sense"] = json!("unknown");
        assert_eq!(volume(&turned), None);
    }

    /// A quarter, a half or a full cylinder of radius 2 and height 5 away from the origin,
    /// closed by flat faces, standing on a circle about `up`.
    fn round(turn: f64, up: f64) -> Value {
        let (r, h, c) = (2.0, 5.0, [7.0, -3.0, 1.0]);
        let whole = (turn - TAU).abs() < 1e-12;
        let rim = |angle: f64, z: f64| add(c, [r * angle.cos(), r * angle.sin(), z]);
        // A circle about -z runs the other way: its arc starts where the other one ends.
        let (first, last) = if up > 0.0 { (0.0, turn) } else { (turn, 0.0) };
        let vertices = [
            rim(first, 0.0),
            rim(last, 0.0),
            rim(first, h),
            rim(last, h),
            c,
            add(c, [0.0, 0.0, h]),
        ];
        let line = |a: usize, b: usize| (json!({"kind": "line"}), a, b, 1.0);
        let circle = |z: f64, a: usize, b: usize| {
            (
                json!({"kind": "circle", "radius": r,
                    "center": {"x": c[0], "y": c[1], "z": c[2] + z},
                    "axis": {"x": 0.0, "y": 0.0, "z": up}}),
                a,
                b,
                turn,
            )
        };
        let edges = [
            circle(0.0, 0, if whole { 0 } else { 1 }),
            circle(h, 2, if whole { 2 } else { 3 }),
            line(0, 2),
            line(1, 3),
            line(4, 5),
            line(4, 0),
            line(4, 1),
            line(5, 2),
            line(5, 3),
        ];
        let plane = |at: usize| {
            let p = vertices[at];
            json!({"kind": "plane", "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
                "origin": {"x": p[0], "y": p[1], "z": p[2]}})
        };
        let side = json!({"kind": "cylinder", "radius": r, "axis": {"x": 0.0, "y": 0.0, "z": 1.0},
            "origin": {"x": c[0], "y": c[1], "z": c[2] - 11.0}});
        // Each face: its surface and its loops, an edge with whether the loop runs along it
        // for a circle about +z.
        let faces: Vec<(Value, Vec<Vec<(usize, bool)>>)> = if whole {
            vec![
                (plane(4), vec![vec![(0, false)]]),
                (plane(5), vec![vec![(1, true)]]),
                (side, vec![vec![(0, true)], vec![(1, false)]]),
            ]
        } else {
            vec![
                (plane(4), vec![vec![(0, false), (5, false), (6, true)]]),
                (plane(5), vec![vec![(1, true), (7, true), (8, false)]]),
                (side, vec![vec![(0, true), (3, true), (1, false), (2, false)]]),
                (plane(4), vec![vec![(5, true), (2, true), (7, false), (4, false)]]),
                (plane(4), vec![vec![(6, false), (4, true), (8, true), (3, false)]]),
            ]
        };
        let (mut surfaces, mut rows, mut loops, mut coedges) = (vec![], vec![], vec![], vec![]);
        for (k, (surface, rings)) in faces.iter().enumerate() {
            surfaces.push(json!({"id": format!("s-{k}"), "geometry": {"value": surface}}));
            let mut ids = Vec::new();
            for (j, ring) in rings.iter().enumerate() {
                let mut uses = Vec::new();
                for (e, along) in ring {
                    // Turning the axis over swaps the two ends of every arc, so the vertical
                    // and radial edges at them swap their places in the loops too.
                    let (e, along) = if up > 0.0 {
                        (*e, *along)
                    } else {
                        match e {
                            0 | 1 => (*e, !along),
                            2 => (3, *along),
                            3 => (2, *along),
                            5 => (6, *along),
                            6 => (5, *along),
                            7 => (8, *along),
                            8 => (7, *along),
                            _ => (*e, *along),
                        }
                    };
                    let id = format!("ce-{k}-{j}-{e}");
                    coedges.push(json!({"id": id, "edge": format!("e-{e}"),
                        "sense": if along { "forward" } else { "reversed" }}));
                    uses.push(id);
                }
                loops.push(json!({"id": format!("l-{k}-{j}"), "boundary": {"coedges": uses}}));
                ids.push(format!("l-{k}-{j}"));
            }
            rows.push(json!({"id": format!("f-{k}"), "surface": format!("s-{k}"),
                "loops": {"loops": ids}}));
        }
        let table = |row: &dyn Fn(usize) -> Value, count: usize| (0..count).map(row).collect::<Vec<_>>();
        json!({"topology": {
            "body": {"transform": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]},
            "surfaces": surfaces, "faces": rows, "loops": loops, "coedges": coedges,
            "edges": table(&|e| json!({"id": format!("e-{e}"),
                "carrier": {"curve": format!("c-{e}"), "param_range": [0.0, edges[e].3]},
                "ends": {"start": format!("v-{}", edges[e].1), "end": format!("v-{}", edges[e].2)}}), 9),
            "curves": table(&|e| json!({"id": format!("c-{e}"), "geometry": {"value": edges[e].0}}), 9),
            "vertices": table(&|v| json!({"id": format!("v-{v}"), "point": format!("p-{v}")}), 6),
            "points": table(&|v| json!({"id": format!("p-{v}"), "position":
                {"x": vertices[v][0], "y": vertices[v][1], "z": vertices[v][2]}}), 6)}})
    }

    #[test]
    fn the_volume_of_round_bodies_is_exact() {
        for up in [1.0, -1.0] {
            for turn in [TAU / 4.0, TAU / 2.0, 2.5, TAU] {
                let found = volume(&round(turn, up));
                // Half the angle times the squared radius times the height.
                let want = turn / 2.0 * 4.0 * 5.0;
                assert!(
                    found.is_some_and(|v| (v - want).abs() < 1e-9 * want),
                    "{turn} about {up}: {found:?}, not {want}"
                );
            }
        }
        // A face of another kind is not measured.
        let mut cone = round(TAU, 1.0);
        cone["topology"]["surfaces"][2]["geometry"]["value"]["kind"] = json!("cone");
        assert_eq!(volume(&cone), None);
    }

    #[test]
    fn a_length_the_body_does_not_have_is_refused() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&model);
        let feature = json!({"id": "extrude"});
        let reason = map(&feature, &blind(5.0, "new_body"), &mut ctx).unwrap_err();
        assert!(reason.contains("not one"), "{reason}");
        assert!(ctx.extra.is_empty());
    }

    #[test]
    fn an_extrude_the_result_cannot_describe_is_refused() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&model);
        let feature = json!({"id": "extrude"});
        let mut sheet = blind(4.0, "new_body");
        sheet["solid"] = json!(false);
        assert!(map(&feature, &sheet, &mut ctx).is_err());
        assert!(map(&feature, &blind(4.0, "intersect"), &mut ctx).is_err());
        // Without the body before it a join has nothing to compare with.
        assert!(map(&feature, &blind(4.0, "join"), &mut ctx).is_err());
        let two = json!({"history_bodies": [
            block("extrude", 10.0, 6.0, 4.0), block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&two);
        assert!(map(&feature, &blind(4.0, "new_body"), &mut ctx).is_err());
    }

    /// The recorded body of an upright prism 4 high over `outline`, counter-clockwise, each
    /// side with the identity of its face.
    fn prism(outline: &[([f64; 2], usize)]) -> Value {
        let n = outline.len();
        let at = |i: usize, top: bool| {
            let [x, y] = outline[i % n].0;
            [x, y, if top { 4.0 } else { 0.0 }]
        };
        let xyz = |p: V3| json!({"x": p[0], "y": p[1], "z": p[2]});
        let name = |i: usize, top: bool| format!("{}-{}", if top { "t" } else { "b" }, i % n);
        let (mut points, mut vertices, mut edges, mut curves) = (vec![], vec![], vec![], vec![]);
        let (mut surfaces, mut faces, mut loops, mut coedges) = (vec![], vec![], vec![], vec![]);
        let mut face = |id: usize, normal: V3, origin: V3, uses: Vec<(String, bool)>| {
            let ids: Vec<String> = uses.iter().map(|(e, _)| format!("ce-{id}-{e}")).collect();
            for ((edge, along), use_id) in uses.iter().zip(&ids) {
                coedges.push(json!({"id": use_id, "edge": edge,
                    "sense": if *along { "forward" } else { "reversed" }}));
            }
            surfaces.push(json!({"id": format!("s-{id}"), "geometry": {"value":
                {"kind": "plane", "normal": xyz(normal), "origin": xyz(origin)}}}));
            loops.push(json!({"id": format!("l-{id}"), "boundary": {"coedges": ids}}));
            faces.push(json!({"id": format!("f-{id}"), "surface": format!("s-{id}"),
                "loops": {"loops": [format!("l-{id}")]}}));
        };
        for (i, (_, id)) in outline.iter().enumerate() {
            for top in [false, true] {
                points.push(json!({"id": format!("p{}", name(i, top)), "position": xyz(at(i, top))}));
                vertices.push(json!({"id": format!("v{}", name(i, top)),
                    "point": format!("p{}", name(i, top))}));
            }
            for (edge, a, b) in [
                (format!("e{}", name(i, false)), name(i, false), name(i + 1, false)),
                (format!("e{}", name(i, true)), name(i, true), name(i + 1, true)),
                (format!("up-{i}"), name(i, false), name(i, true)),
            ] {
                curves.push(json!({"id": format!("c{edge}"), "geometry": {"value": {"kind": "line"}}}));
                edges.push(json!({"id": edge, "carrier": {"curve": format!("c{edge}"),
                    "param_range": [0.0, 1.0]}, "ends": {"start": format!("v{a}"), "end": format!("v{b}")}}));
            }
            let along = sub(at(i + 1, false), at(i, false));
            face(*id, unit(cross(along, [0.0, 0.0, 1.0])).unwrap(), at(i, false), vec![
                (format!("e{}", name(i, false)), true),
                (format!("up-{}", (i + 1) % n), true),
                (format!("e{}", name(i, true)), false),
                (format!("up-{i}"), false),
            ]);
        }
        let cap = |top: bool| (0..n).map(|i| (format!("e{}", name(i, top)), top)).collect();
        face(1, [0.0, 0.0, -1.0], at(0, false), cap(false));
        face(2, [0.0, 0.0, 1.0], at(0, true), cap(true));
        json!({"topology": {
            "body": {"transform": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]},
            "surfaces": surfaces, "faces": faces, "loops": loops, "coedges": coedges,
            "edges": edges, "curves": curves, "vertices": vertices, "points": points}})
    }

    /// Maps a cut of `length` that turns a 10 by 6 block into `after`.
    fn cut(after: &[([f64; 2], usize)], length: f64) -> Result<Value, String> {
        let mut before = prism(&[
            ([0.0, 0.0], 11), ([10.0, 0.0], 12), ([10.0, 6.0], 13), ([0.0, 6.0], 14),
        ]);
        before["consumed_by"] = json!("cut");
        let mut after = prism(after);
        after["produced_by"] = json!("cut");
        assert!(volume(&before).is_some_and(|v| (v - 240.0).abs() < 1e-9));
        let model = json!({"history_bodies": [before, after]});
        let mut ctx = Context::testing(&model);
        map(&json!({"id": "cut"}), &blind(length, "cut"), &mut ctx)?;
        Ok(ctx.extra.remove(0))
    }

    #[test]
    fn a_cut_through_the_body_and_out_of_its_side_is_closed_along_that_side() {
        // A slot 2 wide and 2 deep in the side y = 6, which it leaves in two parts.
        let slot = [
            ([0.0, 0.0], 11), ([10.0, 0.0], 12), ([10.0, 6.0], 21), ([5.0, 6.0], 22),
            ([5.0, 4.0], 23), ([3.0, 4.0], 24), ([3.0, 6.0], 25), ([0.0, 6.0], 14),
        ];
        // Longer than the block is thick, and just as long.
        for length in [20.0, 4.0] {
            let sketch = cut(&slot, length).unwrap();
            assert_eq!(sketch["sketch"]["curves"].as_array().unwrap().len(), 4);
            let points: Vec<(f64, f64)> = sketch["sketch"]["points"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|point| point["id"] != "origin")
                .map(|point| (point["pos"][0].as_f64().unwrap(), point["pos"][1].as_f64().unwrap()))
                .collect();
            let span = |pick: fn(&(f64, f64)) -> f64| {
                let values = points.iter().map(pick);
                values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
            };
            assert_eq!(points.len(), 4);
            assert!((span(|p| p.0) - 2.0).abs() < 1e-9 && (span(|p| p.1) - 2.0).abs() < 1e-9);
            // It starts on a face of the block, not somewhere in the air.
            let height = sketch["plane"]["plane"]["origin"][2].as_f64().unwrap();
            assert!(height == 0.0 || height == 4.0, "{height}");
        }
    }

    #[test]
    fn a_cut_out_of_two_sides_is_refused() {
        // The corner at 10, 6 is gone: a straight edge between the open ends would keep half.
        let corner = [
            ([0.0, 0.0], 11), ([10.0, 0.0], 12), ([10.0, 4.0], 21),
            ([7.0, 4.0], 22), ([7.0, 6.0], 13), ([0.0, 6.0], 14),
        ];
        let why = cut(&corner, 20.0).unwrap_err();
        assert!(why.contains("along one flat side"), "{why}");
    }

    #[test]
    fn open_rims_are_not_a_profile() {
        let line = |a: V3, b: V3| Edge::Line { start: a, end: b };
        let square = vec![
            line([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
            line([1.0, 0.0, 0.0], [1.0, 1.0, 0.0]),
            line([1.0, 1.0, 0.0], [0.0, 1.0, 0.0]),
            line([0.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
        ];
        assert!(closed(&square));
        assert!(!closed(&square[..3]));
    }
}
