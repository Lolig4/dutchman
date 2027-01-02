//! Extrudes of a face of the model as it was earlier in the timeline.
//!
//! CADIR gives such a profile as faces of the feature's own input topology. It carries no
//! surface for them, but it keeps the sampled geometry of every edge that bounds a selected
//! face (its ends, the point halfway along its carrier and the tangent there), and each
//! edge's faces. So the face is rebuilt from its boundary:
//!
//! - Every edge must be a straight line, a circular arc, a full circle, or a spline or a part of an
//!   ellipse whose exact curve is stated, all in one plane.
//!   The plane comes from the boundary's points, never from the final model.
//! - The edges must chain into closed loops. Loops inside loops are holes, as SolidCraft's
//!   own profile rule has them.
//! - The loops become a sketch on that plane, and the extrude takes the regions the faces
//!   bound: every profile of the sketch, where no face has a hole.
//!
//! The sketch's side is not known from the boundary alone: the extrude runs along the face's
//! outward normal, which only the body knows. Mapping assumes a side ([`Proof`]); once
//! SolidCraft has replayed the history before the extrude, [`prove`] finds the face among the
//! rebuilt ones (same plane, same area, every boundary edge on it) and either confirms the
//! side or says the sketch has to be mirrored ([`Proof::sketch`]). A face it cannot find
//! exactly once refuses the extrude.
//!
//! A planar hole entry with circular boundary edges uses the same source plane and
//! complete-boundary replay proof, without creating a profile sketch. Its placement must
//! lie within the filled face; the proven outward normal signs an unsigned drilling axis.

use serde_json::{json, Value};

use super::recovered_profile::free::Curve;
use super::sketch::{cross, dot, synthesized, unit, v3, V3};
use super::Context;
use crate::verify::{Replay, ReplayedEdge, ReplayedFace};

/// Most faces one profile may select, and edges all of them may have.
const FACES: usize = 64;
const EDGES: usize = 4096;
/// How far apart, in millimeters, two positions may be and still be the same.
const NEAR: f64 = crate::tolerances::FACE_POSITION_MM;
/// How far from square or parallel two unit directions may be.
const ANGLE: f64 = crate::tolerances::FACE_DIRECTION;
const TAU: f64 = std::f64::consts::TAU;

/// One boundary edge of a face, as its samples describe it.
#[derive(Clone, Debug)]
pub(super) enum Edge {
    Line {
        start: V3,
        end: V3,
    },
    /// A circular arc from `start` through `mid` to `end`; `axis` is the normal about which
    /// that order runs counter-clockwise.
    Arc {
        start: V3,
        mid: V3,
        end: V3,
        center: V3,
        radius: f64,
        axis: V3,
    },
    Circle {
        start: V3,
        mid: V3,
        center: V3,
        radius: f64,
        axis: V3,
    },
    /// A spline, from the exact curve the edge runs on; a part of an ellipse is one too.
    Free(Curve),
}

impl Edge {
    fn ends(&self) -> (V3, V3) {
        match self {
            Edge::Line { start, end } | Edge::Arc { start, end, .. } => (*start, *end),
            Edge::Circle { start, .. } => (*start, *start),
            Edge::Free(curve) => curve.ends(),
        }
    }

    /// Its ends and middle; a spline has no carrier to tell the rest of it, so all its points.
    fn points(&self) -> Vec<V3> {
        match self {
            Edge::Line { start, end } => vec![*start, scale(add(*start, *end), 0.5), *end],
            Edge::Arc {
                start, mid, end, ..
            } => vec![*start, *mid, *end],
            Edge::Circle { start, mid, .. } => vec![*start, *mid, *start],
            Edge::Free(curve) => curve.along.clone(),
        }
    }

    /// How far the lines [`planar_rings`] draws for the edge lie from it, at most.
    fn chord_error(&self) -> f64 {
        match self {
            Edge::Line { .. } => 0.0,
            Edge::Arc { radius, .. } => {
                radius * (1.0 - (edge_sweep(self).abs() / f64::from(ARC_STEPS) / 2.0).cos())
            }
            Edge::Circle { radius, .. } => {
                radius * (1.0 - (TAU / f64::from(CIRCLE_STEPS) / 2.0).cos())
            }
            // Lines over two steps are off by more than those over one.
            Edge::Free(curve) => curve
                .along
                .windows(3)
                .filter_map(|three| match three {
                    [a, p, b] => Some(beside(*p, *a, *b).1),
                    _ => None,
                })
                .fold(0.0, f64::max),
        }
    }

    /// The edge's length.
    fn length(&self) -> f64 {
        match self {
            Edge::Line { start, end } => norm(sub(*end, *start)),
            Edge::Arc {
                start,
                mid,
                end,
                center,
                radius,
                axis,
            } => {
                let sweep = |a: V3, b: V3| signed_angle(sub(a, *center), sub(b, *center), *axis);
                let first = sweep(*start, *mid).abs();
                let second = sweep(*mid, *end).abs();
                radius * (first + second)
            }
            Edge::Circle { radius, .. } => TAU * radius,
            Edge::Free(curve) => run(curve),
        }
    }
}

/// The boundary of one selected face.
#[derive(Clone, Debug)]
struct Boundary {
    source_id: Option<String>,
    edges: Vec<Edge>,
    /// The area of the face: its loops with holes taken away.
    area: f64,
}

/// What the replay has to confirm about a mapped face profile.
#[derive(Clone, Debug)]
pub(crate) struct Proof {
    /// The id of the sketch feature written for a profile; unused for a hole entry.
    pub(crate) sketch: u64,
    name: String,
    origin: V3,
    x: V3,
    y: V3,
    faces: Vec<Boundary>,
    /// A hole entry instead of a generated profile sketch: its provisional drilling
    /// direction and whether the source gave that direction a sign.
    entry: Option<(V3, bool)>,
    placements: Vec<V3>,
    cylindrical_terminal: bool,
    /// Face transforms keep their original refusal if proof fails and need no profile sketch.
    pub(crate) transform_refusal: Option<&'static str>,
    /// Through-next needs a bijection with every face of the replayed input.
    input_faces: Vec<Proof>,
    pub(crate) inferred_target: bool,
    pub(crate) inferred_body: bool,
    /// The profile is no face of the body (the end cap of a curved wall, see [`map_wall`]), so
    /// there is no face to find in the replay.
    unproven: bool,
    /// Where SolidCraft leaves the source sketches the outline may run along.
    solved: Vec<super::solved::Solved>,
}

/// Maps the faces `value` selects (a `historical_faces` profile) of `feature` to a sketch of
/// their boundary, left in `ctx` for the history, and returns its key in `ctx.sketches` and
/// the profile selection.
///
/// `section` is the position of a loft section the faces are, when they are one: such a section
/// is one face with one outer loop (a loft section with several loops, or a hole, is not
/// proven), and its sketch is kept apart from the other sections' of the same feature.
pub(super) fn map(
    feature: &Value,
    value: &Value,
    ctx: &mut Context,
    section: Option<usize>,
) -> Result<(String, Value), String> {
    let mut faces = boundaries(feature, value, ctx)?;
    if section.is_some() {
        let [face] = faces.as_slice() else {
            return Err("a loft section of several faces is not mapped yet".to_owned());
        };
        if loops(&face.edges)?.len() != 1 {
            return Err(
                "a loft section that is a face with a hole is not mapped yet: whether the \
                 inner loop is a hole in the lofted shape is not known"
                    .to_owned(),
            );
        }
    }
    let points: Vec<V3> = faces
        .iter()
        .flat_map(|face| &face.edges)
        .flat_map(Edge::points)
        .collect();
    let (origin, mut normal) = plane(&faces, &points)?;
    // The sketch starts on the face's outward side where the source states its surface. Until
    // the replay proves the side, later steps are tried on this sketch as it stands.
    if outward(value, ctx).is_some_and(|out| dot(out, normal) < 0.0) {
        normal = scale(normal, -1.0);
    }
    let helper = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .into_iter()
        .min_by(|a, b| dot(*a, normal).abs().total_cmp(&dot(*b, normal).abs()))
        .ok_or("its face has no plane")?;
    let x = unit(cross(helper, normal)).ok_or("its face has no plane")?;
    let y = unit(cross(normal, x)).ok_or("its face has no plane")?;
    for face in &mut faces {
        face.area = area(face, origin, x, y)?;
    }
    let id = ctx.id();
    let name = format!("Face Sketch{id}");
    let proof = Proof {
        sketch: id,
        name,
        origin,
        x,
        y,
        faces,
        entry: None,
        placements: Vec::new(),
        cylindrical_terminal: false,
        transform_refusal: None,
        input_faces: Vec::new(),
        inferred_target: false,
        inferred_body: false,
        unproven: false,
        solved: ctx.solved.values().cloned().collect(),
    };
    let (sketch, mapped) = proof.sketch(false)?;
    let profiles = face_regions(&proof.faces, x, y, &mapped)?;
    let key = format!(
        "historical-face:{}{}",
        feature.get("id").and_then(Value::as_str).unwrap_or("?"),
        section.map_or(String::new(), |section| format!(":{section}"))
    );
    ctx.sketches.insert(key.clone(), mapped);
    ctx.extra.push(sketch);
    ctx.blends.push(super::blend::Pending {
        feature: 0,
        outcome: 0,
        subject: String::new(),
        edges: Vec::new(),
        named_edges: Vec::new(),
        carriers: Vec::new(),
        angle_chamfer: false,
        curvature: false,
        square_faces: false,
        unequal: None,
        face: Some(proof),
        extra: None,
        trimmed: false,
        path: false,
        chain: false,
        radius: None,
    });
    Ok((key, profiles))
}

/// The regions of the sketch that are the selected faces. Where no face has a hole, that is
/// every profile of the sketch. A hole bounds a profile of its own there, so faces with
/// holes are stated one by one, each as its outer loop with its inner ones.
fn face_regions(
    faces: &[Boundary],
    x: V3,
    y: V3,
    mapped: &super::sketch::Mapped,
) -> Result<Value, String> {
    let mut profiles = Vec::new();
    let mut holed = false;
    let mut first = 0usize;
    for face in faces {
        // The area of a loop's bounding box: a face's outer loop has the largest one.
        let extent = |ring: &[(usize, bool)]| {
            let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for edge in ring.iter().filter_map(|(k, _)| face.edges.get(*k)) {
                let points = match edge {
                    Edge::Line { start, end } => vec![(start, 0.0), (end, 0.0)],
                    Edge::Arc {
                        start, mid, end, ..
                    } => vec![(start, 0.0), (mid, 0.0), (end, 0.0)],
                    Edge::Circle { center, radius, .. } => vec![(center, *radius)],
                    Edge::Free(curve) => curve.along.iter().map(|p| (p, 0.0)).collect(),
                };
                for (point, around) in points {
                    let at = [dot(*point, x), dot(*point, y)];
                    low = [low[0].min(at[0] - around), low[1].min(at[1] - around)];
                    high = [high[0].max(at[0] + around), high[1].max(at[1] + around)];
                }
            }
            (high[0] - low[0]) * (high[1] - low[1])
        };
        let mut rings = loops(&face.edges)?;
        rings.sort_by(|a, b| extent(b).total_cmp(&extent(a)));
        holed |= rings.len() > 1;
        let named = rings
            .iter()
            .map(|ring| {
                ring.iter()
                    .map(|(k, _)| format!("face-edge-{}", first.saturating_add(*k)))
                    .collect()
            })
            .collect();
        let mut rings = mapped.boundaries(named)?.into_iter();
        let outer = rings.next().ok_or("its face has no boundary")?;
        profiles.push(json!({"outer": outer, "holes": rings.collect::<Vec<_>>()}));
        first = first.saturating_add(face.edges.len());
    }
    if !holed {
        return Ok(json!({"type": "all"}));
    }
    super::profile::sorted_whole(json!({"type": "whole_boundaries", "profiles": profiles}))
}

/// The profile of an extrude of the wall of a cylinder, a face that has no plane to sketch.
///
/// Fusion extrudes such a face as the flat region the wall closes round its axis: the wall's
/// angular sector, from the axis out to the wall, through the wall's height. That reading was
/// measured on a recorded body (cut and result agree in volume, face count and center), so it
/// stands where the extent runs the wall's whole height, the one case in which the cap at either
/// end gives the same solid; any other extent says nothing about which end the cap is on and is
/// refused. The sketch is that cap, on the end the extrude travels from, its normal along the
/// wall's axis; the body check at the end of the history is the judge.
pub(super) fn map_wall(
    feature: &Value,
    value: &Value,
    ctx: &mut Context,
    reversed: bool,
    length: f64,
) -> Result<(String, Value), String> {
    let faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_slice() else {
        return Err("an extrude of several curved faces is not mapped yet".to_owned());
    };
    let cylinder = cylinder_of(face).map_err(|_| {
        "an extrude of a curved face that is not the wall of a cylinder is not mapped yet"
            .to_owned()
    })?;
    let arcs: Vec<&Edge> = face
        .edges
        .iter()
        .filter(|edge| matches!(edge, Edge::Arc { .. }))
        .collect();
    let straight = face
        .edges
        .iter()
        .filter(|edge| matches!(edge, Edge::Line { .. }))
        .count();
    if arcs.len() != 2 || straight != 2 || face.edges.len() != 4 {
        return Err(
            "an extrude of a cylinder wall is mapped only for a wall of one stretch of arc, \
             two arcs and two lines along the axis"
                .to_owned(),
        );
    }
    let height = cylinder.high - cylinder.low;
    if (length - height).abs() > NEAR * height.max(1.0) {
        return Err(format!(
            "an extrude of a cylinder wall runs {length:.4} mm but the wall is {height:.4} mm              high: which end of the wall its flat region is on is not known"
        ));
    }
    let along = |edge: &&Edge| match edge {
        Edge::Arc { center, .. } => dot(sub(*center, cylinder.origin), cylinder.axis),
        _ => 0.0,
    };
    let cap = if reversed {
        arcs.iter().max_by(|a, b| along(a).total_cmp(&along(b)))
    } else {
        arcs.iter().min_by(|a, b| along(a).total_cmp(&along(b)))
    };
    let Some(Edge::Arc {
        start,
        mid,
        end,
        center,
        radius,
        axis,
    }) = cap.copied().cloned()
    else {
        return Err("its wall has no arc at its end".to_owned());
    };
    let sector = Boundary {
        source_id: face.source_id.clone(),
        edges: vec![
            Edge::Arc {
                start,
                mid,
                end,
                center,
                radius,
                axis,
            },
            Edge::Line {
                start: end,
                end: center,
            },
            Edge::Line {
                start: center,
                end: start,
            },
        ],
        area: 0.0,
    };
    let normal = cylinder.axis;
    let helper = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .into_iter()
        .min_by(|a, b| dot(*a, normal).abs().total_cmp(&dot(*b, normal).abs()))
        .ok_or("its face has no plane")?;
    let x = unit(cross(helper, normal)).ok_or("its face has no plane")?;
    let y = unit(cross(normal, x)).ok_or("its face has no plane")?;
    let mut sector = sector;
    sector.area = area(&sector, center, x, y)?;
    let id = ctx.id();
    let proof = Proof {
        inferred_body: false,
        inferred_target: false,
        sketch: id,
        name: format!("Face Sketch{id}"),
        origin: center,
        x,
        y,
        faces: vec![sector],
        entry: None,
        placements: Vec::new(),
        cylindrical_terminal: false,
        transform_refusal: None,
        input_faces: Vec::new(),
        unproven: true,
        solved: ctx.solved.values().cloned().collect(),
    };
    let (sketch, mapped) = proof.sketch(false)?;
    let key = format!(
        "historical-face:{}",
        feature.get("id").and_then(Value::as_str).unwrap_or("?")
    );
    ctx.sketches.insert(key.clone(), mapped);
    ctx.extra.push(sketch);
    ctx.blends.push(super::blend::Pending {
        carriers: Vec::new(),
        chain: false,
        radius: None,
        named_edges: Vec::new(),
        feature: 0,
        outcome: 0,
        subject: String::new(),
        edges: Vec::new(),
        angle_chamfer: false,
        curvature: false,
        square_faces: false,
        unequal: None,
        face: Some(proof),
        extra: None,
        trimmed: false,
        path: false,
    });
    Ok((key, json!({"type": "all"})))
}

impl Proof {
    /// The sketch feature of the boundary and the sketch as later features see it, on the side
    /// the face's normal `origin → x × y` points to, or the other one when `mirrored`.
    pub(crate) fn sketch(&self, mirrored: bool) -> Result<(Value, super::sketch::Mapped), String> {
        let y = if mirrored {
            scale(self.y, -1.0)
        } else {
            self.y
        };
        let normal = unit(cross(self.x, y)).ok_or("its face has no plane")?;
        let mut entities = Vec::new();
        for (k, edge) in self.faces.iter().flat_map(|face| &face.edges).enumerate() {
            let at = |p: V3| {
                let d = sub(p, self.origin);
                json!({"u": dot(d, self.x), "v": dot(d, y)})
            };
            let geometry = match edge {
                Edge::Line { start, end } => {
                    json!({"kind": "line", "start": at(*start), "end": at(*end)})
                }
                Edge::Circle { center, radius, .. } => {
                    json!({"kind": "circle", "center": at(*center), "radius": radius})
                }
                Edge::Arc {
                    start,
                    end,
                    center,
                    radius,
                    axis,
                    ..
                } => {
                    let angle = |p: V3| {
                        let d = sub(p, *center);
                        dot(d, y).atan2(dot(d, self.x))
                    };
                    // Counter-clockwise on this sketch's side runs from the start to the end
                    // when the arc turns about the same way as the sketch normal.
                    let (from, to) = if dot(*axis, normal) > 0.0 {
                        (*start, *end)
                    } else {
                        (*end, *start)
                    };
                    let start = angle(from);
                    let end = angle(to);
                    let end = if end < start { end + TAU } else { end };
                    json!({
                        "kind": "arc",
                        "center": at(*center),
                        "radius": radius,
                        "start_angle": start,
                        "end_angle": end,
                    })
                }
                Edge::Free(curve) => curve.entity(at),
            };
            entities.push(json!({
                "id": format!("face-edge-{k}"),
                "construction": false,
                "geometry": geometry,
            }));
        }
        let frame = (self.origin, self.x, y);
        let entities = super::solved::seat(entities, frame, self.solved.iter());
        synthesized(self.sketch, &self.name, frame, &entities)
    }
}

/// The least and greatest of `at` over the boundary of the face mapped last by [`map`] (every
/// sampled end and midpoint of its edges, and the whole carrier disk of a full circle). `at`
/// must measure along a unit direction, as the circle's bound adds its radius to it.
pub(super) fn bounds_by(ctx: &Context, at: impl Fn(V3) -> f64) -> Option<(f64, f64)> {
    let proof = ctx.blends.last()?.face.as_ref()?;
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    let mut take = |value: f64| {
        low = low.min(value);
        high = high.max(value);
    };
    for edge in proof.faces.iter().flat_map(|face| &face.edges) {
        match edge {
            Edge::Line { start, end } => {
                take(at(*start));
                take(at(*end));
            }
            Edge::Arc {
                start, mid, end, ..
            } => {
                take(at(*start));
                take(at(*mid));
                take(at(*end));
            }
            Edge::Circle { center, radius, .. } => {
                // The carrier disk bounds a circle, whatever its direction.
                for sign in [-1.0, 1.0] {
                    let probe = at(*center) + sign * radius;
                    take(probe);
                }
            }
            Edge::Free(curve) => curve.along.iter().for_each(|p| take(at(*p))),
        }
    }
    (low.is_finite() && high.is_finite()).then_some((low, high))
}

/// One point on each face `value` selects, from the boundary samples of its input topology:
/// inside a planar face (clear of its edges and its holes), on the middle of a cylindrical one.
/// Faces of any other surface, and boundaries that are not lines, arcs and circles, are refused.
pub(super) fn interior_points(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<Vec<V3>, String> {
    points_on(feature, value, ctx, false)
}

/// Like [`interior_points`], but every face must be planar.
pub(super) fn planar_points(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<Vec<V3>, String> {
    points_on(feature, value, ctx, true)
}

/// A point on every selected face for a move along the normals: planar faces, whole cylinders
/// and any other face whose surface and boundary the input topology states exactly (part of a
/// cylinder, a cone, a sphere). Replay compares the moved body with the source's.
pub(super) fn offset_points(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<Vec<V3>, String> {
    let refused = match planar_points(feature, value, ctx) {
        Ok(points) => return Ok(points),
        Err(refused) => refused,
    };
    if !crate::VersionGate::TransformFace.supported(ctx.target_version) {
        return Err(refused);
    }
    let state = value.get("state").cloned().unwrap_or(Value::Null);
    let mut points = Vec::new();
    for id in value
        .get("faces")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let one = json!({"state": state, "faces": [id]});
        points.extend(
            transform_points(feature, &one, ctx)
                .or_else(|_| interior_points(feature, &one, ctx))
                .map_err(|_| refused.clone())?,
        );
    }
    Ok(points)
}

/// Preserve the planar pick, or pick one whole periodic cylinder. A full cylinder's
/// two rims prove its carrier without an artificial parameter seam in the source.
pub(super) fn transform_points(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<Vec<V3>, String> {
    if let Ok(points) = planar_points(feature, value, ctx) {
        return Ok(points);
    }
    let faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_slice() else {
        return Err("transforming several faces is not supported yet".into());
    };
    let cylinder = cylinder_carrier(face, false)?;
    if !cylinder.curved.iter().all(|c| c.3) {
        return Err("transforming part of a cylinder is not supported yet".into());
    }
    Ok(vec![cylinder_pick(cylinder)?])
}

/// Queue a complete-boundary replay proof for a single planar or whole cylindrical face edit.
pub(super) fn transform_proof(
    feature: &Value,
    value: &Value,
    ctx: &mut Context,
    refusal: &'static str,
) -> Result<(), String> {
    let mut faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_mut_slice() else {
        return Err("transforming several faces is not supported yet".into());
    };
    let (origin, normal, cylindrical) = match plane(std::slice::from_ref(face), &samples(face)) {
        Ok((origin, normal)) => (origin, normal, false),
        Err(_) => {
            let cylinder = cylinder_carrier(face, false)?;
            if !cylinder.curved.iter().all(|c| c.3) {
                return Err("transforming part of a cylinder is not supported yet".into());
            }
            let center = cylinder.origin;
            let axis = cylinder.axis;
            let area = std::f64::consts::TAU * cylinder.radius * (cylinder.high - cylinder.low);
            let origin = cylinder_pick(cylinder)?;
            let delta = sub(origin, center);
            let normal = unit(sub(delta, scale(axis, dot(delta, axis))))
                .ok_or("its cylindrical face has no radial direction")?;
            face.area = area;
            (origin, normal, true)
        }
    };
    let helper = if normal[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let x = unit(cross(helper, normal)).ok_or("its face has no plane")?;
    let y = cross(normal, x);
    if !cylindrical {
        face.area = area(face, origin, x, y)?;
    }
    ctx.blends.push(
        EntryFace {
            point: origin,
            normal,
            rings: Vec::new(),
            sagitta: 0.0,
            proof: Proof {
                sketch: 0,
                name: String::new(),
                origin,
                x,
                y,
                faces,
                entry: None,
                placements: Vec::new(),
                cylindrical_terminal: cylindrical,
                transform_refusal: Some(refusal),
                input_faces: Vec::new(),
                inferred_target: false,
                inferred_body: false,
                unproven: false,
                solved: Vec::new(),
            },
        }
        .existing(),
    );
    Ok(())
}

fn points_on(
    feature: &Value,
    value: &Value,
    ctx: &Context,
    planar_only: bool,
) -> Result<Vec<V3>, String> {
    let state = value.get("state").cloned().unwrap_or(Value::Null);
    let ids = value
        .get("faces")
        .and_then(Value::as_array)
        .filter(|ids| !ids.is_empty() && ids.len() <= FACES)
        .ok_or("its face selection is empty or exceeds the face limit")?;
    let mut points = Vec::new();
    for id in ids {
        let one = json!({"state": state, "faces": [id]});
        let sampled = boundaries(feature, &one, ctx).and_then(|faces| {
            let [face] = faces.as_slice() else {
                return Err(BAD.to_owned());
            };
            point_in(
                face,
                planar_only,
                planar_only && ctx.target_version >= crate::SolidCraftVersion::V0_45_0,
            )
        });
        match sampled {
            Ok(point) => points.push(point),
            // A curved face, or one bounded by curves the sampled reading does not take
            // (ellipses where cylinders meet, splines): find the point in the face's own
            // surface parameters from its edges' carriers.
            Err(reason) if !planar_only => points.push(
                super::curved_face::interior_point(feature, &one, ctx)
                    .map_err(|why| format!("{reason}: {why}"))?,
            ),
            Err(reason) => return Err(reason),
        }
    }
    Ok(points)
}

/// The one plane every face `value` selects lies on, as a point on the first face and the
/// plane's unit normal (its side is not known from the boundaries). Faces that do not all lie
/// on one plane are refused.
pub(super) fn coplanar_faces(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<(V3, V3), String> {
    let ids = value
        .get("faces")
        .and_then(Value::as_array)
        .filter(|ids| !ids.is_empty() && ids.len() <= FACES)
        .ok_or("its face selection is empty or exceeds the face limit")?;
    let mut faces = Vec::new();
    let mut total = 0usize;
    for (index, id) in ids.iter().enumerate() {
        if ids.iter().take(index).any(|previous| previous == id) {
            return Err("its splitting face is selected more than once".to_owned());
        }
        // Tool faces may meet at an edge. Read each boundary independently so the
        // disjoint-profile rule for extrusions does not reject adjacent coplanar tools.
        let one = json!({"state": value.get("state"), "faces": [id]});
        let boundary = boundaries(feature, &one, ctx)?;
        let [face] = boundary.as_slice() else {
            return Err(BAD.to_owned());
        };
        total = total.saturating_add(face.edges.len());
        if total > EDGES {
            return Err("its faces have more boundary edges than the face limit".to_owned());
        }
        plane(&boundary, &samples(face))?;
        faces.extend(boundary);
    }
    let points: Vec<V3> = faces.iter().flat_map(samples).collect();
    plane(&faces, &points).map_err(|_| "its faces are not planar together".to_owned())
}

/// A point inside the one planar face `value` selects, clear of its edges and its holes, and
/// the unit normal of its plane, from the boundary samples of its input topology.
pub(super) fn planar_face(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<(V3, V3), String> {
    let faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_slice() else {
        return Err("a selection without exactly one face is not supported yet".to_owned());
    };
    let (origin, normal) = plane(std::slice::from_ref(face), &samples(face))
        .map_err(|_| "an extrude face that is not planar is not supported yet".to_owned())?;
    Ok((planar_point(face, origin, normal)?, normal))
}

/// Reduce a target set only when all sampled profile rays first hit one planar face.
/// The caller must also demand a matching source result after replay.
pub(super) fn sweep_target(
    feature: &Value,
    value: &Value,
    ctx: &Context,
    origins: &[V3],
    travel: V3,
    complete_input: bool,
) -> Result<(Value, EntryFace), String> {
    const STOP: &str = "a to-shape sweep ending on multiple faces, or without a unique first target face, is not supported yet";
    let ids = value
        .get("faces")
        .and_then(Value::as_array)
        .filter(|v| v.len() <= FACES)
        .ok_or(STOP)?;
    let mut candidates = Vec::new();
    for id in ids {
        let one =
            json!({"state": value.get("state"), "faces": [id], "native": value.get("native")});
        let face = entry_face(feature, &one, ctx, true)?.ok_or(STOP)?;
        candidates.push((one, face));
    }
    let mut chosen = None;
    let mut distance: Option<f64> = None;
    for &origin in origins {
        let mut first: Option<(usize, f64)> = None;
        for (index, (_, face)) in candidates.iter().enumerate() {
            let along = dot(face.normal, travel);
            if along.abs() <= ANGLE {
                continue;
            }
            let t = dot(sub(face.point, origin), face.normal) / along;
            if !t.is_finite() || t <= NEAR {
                continue;
            }
            let hit = add(origin, scale(travel, t));
            let d = sub(hit, face.proof.origin);
            let p = [dot(d, face.proof.x), dot(d, face.proof.y)];
            let boundary = face.sagitta == 0.0
                && face.rings.iter().any(|ring| {
                    (0..ring.len()).any(|i| match (ring.get(i), ring.get((i + 1) % ring.len())) {
                        (Some(a), Some(b)) => segment_distance(p, *a, *b) <= NEAR,
                        _ => false,
                    })
                });
            if !face.contains(hit) && !boundary {
                continue;
            }
            if let Some((_, old)) = first {
                if (t - old).abs() <= NEAR {
                    return Err(STOP.to_owned());
                }
                if t > old {
                    continue;
                }
            }
            first = Some((index, t));
        }
        let (index, t) = first.ok_or(STOP)?;
        if chosen.is_some_and(|old| old != index)
            || distance.is_some_and(|old| (old - t).abs() > NEAR)
        {
            return Err(STOP.to_owned());
        }
        chosen.get_or_insert(index);
        // Compare every ray to the first hit, so small adjacent differences
        // cannot accumulate into a slanted termination across a dense profile.
        distance.get_or_insert(t);
    }
    let index = chosen.ok_or(STOP)?;
    if complete_input {
        next_coverage(&candidates, index, origins, travel, distance.ok_or(STOP)?)?;
    }
    let input_faces = if complete_input {
        candidates
            .iter()
            .map(|(_, face)| face.proof.clone())
            .collect()
    } else {
        Vec::new()
    };
    let (value, mut face) = candidates.into_iter().nth(index).ok_or(STOP)?;
    face.proof.input_faces = input_faces;
    Ok((value, face))
}

/// Prove the entire enclosed profile, including its interior, reaches this one
/// convex end first. Disjoint bounds can exclude other faces; overlapping bounds
/// remain a refusal, even if a boolean result could hide the extra sweep.
fn next_coverage(
    candidates: &[(Value, EntryFace)],
    index: usize,
    origins: &[V3],
    travel: V3,
    distance: f64,
) -> Result<(), String> {
    const STOP: &str = "through-next extrude is not supported yet without complete profile coverage by one convex planar end and no earlier input face";
    let (_, target) = candidates.get(index).ok_or(STOP)?;
    let [ring] = target.rings.as_slice() else {
        return Err(STOP.to_owned());
    };
    if ring.len() < 3
        || ring.len() > 256
        || dot(target.normal, travel).abs() < 1.0 - ANGLE
        || target
            .proof
            .faces
            .iter()
            .flat_map(|face| &face.edges)
            .any(|edge| !matches!(edge, Edge::Line { .. }))
    {
        return Err(STOP.to_owned());
    }
    let origin = *origins.first().ok_or(STOP)?;
    let axes = [target.proof.x, target.proof.y, travel];
    let project = |point: V3| axes.map(|axis| dot(sub(point, origin), axis));
    let empty = || [(f64::INFINITY, f64::NEG_INFINITY); 3];
    let include = |bounds: &mut [(f64, f64); 3], point: V3, radius: f64| -> Result<(), String> {
        for ((low, high), value) in bounds.iter_mut().zip(project(point)) {
            let (a, b) = (value - radius, value + radius);
            if !a.is_finite() || !b.is_finite() {
                return Err(STOP.to_owned());
            }
            *low = low.min(a);
            *high = high.max(b);
        }
        Ok(())
    };
    let mut enclosure = empty();
    for &point in origins {
        include(&mut enclosure, point, 0.0)?;
    }
    let [u, v, w] = enclosure;
    if u.1 - u.0 <= NEAR || v.1 - v.0 <= NEAR || w.0.abs().max(w.1.abs()) > NEAR {
        return Err(STOP.to_owned());
    }
    let corners = [[u.0, v.0], [u.1, v.0], [u.1, v.1], [u.0, v.1]].map(|[u, v]| {
        let world = add(
            add(
                add(origin, scale(target.proof.x, u)),
                scale(target.proof.y, v),
            ),
            scale(travel, distance),
        );
        let delta = sub(world, target.proof.origin);
        [dot(delta, target.proof.x), dot(delta, target.proof.y)]
    });
    let edges = || {
        ring.iter()
            .zip(ring.iter().cycle().skip(1))
            .take(ring.len())
    };
    let signed = edges().map(|(&[a, b], &[c, d])| a * d - c * b).sum::<f64>();
    if !signed.is_finite() || signed.abs() <= NEAR * NEAR {
        return Err(STOP.to_owned());
    }
    for (&[a, b], &[c, d]) in edges() {
        let (du, dv) = (c - a, d - b);
        let slack = NEAR * du.hypot(dv);
        for &[u, v] in ring.iter().chain(&corners) {
            if signed.signum() * (du * (v - b) - dv * (u - a)) < -slack {
                return Err(STOP.to_owned());
            }
        }
    }
    for (other, (_, face)) in candidates.iter().enumerate() {
        if other == index || dot(face.normal, travel).abs() <= ANGLE {
            continue;
        }
        let mut bounds = empty();
        for edge in face.proof.faces.iter().flat_map(|face| &face.edges) {
            match edge {
                Edge::Line { start, end } => {
                    include(&mut bounds, *start, 0.0)?;
                    include(&mut bounds, *end, 0.0)?;
                }
                Edge::Arc { center, radius, .. } | Edge::Circle { center, radius, .. } => {
                    // A ball encloses the whole carrier, regardless of trim or axis.
                    include(&mut bounds, *center, radius * (1.0 + ANGLE) + NEAR)?;
                }
                Edge::Free(curve) => {
                    for p in &curve.along {
                        include(&mut bounds, *p, edge.chord_error() + NEAR)?;
                    }
                }
            }
        }
        let [other_u, other_v, other_w] = bounds;
        if other_u.1 >= u.0 - NEAR
            && other_u.0 <= u.1 + NEAR
            && other_v.1 >= v.0 - NEAR
            && other_v.0 <= v.1 + NEAR
            && other_w.1 > NEAR
            && other_w.0 < distance - NEAR
        {
            return Err(STOP.to_owned());
        }
    }
    Ok(())
}

/// The plane of one historical entry face, without requiring a separate interior
/// pick. The hole's own placement is checked against the complete filled boundary.
pub(super) fn planar_normal(feature: &Value, value: &Value, ctx: &Context) -> Result<V3, String> {
    let faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_slice() else {
        return Err("a selection without exactly one face is not supported yet".to_owned());
    };
    plane(std::slice::from_ref(face), &samples(face)).map(|(_, normal)| normal)
}

/// The unit normal of the plane of the one face `value` selects (its side is not known from
/// the boundary) and the corners of its single straight-edged outline, in order. A face with
/// a curved edge or with holes is refused.
pub(super) fn polygon(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<(V3, Vec<V3>), String> {
    let faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_slice() else {
        return Err("a selection without exactly one face is not supported yet".to_owned());
    };
    let (_, normal) = plane(std::slice::from_ref(face), &samples(face))
        .map_err(|_| "an extrude face that is not planar is not supported yet".to_owned())?;
    if face
        .edges
        .iter()
        .any(|edge| !matches!(edge, Edge::Line { .. }))
    {
        return Err("a face with curved edges is not mapped yet".to_owned());
    }
    let rings = loops(&face.edges)?;
    let [ring] = rings.as_slice() else {
        return Err("a face with holes is not mapped yet".to_owned());
    };
    let corners = ring
        .iter()
        .map(|&(index, forward)| {
            let (start, end) = face.edges.get(index).ok_or(BAD)?.ends();
            Ok(if forward { start } else { end })
        })
        .collect::<Result<Vec<V3>, String>>()?;
    Ok((normal, corners))
}

/// A planar historical hole entry. The sampled boundary proves its plane; replay
/// must still find exactly that bounded face before the hole, and supply its outward side.
pub(super) struct EntryFace {
    pub(super) point: V3,
    pub(super) normal: V3,
    proof: Proof,
    rings: Vec<Vec<[f64; 2]>>,
    /// Maximum distance between a circular boundary and its inscribed chords.
    sagitta: f64,
}

impl EntryFace {
    pub(super) fn contains(&self, point: V3) -> bool {
        let d = sub(point, self.proof.origin);
        let p = [dot(d, self.proof.x), dot(d, self.proof.y)];
        self.rings.iter().filter(|ring| inside(ring, p)).count() % 2 == 1
            && self.rings.iter().all(|ring| {
                (0..ring.len()).all(|i| {
                    let (Some(a), Some(b)) = (ring.get(i), ring.get((i + 1) % ring.len())) else {
                        return false;
                    };
                    // A point farther from every chord than the maximum sagitta
                    // has the same containment against the exact circular boundary.
                    segment_distance(p, *a, *b) > self.sagitta + NEAR
                })
            })
    }

    pub(super) fn pending_at(
        mut self,
        direction: V3,
        fixed: bool,
        point: V3,
    ) -> super::blend::Pending {
        self.proof.placements.push(point);
        self.pending(direction, fixed)
    }

    pub(super) fn pending(mut self, direction: V3, fixed: bool) -> super::blend::Pending {
        self.proof.entry = Some((direction, fixed));
        self.into_pending()
    }

    /// A proof that exactly this bounded face exists before the feature, for a face the
    /// hole ends at: it never changes the hole's direction.
    pub(super) fn existing(self) -> super::blend::Pending {
        self.into_pending()
    }

    fn into_pending(self) -> super::blend::Pending {
        super::blend::Pending {
            feature: 0,
            outcome: 0,
            subject: String::new(),
            edges: Vec::new(),
            named_edges: Vec::new(),
            carriers: Vec::new(),
            angle_chamfer: false,
            curvature: false,
            square_faces: false,
            unequal: None,
            face: Some(self.proof),
            extra: None,
            trimmed: false,
            path: false,
            chain: false,
            radius: None,
        }
    }
}

/// Keep the existing straight cap proof and its output unchanged. Circular edges
/// or inner loops instead need the complete source boundary and a replay proof.
pub(super) fn curved_hole_face(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<Option<EntryFace>, String> {
    entry_face(feature, value, ctx, false)
}

/// A straight-edged entry face no earlier cap accounts for, such as an extrusion's side
/// wall or a cap with another feature in between: replay proves it exists instead.
pub(super) fn replayed_hole_face(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<Option<EntryFace>, String> {
    entry_face(feature, value, ctx, true)
}

fn entry_face(
    feature: &Value,
    value: &Value,
    ctx: &Context,
    terminal: bool,
) -> Result<Option<EntryFace>, String> {
    let mut faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_mut_slice() else {
        return Err("a selection without exactly one face is not supported yet".to_owned());
    };
    let (origin, normal) = plane(std::slice::from_ref(face), &samples(face))
        .map_err(|_| "a hole entry face that is not planar is not supported yet".to_owned())?;
    if !terminal
        && face
            .edges
            .iter()
            .all(|edge| matches!(edge, Edge::Line { .. }))
        && loops(&face.edges)?.len() == 1
    {
        return Ok(None);
    }
    // This extends feature admission only within the current release window;
    // older targets keep their original geometry with a named blocker.
    let minimum: crate::SolidCraftVersion = "0.40.0".parse()?;
    if ctx.target_version < minimum {
        return Err(format!(
            "holes on planar faces with circular boundaries need SolidCraft {minimum} or newer \
             (target SolidCraft {})",
            ctx.target_version
        ));
    }
    let helper = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .into_iter()
        .min_by(|a, b| dot(*a, normal).abs().total_cmp(&dot(*b, normal).abs()))
        .ok_or("its face has no plane")?;
    let x = unit(cross(helper, normal)).ok_or("its face has no plane")?;
    let y = unit(cross(normal, x)).ok_or("its face has no plane")?;
    let rings = planar_rings(face, origin, normal, x, y)?;
    let sagitta = face.edges.iter().map(Edge::chord_error).fold(0.0, f64::max);
    face.area = area(face, origin, x, y)?;
    Ok(Some(EntryFace {
        point: origin,
        normal,
        rings,
        sagitta,
        proof: Proof {
            sketch: 0,
            name: String::new(),
            origin,
            x,
            y,
            faces,
            entry: None,
            placements: Vec::new(),
            cylindrical_terminal: false,
            transform_refusal: None,
            input_faces: Vec::new(),
            inferred_target: false,
            inferred_body: false,
            unproven: false,
            solved: Vec::new(),
        },
    }))
}

impl Proof {
    /// A directed placement keeps its sign and must enter the proven face. An
    /// unsigned axis takes its sign from the face SolidCraft actually rebuilt.
    pub(crate) fn entry_direction(&self, mirrored: bool) -> Result<Option<V3>, String> {
        let Some((direction, fixed)) = self.entry else {
            return Ok(None);
        };
        let normal = unit(cross(self.x, self.y)).ok_or("its face has no plane")?;
        let outward = scale(normal, if mirrored { -1.0 } else { 1.0 });
        if dot(direction, outward) < 0.0 {
            Ok(Some(direction))
        } else if fixed {
            Err("its placement does not drill into its entry face".to_owned())
        } else {
            Ok(Some(scale(direction, -1.0)))
        }
    }
}

/// The ends and middle of every boundary edge of `face`.
fn samples(face: &Boundary) -> Vec<V3> {
    face.edges.iter().flat_map(Edge::points).collect()
}

/// A point on one face: planar when its boundary is flat, else the cylinder it is part of.
fn point_in(face: &Boundary, planar_only: bool, deep: bool) -> Result<V3, String> {
    let samples: Vec<V3> = face.edges.iter().flat_map(Edge::points).collect();
    match plane(std::slice::from_ref(face), &samples) {
        Ok((origin, normal)) => planar_point_with_clearance(face, origin, normal, deep),
        Err(_) if planar_only => Err("a face that is not planar cannot be moved yet".to_owned()),
        Err(_) => cylinder_point(face),
    }
}

/// The point of a planar face farthest from its boundary among the centers of the triangles
/// its outline corners make that lie inside it, holes left out. If those all land in holes,
/// try interval midpoints on bounded scan lines through the same loops.
fn planar_point(face: &Boundary, origin: V3, normal: V3) -> Result<V3, String> {
    planar_point_with_clearance(face, origin, normal, false)
}

/// A point inside the planar face with the boundary `edges`, on the plane through `origin`
/// square to `normal`.
pub(super) fn point_within(edges: Vec<Edge>, origin: V3, normal: V3) -> Option<V3> {
    let face = Boundary {
        source_id: None,
        edges,
        area: 0.0,
    };
    planar_point(&face, origin, normal).ok()
}

/// Offset faces compare scan-line candidates even when a corner triangle fits.
/// On circular trims those triangles hug the rim; subtract the maximum chord
/// error from every candidate's clearance to prove room from the exact curves.
fn planar_point_with_clearance(
    face: &Boundary,
    origin: V3,
    normal: V3,
    deep: bool,
) -> Result<V3, String> {
    let helper = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .into_iter()
        .min_by(|a, b| dot(*a, normal).abs().total_cmp(&dot(*b, normal).abs()))
        .ok_or("its face has no plane")?;
    let x = unit(cross(helper, normal)).ok_or("its face has no plane")?;
    let y = unit(cross(normal, x)).ok_or("its face has no plane")?;
    let rings = planar_rings(face, origin, normal, x, y)?;
    let inside_face = |p: [f64; 2]| rings.iter().filter(|ring| inside(ring, p)).count() % 2 == 1;
    let clearance = |p: [f64; 2]| {
        rings
            .iter()
            .flat_map(|ring| {
                (0..ring.len()).filter_map(move |i| {
                    Some(segment_distance(
                        p,
                        *ring.get(i)?,
                        *ring.get((i + 1) % ring.len())?,
                    ))
                })
            })
            .fold(f64::INFINITY, f64::min)
    };
    let mut best: Option<([f64; 2], f64)> = None;
    let chord_error = face
        .edges
        .iter()
        .fold(0.0_f64, |error, edge| error.max(edge.chord_error()));
    for ring in &rings {
        let n = ring.len();
        for i in 0..n {
            let (Some(a), Some(b), Some(c)) = (
                ring.get((i + n - 1) % n),
                ring.get(i),
                ring.get((i + 1) % n),
            ) else {
                continue;
            };
            let centre = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0];
            if !inside_face(centre) {
                continue;
            }
            let room = clearance(centre) - if deep { chord_error } else { 0.0 };
            if room > 1e-3 && best.is_none_or(|(_, most)| room > most) {
                best = Some((centre, room));
            }
        }
    }
    if deep || best.is_none() {
        // Corner triangles can all land in holes (or the opening of a thin frame).
        // Intersections with every trim ring split a scan line into intervals; their
        // midpoints also find narrow strips that a uniform point grid would miss.
        // Keep the old picks when available, and apply the same containment and
        // clearance proof to every new candidate. Curve chords need extra room:
        // their sagitta bounds the difference from the actual circular boundary.
        for centre in scan_candidates(&rings) {
            if !inside_face(centre) {
                continue;
            }
            let room = clearance(centre) - if deep { chord_error } else { 0.0 };
            let minimum = 1e-3 + if deep { 0.0 } else { chord_error };
            if room > minimum && best.is_none_or(|(_, most)| room > most) {
                best = Some((centre, room));
            }
        }
    }
    let ([u, v], _) = best.ok_or("its face has no resolved planar interior point")?;
    Ok(add(origin, add(scale(x, u), scale(y, v))))
}

/// Bounded inscribed polygons used for interior candidates. Circular placement
/// admission separately accounts for their exact maximum chord error.
fn planar_rings(
    face: &Boundary,
    origin: V3,
    normal: V3,
    x: V3,
    y: V3,
) -> Result<Vec<Vec<[f64; 2]>>, String> {
    let flat = |p: V3| {
        let d = sub(p, origin);
        [dot(d, x), dot(d, y)]
    };
    let mut rings: Vec<Vec<[f64; 2]>> = Vec::new();
    for ring in loops(&face.edges)? {
        let mut polygon = Vec::new();
        for (index, forward) in ring {
            let edge = face.edges.get(index).ok_or(BAD)?;
            let (a, b) = edge.ends();
            let from = if forward { a } else { b };
            polygon.push(flat(from));
            match edge {
                Edge::Line { .. } => {}
                Edge::Arc {
                    center,
                    radius,
                    axis,
                    ..
                } => {
                    let c = flat(*center);
                    let p = flat(from);
                    let turn = edge_sweep(edge) * dot(*axis, normal).signum();
                    let turn = if forward { turn } else { -turn };
                    let first = (p[1] - c[1]).atan2(p[0] - c[0]);
                    for k in 1..ARC_STEPS {
                        let at = first + turn * f64::from(k) / f64::from(ARC_STEPS);
                        polygon.push([c[0] + radius * at.cos(), c[1] + radius * at.sin()]);
                    }
                }
                Edge::Circle { center, radius, .. } => {
                    let c = flat(*center);
                    polygon.clear();
                    for k in 0..CIRCLE_STEPS {
                        let at = TAU * f64::from(k) / f64::from(CIRCLE_STEPS);
                        polygon.push([c[0] + radius * at.cos(), c[1] + radius * at.sin()]);
                    }
                }
                Edge::Free(curve) => polygon.extend(inner(curve, forward).map(flat)),
            }
        }
        rings.push(polygon);
    }
    Ok(rings)
}

/// Midpoints of the widest scan intervals, with fixed work and candidate limits.
fn scan_candidates(rings: &[Vec<[f64; 2]>]) -> Vec<[f64; 2]> {
    let mut candidates = Vec::new();
    for swapped in [false, true] {
        let orient = |[u, v]: [f64; 2]| if swapped { [v, u] } else { [u, v] };
        let low = rings
            .iter()
            .flatten()
            .map(|p| orient(*p)[0])
            .fold(f64::INFINITY, f64::min);
        let high = rings
            .iter()
            .flatten()
            .map(|p| orient(*p)[0])
            .fold(f64::NEG_INFINITY, f64::max);
        for k in 1..16 {
            let at = low + (high - low) * f64::from(k) / 16.0;
            let mut crossings = Vec::new();
            for ring in rings {
                for (a, b) in ring
                    .iter()
                    .zip(ring.iter().cycle().skip(1))
                    .take(ring.len())
                {
                    let ([a0, a1], [b0, b1]) = (orient(*a), orient(*b));
                    if (a0 > at) != (b0 > at) {
                        crossings.push(a1 + (at - a0) * (b1 - a1) / (b0 - a0));
                    }
                }
            }
            crossings.sort_by(f64::total_cmp);
            // Pairing sorted crossings is the even-odd fill rule, across all rings.
            for [a, b] in crossings.as_chunks::<2>().0 {
                candidates.push((b - a, orient([at, (a + b) / 2.0])));
            }
            // Retain only the widest intervals seen so far, bounding allocation
            // by one scan line plus the candidate limit even on hostile inputs.
            candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
            candidates.truncate(256);
        }
    }
    candidates.into_iter().map(|(_, p)| p).collect()
}

/// How far `p` is from the segment `a`-`b`.
fn segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    ((p[0] - a[0] - t * dx).powi(2) + (p[1] - a[1] - t * dy).powi(2)).sqrt()
}

/// A cylinder rebuilt from the boundary of one face: circles or arcs of one radius about one
/// axis, joined by straight edges along the axis.
struct Cylinder {
    /// The center of the first curved edge, a point on the axis.
    origin: V3,
    axis: V3,
    radius: f64,
    /// The extent of the face along the axis, from `origin`.
    low: f64,
    high: f64,
    /// The curved edges: their centers, their middle (a circle's start), and whether each is a
    /// whole circle.
    curved: Vec<(V3, f64, V3, bool)>,
}

const NOT_ROUND: &str = "a face other than a plane or a cylinder is not supported yet";

fn cylinder_of(face: &Boundary) -> Result<Cylinder, String> {
    cylinder_carrier(face, true)
}

fn cylinder_carrier(face: &Boundary, require_seam: bool) -> Result<Cylinder, String> {
    if face.edges.iter().any(|edge| matches!(edge, Edge::Free(_))) {
        return Err(NOT_ROUND.to_owned());
    }
    let curved: Vec<(V3, f64, V3, bool)> = face
        .edges
        .iter()
        .filter_map(|edge| match edge {
            Edge::Arc {
                mid,
                center,
                radius,
                ..
            } => Some((*center, *radius, *mid, false)),
            Edge::Circle {
                start,
                center,
                radius,
                ..
            } => Some((*center, *radius, *start, true)),
            Edge::Line { .. } | Edge::Free(_) => None,
        })
        .collect();
    let (first, rest) = curved.split_first().ok_or(NOT_ROUND)?;
    let far = rest
        .iter()
        .max_by(|a, b| norm(sub(a.0, first.0)).total_cmp(&norm(sub(b.0, first.0))))
        .ok_or(NOT_ROUND)?;
    let axis = unit(sub(far.0, first.0)).ok_or(NOT_ROUND)?;
    let radius = first.1;
    let seams = face
        .edges
        .iter()
        .filter(|edge| matches!(edge, Edge::Line { .. }))
        .count();
    if (seams == 0 && (require_seam || !curved.iter().all(|c| c.3)))
        || curved.iter().any(|(center, r, _, _)| {
            (r - radius).abs() > NEAR * radius.max(1.0)
                || norm(cross(axis, sub(*center, first.0))) > NEAR * radius.max(1.0)
        })
        || face.edges.iter().any(|edge| match edge {
            Edge::Line { start, end } => {
                unit(sub(*end, *start)).is_none_or(|line| norm(cross(line, axis)) > ANGLE)
            }
            _ => false,
        })
    {
        return Err(NOT_ROUND.to_owned());
    }
    let along: Vec<f64> = curved
        .iter()
        .map(|c| dot(sub(c.0, first.0), axis))
        .collect();
    let low = along.iter().copied().fold(f64::INFINITY, f64::min);
    let high = along.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if high - low <= NEAR {
        return Err(NOT_ROUND.to_owned());
    }
    Ok(Cylinder {
        origin: first.0,
        axis,
        radius,
        low,
        high,
        curved,
    })
}

/// A point in the middle of a cylindrical face: its boundary is circles or arcs of one radius
/// about one axis, joined by straight edges along the axis. A full cylinder gets the point
/// opposite its seam, a partial one the middle of its arcs.
fn cylinder_point(face: &Boundary) -> Result<V3, String> {
    cylinder_pick(cylinder_of(face)?)
}

fn cylinder_pick(cylinder: Cylinder) -> Result<V3, String> {
    let Cylinder {
        origin,
        axis,
        radius,
        low,
        high,
        curved,
    } = cylinder;
    let middle = add(origin, scale(axis, (low + high) / 2.0));
    let radial = |point: V3, center: V3| {
        let d = sub(point, center);
        sub(d, scale(axis, dot(d, axis)))
    };
    let direction = match curved.iter().find(|c| c.3) {
        Some(circle) => scale(radial(circle.2, circle.0), -1.0),
        None => curved
            .iter()
            .filter_map(|c| unit(radial(c.2, c.0)))
            .fold([0.0; 3], add),
    };
    let direction = unit(direction).ok_or(NOT_ROUND)?;
    Ok(add(middle, scale(direction, radius)))
}

/// Planar picks retain their original result, including release-specific refusals.
pub(super) fn is_cylinder_end(feature: &Value, value: &Value, ctx: &Context) -> bool {
    let Ok(faces) = boundaries(feature, value, ctx) else {
        return false;
    };
    let [face] = faces.as_slice() else {
        return false;
    };
    plane(&faces, &samples(face)).is_err() && cylinder_carrier(face, false).is_ok()
}

/// A cylindrical terminal face, admitted only after its complete boundary and
/// carrier are found uniquely in the replay before the extrusion.
pub(super) fn cylinder_end(
    feature: &Value,
    value: &Value,
    ctx: &mut Context,
    direction: V3,
) -> Result<V3, String> {
    if !crate::VersionGate::CylindricalTerminalFace.supported(ctx.target_version) {
        return Err("a curved terminal face needs SolidCraft 0.51.2 or newer; not supported yet on this target".to_owned());
    }
    let mut faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_mut_slice() else {
        return Err("a selection without exactly one face is not supported yet".to_owned());
    };
    let cylinder = cylinder_carrier(face, false)?;
    if !cylinder.curved.iter().any(|c| c.3) {
        return Err("an extrude ending at part of a cylinder is not supported yet".to_owned());
    }
    let radial = unit(sub(
        direction,
        scale(cylinder.axis, dot(direction, cylinder.axis)),
    ))
    .ok_or("an extrude along its terminal cylinder axis is not supported yet")?;
    let point = add(
        add(
            cylinder.origin,
            scale(cylinder.axis, (cylinder.low + cylinder.high) / 2.0),
        ),
        scale(radial, cylinder.radius),
    );
    face.area = 2.0 * std::f64::consts::PI * cylinder.radius * (cylinder.high - cylinder.low);
    ctx.terminal_faces.push(Proof {
        sketch: 0,
        name: String::new(),
        origin: point,
        x: [1.0, 0.0, 0.0],
        y: [0.0, 1.0, 0.0],
        faces,
        entry: None,
        placements: Vec::new(),
        cylindrical_terminal: true,
        transform_refusal: None,
        input_faces: Vec::new(),
        inferred_target: false,
        inferred_body: false,
        unproven: false,
        solved: Vec::new(),
    });
    Ok(point)
}

/// The one whole cylinder `value` selects: a point on its axis, the axis direction, its radius
/// and the extent of the face along the axis from that point. Part of a cylinder (arcs only,
/// with no whole circle around it) is refused, as is any other surface.
pub(super) fn whole_cylinder(
    feature: &Value,
    value: &Value,
    ctx: &Context,
) -> Result<(V3, V3, f64, (f64, f64)), String> {
    let faces = boundaries(feature, value, ctx)?;
    let [face] = faces.as_slice() else {
        return Err("a selection without exactly one face is not supported yet".to_owned());
    };
    let cylinder = cylinder_of(face).map_err(|_| {
        "a hole on a face other than a plane or a whole cylinder is not mapped yet".to_owned()
    })?;
    if !cylinder.curved.iter().any(|c| c.3) {
        return Err("a hole on part of a cylinder is not mapped yet".to_owned());
    }
    Ok((
        cylinder.origin,
        cylinder.axis,
        cylinder.radius,
        (cylinder.low, cylinder.high),
    ))
}

/// The refusal for a selected face whose input topology states no boundary edges for it.
pub(super) const NO_EDGE_GEOMETRY: &str = "its input topology carries no edge geometry for the selected face, so the face's boundary is not known";

/// Reads the boundary of every selected face from the feature's input topology.
/// The outward normal of the first selected face, where the input topology states it as a
/// plane.
fn outward(value: &Value, ctx: &Context) -> Option<V3> {
    let state_id = value.get("state").and_then(Value::as_str)?;
    let face = value.get("faces").and_then(Value::as_array)?.first()?;
    let stated = ctx
        .arena("feature_input_topologies")
        .iter()
        .find(|state| state.get("id").and_then(Value::as_str) == Some(state_id))?
        .get("face_geometry")
        .and_then(Value::as_array)?
        .iter()
        .find(|row| row.get("face") == Some(face))?;
    let surface = stated.get("surface")?;
    if surface.get("kind").and_then(Value::as_str) != Some("plane") {
        return None;
    }
    let normal = super::sketch::v3(surface.get("normal"))?;
    let reversed = stated.get("reversed").and_then(Value::as_bool)?;
    Some(if reversed {
        scale(normal, -1.0)
    } else {
        normal
    })
}

fn boundaries(feature: &Value, value: &Value, ctx: &Context) -> Result<Vec<Boundary>, String> {
    let state_id = value
        .get("state")
        .and_then(Value::as_str)
        .ok_or("its input topology is not resolved")?;
    let states = ctx.arena("feature_input_topologies");
    if states.len() > 10_000 {
        return Err("its input topology exceeds the face resolution limit".to_owned());
    }
    let mut states = states
        .iter()
        .filter(|state| state.get("id").and_then(Value::as_str) == Some(state_id));
    let state = states.next().ok_or("its input topology is missing")?;
    if states.next().is_some() || state.get("input_of") != feature.get("id") {
        return Err("its input topology does not uniquely belong to this feature".to_owned());
    }
    let ids = value
        .get("faces")
        .and_then(Value::as_array)
        .filter(|ids| !ids.is_empty() && ids.len() <= FACES)
        .ok_or("its face selection is empty or exceeds the face limit")?;
    let members = state
        .get("faces")
        .and_then(Value::as_array)
        .ok_or("its input faces are missing")?;
    let geometry = state
        .get("edge_geometry")
        .and_then(Value::as_array)
        .filter(|rows| rows.len() <= 10_000)
        .ok_or(NO_EDGE_GEOMETRY)?;
    let mut used: Vec<&str> = Vec::new();
    let mut faces = Vec::new();
    let mut total = 0usize;
    for id in ids {
        if !id.is_string() || members.iter().filter(|member| *member == id).count() != 1 {
            return Err(
                "its selected face is not a unique member of its input topology".to_owned(),
            );
        }
        let mut edges = Vec::new();
        for row in geometry.iter().filter(|row| {
            row.get("faces")
                .and_then(Value::as_array)
                .is_some_and(|faces| faces.contains(id))
        }) {
            let name = row.get("edge").and_then(Value::as_str).ok_or(BAD)?;
            if used.contains(&name) {
                return Err(
                    "its selected faces share an edge, or an edge is sampled twice".to_owned(),
                );
            }
            used.push(name);
            edges.push(edge(row)?);
        }
        if edges.is_empty() {
            return Err(NO_EDGE_GEOMETRY.to_owned());
        }
        total = total.saturating_add(edges.len());
        if total > EDGES {
            return Err("its faces have more boundary edges than the face limit".to_owned());
        }
        faces.push(Boundary {
            source_id: id.as_str().map(str::to_owned),
            edges,
            area: 0.0,
        });
    }
    Ok(faces)
}

const BAD: &str = "a boundary edge of its face is malformed";

/// One edge as a line, an arc or a circle, or as the spline it runs on where it is neither.
fn edge(row: &Value) -> Result<Edge, String> {
    let sampled = sampled(row);
    let Some(curve) = spline(row) else {
        return sampled;
    };
    match sampled {
        // Three points of a spline can lie on a line or an arc the spline itself leaves.
        Ok(edge) if curve.along.iter().all(|p| on_carrier(&edge, *p)) => Ok(edge),
        _ => Ok(Edge::Free(curve)),
    }
}

/// Whether `p` lies on the line or the circle the edge runs on.
fn on_carrier(edge: &Edge, p: V3) -> bool {
    match edge {
        Edge::Line { start, end } => beside(p, *start, *end).1 <= NEAR,
        Edge::Arc {
            center,
            radius,
            axis,
            ..
        }
        | Edge::Circle {
            center,
            radius,
            axis,
            ..
        } => {
            let arm = sub(p, *center);
            (norm(arm) - radius).abs() <= NEAR && dot(arm, *axis).abs() <= NEAR
        }
        Edge::Free(_) => false,
    }
}

/// The spline a sampled edge runs on, when its exact curve is one or an ellipse, and it meets
/// the edge's ends.
fn spline(row: &Value) -> Option<Curve> {
    let curve = row.pointer("/carrier/curve")?;
    let range = row.pointer("/carrier/range")?.as_array()?;
    let [from, to] = range.as_slice() else {
        return None;
    };
    let (from, to) = (from.as_f64()?, to.as_f64()?);
    let curve = match curve.get("kind")?.as_str()? {
        "nurbs" => Curve::read(curve, [from, to])?,
        "ellipse" => {
            let axis = v3(curve.get("axis")).and_then(unit)?;
            let along = v3(curve.get("major_direction")).and_then(unit)?;
            let radius = |key: &str| curve.get(key)?.as_f64().filter(|r| *r > 0.0);
            let major = scale(along, radius("major_radius")?);
            let minor = scale(cross(axis, along), radius("minor_radius")?);
            Curve::elliptical(v3(curve.get("center"))?, (major, minor), (from, to))?
        }
        _ => return None,
    };
    let (start, end) = (v3(row.get("start"))?, v3(row.get("end"))?);
    let (first, last) = curve.ends();
    (close(first, start) && close(last, end) || close(first, end) && close(last, start))
        .then_some(curve)
}

/// The points along a spline between its ends, from its start or from its end.
fn inner(curve: &Curve, forward: bool) -> impl Iterator<Item = V3> + '_ {
    let points = curve.along.get(1..curve.along.len() - 1).unwrap_or(&[]);
    (0..points.len()).filter_map(move |k| {
        let k = if forward { k } else { points.len() - 1 - k };
        points.get(k).copied()
    })
}

/// How far along the segment from `a` to `b` the place nearest to `p` is, and how far `p` is
/// from it.
fn beside(p: V3, a: V3, b: V3) -> (f64, f64) {
    let along = sub(b, a);
    let size = dot(along, along);
    let t = if size > 0.0 {
        (dot(sub(p, a), along) / size).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (t * size.sqrt(), norm(sub(p, add(a, scale(along, t)))))
}

/// The length of the lines through a spline's points.
fn run(curve: &Curve) -> f64 {
    let steps = curve.along.iter().zip(curve.along.iter().skip(1));
    steps.map(|(a, b)| norm(sub(*b, *a))).sum()
}

/// How far along a spline the place nearest to `p` is, and how far `p` is from it.
fn place_on(curve: &Curve, p: V3) -> (f64, f64) {
    let (mut before, mut best) = (0.0, (0.0, f64::INFINITY));
    for (a, b) in curve.along.iter().zip(curve.along.iter().skip(1)) {
        let (at, off) = beside(p, *a, *b);
        if off < best.1 {
            best = (before + at, off);
        }
        before += norm(sub(*b, *a));
    }
    best
}

/// The length of a spline one rebuilt piece of it covers: from its start through its midpoint
/// to its end. Each half takes the short way round on a closed spline. `None` where the piece
/// does not lie on it; the midpoint of a piece measured as a chord lies inside the curve.
fn piece_run(curve: &Curve, rebuilt: &ReplayedEdge) -> Option<f64> {
    let (start, mid, end) = (
        place_on(curve, rebuilt.start),
        place_on(curve, rebuilt.mid),
        place_on(curve, rebuilt.end),
    );
    let (first, last) = curve.ends();
    let (whole, around) = (run(curve), close(first, last));
    let between = |a: f64, b: f64| {
        let way = (a - b).abs();
        if around {
            way.min(whole - way)
        } else {
            way
        }
    };
    let piece = between(start.0, mid.0) + between(mid.0, end.0);
    let error = Edge::Free(curve.clone()).chord_error() + 2.0 * NEAR;
    (start.1 <= error && end.1 <= error && mid.1 <= error + MID_SHARE * piece).then_some(piece)
}

/// How far the midpoint of a rebuilt piece may lie beside its spline, by the piece's length.
const MID_SHARE: f64 = 0.02;
/// How far the rebuilt pieces of a spline may leave its length, by that length.
const RUN_SHARE: f64 = 0.01;

/// One sampled edge as a line, an arc or a circle.
fn sampled(row: &Value) -> Result<Edge, String> {
    let mid = v3(row.get("interior")).ok_or(BAD)?;
    let start = v3(row.get("start")).ok_or("a boundary edge of its face has no end position")?;
    let end = v3(row.get("end")).ok_or("a boundary edge of its face has no end position")?;
    let tangent = v3(row.get("tangent")).and_then(unit);
    let chord = sub(end, start);
    if norm(chord) <= NEAR {
        // A closed edge: the circle whose diameter runs from its end to its far point.
        let diameter = sub(mid, start);
        let tangent = tangent.ok_or("a closed boundary edge of its face has no tangent")?;
        let radius = norm(diameter) / 2.0;
        let straight = unit(diameter).ok_or(BAD)?;
        if radius <= NEAR || dot(straight, tangent).abs() > ANGLE {
            return Err("a closed boundary edge of its face is not a circle".to_owned());
        }
        let axis = unit(cross(diameter, tangent)).ok_or(BAD)?;
        return Ok(Edge::Circle {
            start,
            mid,
            center: scale(add(start, mid), 0.5),
            radius,
            axis,
        });
    }
    let along = cross(sub(mid, start), chord);
    if norm(along) <= NEAR * norm(chord) {
        let t = dot(sub(mid, start), chord) / dot(chord, chord);
        if !(0.0..=1.0).contains(&t) {
            return Err(BAD.to_owned());
        }
        if let Some(tangent) = tangent {
            if (dot(unit(chord).ok_or(BAD)?, tangent).abs() - 1.0).abs() > ANGLE {
                return Err(BAD.to_owned());
            }
        }
        return Ok(Edge::Line { start, end });
    }
    // The circle through the ends and the midpoint, if the tangent there is square to its
    // radius and along the chord, as it is on a circular arc.
    let (ab, ac) = (sub(mid, start), chord);
    let w = cross(ab, ac);
    let center = add(
        start,
        scale(
            add(
                scale(cross(w, ab), dot(ac, ac)),
                scale(cross(ac, w), dot(ab, ab)),
            ),
            1.0 / (2.0 * dot(w, w)),
        ),
    );
    let radius = norm(sub(center, start));
    let tangent = tangent
        .ok_or("a boundary edge of its face is neither a line nor an arc with a known tangent")?;
    let radial = unit(sub(mid, center)).ok_or(BAD)?;
    if !radius.is_finite()
        || dot(radial, tangent).abs() > ANGLE
        || norm(cross(unit(chord).ok_or(BAD)?, tangent)) > ANGLE
    {
        return Err("a boundary edge of its face is neither a line nor a circular arc".to_owned());
    }
    Ok(Edge::Arc {
        start,
        mid,
        end,
        center,
        radius,
        axis: unit(w).ok_or(BAD)?,
    })
}

/// A point on the faces' plane and its unit normal, which every boundary point must lie on.
fn plane(faces: &[Boundary], points: &[V3]) -> Result<(V3, V3), String> {
    let origin = *points.first().ok_or("its face has no boundary")?;
    let far = points
        .iter()
        .copied()
        .max_by(|a, b| norm(sub(*a, origin)).total_cmp(&norm(sub(*b, origin))))
        .ok_or("its face has no boundary")?;
    let size = norm(sub(far, origin)).max(1.0);
    let line = unit(sub(far, origin));
    let third = line.and_then(|line| {
        points
            .iter()
            .copied()
            .map(|p| (p, norm(cross(line, sub(p, origin)))))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, off)| *off > NEAR * size)
            .map(|(p, _)| p)
    });
    // A boundary of one circle, or of points on one line, takes its normal from the curve.
    let normal = match third {
        Some(third) => unit(cross(sub(far, origin), sub(third, origin))),
        None => faces
            .iter()
            .flat_map(|face| &face.edges)
            .find_map(|edge| match edge {
                Edge::Arc { axis, .. } | Edge::Circle { axis, .. } => Some(*axis),
                Edge::Line { .. } | Edge::Free(_) => None,
            }),
    }
    .ok_or("its face boundary does not span a plane")?;
    let flat = NEAR * size;
    let off = points
        .iter()
        .map(|p| dot(sub(*p, origin), normal).abs())
        .fold(0.0, f64::max);
    if off > flat {
        // Say how far off, so a curved face (a cylinder wall has a boundary circle at each
        // end, in two planes) is told apart from a boundary only a rounding error off.
        return Err(format!(
            "its face boundary is not planar: its edges lie up to {off:.4} mm off the plane \
             through the first three (tolerance {flat:.5} mm), as on the wall of a cylinder \
             or another curved face; only a flat face can be sketched"
        ));
    }
    if faces
        .iter()
        .flat_map(|face| &face.edges)
        .any(|edge| match edge {
            Edge::Arc { axis, .. } | Edge::Circle { axis, .. } => {
                norm(cross(*axis, normal)) > ANGLE
            }
            Edge::Line { .. } | Edge::Free(_) => false,
        })
    {
        return Err(
            "its face boundary is not planar: its circles and arcs are not square to one \
             plane (the two end circles of a cylinder wall face opposite ways), so it is a \
             curved face; only a flat face can be sketched"
                .to_owned(),
        );
    }
    Ok((origin, normal))
}

/// The area of a face: its loops chained from its edges, with the loops inside an odd number
/// of others taken away, in the frame `origin`, `x`, `y`.
fn area(face: &Boundary, origin: V3, x: V3, y: V3) -> Result<f64, String> {
    let normal = unit(cross(x, y)).ok_or("its face has no plane")?;
    let loops = loops(&face.edges)?;
    let flat = |p: V3| {
        let d = sub(p, origin);
        [dot(d, x), dot(d, y)]
    };
    let mut rings: Vec<(f64, Vec<[f64; 2]>)> = Vec::new();
    for ring in &loops {
        let mut twice = 0.0;
        let mut polygon = Vec::new();
        for &(index, forward) in ring {
            let edge = face.edges.get(index).ok_or(BAD)?;
            let (a, b) = edge.ends();
            let (from, to) = if forward { (a, b) } else { (b, a) };
            let (p, q) = (flat(from), flat(to));
            polygon.push(p);
            match edge {
                Edge::Line { .. } => twice += p[0] * q[1] - p[1] * q[0],
                Edge::Arc {
                    center,
                    radius,
                    axis,
                    ..
                } => {
                    let c = flat(*center);
                    let turn = edge_sweep(edge) * dot(*axis, normal).signum();
                    let turn = if forward { turn } else { -turn };
                    twice += radius * radius * turn + c[0] * (q[1] - p[1]) - c[1] * (q[0] - p[0]);
                    let first = (p[1] - c[1]).atan2(p[0] - c[0]);
                    for k in 1..ARC_STEPS {
                        let at = first + turn * f64::from(k) / f64::from(ARC_STEPS);
                        polygon.push([c[0] + radius * at.cos(), c[1] + radius * at.sin()]);
                    }
                }
                Edge::Circle { center, radius, .. } => {
                    let c = flat(*center);
                    twice += TAU * radius * radius;
                    for k in 0..CIRCLE_STEPS {
                        let at = TAU * f64::from(k) / f64::from(CIRCLE_STEPS);
                        polygon.push([c[0] + radius * at.cos(), c[1] + radius * at.sin()]);
                    }
                }
                Edge::Free(curve) => {
                    let mut last = p;
                    for at in inner(curve, forward).map(flat) {
                        twice += last[0] * at[1] - last[1] * at[0];
                        polygon.push(at);
                        last = at;
                    }
                    twice += last[0] * q[1] - last[1] * q[0];
                }
            }
        }
        rings.push((twice.abs() / 2.0, polygon));
    }
    let mut total = 0.0;
    for (i, (size, polygon)) in rings.iter().enumerate() {
        let Some(at) = polygon.first() else {
            return Err(BAD.to_owned());
        };
        let depth = rings
            .iter()
            .enumerate()
            .filter(|(j, (_, other))| *j != i && inside(other, *at))
            .count();
        total += if depth % 2 == 0 { *size } else { -*size };
    }
    if total.is_finite() && total > 0.0 {
        Ok(total)
    } else {
        Err("its face has no positive area".to_owned())
    }
}

const ARC_STEPS: u32 = 16;
const CIRCLE_STEPS: u32 = 64;

/// The signed angle an arc turns from its start through its midpoint to its end, about its axis.
fn edge_sweep(edge: &Edge) -> f64 {
    match edge {
        Edge::Arc {
            start,
            mid,
            end,
            center,
            axis,
            ..
        } => {
            signed_angle(sub(*start, *center), sub(*mid, *center), *axis)
                + signed_angle(sub(*mid, *center), sub(*end, *center), *axis)
        }
        _ => 0.0,
    }
}

/// Chains edges into closed loops, each as (edge index, whether it runs start to end).
fn loops(edges: &[Edge]) -> Result<Vec<Vec<(usize, bool)>>, String> {
    let mut left: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for (index, edge) in edges.iter().enumerate() {
        let (start, end) = edge.ends();
        if matches!(edge, Edge::Circle { .. } | Edge::Free(_)) && close(start, end) {
            out.push(vec![(index, true)]);
        } else {
            left.push(index);
        }
    }
    while let Some(first) = left.pop() {
        let (begin, mut at) = edges.get(first).ok_or(BAD)?.ends();
        let mut ring = vec![(first, true)];
        while !close(at, begin) {
            let mut next = left.iter().copied().filter(|&i| {
                edges.get(i).is_some_and(|edge| {
                    let (a, b) = edge.ends();
                    close(a, at) || close(b, at)
                })
            });
            let (Some(found), None) = (next.next(), next.next()) else {
                return Err("its face boundary does not close into loops".to_owned());
            };
            left.retain(|&i| i != found);
            let (a, b) = edges.get(found).ok_or(BAD)?.ends();
            let forward = close(a, at);
            at = if forward { b } else { a };
            ring.push((found, forward));
        }
        out.push(ring);
    }
    Ok(out)
}

fn close(a: V3, b: V3) -> bool {
    norm(sub(a, b)) <= NEAR
}

/// Whether `p` is inside the polygon (even-odd).
fn inside(polygon: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    let n = polygon.len();
    for i in 0..n {
        let (Some(a), Some(b)) = (polygon.get(i), polygon.get((i + 1) % n)) else {
            continue;
        };
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}

/// Finds each mapped face among the faces SolidCraft rebuilt before the extrude, and says
/// whether the sketch has to be mirrored to run along their outward normal.
#[cfg(test)]
fn prove(proof: &Proof, replay: &Replay) -> Result<bool, String> {
    prove_for_outcome(proof, replay, None)
}

/// The sketch of a proven face profile as SolidCraft's own projection of those faces, which
/// follows them when the design changes, in place of the drawn outline. A link holds a point on
/// its face and the name the replay gives it: after an edit the point may lie beside the face,
/// and the name still finds it. `mirrored` is the side the proof took. None where the profile is no whole face of one body.
pub(crate) fn linked(proof: &Proof, replay: &Replay, mirrored: bool) -> Option<Value> {
    if proof.unproven
        || proof.cylindrical_terminal
        || proof.entry.is_some()
        || !proof.input_faces.is_empty()
    {
        return None;
    }
    let (_, identities) = prove_selected(proof, replay, &mut Vec::new()).ok()?;
    let mut on_bodies = Vec::new();
    for (body, on) in &identities {
        let face = replay.faces.get(*body)?.get(*on)?;
        on_bodies.push((
            replay.bodies.get(*body)?.0.as_str(),
            Some(face.name.as_str()).filter(|name| !name.is_empty()),
        ));
    }
    links(proof, &on_bodies, mirrored)
}

/// The same for faces that all are on the body named `body`, before any replay shows it: only
/// a measured replay of the step tells whether they are.
pub(super) fn linked_on(proof: &Proof, body: &str) -> Option<Value> {
    if proof.unproven
        || proof.cylindrical_terminal
        || proof.entry.is_some()
        || !proof.input_faces.is_empty()
    {
        return None;
    }
    links(proof, &vec![(body, None); proof.faces.len()], false)
}

/// The sketch of links to the faces of `proof`, each on the body and with the face name given.
fn links(proof: &Proof, on: &[(&str, Option<&str>)], mirrored: bool) -> Option<Value> {
    let mut links = Vec::new();
    for (face, (body_name, face_name)) in proof.faces.iter().zip(on) {
        let at = point_in(face, true, false).ok()?;
        let mut link = json!({
            "id": format!("j{}", links.len() + 1),
            "kind": "project",
            "source": {"at": at, "body": body_name, "type": "face"},
        });
        if let (Some(name), Some(fields)) = (face_name, link.as_object_mut()) {
            fields.insert("face_name".to_owned(), json!(name));
        }
        links.push(link);
    }
    let at = links.first()?.pointer("/source/at")?.clone();
    let y = if mirrored {
        scale(proof.y, -1.0)
    } else {
        proof.y
    };
    Some(json!({
        "plane": {"type": "face", "at": at,
            "plane": {"origin": proof.origin, "x_dir": proof.x, "y_dir": y}},
        "sketch": {
            "points": [{"id": "origin", "pos": [0.0, 0.0], "fixed": true}],
            "curves": [],
            "constraints": [],
            "links": links,
        },
    }))
}

/// Attach unresolved source picks to the report without changing the refusal text.
pub(crate) fn prove_for_outcome(
    proof: &Proof,
    replay: &Replay,
    outcome: Option<&mut dutchman_core::FeatureOutcome>,
) -> Result<bool, String> {
    let mut selected = Vec::new();
    let result = prove_covered(proof, replay, &mut selected);
    if let Some(outcome) = outcome {
        outcome.selected_face_ids = selected;
    }
    result
}

fn prove_covered(
    proof: &Proof,
    replay: &Replay,
    selected: &mut Vec<String>,
) -> Result<bool, String> {
    if proof.unproven {
        return Ok(false);
    }
    if !proof.input_faces.is_empty() {
        const INCOMPLETE: &str = "through-next needs complete input face coverage: the stored faces do not uniquely account for every face rebuilt before it";
        let count = replay
            .faces
            .iter()
            .try_fold(0usize, |n, faces| n.checked_add(faces.len()))
            .ok_or(INCOMPLETE)?;
        if proof.input_faces.len() > FACES || count != proof.input_faces.len() {
            return Err(INCOMPLETE.to_owned());
        }
        let mut used = std::collections::BTreeSet::new();
        for face in &proof.input_faces {
            let (_, identities) = prove_selected(face, replay, selected)?;
            for identity in identities {
                if !used.insert(identity) {
                    return Err(INCOMPLETE.to_owned());
                }
            }
        }
        if used.len() != count {
            return Err(INCOMPLETE.to_owned());
        }
    }
    prove_selected(proof, replay, selected).map(|(mirrored, _)| mirrored)
}

fn prove_selected(
    proof: &Proof,
    replay: &Replay,
    selected: &mut Vec<String>,
) -> Result<(bool, Vec<(usize, usize)>), String> {
    if replay.faces.len() != replay.bodies.len() {
        return Err("SolidCraft's replay of the history before it has no faces".to_owned());
    }
    let normal = unit(cross(proof.x, proof.y)).ok_or("its face has no plane")?;
    let mut sides = Vec::new();
    let mut identities = Vec::new();
    for face in &proof.faces {
        // SolidCraft measures a face with curved edges from its mesh, a little under the exact
        // area, so those faces are compared to a percent and the edges decide.
        let curved = face
            .edges
            .iter()
            .any(|edge| !matches!(edge, Edge::Line { .. }));
        let slack = if curved {
            crate::tolerances::FACE_AREA_CURVED
        } else {
            crate::tolerances::FACE_AREA_STRAIGHT
        };
        let mut found = Vec::new();
        // The nearest in area of the faces on its plane, for the reason a face is not found.
        let mut nearest: Option<(f64, &ReplayedFace, &[ReplayedEdge])> = None;
        for (body_index, ((_, edges), faces)) in replay.bodies.iter().zip(&replay.faces).enumerate()
        {
            for (face_index, candidate) in faces.iter().enumerate() {
                let cylindrical = if proof.cylindrical_terminal {
                    Some(cylinder_carrier(face, false)?)
                } else {
                    None
                };
                let outward = if let Some(source) = &cylindrical {
                    let Some(rebuilt) = candidate.cylinder else {
                        continue;
                    };
                    let delta = sub(rebuilt.origin, source.origin);
                    if (dot(rebuilt.axis, source.axis).abs() - 1.0).abs() > ANGLE
                        || (rebuilt.radius - source.radius).abs() > NEAR
                        || norm(sub(delta, scale(source.axis, dot(delta, source.axis)))) > NEAR
                    {
                        continue;
                    }
                    normal
                } else {
                    let Some(outward) = candidate.normal.and_then(unit) else {
                        continue;
                    };
                    if (dot(outward, normal).abs() - 1.0).abs() > ANGLE
                        || dot(sub(candidate.point, proof.origin), normal).abs()
                            > crate::tolerances::FACE_PLANE_MM
                    {
                        continue;
                    }
                    outward
                };
                let off = (candidate.area - face.area).abs();
                if nearest.is_none_or(|(best, _, _)| off < best) {
                    nearest = Some((off, candidate, edges));
                }

                // Its edges are the face's, no more and no fewer.
                let named: Vec<&ReplayedEdge> = edges
                    .iter()
                    .filter(|rebuilt| {
                        rebuilt.joins(&candidate.name)
                            || (cylindrical.is_none()
                                && inherited_side(face, candidate, outward, rebuilt))
                    })
                    .collect();
                if proof.entry.is_some()
                    && !proof.placements.is_empty()
                    && candidate.area >= face.area
                    && contains_hole_face(proof, face, candidate, &named)
                {
                    found.push((dot(outward, normal) < 0.0, (body_index, face_index)));
                    continue;
                }
                if off > slack * face.area.max(1.0) {
                    continue;
                }
                let bounded = if let Some(source) = &cylindrical {
                    // A whole cylinder has no physical axial boundary. Kernels may
                    // expose a parameter seam, whose azimuth is arbitrary on replay.
                    // Prove such edges lie on the same carrier between its two rims.
                    let physical: Vec<&ReplayedEdge> = named
                        .iter()
                        .copied()
                        .filter(|edge| {
                            let delta = sub(edge.end, edge.start);
                            let axial =
                                norm(cross(delta, source.axis)) <= NEAR && norm(delta) > NEAR;
                            let on = |p: V3| {
                                let d = sub(p, source.origin);
                                let h = dot(d, source.axis);
                                h >= source.low - NEAR
                                    && h <= source.high + NEAR
                                    && (norm(sub(d, scale(source.axis, h))) - source.radius).abs()
                                        <= NEAR
                            };
                            !(source.curved.iter().all(|c| c.3)
                                && axial
                                && on(edge.start)
                                && on(edge.mid)
                                && on(edge.end))
                        })
                        .collect();
                    let mut rims = face.clone();
                    rims.edges.retain(|edge| !matches!(edge, Edge::Line { .. }));
                    bounds(&rims, &physical)
                } else {
                    bounds(face, &named)
                };
                if bounded {
                    found.push((dot(outward, normal) < 0.0, (body_index, face_index)));
                }
            }
        }
        match found.as_slice() {
            [(side, identity)] => {
                sides.push(*side);
                identities.push(*identity);
            }
            [] => {
                selected.extend(face.source_id.clone());
                return Err(not_found(face, nearest));
            }
            _ => {
                return Err(
                    "its face matches several faces SolidCraft rebuilds before it".to_owned(),
                )
            }
        }
    }
    let mirrored = sides.first().copied().ok_or("its face is not found")?;
    if sides.iter().any(|side| *side != mirrored) {
        return Err("its faces do not face the same way".to_owned());
    }
    Ok((mirrored, identities))
}

/// Reuse the planar boundary and clearance checks for a merged hole entry.
/// Only measured circular carriers or proven straight edges describe a rebuilt boundary.
fn contains_hole_face(
    proof: &Proof,
    source: &Boundary,
    candidate: &ReplayedFace,
    named: &[&ReplayedEdge],
) -> bool {
    let mut edges = Vec::new();
    if named.is_empty() || named.len() > EDGES {
        return false;
    }
    for rebuilt in named {
        let edge = if is_straight(rebuilt) {
            Edge::Line {
                start: rebuilt.start,
                end: rebuilt.end,
            }
        } else if let Some(circle) = &rebuilt.circle {
            if circle.whole {
                Edge::Circle {
                    start: rebuilt.start,
                    mid: rebuilt.mid,
                    center: circle.center,
                    radius: circle.radius,
                    axis: circle.axis,
                }
            } else {
                Edge::Arc {
                    start: rebuilt.start,
                    mid: rebuilt.mid,
                    end: rebuilt.end,
                    center: circle.center,
                    radius: circle.radius,
                    axis: circle.axis,
                }
            }
        } else {
            return false;
        };
        edges.push(edge);
    }
    let boundary = Boundary {
        source_id: None,
        edges,
        area: candidate.area,
    };
    let Some(normal) = unit(cross(proof.x, proof.y)) else {
        return false;
    };
    let Ok(rings) = planar_rings(&boundary, proof.origin, normal, proof.x, proof.y) else {
        return false;
    };
    let sagitta = boundary
        .edges
        .iter()
        .map(Edge::chord_error)
        .fold(0.0, f64::max);
    let entry = EntryFace {
        point: proof.origin,
        normal,
        proof: proof.clone(),
        rings,
        sagitta,
    };
    let Ok(source_rings) = planar_rings(source, proof.origin, normal, proof.x, proof.y) else {
        return false;
    };
    proof.placements.iter().all(|p| entry.contains(*p))
        && source_rings.iter().flatten().all(|&[u, v]| {
            entry.contains(add(proof.origin, add(scale(proof.x, u), scale(proof.y, v))))
        })
}

/// Why a face is not among the rebuilt ones: the face on its plane nearest in area, and how its
/// edges differ.
fn not_found(face: &Boundary, nearest: Option<(f64, &ReplayedFace, &[ReplayedEdge])>) -> String {
    let head = format!(
        "its face ({:.4} mm2, {} source boundary edges before joining collinear lines) is not among the faces SolidCraft rebuilds \
         before it",
        face.area,
        face.edges.len()
    );
    let Some((_, candidate, edges)) = nearest else {
        return format!("{head}: none lies on its plane");
    };
    let named: Vec<&ReplayedEdge> = edges
        .iter()
        .filter(|rebuilt| rebuilt.joins(&candidate.name))
        .collect();
    let unmatched = face
        .edges
        .iter()
        .position(|edge| !named.iter().any(|rebuilt| lies_on(edge, rebuilt)));
    let detail = match unmatched {
        Some(k) => {
            let shown = |p: V3| format!("({:.3}, {:.3}, {:.3})", p[0], p[1], p[2]);
            let mine = face.edges.get(k).map_or_else(String::new, |edge| {
                let (a, b) = edge.ends();
                let kind = match edge {
                    Edge::Line { .. } => "line",
                    Edge::Arc { .. } => "arc",
                    Edge::Circle { .. } => "circle",
                    Edge::Free(_) => "spline",
                };
                format!("{kind} {}-{} long {:.4}", shown(a), shown(b), edge.length())
            });
            let theirs: Vec<String> = named
                .iter()
                .take(4)
                .map(|rebuilt| {
                    format!(
                        "{}-{} long {:.4}",
                        shown(rebuilt.start),
                        shown(rebuilt.end),
                        rebuilt.length
                    )
                })
                .collect();
            format!(
                "its edge {k} of {} ({mine}) has no match among [{}]",
                face.edges.len(),
                theirs.join("; ")
            )
        }
        None => "its edges all match".to_owned(),
    };
    format!(
        "{head}: the nearest face on its plane is {:.4} mm2 with {} rebuilt edges before joining collinear lines, and {detail}",
        candidate.area,
        named.len()
    )
}

/// Whether a straight rebuilt edge that the candidate's name does not list still bounds it: a
/// later feature can rename the edges it splits, so a side of the face may carry another name.
/// Only an edge in the candidate's plane that lies wholly within a joined straight run of the
/// source outline counts; an edge anywhere else on the plane belongs to another face and is
/// ignored, and an edge running past the source run keeps the boundaries from matching.
fn inherited_side(
    face: &Boundary,
    candidate: &ReplayedFace,
    normal: V3,
    rebuilt: &ReplayedEdge,
) -> bool {
    if !is_straight(rebuilt)
        || unit(normal).is_none()
        || [rebuilt.start, rebuilt.mid, rebuilt.end]
            .iter()
            .any(|p| dot(sub(*p, candidate.point), normal).abs() > crate::tolerances::FACE_PLANE_MM)
    {
        return false;
    }
    let runs = straight_runs(
        face.edges
            .iter()
            .filter_map(|edge| match edge {
                Edge::Line { start, end } => Some((*start, *end)),
                _ => None,
            })
            .collect(),
    );
    runs.iter().any(|(a, b)| {
        [rebuilt.start, rebuilt.mid, rebuilt.end]
            .iter()
            .all(|p| on_segment(*p, *a, *b))
    })
}

/// Whether `p` lies on the segment from `start` to `end`.
fn on_segment(p: V3, start: V3, end: V3) -> bool {
    let along = sub(end, start);
    let t = dot(sub(p, start), along) / dot(along, along);
    (-1e-6..=1.0 + 1e-6).contains(&t) && norm(sub(p, add(start, scale(along, t)))) <= 1e-4
}

/// Whether SolidCraft's edge is a straight line: not a measured circle, its midpoint on its
/// chord between the ends, and no longer than the chord.
fn is_straight(edge: &ReplayedEdge) -> bool {
    let chord = sub(edge.end, edge.start);
    let length = norm(chord);
    edge.circle.is_none()
        && length > NEAR
        && norm(cross(sub(edge.mid, edge.start), chord)) / length <= NEAR
        && dot(sub(edge.mid, edge.start), sub(edge.end, edge.mid)) >= 0.0
        && (edge.length - length).abs() <= NEAR
}

/// Join only endpoint-connected, forward-running pieces of the same straight carrier.
/// Keep every original endpoint so repeated joins cannot gradually erase a bend.
fn straight_runs(lines: Vec<(V3, V3)>) -> Vec<(V3, V3)> {
    let mut runs: Vec<(V3, V3, Vec<V3>)> =
        lines.into_iter().map(|(a, b)| (a, b, vec![a, b])).collect();
    loop {
        let mut join = None;
        'pairs: for (i, (a, b, points)) in runs.iter().enumerate() {
            for (j, (c, d, other)) in runs.iter().enumerate().skip(i + 1) {
                for (start, at, next, end) in [
                    (*a, *b, *c, *d),
                    (*a, *b, *d, *c),
                    (*b, *a, *c, *d),
                    (*b, *a, *d, *c),
                ] {
                    if !close(at, next) || dot(sub(at, start), sub(end, next)) <= 0.0 {
                        continue;
                    }
                    let direction = sub(end, start);
                    let length = norm(direction);
                    if length <= NEAR {
                        continue;
                    }
                    let on = |p: &V3| norm(cross(sub(*p, start), direction)) / length <= NEAR;
                    if points.iter().chain(other).all(on) {
                        join = Some((i, j, start, end));
                        break 'pairs;
                    }
                }
            }
        }
        let Some((i, j, start, end)) = join else {
            break;
        };
        let (_, _, other) = runs.remove(j);
        if let Some(run) = runs.get_mut(i) {
            run.0 = start;
            run.1 = end;
            run.2.extend(other);
        }
    }
    runs.into_iter().map(|(a, b, _)| (a, b)).collect()
}

/// Whether the face's junction `p` and the rebuilt one `q`, both on one straight side, are one
/// place where that side runs into an arc without a corner: the arc ends at `p`, and the two
/// points and the one between them lie on its circle, so that along this stretch line and
/// circle are the same within the tolerance. Where they touch, the rounding of either carrier
/// moves the computed junction along the line by far more than it moves a point off it.
fn slid(face: &Boundary, p: V3, q: V3) -> bool {
    face.edges.iter().any(|edge| {
        let Edge::Arc {
            start,
            end,
            center,
            radius,
            axis,
            ..
        } = edge
        else {
            return false;
        };
        let on = |point: V3| {
            let from = sub(point, *center);
            (norm(from) - radius).abs() <= NEAR && dot(from, *axis).abs() <= NEAR
        };
        (close(*start, p) || close(*end, p)) && on(p) && on(q) && on(scale(add(p, q), 0.5))
    })
}

/// Whether `named`, the edges SolidCraft names for a face, are exactly the face's edges: each
/// lies along one of them, and together they run its whole length. SolidCraft may split a
/// circle in two, and measures a curved edge from its mesh: a short arc can come back as a
/// single chord. Straight runs are joined on both sides before comparing endpoints;
/// an arc or circle is covered by the turn its pieces span about its center.
fn bounds(face: &Boundary, named: &[&ReplayedEdge]) -> bool {
    let source_lines = straight_runs(
        face.edges
            .iter()
            .filter_map(|edge| match edge {
                Edge::Line { start, end } => Some((*start, *end)),
                _ => None,
            })
            .collect(),
    );
    let mut line_pieces = Vec::new();
    let mut curved = Vec::new();
    for rebuilt in named {
        if is_straight(rebuilt)
            && source_lines.iter().any(|(a, b)| {
                let direction = sub(*b, *a);
                [rebuilt.start, rebuilt.end]
                    .iter()
                    .all(|p| norm(cross(sub(*p, *a), direction)) / norm(direction) <= NEAR)
            })
        {
            line_pieces.push((rebuilt.start, rebuilt.end));
        } else {
            curved.push(*rebuilt);
        }
    }
    let rebuilt_lines = straight_runs(line_pieces);
    if source_lines.len() != rebuilt_lines.len()
        || source_lines.iter().any(|(a, b)| {
            rebuilt_lines
                .iter()
                .filter(|(c, d)| {
                    let same = |p, q| close(p, q) || slid(face, p, q);
                    (same(*a, *c) && same(*b, *d)) || (same(*a, *d) && same(*b, *c))
                })
                .count()
                != 1
        })
    {
        return false;
    }
    let mut covered = vec![0.0; face.edges.len()];
    for rebuilt in curved {
        let mut along = face
            .edges
            .iter()
            .enumerate()
            .filter(|(_, edge)| lies_on(edge, rebuilt));
        let (Some((k, edge)), None) = (along.next(), along.next()) else {
            return false;
        };
        let part = match edge {
            Edge::Line { .. } => rebuilt.length,
            Edge::Free(curve) => piece_run(curve, rebuilt).unwrap_or(0.0),
            _ => piece_turn(edge, rebuilt).unwrap_or(0.0),
        };
        if let Some(total) = covered.get_mut(k) {
            *total += part;
        }
    }
    face.edges
        .iter()
        .zip(&covered)
        .all(|(edge, total)| match edge {
            Edge::Line { .. } => *total == 0.0,
            Edge::Arc { .. } => (total - edge_sweep(edge).abs()).abs() <= TURN_SLACK,
            Edge::Circle { .. } => (total - TAU).abs() <= TURN_SLACK,
            Edge::Free(curve) => (total - run(curve)).abs() <= RUN_SHARE * run(curve),
        })
}

/// How far apart, in radians, the turn a curved edge's rebuilt pieces span may be from its own.
const TURN_SLACK: f64 = crate::tolerances::FACE_TURN_RAD;

/// The center, radius and axis of a curved edge.
fn carrier(edge: &Edge) -> Option<(V3, f64, V3)> {
    match edge {
        Edge::Line { .. } | Edge::Free(_) => None,
        Edge::Arc {
            center,
            radius,
            axis,
            ..
        }
        | Edge::Circle {
            center,
            radius,
            axis,
            ..
        } => Some((*center, *radius, *axis)),
    }
}

/// The turn, about a curved edge's center, that one rebuilt piece of it spans: from its start
/// through its midpoint to its end. A piece that closes on itself spans a whole turn.
fn piece_turn(edge: &Edge, rebuilt: &ReplayedEdge) -> Option<f64> {
    let (center, _, axis) = carrier(edge)?;
    let first = signed_angle(sub(rebuilt.start, center), sub(rebuilt.mid, center), axis);
    let second = signed_angle(sub(rebuilt.mid, center), sub(rebuilt.end, center), axis);
    Some(first.abs() + second.abs())
}

/// Whether SolidCraft's edge, by its ends and midpoint, lies along the sampled `edge`. A curved
/// edge's piece has its ends on the circle, within the edge's own turn; its midpoint may sit
/// inside the circle by as much as a chord spanning the piece's turn would, and its length
/// lies between that chord's and the arc's.
fn lies_on(edge: &Edge, rebuilt: &ReplayedEdge) -> bool {
    match edge {
        Edge::Line { start, end } => [rebuilt.start, rebuilt.mid, rebuilt.end]
            .into_iter()
            .all(|p| on_segment(p, *start, *end)),
        Edge::Free(curve) => piece_run(curve, rebuilt).is_some(),
        Edge::Arc { .. } | Edge::Circle { .. } => {
            let Some((center, radius, axis)) = carrier(edge) else {
                return false;
            };
            let Some(turn) = piece_turn(edge, rebuilt) else {
                return false;
            };
            let tolerance = crate::tolerances::FACE_ARC_RADIUS * radius.max(1.0);
            let on = |p: V3| (norm(sub(p, center)) - radius).abs() <= tolerance;
            let half = (turn / 2.0).min(std::f64::consts::FRAC_PI_2);
            let inner = radius * half.cos() - tolerance;
            let from_center = norm(sub(rebuilt.mid, center));
            let chord = 2.0 * radius * half.sin();
            let planar = dot(sub(rebuilt.mid, center), axis).abs() <= tolerance
                && dot(sub(rebuilt.start, center), axis).abs() <= tolerance;
            on(rebuilt.start)
                && on(rebuilt.end)
                && planar
                && (inner..=radius + tolerance).contains(&from_center)
                && (chord - tolerance..=radius * turn + tolerance).contains(&rebuilt.length)
                && [rebuilt.start, rebuilt.mid, rebuilt.end]
                    .into_iter()
                    .all(|p| within_turn(edge, center, axis, p))
        }
    }
}

/// Whether `p` lies, about `center`, within the turn of `edge`: anywhere for a circle, within
/// the arc's own turn (give or take its ends) for an arc.
fn within_turn(edge: &Edge, center: V3, axis: V3, p: V3) -> bool {
    let Edge::Arc { start, .. } = edge else {
        return true;
    };
    let turn = edge_sweep(edge);
    let at = signed_angle(sub(*start, center), sub(p, center), axis);
    let from_start = if turn >= 0.0 { at } else { -at };
    let from_start = if from_start < -1e-3 {
        from_start + TAU
    } else {
        from_start
    };
    from_start <= turn.abs() + 1e-3
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// The angle from `a` to `b` about `axis`, in (-pi, pi].
fn signed_angle(a: V3, b: V3, axis: V3) -> f64 {
    dot(cross(a, b), axis).atan2(dot(a, b))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn a_face_sketch_starts_on_the_side_its_surface_states() {
        let corners = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]];
        let edges: Vec<Value> = corners
            .iter()
            .zip(corners.iter().cycle().skip(1))
            .take(4)
            .enumerate()
            .map(|(k, (a, b))| {
                json!({"edge": format!("e{k}"), "faces": ["f"], "start": point(a[0], a[1]),
                    "end": point(b[0], b[1]),
                    "interior": point((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0),
                    "tangent": {"x": (b[0] - a[0]) / 4.0, "y": (b[1] - a[1]) / 4.0, "z": 0.0}})
            })
            .collect();
        for (reversed, z) in [(false, 1.0), (true, -1.0)] {
            let model = json!({"feature_input_topologies": [{"id": "state", "input_of": "extrude",
                "faces": ["f"], "edge_geometry": edges, "face_geometry": [{"face": "f",
                    "reversed": reversed, "surface": {"kind": "plane",
                        "normal": {"x": 0.0, "y": 0.0, "z": 1.0}}}]}]});
            let mut ctx = Context::testing(&model);
            let value = json!({"state": "state", "faces": ["f"]});
            map(&json!({"id": "extrude"}), &value, &mut ctx, None).unwrap();
            let normal = ctx.sketches.values().next().unwrap().normal;
            assert_eq!(normal, [0.0, 0.0, z]);
        }
    }

    #[test]
    fn a_face_with_elliptical_and_spline_edges_is_drawn_and_found_by_its_exact_curves() {
        // Half an ellipse over the line from (-6, 0) to (6, 0), and the same outline closed by a
        // spline instead: three points of either lie on no circle.
        let edge = |start: (f64, f64), end: (f64, f64), mid: (f64, f64), carrier: Value| {
            json!({"edge": format!("{start:?}"), "faces": ["f"], "start": point(start.0, start.1),
                "end": point(end.0, end.1), "interior": point(mid.0, mid.1),
                "tangent": {"x": 1.0, "y": 0.0, "z": 0.0}, "carrier": carrier})
        };
        let line = edge((-6.0, 0.0), (6.0, 0.0), (0.0, 0.0), Value::Null);
        let half = edge(
            (6.0, 0.0),
            (-6.0, 0.0),
            (0.0, 2.0),
            json!({"range": [0.0, TAU / 2.0],
            "curve": {"kind": "ellipse", "center": point(0.0, 0.0), "axis": {"x": 0.0, "y": 0.0,
                "z": 1.0}, "major_direction": {"x": 1.0, "y": 0.0, "z": 0.0},
                "major_radius": 6.0, "minor_radius": 2.0}}),
        );
        let spline = edge(
            (6.0, 0.0),
            (-6.0, 0.0),
            (0.0, 2.0),
            json!({"range": [0.0, 1.0],
            "curve": {"kind": "nurbs", "degree": 2, "periodic": false,
                "knots": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0], "poles": {"kind": "non_rational",
                    "points": [point(6.0, 0.0), point(0.0, 4.0), point(-6.0, 0.0)]}}}),
        );
        for (curved, size, drawn) in [
            (half, 6.0 * TAU / 2.0, vec!["line", "conic", "conic"]),
            (spline, 16.0, vec!["line", "spline"]),
        ] {
            let model = json!({"feature_input_topologies": [{"id": "state", "input_of": "extrude",
                "faces": ["f"], "edge_geometry": [line, curved]}]});
            let mut ctx = Context::testing(&model);
            let value = json!({"state": "state", "faces": ["f"]});
            map(&json!({"id": "extrude"}), &value, &mut ctx, None).unwrap();
            let curves = ctx.extra[0]["sketch"]["curves"].as_array().unwrap();
            let kinds: Vec<_> = curves.iter().map(|c| c["type"].as_str().unwrap()).collect();
            assert_eq!(kinds, drawn);
            let face = ctx.blends[0].face.as_ref().unwrap().faces[0].clone();
            assert!((face.area - size).abs() < 1e-3, "{}", face.area);
            // The rebuilt curve in two pieces bounds the face; the flat half of it does not.
            let Some(Edge::Free(curve)) = face.edges.get(1) else {
                panic!("the curved edge is read as it is")
            };
            let (n, along) = (curve.along.len() - 1, &curve.along);
            let rebuilt = |[start, mid, end]: [V3; 3], length: f64| ReplayedEdge {
                start,
                end,
                mid,
                length,
                name: String::new(),
                index: None,
                circle: None,
            };
            let piece = |from: usize, to: usize| {
                let ends = [from, usize::midpoint(from, to), to];
                rebuilt(ends.map(|at| along[at]), run(curve) / 2.0)
            };
            let straight = rebuilt([[-6.0, 0.0, 0.0], [0.0; 3], [6.0, 0.0, 0.0]], 12.0);
            let (one, two) = (piece(0, n / 2), piece(n / 2, n));
            assert!(bounds(&face, &[&straight, &one, &two]));
            assert!(!bounds(&face, &[&straight, &one]));
        }
    }

    #[test]
    fn faces_with_a_hole_are_the_regions_of_their_own_loops() {
        let square = |low: f64, high: f64| {
            let corners = [[low, low], [high, low], [high, high], [low, high]];
            corners
                .iter()
                .zip(corners.iter().cycle().skip(1))
                .take(4)
                .map(|(a, b)| {
                    json!({"faces": ["plate"], "start": point(a[0], a[1]), "end": point(b[0], b[1]),
                        "interior": point((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0),
                        "tangent": {"x": (b[0] - a[0]) / (high - low),
                            "y": (b[1] - a[1]) / (high - low), "z": 0.0}})
                })
                .enumerate()
                .map(|(k, mut edge)| {
                    edge["edge"] = json!(format!("{low}-{k}"));
                    edge
                })
                .collect::<Vec<_>>()
        };
        let mut edges = square(0.0, 10.0);
        edges.extend(square(3.0, 7.0));
        let model = json!({"feature_input_topologies": [{"id": "state", "input_of": "extrude",
            "faces": ["plate"], "edge_geometry": edges}]});
        let mut ctx = Context::testing(&model);
        let value = json!({"state": "state", "faces": ["plate"]});
        let (_, profiles) = map(&json!({"id": "extrude"}), &value, &mut ctx, None).unwrap();
        assert_eq!(profiles["type"], "whole_boundaries");
        let regions = profiles["profiles"].as_array().unwrap();
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0]["outer"].as_array().unwrap().len(), 4);
        assert_eq!(regions[0]["holes"][0].as_array().unwrap().len(), 4);
    }

    #[test]
    fn next_face_coverage_checks_the_profile_interior() {
        let rectangle = |z: f64, low: f64, high: f64| {
            let corners = [
                [low, low, z],
                [high, low, z],
                [high, high, z],
                [low, high, z],
            ];
            let edges = corners
                .iter()
                .zip(corners.iter().cycle().skip(1))
                .take(4)
                .map(|(&start, &end)| Edge::Line { start, end })
                .collect();
            EntryFace {
                point: [(low + high) / 2.0, (low + high) / 2.0, z],
                normal: [0.0, 0.0, 1.0],
                rings: vec![vec![[low, low], [high, low], [high, high], [low, high]]],
                sagitta: 0.0,
                proof: Proof {
                    sketch: 0,
                    name: String::new(),
                    origin: [0.0, 0.0, z],
                    x: [1.0, 0.0, 0.0],
                    y: [0.0, 1.0, 0.0],
                    faces: vec![Boundary {
                        edges,
                        area: (high - low).powi(2),
                        source_id: None,
                    }],
                    entry: None,
                    placements: Vec::new(),
                    cylindrical_terminal: false,
                    transform_refusal: None,
                    input_faces: Vec::new(),
                    inferred_target: false,
                    inferred_body: false,
                    unproven: false,
                    solved: Vec::new(),
                },
            }
        };
        let origins = [
            [0.0, 0.0, 10.0],
            [10.0, 0.0, 10.0],
            [10.0, 10.0, 10.0],
            [0.0, 10.0, 10.0],
        ];
        let travel = [0.0, 0.0, -1.0];
        let mut faces = vec![
            (Value::Null, rectangle(8.0, 0.0, 10.0)),
            (Value::Null, rectangle(0.0, 0.0, 10.0)),
        ];
        assert!(next_coverage(&faces, 0, &origins, travel, 2.0).is_ok());
        // Boundary samples miss this earlier interior patch.
        faces.push((Value::Null, rectangle(9.0, 3.0, 7.0)));
        assert!(next_coverage(&faces, 0, &origins, travel, 2.0).is_err());
        faces.pop();
        faces.push((Value::Null, rectangle(9.0, 20.0, 22.0)));
        assert!(next_coverage(&faces, 0, &origins, travel, 2.0).is_ok());
        faces[0]
            .1
            .rings
            .push(vec![[3.0, 3.0], [7.0, 3.0], [7.0, 7.0], [3.0, 7.0]]);
        assert!(next_coverage(&faces, 0, &origins, travel, 2.0).is_err());
    }

    fn point(x: f64, y: f64) -> Value {
        json!({"x": x, "y": y, "z": 0.0})
    }

    fn row(start: (f64, f64), mid: (f64, f64), end: (f64, f64), tangent: (f64, f64)) -> Value {
        json!({"edge": "e", "interior": point(mid.0, mid.1), "start": point(start.0, start.1), "end": point(end.0, end.1), "tangent": point(tangent.0, tangent.1), "faces": []})
    }

    const FRAME: (V3, V3, V3) = ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);

    fn face(edges: Vec<Edge>) -> f64 {
        let boundary = Boundary {
            source_id: None,
            edges,
            area: 0.0,
        };
        area(&boundary, FRAME.0, FRAME.1, FRAME.2).unwrap()
    }

    fn circle(radius: f64) -> Edge {
        let r = row((radius, 0.0), (-radius, 0.0), (radius, 0.0), (0.0, -1.0));
        edge(&r).unwrap()
    }

    fn ring(at: V3, radius: f64, axis: V3, side: V3) -> Edge {
        Edge::Circle {
            start: add(at, scale(side, radius)),
            mid: add(at, scale(side, -radius)),
            center: at,
            radius,
            axis,
        }
    }

    #[test]
    fn planar_boundaries_far_from_the_origin_pass() {
        // A circle on X = 240.80785, a circle of radius 3.933 on Y = -150, and a square
        // at 600 mm: planar however far from the origin.
        let x = ring(
            [240.80785, 60.0, 150.0],
            1.75,
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
        );
        let (_, normal) = plane(
            &[Boundary {
                source_id: None,
                edges: vec![x.clone()],
                area: 0.0,
            }],
            &samples(&Boundary {
                source_id: None,
                edges: vec![x],
                area: 0.0,
            }),
        )
        .unwrap();
        assert!(normal[0].abs() > 1.0 - 1e-9, "{normal:?}");
        let y = ring(
            [140.0, -150.0, 30.0],
            3.933,
            [0.0, -1.0, 0.0],
            [1.0, 0.0, 0.0],
        );
        let boundary = Boundary {
            source_id: None,
            edges: vec![y],
            area: 0.0,
        };
        let (_, normal) = plane(std::slice::from_ref(&boundary), &samples(&boundary)).unwrap();
        assert!(normal[1].abs() > 1.0 - 1e-9, "{normal:?}");
        let corners = [
            [600.0, 3.0, 1.0],
            [610.0, 3.0, 1.0],
            [610.0, 3.0, 9.0],
            [600.0, 3.0, 9.0],
        ];
        let edges = (0..4)
            .map(|k| Edge::Line {
                start: corners[k],
                end: corners[(k + 1) % 4],
            })
            .collect();
        let boundary = Boundary {
            source_id: None,
            edges,
            area: 0.0,
        };
        assert!(plane(std::slice::from_ref(&boundary), &samples(&boundary)).is_ok());
    }

    #[test]
    fn a_boundary_a_little_off_its_plane_is_still_refused_with_the_distance() {
        let mut corners = [
            [0.0, 0.0, 240.0],
            [10.0, 0.0, 240.0],
            [10.0, 10.0, 240.0],
            [0.0, 10.0, 240.0],
        ];
        corners[2][2] += 0.01;
        let edges = (0..4)
            .map(|k| Edge::Line {
                start: corners[k],
                end: corners[(k + 1) % 4],
            })
            .collect();
        let boundary = Boundary {
            source_id: None,
            edges,
            area: 0.0,
        };
        let reason = plane(std::slice::from_ref(&boundary), &samples(&boundary)).unwrap_err();
        assert!(
            reason.starts_with("its face boundary is not planar: its edges lie up to 0.0"),
            "{reason}"
        );
    }

    #[test]
    fn a_cylinder_wall_boundary_is_refused_naming_the_curved_face() {
        // The two end circles of a 398 mm shaft: planes 398 mm apart.
        let edges = vec![
            ring(
                [140.0, 248.0, 30.0],
                3.933,
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0],
            ),
            ring(
                [140.0, -150.0, 30.0],
                3.933,
                [0.0, -1.0, 0.0],
                [1.0, 0.0, 0.0],
            ),
        ];
        let boundary = Boundary {
            source_id: None,
            edges,
            area: 0.0,
        };
        let reason = plane(std::slice::from_ref(&boundary), &samples(&boundary)).unwrap_err();
        assert!(
            reason.contains("not planar") && reason.contains("cylinder"),
            "{reason}"
        );
    }

    #[test]
    fn offset_annulus_pick_stays_well_inside_both_exact_rims() {
        // Concentric synthetic trims. The old corner-triangle candidate is
        // barely inside the outer rim; the scan intervals reach the ring's middle.
        let face = Boundary {
            source_id: None,
            edges: vec![circle(10.0), circle(4.0)],
            area: 0.0,
        };
        let old = point_in(&face, true, false).unwrap();
        let p = point_in(&face, true, true).unwrap();
        assert!(norm(old) > 9.9, "{old:?}");
        assert!(norm(p) > 6.0 && norm(p) < 8.0, "{p:?}");
        assert_eq!(p[2], 0.0);
    }

    fn entry_from_rows(mut rows: Vec<Value>) -> Result<Option<EntryFace>, String> {
        for (k, row) in rows.iter_mut().enumerate() {
            row["edge"] = json!(format!("edge{k}"));
            row["faces"] = json!(["face"]);
        }
        let model = json!({"feature_input_topologies": [{"id": "state", "input_of": "hole",
            "faces": ["face"], "edge_geometry": rows}]});
        curved_hole_face(
            &json!({"id": "hole"}),
            &json!({"state": "state", "faces": ["face"]}),
            &Context::testing(&model),
        )
    }

    #[test]
    fn circular_hole_entry_placement_stays_clear_of_the_exact_inner_and_outer_rims() {
        let face = entry_from_rows(vec![
            row((10.0, 0.0), (-10.0, 0.0), (10.0, 0.0), (0.0, 1.0)),
            row((4.0, 0.0), (-4.0, 0.0), (4.0, 0.0), (0.0, 1.0)),
        ])
        .unwrap()
        .unwrap();
        assert!(face.contains([7.0, 0.0, 0.0]));
        assert!(!face.contains([0.0, 0.0, 0.0]));
        assert!(!face.contains([11.0, 0.0, 0.0]));
        // Between an inner chord and its true arc: must never enter the old hole.
        let at = std::f64::consts::PI / 64.0;
        assert!(!face.contains([3.999 * at.cos(), 3.999 * at.sin(), 0.0]));
        assert!(!face.contains([4.0, 0.0, 0.0]));
    }

    #[test]
    fn a_small_planar_entry_uses_the_placement_instead_of_a_separate_interior_pick() {
        let face = entry_from_rows(vec![row((0.1, 0.0), (-0.1, 0.0), (0.1, 0.0), (0.0, 1.0))])
            .unwrap()
            .unwrap();
        assert!(face.contains([0.0; 3]));
        assert!(!face.contains([0.2, 0.0, 0.0]));
    }

    #[test]
    fn nonplanar_hole_entry_boundaries_have_a_named_refusal() {
        let mut top = row((10.0, 0.0), (-10.0, 0.0), (10.0, 0.0), (0.0, 1.0));
        for key in ["start", "interior", "end"] {
            top[key]["z"] = json!(2.0);
        }
        let why = entry_from_rows(vec![
            row((10.0, 0.0), (-10.0, 0.0), (10.0, 0.0), (0.0, 1.0)),
            top,
        ])
        .err()
        .unwrap();
        assert_eq!(
            why,
            "a hole entry face that is not planar is not supported yet"
        );
    }

    #[test]
    fn a_curved_face_a_hole_ends_at_is_proven_without_a_direction() {
        // A ring face with a circular outer and inner boundary.
        let face = entry_from_rows(vec![
            row((10.0, 0.0), (-10.0, 0.0), (10.0, 0.0), (0.0, 1.0)),
            row((3.0, 0.0), (-3.0, 0.0), (3.0, 0.0), (0.0, 1.0)),
        ])
        .unwrap()
        .unwrap();
        assert!(face.contains([6.0, 0.0, 0.0]));
        assert!(!face.contains([0.0, 0.0, 0.0]));
        let proof = face.existing().face.unwrap();
        assert!(proof.entry.is_none());
        assert_eq!(proof.entry_direction(false).unwrap(), None);
    }

    #[test]
    fn a_historical_cylinder_maps_only_as_an_end() {
        let mut rows: Vec<Value> = [0.0, 8.0]
            .into_iter()
            .enumerate()
            .map(|(i, z)| {
                json!({"edge": format!("edge{i}"), "faces": ["wall"],
                "start": {"x": 5.0, "y": 0.0, "z": z},
                "end": {"x": 5.0, "y": 0.0, "z": z},
                "interior": {"x": -5.0, "y": 0.0, "z": z},
                "tangent": {"x": 0.0, "y": 1.0, "z": 0.0}})
            })
            .collect();
        rows.push(json!({"edge": "seam", "faces": ["wall"],
            "start": {"x": 5.0, "y": 0.0, "z": 0.0},
            "end": {"x": 5.0, "y": 0.0, "z": 8.0},
            "interior": {"x": 5.0, "y": 0.0, "z": 4.0},
            "tangent": {"x": 0.0, "y": 0.0, "z": 1.0}}));
        let model = json!({"feature_input_topologies": [{"id": "state", "input_of": "extrude",
            "faces": ["wall"], "edge_geometry": rows}]});
        let feature = json!({"id": "extrude"});
        let value = json!({"state": "state", "faces": ["wall"]});
        let selection = json!({"kind": "historical", "value": value});
        let mut ctx = Context::testing(&model);
        ctx.target_version = "0.51.2".parse().unwrap();
        assert!(cylinder_end(&feature, &value, &mut ctx, [1.0, 0.0, 0.0]).is_ok());
        assert_eq!(ctx.terminal_faces.len(), 1);
        // Mapping a terminal must not create a blend with placeholder bookkeeping.
        assert!(ctx.blends.is_empty());
        let positive = cylinder_end(&feature, &value, &mut ctx, [1.0, 0.0, 0.0]).unwrap();
        let negative = cylinder_end(&feature, &value, &mut ctx, [-1.0, 0.0, 0.0]).unwrap();
        assert!(positive[0] > 0.0 && negative[0] < 0.0);
        assert!(ctx.terminal_faces[0].cylindrical_terminal);
        // A generator parallel to the cylinder either never meets it or lies on it:
        // neither case supplies a unique terminal depth. Keep the named loss.
        for direction in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0]] {
            let count = ctx.terminal_faces.len();
            let reason = cylinder_end(&feature, &value, &mut ctx, direction).unwrap_err();
            assert!(reason.starts_with("an extrude along its terminal cylinder axis"));
            assert_eq!(ctx.terminal_faces.len(), count);
            let mut report = dutchman_core::Report::default();
            super::super::refusal::report(&feature, &reason, &mut report);
            assert_eq!(
                report.losses()[0].code.as_deref(),
                Some("history/terminal-cylinder-axis")
            );
        }

        let reason =
            super::super::faces::pick(&ctx, &feature, Some(&selection), [1.0, 0.0, 0.0], true)
                .unwrap_err();
        assert!(reason.contains("not planar") && reason.contains("not supported yet"));
        assert!(!crate::VersionGate::CylindricalTerminalFace.supported("0.51.1".parse().unwrap()));
        ctx.target_version = "0.18.2".parse().unwrap();
        assert!(cylinder_end(&feature, &value, &mut ctx, [1.0, 0.0, 0.0])
            .unwrap_err()
            .contains("0.51.2"));
    }

    /// A quarter of a cylinder wall of radius 4 about (10, 20), between z = 1 and z = 4.
    fn quarter_wall() -> Value {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let arc = |name: &str, z: f64| {
            json!({"edge": name, "faces": ["wall"],
                "start": {"x": 14.0, "y": 20.0, "z": z},
                "end": {"x": 10.0, "y": 24.0, "z": z},
                "interior": {"x": 10.0 + 4.0 * h, "y": 20.0 + 4.0 * h, "z": z},
                "tangent": {"x": -h, "y": h, "z": 0.0}})
        };
        let seam = |name: &str, x: f64, y: f64| {
            json!({"edge": name, "faces": ["wall"],
                "start": {"x": x, "y": y, "z": 1.0}, "end": {"x": x, "y": y, "z": 4.0},
                "interior": {"x": x, "y": y, "z": 2.5},
                "tangent": {"x": 0.0, "y": 0.0, "z": 1.0}})
        };
        json!({"feature_input_topologies": [{"id": "state", "input_of": "extrude",
            "faces": ["wall"], "edge_geometry": [
                arc("low", 1.0), arc("high", 4.0),
                seam("a", 14.0, 20.0), seam("b", 10.0, 24.0)]}]})
    }

    #[test]
    fn an_extrude_of_a_wall_the_height_of_the_wall_is_the_sector_at_the_end_it_travels_from() {
        let model = quarter_wall();
        let feature = json!({"id": "extrude"});
        let value = json!({"state": "state", "faces": ["wall"]});
        for (reversed, z) in [(true, 4.0), (false, 1.0)] {
            let mut ctx = Context::testing(&model);
            let (key, profiles) = map_wall(&feature, &value, &mut ctx, reversed, 3.0).unwrap();
            assert_eq!(profiles, json!({"type": "all"}));
            assert!(ctx.sketches.contains_key(&key));
            let proof = ctx.blends.pop().and_then(|pending| pending.face).unwrap();
            // Nothing in the body is this region, so the replay has no face to find.
            assert!(proof.unproven);
            assert!((proof.origin[2] - z).abs() < 1e-9, "{:?}", proof.origin);
            assert!((proof.origin[0] - 10.0).abs() < 1e-9 && (proof.origin[1] - 20.0).abs() < 1e-9);
            let sector = std::f64::consts::PI / 4.0 * 16.0;
            assert!(
                (proof.faces[0].area - sector).abs() < 1e-9,
                "{}",
                proof.faces[0].area
            );
            // The travel goes into the wall from the cap, whichever way the cap's side faces.
            let normal = unit(cross(proof.x, proof.y)).unwrap();
            assert!((normal[2] - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn an_extrude_of_a_wall_not_its_height_says_which_end_is_not_known() {
        let model = quarter_wall();
        let feature = json!({"id": "extrude"});
        let value = json!({"state": "state", "faces": ["wall"]});
        let mut ctx = Context::testing(&model);
        let reason = map_wall(&feature, &value, &mut ctx, true, 2.0).unwrap_err();
        assert!(reason.contains("which end of the wall"), "{reason}");
        assert!(ctx.blends.is_empty() && ctx.sketches.is_empty());
    }

    #[test]
    fn cylindrical_terminal_requires_unique_carrier_and_complete_boundary() {
        let mut edges: Vec<Edge> = [0.0, 8.0]
            .into_iter()
            .map(|z| ring([0.0, 0.0, z], 5.0, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]))
            .collect();
        edges.push(Edge::Line {
            start: [5.0, 0.0, 0.0],
            end: [5.0, 0.0, 8.0],
        });
        let area = TAU * 5.0 * 8.0;
        let proof = Proof {
            sketch: 0,
            name: String::new(),
            origin: [5.0, 0.0, 4.0],
            x: [1.0, 0.0, 0.0],
            y: [0.0, 1.0, 0.0],
            faces: vec![Boundary {
                source_id: None,
                edges: edges.clone(),
                area,
            }],
            entry: None,
            placements: Vec::new(),
            cylindrical_terminal: true,
            transform_refusal: None,
            input_faces: Vec::new(),
            inferred_target: false,
            inferred_body: false,
            unproven: false,
            solved: Vec::new(),
        };
        let rebuilt = edges
            .iter()
            .map(|edge| {
                let (start, end) = edge.ends();
                let mid = match edge {
                    Edge::Circle { mid, .. } => *mid,
                    _ => scale(add(start, end), 0.5),
                };
                ReplayedEdge {
                    start,
                    end,
                    mid,
                    length: if matches!(edge, Edge::Circle { .. }) {
                        TAU * 5.0
                    } else {
                        8.0
                    },
                    name: "wall".to_owned(),
                    index: None,
                    circle: None,
                }
            })
            .collect();
        let wall = ReplayedFace {
            name: "wall".to_owned(),
            area,
            normal: None,
            cylinder: Some(crate::verify::ReplayedCylinder {
                origin: [0.0; 3],
                axis: [0.0, 0.0, 1.0],
                radius: 5.0,
            }),
            point: [5.0, 0.0, 4.0],
        };
        let mut replay = Replay {
            bodies: vec![("Target".to_owned(), rebuilt)],
            faces: vec![vec![wall]],
        };
        assert!(prove(&proof, &replay).is_ok());
        let mut seamless = proof.clone();
        seamless.faces[0]
            .edges
            .retain(|edge| !matches!(edge, Edge::Line { .. }));
        assert!(prove(&seamless, &replay).is_ok());
        assert!(cylinder_of(&seamless.faces[0]).is_err());
        assert!(cylinder_carrier(&seamless.faces[0], false).is_ok());
        replay.faces[0][0].cylinder.as_mut().unwrap().radius = 6.0;
        assert!(prove(&proof, &replay).is_err());
        replay.faces[0][0].cylinder.as_mut().unwrap().radius = 5.0;
        let duplicate = replay.faces[0][0].clone();
        replay.faces[0].push(duplicate);
        assert!(prove(&proof, &replay).is_err());
        replay.faces[0].pop();
        replay.bodies[0].1.remove(0);
        assert!(prove(&proof, &replay).is_err());
        // The same cylindrical boundary cannot be admitted as a start plane.
        assert!(plane(&proof.faces, &samples(&proof.faces[0])).is_err());
    }

    #[test]
    fn planar_full_circle_proves_and_hole_entry_uses_the_rebuilt_face() {
        let face = entry_from_rows(vec![row(
            (10.0, 0.0),
            (-10.0, 0.0),
            (10.0, 0.0),
            (0.0, 1.0),
        )])
        .unwrap()
        .unwrap();
        let mut proof = face.pending([0.0, 0.0, 1.0], false).face.unwrap();
        let edge = ReplayedEdge {
            start: [10.0, 0.0, 0.0],
            mid: [-10.0, 0.0, 0.0],
            end: [10.0, 0.0, 0.0],
            length: TAU * 10.0,
            name: "cap".to_owned(),
            index: None,
            circle: None,
        };
        let cap = ReplayedFace {
            name: "cap".to_owned(),
            area: std::f64::consts::PI * 100.0,
            normal: Some([0.0, 0.0, 1.0]),
            cylinder: None,
            point: [0.0; 3],
        };
        let mut replay = Replay {
            bodies: vec![("body".to_owned(), vec![edge])],
            faces: vec![vec![cap]],
        };
        let mut planar = proof.clone();
        planar.entry = None;
        assert!(!planar.cylindrical_terminal);
        assert!(prove(&planar, &replay).is_ok());
        let mirrored = prove(&proof, &replay).unwrap();
        assert_eq!(
            proof.entry_direction(mirrored).unwrap(),
            Some([0.0, 0.0, -1.0])
        );
        proof.entry = Some(([0.0, 0.0, 1.0], true));
        assert!(proof.entry_direction(mirrored).is_err());
        // Equal area and plane alone are insufficient: the radius/center must match.
        replay.bodies[0].1[0].start[0] = 9.0;
        assert!(prove(&proof, &replay).is_err());
        replay.bodies[0].1[0].start[0] = 10.0;
        let duplicate = replay.faces[0][0].clone();
        replay.faces[0].push(duplicate);
        assert!(prove(&proof, &replay)
            .unwrap_err()
            .contains("several faces"));
    }

    #[test]
    fn a_circular_boss_entry_maps_to_a_larger_coplanar_face() {
        let source = Boundary {
            source_id: None,
            edges: vec![circle(2.0)],
            area: std::f64::consts::PI * 4.0,
        };
        let mut proof = proof_of(source);
        proof.entry = Some(([0.0, 0.0, -1.0], false));
        proof.placements = vec![[0.0; 3], [1.0, 0.0, 0.0]];
        let boundary = Boundary {
            source_id: None,
            edges: vec![
                Edge::Line {
                    start: [-10.0, -10.0, 0.0],
                    end: [10.0, -10.0, 0.0],
                },
                Edge::Line {
                    start: [10.0, -10.0, 0.0],
                    end: [10.0, 10.0, 0.0],
                },
                Edge::Line {
                    start: [10.0, 10.0, 0.0],
                    end: [-10.0, 10.0, 0.0],
                },
                Edge::Line {
                    start: [-10.0, 10.0, 0.0],
                    end: [-10.0, -10.0, 0.0],
                },
            ],
            area: 400.0,
        };
        let mut edges = replay_lines(&boundary);
        for edge in &mut edges {
            edge.name = "cap".to_owned();
        }
        let mut cap = flat_face("cap");
        cap.area = 400.0;
        let mut replay = Replay {
            bodies: vec![("boss".to_owned(), edges)],
            faces: vec![vec![cap]],
        };
        assert!(prove(&proof, &replay).is_ok());
        proof.placements.push([11.0, 0.0, 0.0]);
        assert!(prove(&proof, &replay).is_err());
        proof.placements.pop();
        replay.faces[0][0].point[2] = 1.0;
        assert!(prove(&proof, &replay).is_err());
        replay.faces[0][0].point[2] = 0.0;
        let duplicate = replay.faces[0][0].clone();
        replay.faces[0].push(duplicate);
        assert!(prove(&proof, &replay)
            .unwrap_err()
            .contains("several faces"));
    }

    #[test]
    fn a_circle_inside_a_circle_is_a_hole() {
        let area = face(vec![circle(10.0), circle(4.0)]);
        assert!((area - std::f64::consts::PI * 84.0).abs() < 1e-6, "{area}");
    }

    #[test]
    fn an_arc_and_its_chord_close_a_half_disc_either_way_round() {
        for flip in [1.0, -1.0] {
            let top = edge(&row(
                (10.0, 0.0),
                (0.0, 10.0 * flip),
                (-10.0, 0.0),
                (-1.0, 0.0),
            ))
            .unwrap();
            assert!(matches!(top, Edge::Arc { .. }));
            let chord = edge(&row((-10.0, 0.0), (0.0, 0.0), (10.0, 0.0), (1.0, 0.0))).unwrap();
            let area = face(vec![top.clone(), chord]);
            assert!(
                (area - std::f64::consts::PI * 50.0).abs() < 1e-6,
                "{flip}: {area}"
            );
            assert!((top.length() - std::f64::consts::PI * 10.0).abs() < 1e-6);
        }
    }

    fn rebuilt(start: (f64, f64), mid: (f64, f64), end: (f64, f64)) -> ReplayedEdge {
        let at = |p: (f64, f64)| [p.0, p.1, 0.0];
        let length = norm(sub(at(mid), at(start))) + norm(sub(at(end), at(mid)));
        ReplayedEdge {
            start: at(start),
            end: at(end),
            mid: at(mid),
            length,
            name: "f".to_owned(),
            index: None,
            circle: None,
        }
    }

    /// A square with one corner rounded to radius 2, its top side `drop` under the top of
    /// that circle, and the arc and the top side meeting at `x`.
    fn rounded_square(drop: f64, x: f64) -> (Boundary, Vec<ReplayedEdge>) {
        let top = 10.0 - drop;
        let on_circle = |angle: f64| (8.0 + 2.0 * angle.cos(), 8.0 + 2.0 * angle.sin());
        let end = (top - 8.0) / 2.0;
        let turn = if x < 8.0 {
            std::f64::consts::PI - end.asin()
        } else {
            end.asin()
        };
        let mid = on_circle(turn / 2.0);
        let at = |p: (f64, f64)| [p.0, p.1, 0.0];
        let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 8.0)];
        let mut edges: Vec<Edge> = corners
            .windows(2)
            .map(|pair| Edge::Line {
                start: at(pair[0]),
                end: at(pair[1]),
            })
            .collect();
        edges.push(Edge::Arc {
            start: at((10.0, 8.0)),
            mid: at(mid),
            end: at((x, top)),
            center: [8.0, 8.0, 0.0],
            radius: 2.0,
            axis: [0.0, 0.0, 1.0],
        });
        for (from, to) in [((x, top), (0.0, top)), ((0.0, top), (0.0, 0.0))] {
            edges.push(Edge::Line {
                start: at(from),
                end: at(to),
            });
        }
        let pieces = edges
            .iter()
            .map(|edge| {
                let (a, b) = edge.ends();
                let middle = edge.points()[1];
                rebuilt((a[0], a[1]), (middle[0], middle[1]), (b[0], b[1]))
            })
            .collect();
        let face = Boundary {
            source_id: None,
            area: 100.0,
            edges,
        };
        (face, pieces)
    }

    #[test]
    fn a_junction_slid_along_a_side_that_touches_its_arc_is_the_same_junction() {
        // The side passes a hair under the top of the circle and crosses it twice there.
        let drop = 2e-7_f64;
        let aside = (2.0 * 2.0 * drop).sqrt();
        let (face, _) = rounded_square(drop, 8.0 + aside);
        let (_, other) = rounded_square(drop, 8.0 - aside);
        assert!(bounds(&face, &other.iter().collect::<Vec<_>>()));
    }

    #[test]
    fn a_junction_moved_where_the_side_crosses_the_arc_is_another() {
        // Far enough under the top that the two crossings are two places.
        let drop = 1e-3_f64;
        let aside = (2.0 * 2.0 * drop).sqrt();
        let (face, _) = rounded_square(drop, 8.0 + aside);
        let (_, other) = rounded_square(drop, 8.0 - aside);
        assert!(!bounds(&face, &other.iter().collect::<Vec<_>>()));
    }

    fn square_boundary(split: bool) -> Boundary {
        let points = if split {
            vec![
                (0.0, 0.0),
                (4.0, 0.0),
                (10.0, 0.0),
                (10.0, 3.0),
                (10.0, 7.0),
                (10.0, 10.0),
                (0.0, 10.0),
                (0.0, 0.0),
            ]
        } else {
            vec![
                (0.0, 0.0),
                (10.0, 0.0),
                (10.0, 10.0),
                (0.0, 10.0),
                (0.0, 0.0),
            ]
        };
        Boundary {
            source_id: None,
            area: 100.0,
            edges: points
                .windows(2)
                .map(|pair| Edge::Line {
                    start: [pair[0].0, pair[0].1, 0.0],
                    end: [pair[1].0, pair[1].1, 0.0],
                })
                .collect(),
        }
    }

    fn replay_lines(face: &Boundary) -> Vec<ReplayedEdge> {
        face.edges
            .iter()
            .map(|edge| {
                let (a, b) = edge.ends();
                rebuilt(
                    (a[0], a[1]),
                    ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0),
                    (b[0], b[1]),
                )
            })
            .collect()
    }

    fn proof_of(face: Boundary) -> Proof {
        Proof {
            sketch: 0,
            name: String::new(),
            origin: [0.0; 3],
            x: [1.0, 0.0, 0.0],
            y: [0.0, 1.0, 0.0],
            faces: vec![face],
            entry: None,
            placements: Vec::new(),
            cylindrical_terminal: false,
            transform_refusal: None,
            input_faces: Vec::new(),
            inferred_target: false,
            inferred_body: false,
            unproven: false,
            solved: Vec::new(),
        }
    }

    fn flat_face(name: &str) -> ReplayedFace {
        ReplayedFace {
            name: name.to_owned(),
            area: 100.0,
            normal: Some([0.0, 0.0, 1.0]),
            cylinder: None,
            point: [0.0; 3],
        }
    }

    /// The rebuilt body: each edge named as given, the first name being the face's own.
    fn named_replay(edges: &mut [ReplayedEdge], faces: Vec<ReplayedFace>) -> Replay {
        for (k, edge) in edges.iter_mut().enumerate() {
            edge.name = if k % 2 == 0 { "face" } else { "Chamfer1" }.to_owned();
        }
        Replay {
            bodies: vec![("body".to_owned(), edges.to_vec())],
            faces: vec![faces],
        }
    }

    #[test]
    fn a_proven_face_is_written_as_a_projection_of_that_face_on_the_side_proven() {
        let proof = proof_of(square_boundary(false));
        let mut edges = replay_lines(&square_boundary(false));
        let replay = named_replay(&mut edges, vec![flat_face("face")]);
        for (mirrored, y) in [(false, proof.y), (true, scale(proof.y, -1.0))] {
            let sketch = linked(&proof, &replay, mirrored).unwrap();
            assert_eq!(sketch.pointer("/plane/type"), Some(&json!("face")));
            assert_eq!(sketch.pointer("/plane/plane/y_dir"), Some(&json!(y)));
            assert_eq!(sketch.pointer("/sketch/curves"), Some(&json!([])));
            assert_eq!(
                sketch.pointer("/sketch/links/0/source/body"),
                Some(&json!("body"))
            );
            assert_eq!(
                sketch.pointer("/sketch/links/0/face_name"),
                Some(&json!("face"))
            );
        }
        // A face without a name is found by its point alone.
        let nameless = named_replay(&mut edges, vec![flat_face("")]);
        let sketch = linked(&proof, &nameless, false).unwrap();
        assert!(sketch.pointer("/sketch/links/0/face_name").is_none());
        // A face the replay does not have is not projected.
        let none = named_replay(&mut edges, Vec::new());
        assert!(linked(&proof, &none, false).is_none());
    }

    #[test]
    fn a_face_whose_side_a_later_feature_split_is_found_either_way_round() {
        for (source, target) in [(true, false), (false, true)] {
            let proof = proof_of(square_boundary(source));
            let mut edges = replay_lines(&square_boundary(target));
            let replay = named_replay(&mut edges, vec![flat_face("face")]);
            assert!(prove_selected(&proof, &replay, &mut Vec::new()).is_ok());
        }
    }

    #[test]
    fn an_equal_area_face_with_another_outline_is_refused() {
        let points = [
            (0.0, 0.0),
            (14.0, 0.0),
            (14.0, 4.0),
            (4.0, 4.0),
            (4.0, 15.0),
            (0.0, 15.0),
            (0.0, 0.0),
        ];
        let l_shape = Boundary {
            source_id: None,
            area: 100.0,
            edges: points
                .windows(2)
                .map(|pair| Edge::Line {
                    start: [pair[0].0, pair[0].1, 0.0],
                    end: [pair[1].0, pair[1].1, 0.0],
                })
                .collect(),
        };
        let mut edges = replay_lines(&square_boundary(false));
        let replay = named_replay(&mut edges, vec![flat_face("face")]);
        assert!(prove_selected(&proof_of(l_shape.clone()), &replay, &mut Vec::new()).is_err());
        let mut edges = replay_lines(&l_shape);
        let replay = named_replay(&mut edges, vec![flat_face("face")]);
        assert!(
            prove_selected(&proof_of(square_boundary(true)), &replay, &mut Vec::new()).is_err()
        );
    }

    #[test]
    fn two_faces_that_both_match_after_joining_are_ambiguous() {
        let mut edges = replay_lines(&square_boundary(false));
        for edge in &mut edges {
            edge.name = "face|twin".to_owned();
        }
        let replay = Replay {
            bodies: vec![("body".to_owned(), edges)],
            faces: vec![vec![flat_face("face"), flat_face("twin")]],
        };
        let reason =
            prove_selected(&proof_of(square_boundary(true)), &replay, &mut Vec::new()).unwrap_err();
        assert!(reason.contains("several faces"), "{reason}");
    }

    #[test]
    fn a_coplanar_edge_off_the_outline_is_not_taken_for_a_side() {
        let mut edges = replay_lines(&square_boundary(false));
        let mut replay = named_replay(&mut edges, vec![flat_face("face")]);
        replay.bodies[0]
            .1
            .push(rebuilt((20.0, 0.0), (25.0, 0.0), (30.0, 0.0)));
        assert!(prove_selected(&proof_of(square_boundary(true)), &replay, &mut Vec::new()).is_ok());
    }

    #[test]
    fn collinear_partition_matches_in_both_directions() {
        for (source, target) in [(true, false), (false, true)] {
            let source = square_boundary(source);
            let mut target = replay_lines(&square_boundary(target));
            // Naming order and edge orientation need not follow loop traversal.
            target.reverse();
            for edge in &mut target {
                std::mem::swap(&mut edge.start, &mut edge.end);
            }
            assert!(bounds(&source, &target.iter().collect::<Vec<_>>()));
        }
    }

    #[test]
    fn collinear_partition_rejects_a_real_turn_gap_or_overlap() {
        for offset in [0.001, -0.001] {
            let mut source = square_boundary(true);
            if let Some(Edge::Line { end, .. }) = source.edges.get_mut(0) {
                end[0] += offset;
            }
            let target = replay_lines(&square_boundary(false));
            assert!(!bounds(&source, &target.iter().collect::<Vec<_>>()));
            let split = replay_lines(&source);
            assert!(!bounds(
                &square_boundary(false),
                &split.iter().collect::<Vec<_>>()
            ));
        }
        let mut source = square_boundary(true);
        if let Some(Edge::Line { end, .. }) = source.edges.get_mut(0) {
            end[1] = 0.001;
        }
        if let Some(Edge::Line { start, .. }) = source.edges.get_mut(1) {
            start[1] = 0.001;
        }
        let target = replay_lines(&square_boundary(false));
        assert!(!bounds(&source, &target.iter().collect::<Vec<_>>()));
        let split = replay_lines(&source);
        assert!(!bounds(
            &square_boundary(false),
            &split.iter().collect::<Vec<_>>()
        ));
    }

    #[test]
    fn missing_face_pick_records_source_ids_on_the_row() {
        let mut boundary = quarter_disc();
        boundary.source_id = Some("face-a".to_owned());
        let mut other = boundary.clone();
        other.source_id = Some("face-b".to_owned());
        let proof = Proof {
            sketch: 0,
            name: String::new(),
            origin: [0.0; 3],
            x: [1.0, 0.0, 0.0],
            y: [0.0, 1.0, 0.0],
            faces: vec![boundary, other],
            entry: None,
            placements: Vec::new(),
            cylindrical_terminal: false,
            transform_refusal: None,
            input_faces: Vec::new(),
            inferred_target: false,
            inferred_body: false,
            unproven: false,
            solved: Vec::new(),
        };
        let mut row = dutchman_core::FeatureOutcome {
            source_id: Some("feature-a".to_owned()),
            selected_face_ids: Vec::new(),
            fillet_order_evidence: None,
            blend_diagnostics: Vec::new(),
            output: Default::default(),
            name: None,
            kind: "extrude".to_owned(),
            status: dutchman_core::FeatureStatus::Blocked,
            reason: None,
            ordinal: None,
            variant: None,
            profile_unverified: false,
            body_unchecked: false,
            reapplied: false,
            imported: false,
            final_body: false,
            inferred: None,
        };
        let replay = Replay {
            bodies: Vec::new(),
            faces: Vec::new(),
        };
        let reason = prove_for_outcome(&proof, &replay, Some(&mut row)).unwrap_err();
        assert!(reason.contains("is not among the faces SolidCraft rebuilds before it"));
        // Only the face that was not found is named, not every face of the pick.
        assert_eq!(row.selected_face_ids, ["face-a"]);
        assert_eq!(row.source_id.as_deref(), Some("feature-a"));
    }

    /// A unit quarter disc: an arc from (1, 0) to (0, 1) about the origin, closed by two lines.
    fn quarter_disc() -> Boundary {
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let arc = edge(&row((1.0, 0.0), (half, half), (0.0, 1.0), (-1.0, 1.0))).unwrap();
        let line = |a: (f64, f64), b: (f64, f64)| {
            edge(&row(
                a,
                ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
                b,
                (b.0 - a.0, b.1 - a.1),
            ))
            .unwrap()
        };
        Boundary {
            source_id: None,
            edges: vec![
                arc,
                line((0.0, 1.0), (0.0, 0.0)),
                line((0.0, 0.0), (1.0, 0.0)),
            ],
            area: std::f64::consts::FRAC_PI_4,
        }
    }

    #[test]
    fn a_short_arc_meshed_as_one_chord_still_bounds_its_face() {
        let face = quarter_disc();
        let sides = [
            rebuilt((0.0, 1.0), (0.0, 0.5), (0.0, 0.0)),
            rebuilt((0.0, 0.0), (0.5, 0.0), (1.0, 0.0)),
        ];
        // One chord, as SolidCraft reports a small rounded corner.
        let chord = rebuilt((1.0, 0.0), (0.5, 0.5), (0.0, 1.0));
        let named: Vec<&ReplayedEdge> = sides.iter().chain([&chord]).collect();
        assert!(bounds(&face, &named));
        // Two chords meeting on the arc.
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let first = rebuilt((1.0, 0.0), ((1.0 + half) / 2.0, half / 2.0), (half, half));
        let second = rebuilt((half, half), (half / 2.0, (1.0 + half) / 2.0), (0.0, 1.0));
        let named: Vec<&ReplayedEdge> = sides.iter().chain([&first, &second]).collect();
        assert!(bounds(&face, &named));
    }

    #[test]
    fn a_chord_that_leaves_the_arc_or_stops_short_does_not_bound_it() {
        let face = quarter_disc();
        let sides = [
            rebuilt((0.0, 1.0), (0.0, 0.5), (0.0, 0.0)),
            rebuilt((0.0, 0.0), (0.5, 0.0), (1.0, 0.0)),
        ];
        // Its midpoint lies outside the circle: another curve.
        let bulging = rebuilt((1.0, 0.0), (0.9, 0.9), (0.0, 1.0));
        let named: Vec<&ReplayedEdge> = sides.iter().chain([&bulging]).collect();
        assert!(!bounds(&face, &named));
        // It covers only part of the arc's turn.
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let short = rebuilt((1.0, 0.0), ((1.0 + half) / 2.0, half / 2.0), (half, half));
        let named: Vec<&ReplayedEdge> = sides.iter().chain([&short]).collect();
        assert!(!bounds(&face, &named));
    }

    #[test]
    fn an_open_boundary_is_refused() {
        let line = |a: (f64, f64), b: (f64, f64)| {
            edge(&row(
                a,
                ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
                b,
                (b.0 - a.0, b.1 - a.1),
            ))
            .unwrap()
        };
        let boundary = Boundary {
            source_id: None,
            edges: vec![
                line((0.0, 0.0), (10.0, 0.0)),
                line((10.0, 0.0), (10.0, 10.0)),
            ],
            area: 0.0,
        };
        assert!(area(&boundary, FRAME.0, FRAME.1, FRAME.2)
            .unwrap_err()
            .contains("does not close"));
    }

    #[test]
    fn a_curve_that_is_not_a_circle_is_refused() {
        // Its tangent at the midpoint is not along the chord.
        let bad = edge(&row((0.0, 0.0), (5.0, 3.0), (10.0, 0.0), (1.0, 1.0)));
        assert!(bad.is_err());
    }

    fn arc_row(centre_z: f64, from: f64, to: f64) -> Value {
        // A quarter arc of radius 5 about the z axis at height `center_z`.
        let at = |a: f64| json!({"x": 5.0 * a.cos(), "y": 5.0 * a.sin(), "z": centre_z});
        let mid = (from + to) / 2.0;
        json!({"edge": "e", "interior": at(mid), "start": at(from), "end": at(to), "tangent": {"x": -mid.sin(), "y": mid.cos(), "z": 0.0}, "faces": []})
    }

    #[test]
    fn a_partial_cylinder_gets_a_point_on_its_middle() {
        let quarter = std::f64::consts::FRAC_PI_2;
        let line = |angle: f64| {
            let at = |z: f64| json!({"x": 5.0 * angle.cos(), "y": 5.0 * angle.sin(), "z": z});
            json!({"edge": "e", "interior": at(5.0), "start": at(0.0), "end": at(10.0), "tangent": {"x": 0.0, "y": 0.0, "z": 1.0}, "faces": []})
        };
        let rows = [
            arc_row(0.0, 0.0, quarter),
            arc_row(10.0, 0.0, quarter),
            line(0.0),
            line(quarter),
        ];
        let edges: Vec<Edge> = rows.iter().map(|r| edge(r).unwrap()).collect();
        let p = point_in(
            &Boundary {
                source_id: None,
                edges,
                area: 1.0,
            },
            false,
            false,
        )
        .unwrap();
        let half = quarter / 2.0;
        assert!((p[0] - 5.0 * half.cos()).abs() < 1e-6, "{p:?}");
        assert!((p[1] - 5.0 * half.sin()).abs() < 1e-6, "{p:?}");
        assert!((p[2] - 5.0).abs() < 1e-6, "{p:?}");
    }

    #[test]
    fn a_thin_frame_with_many_holes_gets_a_point_outside_every_hole() {
        // Synthetic rectangular frame: every old corner-triangle center lies in
        // the central opening. Twenty circular perforations occupy the top rail.
        let rectangle = |low: [f64; 2], high: [f64; 2]| {
            let corners = [low, [high[0], low[1]], high, [low[0], high[1]]];
            (0..4).map(move |k| Edge::Line {
                start: [corners[k][0], corners[k][1], 0.0],
                end: [corners[(k + 1) % 4][0], corners[(k + 1) % 4][1], 0.0],
            })
        };
        let holes: Vec<V3> = (0..20)
            .map(|k| [5.0 + 5.0 * f64::from(k), 79.0, 0.0])
            .collect();
        let mut edges: Vec<Edge> = rectangle([0.0, 0.0], [120.0, 80.0])
            .chain(rectangle([2.0, 2.0], [118.0, 78.0]))
            .collect();
        edges.extend(holes.iter().map(|&center| Edge::Circle {
            start: add(center, [0.35, 0.0, 0.0]),
            mid: add(center, [-0.35, 0.0, 0.0]),
            center,
            radius: 0.35,
            axis: [0.0, 0.0, 1.0],
        }));
        let p = point_in(
            &Boundary {
                source_id: None,
                edges,
                area: 0.0,
            },
            true,
            false,
        )
        .unwrap();
        assert_eq!(p[2], 0.0);
        assert!(
            p[0] > 0.001 && p[0] < 119.999 && p[1] > 0.001 && p[1] < 79.999,
            "{p:?}"
        );
        assert!(
            p[0] < 1.999 || p[0] > 118.001 || p[1] < 1.999 || p[1] > 78.001,
            "{p:?}"
        );
        assert!(holes.iter().all(|&c| norm(sub(p, c)) > 0.351), "{p:?}");
    }

    #[test]
    fn a_square_face_gets_a_point_well_inside() {
        let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let edges: Vec<Edge> = (0..4)
            .map(|k| {
                let (a, b) = (corners[k], corners[(k + 1) % 4]);
                edge(&row(
                    a,
                    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
                    b,
                    ((b.0 - a.0) / 10.0, (b.1 - a.1) / 10.0),
                ))
                .unwrap()
            })
            .collect();
        let p = point_in(
            &Boundary {
                source_id: None,
                edges,
                area: 100.0,
            },
            false,
            false,
        )
        .unwrap();
        assert!(
            p[0] > 1.0 && p[0] < 9.0 && p[1] > 1.0 && p[1] < 9.0,
            "{p:?}"
        );
    }
}

/// Defer an unstated hole target to the actual body before the hole.
pub(super) fn inferred_hole_target(placements: &[Value]) -> Result<super::blend::Pending, String> {
    if placements.is_empty() || placements.len() > EDGES {
        return Err("its hole positions are empty or exceed the resolution limit".into());
    }
    let first = placements.first().ok_or("its hole positions are missing")?;
    let direction = v3(first.get("direction"))
        .and_then(unit)
        .ok_or("its hole direction is not resolved")?;
    let points = placements
        .iter()
        .map(|p| {
            let along = v3(p.get("direction"))
                .and_then(unit)
                .ok_or("its hole direction is not resolved")?;
            if dot(along, direction) < 1.0 - 1e-9 {
                return Err("its hole positions have different drilling directions".to_owned());
            }
            v3(p.get("position")).ok_or_else(|| "its hole position is not resolved".to_owned())
        })
        .collect::<Result<Vec<_>, String>>()?;
    let normal = scale(direction, -1.0);
    let helper = if normal.first().copied().unwrap_or(0.0).abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let x = unit(cross(helper, normal)).ok_or("its hole direction is not resolved")?;
    let proof = Proof {
        solved: Vec::new(),
        unproven: false,
        sketch: 0,
        name: String::new(),
        origin: *points.first().ok_or("its hole positions are missing")?,
        x,
        y: cross(normal, x),
        faces: Vec::new(),
        entry: Some((direction, true)),
        placements: points,
        cylindrical_terminal: false,
        transform_refusal: None,
        input_faces: Vec::new(),
        inferred_target: true,
        inferred_body: false,
    };
    Ok(EntryFace {
        point: proof.origin,
        normal,
        proof,
        rings: Vec::new(),
        sagitta: 0.0,
    }
    .into_pending())
}

/// Select exactly one bounded face on the rebuilt input, never on final geometry.
pub(super) fn infer_hole_target(proof: &Proof, replay: &Replay) -> Result<String, String> {
    if proof.inferred_body {
        return match replay.bodies.as_slice() {
            [(body, _)] => Ok(body.clone()),
            _ => Err("its target body is not stated in the file; exactly one rebuilt body must exist before the hole".into()),
        };
    }
    const NONE: &str = "its target face is not stated in the file; no rebuilt face contains every hole position with the required inward direction";
    const MANY: &str = "its target face is not stated in the file; several rebuilt faces contain every hole position with the required inward direction";
    let direction = proof.entry.map(|e| e.0).ok_or(NONE)?;
    if replay.faces.len() != replay.bodies.len()
        || proof.placements.is_empty()
        || proof.placements.len() > EDGES
    {
        return Err(
            "its unstated hole target needs bounded faces of every rebuilt input body".into(),
        );
    }
    let mut planar = Vec::new();
    let mut cylindrical = Vec::new();
    for cylindrical_pass in [false, true] {
        for ((body, edges), faces) in replay.bodies.iter().zip(&replay.faces) {
            if faces.len() > EDGES || edges.len() > EDGES {
                return Err("its hole target topology exceeds the resolution limit".into());
            }
            for face in faces {
                if face.cylinder.is_some() != cylindrical_pass {
                    continue;
                }
                if let Some(normal) = face
                    .normal
                    .filter(|_| face.cylinder.is_none())
                    .and_then(unit)
                {
                    if dot(normal, direction) > -1.0 + 1e-9
                        || !proof
                            .placements
                            .iter()
                            .all(|p| dot(sub(*p, face.point), normal).abs() <= NEAR)
                    {
                        continue;
                    }
                    let boundary = inferred_boundary(face, edges)?;
                    let rings = planar_rings(&boundary, proof.origin, normal, proof.x, proof.y)?;
                    let sagitta = boundary
                        .edges
                        .iter()
                        .map(Edge::chord_error)
                        .fold(0.0, f64::max);
                    let entry = EntryFace {
                        point: face.point,
                        normal,
                        proof: proof.clone(),
                        rings,
                        sagitta,
                    };
                    if proof.placements.iter().all(|p| entry.contains(*p)) {
                        planar.push(body.clone());
                    }
                } else if let Some(cylinder) = face.cylinder {
                    let Some(axis) = unit(cylinder.axis) else {
                        continue;
                    };
                    let radial = |p: V3| {
                        let delta = sub(p, cylinder.origin);
                        sub(delta, scale(axis, dot(delta, axis)))
                    };
                    if !proof.placements.iter().all(|p| {
                        let r = radial(*p);
                        (norm(r) - cylinder.radius).abs() <= NEAR
                    }) {
                        continue;
                    }
                    // Two measured full rims establish a whole bounded cylinder. Partial
                    // cylinders cannot supply a unique target proof without their trims.
                    let rims: Vec<_> = edges
                        .iter()
                        .filter(|e| e.joins(&face.name))
                        .filter_map(|e| e.circle.as_ref())
                        .filter(|c| {
                            c.whole
                                && (c.radius - cylinder.radius).abs() <= NEAR
                                && dot(c.axis, axis).abs() > 1.0 - 1e-9
                                && norm(radial(c.center)) <= NEAR
                        })
                        .collect();
                    let [first, last] = rims.as_slice() else {
                        return Err("its unstated cylindrical hole target needs two complete measured rims, which is not supported yet".into());
                    };
                    let a = dot(sub(first.center, cylinder.origin), axis);
                    let b = dot(sub(last.center, cylinder.origin), axis);
                    if proof.placements.iter().all(|p| {
                        let h = dot(sub(*p, cylinder.origin), axis);
                        h > a.min(b) + NEAR && h < a.max(b) - NEAR
                    }) && cylinder_drills_inward(
                        proof,
                        first.center,
                        cylinder.radius,
                        axis,
                        edges,
                        faces,
                    )? {
                        cylindrical.push(body.clone());
                    }
                }
            }
        }
        let found = if cylindrical_pass {
            &cylindrical
        } else {
            &planar
        };
        match found.as_slice() {
            [body] => return Ok(body.clone()),
            [] => {}
            _ => return Err(MANY.into()),
        }
    }
    Err(NONE.into())
}

#[cfg(test)]
mod inferred_hole_tests {
    use super::*;
    use crate::verify::ReplayedFace;

    fn replay() -> Replay {
        let corners = [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
        ];
        let edges = corners
            .iter()
            .zip(corners.iter().cycle().skip(1))
            .take(4)
            .map(|(a, b)| ReplayedEdge {
                start: *a,
                end: *b,
                mid: scale(add(*a, *b), 0.5),
                length: norm(sub(*b, *a)),
                name: "entry|side".into(),
                index: None,
                circle: None,
            })
            .collect();
        Replay {
            bodies: vec![("block".into(), edges)],
            faces: vec![vec![ReplayedFace {
                name: "entry".into(),
                area: 100.0,
                normal: Some([0.0, 0.0, 1.0]),
                cylinder: None,
                point: [0.0, 0.0, 0.0],
            }]],
        }
    }
    fn proof(points: &[[f64; 3]]) -> Proof {
        let placements: Vec<_> = points
            .iter()
            .map(|p| json!({"position":{"x":p[0],"y":p[1],"z":p[2]},"direction":{"x":0.0,"y":0.0,"z":-1.0}}))
            .collect();
        inferred_hole_target(&placements).unwrap().face.unwrap()
    }
    #[test]
    fn cylindrical_hole_targets_need_unique_rims_and_a_proven_material_side() {
        let circles: Vec<_> = [0.0, 10.0]
            .into_iter()
            .enumerate()
            .map(|(i, z)| ReplayedEdge {
                start: [5.0, 0.0, z],
                end: [5.0, 0.0, z],
                mid: [-5.0, 0.0, z],
                length: TAU * 5.0,
                name: format!("wall|cap{i}"),
                index: None,
                circle: Some(crate::verify::ReplayedCircle {
                    center: [0.0, 0.0, z],
                    axis: [0.0, 0.0, 1.0],
                    radius: 5.0,
                    length: TAU * 5.0,
                    whole: true,
                }),
            })
            .collect();
        let wall = ReplayedFace {
            name: "wall".into(),
            area: TAU * 50.0,
            normal: None,
            cylinder: Some(crate::verify::ReplayedCylinder {
                origin: [0.0, 0.0, 0.0],
                axis: [0.0, 0.0, 1.0],
                radius: 5.0,
            }),
            point: [5.0, 0.0, 5.0],
        };
        let cap = ReplayedFace {
            name: "cap0".into(),
            area: std::f64::consts::PI * 25.0,
            normal: Some([0.0, 0.0, -1.0]),
            cylinder: None,
            point: [0.0, 0.0, 0.0],
        };
        let mut r = Replay {
            bodies: vec![("round".into(), circles)],
            faces: vec![vec![wall, cap]],
        };
        let p = inferred_hole_target(&[
            json!({"position":{"x":5.0,"y":0.0,"z":5.0},"direction":{"x":-1.0,"y":0.0,"z":0.0}}),
        ])
        .unwrap()
        .face
        .unwrap();
        assert_eq!(infer_hole_target(&p, &r).unwrap(), "round");
        r.bodies.push(r.bodies[0].clone());
        r.faces.push(r.faces[0].clone());
        assert!(infer_hole_target(&p, &r)
            .unwrap_err()
            .contains("several rebuilt faces"));
        r.bodies.pop();
        r.faces.pop();
        r.faces[0].pop();
        assert!(infer_hole_target(&p, &r)
            .unwrap_err()
            .contains("material side"));
    }

    #[test]
    fn unstated_hole_body_uses_only_one_rebuilt_body() {
        let proof = inferred_hole_body([2.0, 2.0, 0.0], [0.0, 0.0, -1.0])
            .unwrap()
            .face
            .unwrap();
        let mut r = replay();
        r.faces.clear();
        assert_eq!(infer_hole_target(&proof, &r).unwrap(), "block");
        r.bodies.push(r.bodies[0].clone());
        assert!(infer_hole_target(&proof, &r)
            .unwrap_err()
            .contains("exactly one rebuilt body"));
        r.bodies.clear();
        assert!(infer_hole_target(&proof, &r)
            .unwrap_err()
            .contains("exactly one rebuilt body"));
    }

    #[test]
    fn unstated_hole_target_requires_one_face_for_every_position() {
        let p = proof(&[[2.0, 2.0, 0.0], [7.0, 7.0, 0.0]]);
        let mut r = replay();
        assert_eq!(infer_hole_target(&p, &r).unwrap(), "block");
        r.bodies.push(r.bodies[0].clone());
        r.faces.push(r.faces[0].clone());
        assert!(infer_hole_target(&p, &r)
            .unwrap_err()
            .contains("several rebuilt faces"));
        assert!(
            infer_hole_target(&proof(&[[2.0, 2.0, 0.0], [12.0, 2.0, 0.0]]), &replay())
                .unwrap_err()
                .contains("no rebuilt face")
        );
        assert!(infer_hole_target(&proof(&[[2.0, 2.0, 1.0]]), &replay())
            .unwrap_err()
            .contains("no rebuilt face"));
        let mut outward = replay();
        outward.faces[0][0].normal = Some([0.0, 0.0, -1.0]);
        assert!(infer_hole_target(&p, &outward)
            .unwrap_err()
            .contains("no rebuilt face"));
    }
}

pub(super) fn inferred_hole_body(
    position: V3,
    direction: V3,
) -> Result<super::blend::Pending, String> {
    let xyz = |v: V3| {
        let [x, y, z] = v;
        json!({"x":x,"y":y,"z":z})
    };
    let mut pending =
        inferred_hole_target(&[json!({"position":xyz(position),"direction":xyz(direction)})])?;
    if let Some(proof) = &mut pending.face {
        proof.inferred_body = true;
    }
    Ok(pending)
}

fn inferred_boundary(face: &ReplayedFace, edges: &[ReplayedEdge]) -> Result<Boundary, String> {
    let mut boundary = Boundary {
        source_id: None,
        edges: Vec::new(),
        area: face.area,
    };
    for edge in edges.iter().filter(|e| e.joins(&face.name)) {
        boundary.edges.push(if is_straight(edge) {
            Edge::Line {
                start: edge.start,
                end: edge.end,
            }
        } else if let Some(circle) = &edge.circle {
            if circle.whole {
                Edge::Circle {
                    start: edge.start,
                    mid: edge.mid,
                    center: circle.center,
                    axis: circle.axis,
                    radius: circle.radius,
                }
            } else {
                Edge::Arc {
                    start: edge.start,
                    mid: edge.mid,
                    end: edge.end,
                    center: circle.center,
                    axis: circle.axis,
                    radius: circle.radius,
                }
            }
        } else {
            return Err(
                "its unstated hole target has a rebuilt boundary that is not supported yet".into(),
            );
        });
    }
    Ok(boundary)
}

/// A cylindrical carrier has no outward side. The parity of the adjacent planar
/// cap's other loops proves whether material is radially inside or outside the rim.
fn cylinder_drills_inward(
    proof: &Proof,
    center: V3,
    radius: f64,
    axis: V3,
    edges: &[ReplayedEdge],
    faces: &[ReplayedFace],
) -> Result<bool, String> {
    const UNKNOWN: &str = "its unstated cylindrical hole target has no proven material side, which is not supported yet";
    let direction = proof.entry.map(|e| e.0).ok_or(UNKNOWN)?;
    for cap in faces {
        let Some(normal) = cap.normal.and_then(unit) else {
            continue;
        };
        if dot(normal, axis).abs() < 1.0 - 1e-9 || dot(sub(center, cap.point), normal).abs() > NEAR
        {
            continue;
        }
        let mut boundary = inferred_boundary(cap, edges)?;
        let before = boundary.edges.len();
        boundary.edges.retain(|edge| !matches!(edge, Edge::Circle {center:c,radius:r,..} if norm(sub(*c,center)) <= NEAR && (*r-radius).abs() <= NEAR));
        if before != boundary.edges.len().saturating_add(1) {
            continue;
        }
        let helper = if normal.first().copied().unwrap_or(0.0).abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let x = unit(cross(helper, normal)).ok_or(UNKNOWN)?;
        let y = cross(normal, x);
        let rings = planar_rings(&boundary, center, normal, x, y)?;
        let slack = boundary
            .edges
            .iter()
            .map(Edge::chord_error)
            .fold(0.0, f64::max)
            + NEAR;
        for p in &proof.placements {
            let delta = sub(*p, center);
            let radial = unit(sub(delta, scale(axis, dot(delta, axis)))).ok_or(UNKNOWN)?;
            let on = scale(radial, radius);
            let uv = [dot(on, x), dot(on, y)];
            if !rings.iter().all(|ring| {
                ring.iter()
                    .zip(ring.iter().cycle().skip(1))
                    .take(ring.len())
                    .all(|(a, b)| segment_distance(uv, *a, *b) > slack)
            }) {
                return Err(UNKNOWN.into());
            }
            let inward = if rings.iter().filter(|ring| inside(ring, uv)).count() % 2 == 0 {
                scale(radial, -1.0)
            } else {
                radial
            };
            if dot(inward, direction) < 1.0 - 1e-9 {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    Err(UNKNOWN.into())
}
