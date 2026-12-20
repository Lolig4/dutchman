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

/// Maps the profile of `feature` from its recorded result body: the sketch written for it,
/// left in `ctx`, its key in `ctx.sketches` and the selection of all its loops.
pub(super) fn map(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<(String, Value), String> {
    const WHY: &str = "its profile is native because the source sketch is gone, and the recorded result body does not prove it";
    if definition.get("op").and_then(Value::as_str) != Some("new_body")
        || definition.get("solid").and_then(Value::as_bool) == Some(false)
    {
        return Err(
            "recovering a deleted sketch's profile from the result body is not supported yet for a cut, join, intersect or sheet extrude"
                .to_owned(),
        );
    }
    let length = length(definition)?;
    let id = feature
        .get("id")
        .and_then(Value::as_str)
        .ok_or("it has no identity")?;
    let mut bodies = ctx
        .arena("history_bodies")
        .iter()
        .filter(|body| body.get("produced_by").and_then(Value::as_str) == Some(id));
    let body = bodies
        .next()
        .ok_or("its profile sketch is gone and cadmpeg stored no result body of the feature to recover it from")?;
    if bodies.next().is_some() {
        return Err(format!("{WHY}: the feature has several recorded result bodies"));
    }
    let topology = body.get("topology").ok_or(WHY)?;
    let transform = topology.pointer("/body/transform");
    let identity = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
    let placed = transform.and_then(Value::as_array).is_some_and(|rows| {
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
        return Err(format!("{WHY}: the recorded body is placed by a transform"));
    }
    let surfaces = rows(topology, "surfaces")?;
    let loops = rows(topology, "loops")?;
    let coedges = rows(topology, "coedges")?;
    let edges = rows(topology, "edges")?;
    let curves = rows(topology, "curves")?;
    let vertices = rows(topology, "vertices")?;
    let points = rows(topology, "points")?;
    let faces: Vec<Face> = topology
        .get("faces")
        .and_then(Value::as_array)
        .ok_or(WHY)?
        .iter()
        .map(|row| {
            let surface = row
                .get("surface")
                .and_then(Value::as_str)
                .and_then(|id| surfaces.get(id))
                .and_then(|surface| surface.pointer("/geometry/value"))
                .ok_or(WHY)?;
            let reversed = row.get("sense").and_then(Value::as_str) == Some("reversed");
            let sign = if reversed { -1.0 } else { 1.0 };
            match surface.get("kind").and_then(Value::as_str) {
                Some("plane") => {
                    let normal = v3(surface.get("normal")).and_then(unit).ok_or(WHY)?;
                    let origin = v3(surface.get("origin")).ok_or(WHY)?;
                    Ok(Face {
                        row,
                        plane: Some((scale(normal, sign), origin)),
                        cylinder: None,
                    })
                }
                Some("cylinder") => Ok(Face {
                    row,
                    plane: None,
                    cylinder: Some(v3(surface.get("axis")).and_then(unit).ok_or(WHY)?),
                }),
                _ => Err(format!(
                    "{WHY}: the recorded body has a face that is neither a plane nor a cylinder"
                )),
            }
        })
        .collect::<Result<_, String>>()?;
    // The two caps: opposite outward normals, the blind length apart, on one axis.
    let mut caps = Vec::new();
    for (i, a) in faces.iter().enumerate() {
        for b in faces.iter().skip(i.saturating_add(1)) {
            let (Some((na, oa)), Some((nb, _))) = (a.plane, b.plane) else {
                continue;
            };
            if norm(add(na, nb)) > ANGLE {
                continue;
            }
            let Some((_, ob)) = b.plane else { continue };
            // The distance between the planes along the axis.
            let gap = dot(sub(ob, oa), na).abs();
            if (gap - length).abs() <= NEAR {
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
    let axis = *na;
    for face in &faces {
        let parallel = match (face.plane, face.cylinder) {
            (Some((normal, _)), _) => dot(normal, axis).abs() <= ANGLE,
            (_, Some(cylinder)) => norm(cross(cylinder, axis)) <= ANGLE,
            _ => false,
        };
        let cap = std::ptr::eq(face.row, a.row) || std::ptr::eq(face.row, b.row);
        if !parallel && !cap {
            return Err(format!(
                "{WHY}: a face of the recorded body is not parallel to the extrude axis"
            ));
        }
    }
    // The sketch starts on cap `a` and runs along the inward normal, which is `-na`... the
    // direction from `a` to `b`.
    let inward = scale(*na, -1.0);
    let plane_origin = a.plane.map(|(_, origin)| origin).ok_or(WHY)?;
    let boundary_a = boundary(a.row, (&loops, &coedges, &edges, &curves, &vertices, &points))?;
    let boundary_b = boundary(b.row, (&loops, &coedges, &edges, &curves, &vertices, &points))?;
    if !congruent(&boundary_a, &boundary_b, scale(inward, length)) {
        return Err(format!(
            "{WHY}: the two end faces do not have the same boundary"
        ));
    }
    let helper = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .into_iter()
        .min_by(|p, q| dot(*p, inward).abs().total_cmp(&dot(*q, inward).abs()))
        .ok_or(WHY)?;
    let x = unit(cross(helper, inward)).ok_or(WHY)?;
    let y = unit(cross(inward, x)).ok_or(WHY)?;
    let at = |p: V3| {
        let d = sub(p, plane_origin);
        json!({"u": dot(d, x), "v": dot(d, y)})
    };
    let mut entities = Vec::new();
    for (k, edge) in boundary_a.iter().enumerate() {
        let geometry = match edge {
            Edge::Line { start, end } => {
                json!({"kind": "line", "start": at(*start), "end": at(*end)})
            }
            Edge::Circle { center, radius } => {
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
                    let d = sub(p, *center);
                    dot(d, y).atan2(dot(d, x))
                };
                // Counter-clockwise about the curve's axis runs from `from` to `to`;
                // seen from this sketch's side that is the same way only when the axes agree.
                let start = if dot(*axis, inward) > 0.0 {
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

type Rows<'a> = std::collections::HashMap<&'a str, &'a Value>;

/// The edges of every loop of `face`.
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
            let edge = edges
                .get(coedge.get("edge").and_then(Value::as_str).ok_or(BAD)?)
                .ok_or(BAD)?;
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
                        Edge::Circle { center, radius }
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
    let shape = |edge: &Edge| match edge {
        Edge::Line { start, end } => (*start, *end),
        Edge::Circle { center, .. } => (*center, *center),
        Edge::Arc { from, to, .. } => (*from, *to),
    };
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
