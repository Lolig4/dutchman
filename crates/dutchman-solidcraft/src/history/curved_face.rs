//! A point inside a face of a feature's input topology, from the face's surface and the exact
//! carriers of its boundary edges.
//!
//! SolidCraft picks a face by a point on it. The sampled reading in [`super::face_profile`]
//! knows each boundary edge only by its ends, a midpoint and a tangent, so it takes planar faces
//! bounded by lines and circular arcs. Here the face is laid out in its surface's own
//! parameters (a cylinder's angle and height, a cone's angle and height, a sphere's longitude
//! and latitude, a plane's two axes); each boundary edge is sampled densely along its carrier
//! (line, circle, ellipse); and the point is taken in the middle of the widest stretch of the
//! face along a line of constant height through its middle. The edges need not be ordered: a
//! scan line crosses the outline the same number of times whatever order its pieces come in.

use serde_json::Value;

use super::sketch::{cross, dot, unit, v3, V3};
use super::Context;

/// Samples along each edge. The outline only has to put the chosen point inside the face; the
/// point is then placed exactly on the surface.
const SAMPLES: usize = 48;
/// The most edges one face may have here.
const EDGES: usize = 512;

pub(super) fn interior_point(feature: &Value, value: &Value, ctx: &Context) -> Result<V3, String> {
    let state_id = value
        .get("state")
        .and_then(Value::as_str)
        .ok_or("its input topology is not resolved")?;
    let [id] = value
        .get("faces")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    else {
        return Err("a curved face is picked one at a time".to_owned());
    };
    let mut states = ctx
        .arena("feature_input_topologies")
        .iter()
        .filter(|state| state.get("id").and_then(Value::as_str) == Some(state_id));
    let state = states.next().ok_or("its input topology is missing")?;
    if states.next().is_some() || state.get("input_of") != feature.get("id") {
        return Err("its input topology does not uniquely belong to this feature".to_owned());
    }
    let surfaces: Vec<&Value> = list(state.get("face_geometry"))
        .iter()
        .filter(|row| row.get("face") == Some(id))
        .collect();
    let [surface] = surfaces.as_slice() else {
        return Err("its face has no single stated surface".to_owned());
    };
    let surface = Surface::read(surface.get("surface").ok_or("its face has no surface")?)?;
    let edges: Vec<&Value> = list(state.get("edge_geometry"))
        .iter()
        .filter(|row| list(row.get("faces")).contains(id))
        .collect();
    if edges.is_empty() || edges.len() > EDGES {
        return Err("its face has no boundary edges, or too many".to_owned());
    }
    // The outline in surface parameters, as segments.
    let mut segments: Vec<([f64; 2], [f64; 2])> = Vec::new();
    let mut points: Vec<Vec<V3>> = Vec::new();
    for edge in &edges {
        points.push(sample(edge)?);
    }
    let flat: Vec<V3> = points.iter().flatten().copied().collect();
    let seam = surface.seam(&flat);
    for run in &points {
        let uv: Vec<[f64; 2]> = run.iter().map(|p| surface.uv(*p, seam)).collect();
        segments.extend(uv.iter().copied().zip(uv.iter().copied().skip(1)));
    }
    let (low, high) = segments
        .iter()
        .flat_map(|(a, b)| [a[1], b[1]])
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v), hi.max(v))
        });
    if !(high - low).is_finite() || high - low <= 1e-9 {
        return Err("its face has no extent across its surface".to_owned());
    }
    // Scan lines through the middle first, then off it, for a face whose middle is a hole.
    let mut best: Option<(f64, [f64; 2])> = None;
    for fraction in [0.5, 0.37, 0.63, 0.25, 0.75, 0.13, 0.87] {
        let v = low + (high - low) * fraction;
        let mut crossings: Vec<f64> = segments
            .iter()
            .filter_map(|(a, b)| {
                // Half-open, so a vertex on the scan line counts once.
                let (a, b) = if a[1] <= b[1] { (a, b) } else { (b, a) };
                (a[1] <= v && v < b[1]).then(|| a[0] + (v - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
            })
            .collect();
        crossings.sort_by(f64::total_cmp);
        if !crossings.len().is_multiple_of(2) {
            continue;
        }
        for [from, to] in crossings.as_chunks::<2>().0 {
            let width = to - from;
            if best.is_none_or(|(widest, _)| width > widest) {
                best = Some((width, [(from + to) / 2.0, v]));
            }
        }
        if best.is_some_and(|(width, _)| width > 1e-6) {
            break;
        }
    }
    let (width, uv) = best.ok_or("no point inside its face was found")?;
    if width <= 1e-6 {
        return Err("its face is too narrow to pick".to_owned());
    }
    Ok(surface.point(uv, seam))
}

fn list(value: Option<&Value>) -> &[Value] {
    value
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|x| x.is_finite())
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// A frame square to `axis`, starting from `reference` when it is given and not along it.
fn frame(axis: V3, reference: Option<V3>) -> Option<(V3, V3)> {
    let pick = |r: V3| unit(sub(r, scale(axis, dot(r, axis))));
    let x = reference
        .and_then(pick)
        .or_else(|| pick([1.0, 0.0, 0.0]))
        .or_else(|| pick([0.0, 1.0, 0.0]))?;
    Some((x, cross(axis, x)))
}

/// Points along an edge's carrier over its range, ends included.
fn sample(edge: &Value) -> Result<Vec<V3>, String> {
    const BAD: &str = "a boundary edge of its face has no readable carrier";
    let carrier = edge.get("carrier").ok_or(BAD)?;
    let curve = carrier.get("curve").ok_or(BAD)?;
    let range = carrier.get("range").and_then(Value::as_array).ok_or(BAD)?;
    let (t0, t1) = (
        number(range.first()).ok_or(BAD)?,
        number(range.get(1)).ok_or(BAD)?,
    );
    let at = |i: usize| t0 + (t1 - t0) * i as f64 / SAMPLES as f64;
    let points = match curve.get("kind").and_then(Value::as_str) {
        Some("line") => {
            let origin = v3(curve.get("origin")).ok_or(BAD)?;
            let direction = v3(curve.get("direction")).ok_or(BAD)?;
            (0..=SAMPLES)
                .map(|i| add(origin, scale(direction, at(i))))
                .collect()
        }
        Some("circle") => {
            let center = v3(curve.get("center")).ok_or(BAD)?;
            let axis = v3(curve.get("axis")).and_then(unit).ok_or(BAD)?;
            let radius = number(curve.get("radius")).ok_or(BAD)?;
            let (x, y) = frame(axis, v3(curve.get("ref_direction"))).ok_or(BAD)?;
            (0..=SAMPLES)
                .map(|i| {
                    let t = at(i);
                    add(
                        center,
                        add(scale(x, radius * t.cos()), scale(y, radius * t.sin())),
                    )
                })
                .collect()
        }
        Some("ellipse") => {
            let center = v3(curve.get("center")).ok_or(BAD)?;
            let axis = v3(curve.get("axis")).and_then(unit).ok_or(BAD)?;
            let major = number(curve.get("major_radius")).ok_or(BAD)?;
            let minor = number(curve.get("minor_radius")).ok_or(BAD)?;
            let (x, y) = frame(axis, v3(curve.get("major_direction"))).ok_or(BAD)?;
            (0..=SAMPLES)
                .map(|i| {
                    let t = at(i);
                    add(
                        center,
                        add(scale(x, major * t.cos()), scale(y, minor * t.sin())),
                    )
                })
                .collect()
        }
        // Any other carrier: its stated ends and interior point.
        _ => [edge.get("start"), edge.get("interior"), edge.get("end")]
            .into_iter()
            .map(v3)
            .collect::<Option<Vec<_>>>()
            .ok_or(BAD)?,
    };
    // The carrier must pass through the edge's stated ends, else the reading is wrong.
    for (end, point) in [
        (edge.get("start"), points.first()),
        (edge.get("end"), points.last()),
    ] {
        if let (Some(end), Some(point)) = (v3(end), point) {
            let gap = sub(end, *point);
            if dot(gap, gap).sqrt() > 1e-4 {
                return Err("a boundary edge's carrier does not meet its stated ends".to_owned());
            }
        }
    }
    Ok(points)
}

/// The surfaces a face can be laid out on.
enum Surface {
    Plane {
        origin: V3,
        x: V3,
        y: V3,
    },
    Cylinder {
        origin: V3,
        axis: V3,
        x: V3,
        y: V3,
        radius: f64,
    },
    Cone {
        origin: V3,
        axis: V3,
        x: V3,
        y: V3,
        radius: f64,
        slope: f64,
    },
    Sphere {
        center: V3,
        axis: V3,
        x: V3,
        y: V3,
        radius: f64,
    },
}

impl Surface {
    fn read(surface: &Value) -> Result<Self, String> {
        const BAD: &str = "its face's surface is not readable";
        let axis = || v3(surface.get("axis")).and_then(unit).ok_or(BAD);
        let reference = v3(surface.get("ref_direction"));
        match surface.get("kind").and_then(Value::as_str) {
            Some("plane") => {
                let normal = v3(surface.get("normal")).and_then(unit).ok_or(BAD)?;
                let (x, y) = frame(normal, v3(surface.get("u_axis")).or(reference)).ok_or(BAD)?;
                Ok(Self::Plane {
                    origin: v3(surface.get("origin")).ok_or(BAD)?,
                    x,
                    y,
                })
            }
            Some("cylinder") => {
                let axis = axis()?;
                let (x, y) = frame(axis, reference).ok_or(BAD)?;
                Ok(Self::Cylinder {
                    origin: v3(surface.get("origin")).ok_or(BAD)?,
                    axis,
                    x,
                    y,
                    radius: number(surface.get("radius"))
                        .filter(|r| *r > 0.0)
                        .ok_or(BAD)?,
                })
            }
            Some("cone") => {
                let axis = axis()?;
                let (x, y) = frame(axis, reference).ok_or(BAD)?;
                let half = number(surface.get("half_angle")).ok_or(BAD)?;
                Ok(Self::Cone {
                    origin: v3(surface.get("origin")).ok_or(BAD)?,
                    axis,
                    x,
                    y,
                    radius: number(surface.get("radius")).ok_or(BAD)?,
                    slope: half.tan(),
                })
            }
            Some("sphere") => {
                let axis = v3(surface.get("axis"))
                    .and_then(unit)
                    .unwrap_or([0.0, 0.0, 1.0]);
                let (x, y) = frame(axis, reference).ok_or(BAD)?;
                Ok(Self::Sphere {
                    center: v3(surface.get("center").or(surface.get("origin"))).ok_or(BAD)?,
                    axis,
                    x,
                    y,
                    radius: number(surface.get("radius"))
                        .filter(|r| *r > 0.0)
                        .ok_or(BAD)?,
                })
            }
            _ => Err("its face's surface kind is not laid out yet".to_owned()),
        }
    }

    /// The angle `point` makes about an axis, from `x` towards `y`.
    fn angle(origin: V3, x: V3, y: V3, point: V3) -> f64 {
        let r = sub(point, origin);
        dot(r, y).atan2(dot(r, x))
    }

    /// For a surface closed around its axis, the angle where the face does not reach: the
    /// middle of the widest gap between the angles of its boundary. Angles are measured from
    /// there, so the face's outline does not wrap.
    fn seam(&self, points: &[V3]) -> f64 {
        let (origin, x, y) = match self {
            Self::Plane { .. } => return 0.0,
            Self::Cylinder { origin, x, y, .. } | Self::Cone { origin, x, y, .. } => {
                (*origin, *x, *y)
            }
            Self::Sphere { center, x, y, .. } => (*center, *x, *y),
        };
        let mut angles: Vec<f64> = points
            .iter()
            .map(|p| Self::angle(origin, x, y, *p))
            .collect();
        angles.sort_by(f64::total_cmp);
        // Past the last angle comes the first one, a turn on.
        let turn = angles.first().map(|first| first + std::f64::consts::TAU);
        let mut seam = 0.0;
        let mut widest = -1.0;
        for (angle, next) in angles
            .iter()
            .zip(angles.iter().copied().skip(1).chain(turn))
        {
            if next - angle > widest {
                widest = next - angle;
                seam = (angle + next) / 2.0;
            }
        }
        seam
    }

    /// An angle measured from the seam, in (0, 2π).
    fn unwrap(angle: f64, seam: f64) -> f64 {
        (angle - seam).rem_euclid(std::f64::consts::TAU)
    }

    fn uv(&self, point: V3, seam: f64) -> [f64; 2] {
        match self {
            Self::Plane { origin, x, y } => {
                let r = sub(point, *origin);
                [dot(r, *x), dot(r, *y)]
            }
            Self::Cylinder {
                origin, axis, x, y, ..
            }
            | Self::Cone {
                origin, axis, x, y, ..
            } => [
                Self::unwrap(Self::angle(*origin, *x, *y, point), seam),
                dot(sub(point, *origin), *axis),
            ],
            Self::Sphere {
                center,
                axis,
                x,
                y,
                radius,
            } => {
                let r = sub(point, *center);
                [
                    Self::unwrap(Self::angle(*center, *x, *y, point), seam),
                    (dot(r, *axis) / radius).clamp(-1.0, 1.0).asin(),
                ]
            }
        }
    }

    /// The point on the surface at parameters `uv`, angles measured from `seam`.
    fn point(&self, [u, v]: [f64; 2], seam: f64) -> V3 {
        let around = |origin: V3, x: V3, y: V3, radius: f64| {
            let angle = u + seam;
            add(
                origin,
                add(
                    scale(x, radius * angle.cos()),
                    scale(y, radius * angle.sin()),
                ),
            )
        };
        match self {
            Self::Plane { origin, x, y } => add(*origin, add(scale(*x, u), scale(*y, v))),
            Self::Cylinder {
                origin,
                axis,
                x,
                y,
                radius,
            } => around(add(*origin, scale(*axis, v)), *x, *y, *radius),
            Self::Cone {
                origin,
                axis,
                x,
                y,
                radius,
                slope,
            } => around(add(*origin, scale(*axis, v)), *x, *y, radius + v * slope),
            Self::Sphere {
                center,
                axis,
                x,
                y,
                radius,
            } => around(
                add(*center, scale(*axis, radius * v.sin())),
                *x,
                *y,
                radius * v.cos(),
            ),
        }
    }
}
