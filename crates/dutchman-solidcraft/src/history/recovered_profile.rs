//! Extrudes whose profile sketch the source no longer has.
//!
//! Fusion keeps the result of every feature even when the sketch it was made from was deleted
//! afterwards: the profile selection then names no sketch and the decoded profile stays native.
//! For a one-sided blind new-body extrude from its profile plane the recorded result body is a
//! straight prism, so its profile is the boundary of either end cap:
//!
//! - The body is the one history body the feature produced, in a single state.
//! - Exactly two planar faces face away from each other, the blind length apart; every other
//!   face is a plane parallel to the extrude axis or a cylinder around that axis.
//! - The two caps have the same boundary, one translated by the length along the axis.
//! - Every boundary edge is a straight line or a circular arc or circle, and the loops close.
//!
//! The boundary of the cap the extrude starts from becomes a sketch on that plane, running
//! into the body. Which cap the source started from is not recorded, and both give the same
//! solid; the replay of the history compares the result with the recorded body, so a profile
//! that does not rebuild it is refused there. The sketch is reported as recovered from the
//! result geometry.

use serde_json::{json, Value};

use super::sketch::{cross, dot, synthesized, unit, v3, V3};
use super::Context;

/// What `Context::measured` says of a profile recovered this way.
pub(super) const KIND: &str = "profile recovered from the recorded result body";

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
}

impl Face<'_> {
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
    let find = |consumed: bool| -> Result<Option<&Value>, String> {
        let key = if consumed { "consumed_by" } else { "produced_by" };
        let mut bodies = ctx
            .arena("history_bodies")
            .iter()
            .filter(|body| body.get(key).and_then(Value::as_str) == Some(id));
        let found = bodies.next();
        if bodies.next().is_some() {
            return Err(format!(
                "{WHY}: the feature has several recorded bodies in the state {} it works on or makes",
                if consumed { "before" } else { "after" }
            ));
        }
        Ok(found)
    };
    let result = find(false)?
        .ok_or("its profile sketch is gone and cadmpeg stored no result body of the feature to recover it from")?;
    let tables = Tables::new(result, WHY)?;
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
        let (from, to) = (tables.boundary(a.row, None)?, tables.boundary(b.row, None)?);
        if !congruent(&from, &to, scale(travel, length)) {
            return Err(format!("{WHY}: the two end faces do not have the same boundary"));
        }
        (from, origin, travel, [0.0; 3])
    } else {
        // The faces the feature adds: those whose slot the body before it does not hold.
        let before_body = find(true)?.ok_or(
            "its profile sketch is gone and cadmpeg stored no body before the feature to recover it from",
        )?;
        let before = Tables::new(before_body, WHY)?;
        let held = before.face_slots();
        let added: Vec<&Face> = faces
            .iter()
            .filter(|face| slot(face.row).is_none_or(|slot| !held.contains(&slot)))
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
            for edge in tables.boundary(face.row, None)? {
                let height = match &edge {
                    Edge::Line { start, end } => {
                        if norm(cross(sub(*end, *start), axis)) <= ANGLE * norm(sub(*end, *start)) {
                            // Along the axis: a side of the prism, which must be as long.
                            if dot(sub(*end, *start), axis).abs() > length + NEAR {
                                return Err(format!(
                                    "{WHY}: a wall edge along the axis is not the extrude length"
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
        let (start, end) = if let Some((low, high)) = spanning {
            // The plane the extrude starts from has a face of the body before it that looks
            // into the extrude for a join (the new material stands on it) and away from it
            // for a cut (the extrude digs into its material); the other plane has none.
            let before_faces = before.faces(WHY)?;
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
        let rim: Vec<Edge> = rims
            .into_iter()
            .filter(|(h, _)| (h - end).abs() <= NEAR)
            .map(|(_, edge)| edge)
            .collect();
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
        let placed = topology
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
                        })
                    }
                    Some("cylinder") => Ok(Face {
                        row,
                        plane: None,
                        cylinder: Some(v3(surface.get("axis")).and_then(unit).ok_or(why.to_owned())?),
                    }),
                    _ => Ok(Face {
                        row,
                        plane: None,
                        cylinder: None,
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

    fn vertex_positions(&self) -> Vec<V3> {
        self.vertices
            .values()
            .filter_map(|vertex| {
                let point = self.points.get(vertex.get("point")?.as_str()?)?;
                v3(point.get("position"))
            })
            .collect()
    }

    fn boundary(
        &self,
        face: &Value,
        only: Option<&std::collections::HashSet<&str>>,
    ) -> Result<Vec<Edge>, String> {
        boundary(
            face,
            only,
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
    /// The edge's two ends; a circle has its center for both.
    fn ends(&self) -> (V3, V3) {
        match self {
            Edge::Line { start, end } => (*start, *end),
            Edge::Circle { start, .. } => (*start, *start),
            Edge::Arc { from, to, .. } => (*from, *to),
        }
    }
}

type Rows<'a> = std::collections::HashMap<&'a str, &'a Value>;

/// The edges of every loop of `face`.
fn boundary(
    face: &Value,
    only: Option<&std::collections::HashSet<&str>>,
    (loops, coedges, edges, curves, vertices, points): (
        &Rows,
        &Rows,
        &Rows,
        &Rows,
        &Rows,
        &Rows,
    ),
) -> Result<Vec<Edge>, String> {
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
            let edge_id = coedge.get("edge").and_then(Value::as_str).ok_or(BAD)?;
            if only.is_some_and(|only| !only.contains(edge_id)) {
                continue;
            }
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
            out.push(match curve.get("kind").and_then(Value::as_str) {
                Some("line") => Edge::Line { start, end },
                Some("circle") => {
                    let center = v3(curve.get("center")).ok_or(BAD)?;
                    let axis = v3(curve.get("axis")).and_then(unit).ok_or(BAD)?;
                    let radius = curve.get("radius").and_then(Value::as_f64).ok_or(BAD)?;
                    let sweep = range.1 - range.0;
                    if (sweep.abs() - TAU).abs() <= 1e-9 || norm(sub(start, end)) <= NEAR && sweep.abs() > 1.0 {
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
            });
        }
    }
    if out.len() > 4096 {
        return Err(BAD.to_owned());
    }
    Ok(out)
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
            for e in bounds {
                coedges.push(json!({"id": format!("ce-{k}-{e}"), "edge": format!("e-{e}")}));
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
