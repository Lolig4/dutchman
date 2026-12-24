//! What a Delete Face of the source did, read from the recorded bodies around it, and what to
//! try where SolidCraft cannot do it with the source's own pick.
//!
//! Everything here works on the recorded body before the step and the one after it, reduced to
//! faces with their surfaces and bounding edges ([`Shape`]). It decides nothing about names or
//! the document: whatever it proposes still has to rebuild the recorded body.
//!
//! - [`unchanged`]: the step leaves the shape as it was (it joins two pieces of one face), shown
//!   surface by surface.
//! - [`end_extrudes`]: the step takes away more faces than it names, and those faces are a
//!   straight prism, which an extrude of its end face fills or removes.
//! - [`retries`]: the other ways to order or group a run of steps that do not rebuild one by one.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

type V3 = [f64; 3];

/// How far apart, in millimeters, two positions of the recorded bodies may be and still be the
/// same place.
const NEAR: f64 = crate::tolerances::FACE_POSITION_MM;
/// How far from parallel or square two unit directions may be.
const ANGLE: f64 = crate::tolerances::FACE_DIRECTION;
/// Most faces one side of a step is compared with.
const FACES: usize = 20_000;

/// The surface a face lies on. A round one is `inward` when the material is outside it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Surface {
    Plane {
        origin: V3,
        /// Out of the material.
        normal: V3,
    },
    Cylinder {
        origin: V3,
        axis: V3,
        radius: f64,
        inward: bool,
    },
    Sphere {
        center: V3,
        radius: f64,
        inward: bool,
    },
    Torus {
        center: V3,
        axis: V3,
        major: f64,
        minor: f64,
        inward: bool,
    },
    /// Any other surface: the same only when it is stored the same.
    Other { stored: String, inward: bool },
}

/// The curve of one bounding edge.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Curve {
    Line {
        start: V3,
        end: V3,
    },
    /// A circle or ellipse from parameter `from` to `to`; `u` and `v` are its half axes.
    Arc {
        center: V3,
        u: V3,
        v: V3,
        from: f64,
        to: f64,
    },
    /// Any other curve: the same only when it is stored the same.
    Other(String),
}

/// One edge of a face's outline, under the identity both faces that share it give it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Edge {
    pub(super) id: String,
    pub(super) curve: Curve,
}

/// One face; `slot` is its record's number, the same in every stored state.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Face {
    pub(super) slot: u64,
    pub(super) surface: Surface,
    pub(super) edges: Vec<Edge>,
}

/// The faces of the recorded bodies on one side of a step.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Shape {
    pub(super) bodies: usize,
    pub(super) faces: Vec<Face>,
}

/// An extrude of one face of the input body that does what the step did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct EndExtrude {
    /// The record number of the face to extrude.
    pub(super) face: u64,
    /// How far, in millimeters, along the face's outward normal (`join`) or against it.
    pub(super) distance: f64,
    /// Whether the extrude adds material; otherwise it cuts.
    pub(super) join: bool,
}

/// One Delete Face to write: the positions, in the run, of the source steps whose picks it takes.
pub(super) type Group = Vec<usize>;

/// The other ways to write the steps of a run from `first` on, in the order to try them: the
/// next step before this one, then both as one, then three as one. Each is checked against the
/// body recorded after the last step it covers; the states between are not recorded ones.
pub(super) fn retries(first: usize, run: usize) -> Vec<Vec<Group>> {
    let left = run.saturating_sub(first);
    let mut out = Vec::new();
    if left >= 2 {
        out.push(vec![vec![first + 1], vec![first]]);
        out.push(vec![vec![first, first + 1]]);
    }
    if left >= 3 {
        out.push(vec![vec![first, first + 1, first + 2]]);
    }
    out
}

/// The name of one feature that stands for the source steps `names`.
pub(super) fn group_name(names: &[&str]) -> String {
    names.join(" + ")
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V3, by: f64) -> V3 {
    [a[0] * by, a[1] * by, a[2] * by]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

fn parallel(a: V3, b: V3) -> bool {
    norm(cross(a, b)) <= ANGLE
}

fn arc_point(center: V3, u: V3, v: V3, at: f64) -> V3 {
    add(center, add(scale(u, at.cos()), scale(v, at.sin())))
}

/// Points along a curve, its ends included; none for a curve compared as stored.
fn samples(curve: &Curve) -> Vec<V3> {
    const STEPS: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
    match curve {
        Curve::Line { start, end } => STEPS
            .iter()
            .map(|at| add(*start, scale(sub(*end, *start), *at)))
            .collect(),
        Curve::Arc {
            center,
            u,
            v,
            from,
            to,
        } => STEPS
            .iter()
            .map(|at| arc_point(*center, *u, *v, from + (to - from) * at))
            .collect(),
        Curve::Other(_) => Vec::new(),
    }
}

/// How far `point` is from `curve`.
fn distance(point: V3, curve: &Curve) -> f64 {
    match curve {
        Curve::Line { start, end } => {
            let along = sub(*end, *start);
            let length = dot(along, along);
            let at = if length > 0.0 {
                (dot(sub(point, *start), along) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            norm(sub(point, add(*start, scale(along, at))))
        }
        Curve::Arc {
            center,
            u,
            v,
            from,
            to,
        } => {
            let (a, b) = (dot(*u, *u), dot(*v, *v));
            if a <= 0.0 || b <= 0.0 {
                return f64::INFINITY;
            }
            let offset = sub(point, *center);
            let angle = (dot(offset, *v) / b).atan2(dot(offset, *u) / a);
            let turn = std::f64::consts::TAU;
            let past = (angle - from).rem_euclid(turn);
            let mut nearest = f64::INFINITY;
            if past <= to - from {
                nearest = norm(sub(point, arc_point(*center, *u, *v, angle)));
            }
            for end in [from, to] {
                nearest = nearest.min(norm(sub(point, arc_point(*center, *u, *v, *end))));
            }
            nearest
        }
        Curve::Other(_) => f64::INFINITY,
    }
}

/// Whether `point` lies on `surface`; `false` for a surface known only as stored.
fn on(point: V3, surface: &Surface) -> bool {
    let from_axis = |origin: V3, axis: V3| {
        let offset = sub(point, origin);
        (dot(offset, axis), norm(cross(offset, axis)))
    };
    match surface {
        Surface::Plane { origin, normal } => dot(sub(point, *origin), *normal).abs() <= NEAR,
        Surface::Cylinder {
            origin,
            axis,
            radius,
            ..
        } => (from_axis(*origin, *axis).1 - radius).abs() <= NEAR,
        Surface::Sphere { center, radius, .. } => {
            (norm(sub(point, *center)) - radius).abs() <= NEAR
        }
        Surface::Torus {
            center,
            axis,
            major,
            minor,
            ..
        } => {
            let (height, out) = from_axis(*center, *axis);
            ((out - major).hypot(height) - minor.abs()).abs() <= NEAR
        }
        Surface::Other { .. } => false,
    }
}

/// Whether two faces lie on one surface, facing the same way.
fn same_surface(one: &Face, other: &Face) -> bool {
    let covers = |surface: &Surface, face: &Face| {
        face.edges
            .iter()
            .flat_map(|edge| samples(&edge.curve))
            .all(|point| on(point, surface))
    };
    let alike = match (&one.surface, &other.surface) {
        (Surface::Plane { normal: a, .. }, Surface::Plane { normal: b, .. }) => {
            dot(*a, *b) > 0.0 && norm(cross(*a, *b)) <= 1e-3
        }
        (
            Surface::Cylinder {
                origin: a,
                axis: x,
                radius: r,
                inward: i,
            },
            Surface::Cylinder {
                origin: b,
                axis: y,
                radius: s,
                inward: j,
            },
        ) => {
            i == j
                && (r - s).abs() <= NEAR
                && parallel(*x, *y)
                && norm(cross(sub(*b, *a), *x)) <= NEAR
        }
        (
            Surface::Sphere {
                center: a,
                radius: r,
                inward: i,
            },
            Surface::Sphere {
                center: b,
                radius: s,
                inward: j,
            },
        ) => i == j && (r - s).abs() <= NEAR && norm(sub(*a, *b)) <= NEAR,
        (
            Surface::Torus {
                center: a,
                axis: x,
                major: r,
                minor: m,
                inward: i,
            },
            Surface::Torus {
                center: b,
                axis: y,
                major: s,
                minor: n,
                inward: j,
            },
        ) => {
            i == j
                && (r - s).abs() <= NEAR
                && (m - n).abs() <= NEAR
                && parallel(*x, *y)
                && norm(sub(*a, *b)) <= NEAR
        }
        (a @ Surface::Other { .. }, b @ Surface::Other { .. }) => return a == b,
        _ => false,
    };
    // One way is enough: a sliver that leans a little lies on the large face's surface, while
    // the large face, followed out, leaves the sliver's.
    alike && (covers(&one.surface, other) || covers(&other.surface, one))
}

/// The outline of the region `faces` cover together: the edges only one of them has.
fn outline<'a>(faces: &[&'a Face]) -> Vec<&'a Curve> {
    let mut uses: BTreeMap<&str, (usize, &Curve)> = BTreeMap::new();
    for edge in faces.iter().flat_map(|face| &face.edges) {
        uses.entry(&edge.id).or_insert((0, &edge.curve)).0 += 1;
    }
    uses.into_values()
        .filter(|(count, _)| *count == 1)
        .map(|(_, curve)| curve)
        .collect()
}

/// Whether every curve of `one` runs along the curves of `other`.
fn within(one: &[&Curve], other: &[&Curve]) -> bool {
    one.iter().all(|curve| {
        let points = samples(curve);
        if points.is_empty() {
            other.contains(curve)
        } else {
            points
                .iter()
                .all(|point| other.iter().any(|by| distance(*point, by) <= NEAR))
        }
    })
}

/// The faces of `shape` when pieces of one surface that share an edge are one face, as
/// SolidCraft shows them.
pub(super) fn joined_count(shape: &Shape) -> u64 {
    let mut users: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (at, face) in shape.faces.iter().enumerate() {
        for edge in &face.edges {
            users.entry(&edge.id).or_default().push(at);
        }
    }
    let mut groups: Vec<usize> = (0..shape.faces.len()).collect();
    let root = |groups: &[usize], mut at: usize| {
        while let Some(&next) = groups.get(at).filter(|next| **next != at) {
            at = next;
        }
        at
    };
    // Where a body touches itself along an edge, more than two faces share it.
    for found in users.values() {
        for (k, a) in found.iter().enumerate() {
            for b in found.iter().skip(k.saturating_add(1)) {
                let (first, second) = (root(&groups, *a), root(&groups, *b));
                let alike = shape
                    .faces
                    .get(*a)
                    .zip(shape.faces.get(*b))
                    .is_some_and(|(one, other)| same_surface(one, other));
                if let Some(entry) = groups.get_mut(first).filter(|_| alike && first != second) {
                    *entry = second;
                }
            }
        }
    }
    let roots = (0..groups.len()).filter(|at| groups.get(*at) == Some(at));
    u64::try_from(roots.count()).unwrap_or(u64::MAX)
}

/// Whether the step left the shape as it was: on every surface, the faces before and after it
/// cover the same region, however they are cut into pieces.
pub(super) fn unchanged(before: &Shape, after: &Shape) -> bool {
    if before.bodies != after.bodies
        || before.faces.is_empty()
        || after.faces.is_empty()
        || before.faces.len() > FACES
        || after.faces.len() > FACES
    {
        return false;
    }
    // The faces of both sides, gathered by the surface they lie on.
    let mut surfaces: Vec<(Vec<&Face>, Vec<&Face>)> = Vec::new();
    let sides = before
        .faces
        .iter()
        .map(|face| (false, face))
        .chain(after.faces.iter().map(|face| (true, face)));
    for (is_after, face) in sides {
        let found = surfaces.iter().position(|(old, new)| {
            old.first()
                .or_else(|| new.first())
                .is_some_and(|first| same_surface(first, face))
        });
        let index = found.unwrap_or_else(|| {
            surfaces.push((Vec::new(), Vec::new()));
            surfaces.len() - 1
        });
        if let Some((old, new)) = surfaces.get_mut(index) {
            if is_after { new } else { old }.push(face);
        }
    }
    surfaces.iter().all(|(old, new)| {
        if old.is_empty() || new.is_empty() {
            return false;
        }
        let (old, new) = (outline(old), outline(new));
        within(&old, &new) && within(&new, &old)
    })
}

/// The record numbers of the faces that are gone after a step, when it made no face of its own
/// and took at least one.
pub(super) fn vanished(before: &Shape, after: &Shape) -> Option<Vec<u64>> {
    let kept: BTreeSet<u64> = after.faces.iter().map(|face| face.slot).collect();
    let had: BTreeSet<u64> = before.faces.iter().map(|face| face.slot).collect();
    let gone: Vec<u64> = had.difference(&kept).copied().collect();
    (kept.is_subset(&had) && !gone.is_empty()).then_some(gone)
}

/// The extrudes that may do what a step did which took away more faces than it names
/// (`picked`, by record number), when those faces are a straight prism: a flat end, and walls
/// that run square to it, each as far as the others. Walls on the outward side of the end were
/// a notch the step filled; walls behind it were material it removed. A box-shaped notch has
/// several such ends; those the source names come first.
pub(super) fn end_extrudes(before: &Shape, after: &Shape, picked: &[u64]) -> Vec<EndExtrude> {
    let kept: BTreeSet<u64> = after.faces.iter().map(|face| face.slot).collect();
    let had: BTreeSet<u64> = before.faces.iter().map(|face| face.slot).collect();
    // A step that made a face of its own did more than take a prism away.
    if !kept.is_subset(&had) {
        return Vec::new();
    }
    let gone: Vec<&Face> = before
        .faces
        .iter()
        .filter(|face| !kept.contains(&face.slot))
        .collect();
    let named = |slot: u64| gone.iter().any(|face| face.slot == slot);
    if gone.len() <= picked.len() || !picked.iter().all(|slot| named(*slot)) {
        return Vec::new();
    }
    let mut found: Vec<EndExtrude> = gone.iter().filter_map(|end| prism(end, &gone)).collect();
    found.sort_by_key(|one| !picked.contains(&one.face));
    found
}

/// The extrude of `end` when the other faces of `gone` are its walls.
fn prism(end: &Face, gone: &[&Face]) -> Option<EndExtrude> {
    let Surface::Plane { origin, normal } = end.surface else {
        return None;
    };
    let touches = |wall: &Face| {
        wall.edges
            .iter()
            .any(|edge| end.edges.iter().any(|own| own.id == edge.id))
    };
    let mut depth: Option<f64> = None;
    for wall in gone.iter().filter(|wall| wall.slot != end.slot) {
        let square = match wall.surface {
            Surface::Plane { normal: side, .. } => dot(side, normal).abs() <= ANGLE,
            Surface::Cylinder { axis, .. } => parallel(axis, normal),
            _ => false,
        };
        if !square || !touches(wall) {
            return None;
        }
        let (mut low, mut high) = (0.0_f64, 0.0_f64);
        for point in wall.edges.iter().flat_map(|edge| samples(&edge.curve)) {
            let at = dot(sub(point, origin), normal);
            low = low.min(at);
            high = high.max(at);
        }
        // All on one side of the end, and as deep as the other walls.
        let reach = match (low < -NEAR, high > NEAR) {
            (false, true) => high,
            (true, false) => low,
            _ => return None,
        };
        if depth.is_some_and(|depth| (depth - reach).abs() > NEAR) {
            return None;
        }
        depth = Some(reach);
    }
    let depth = depth?;
    Some(EndExtrude {
        face: end.slot,
        distance: depth.abs(),
        join: depth > 0.0,
    })
}

/// A sketch plane (origin and the two axes, whose cross product is its normal).
pub(super) type Frame = (V3, V3, V3);

/// The outline of a flat face as sketch entities on the face's own plane, its normal out of
/// the material. `None` when the face is not flat or has an edge that is neither a line nor a
/// circle's arc.
pub(super) fn outline_sketch(face: &Face) -> Option<(Frame, Vec<Value>)> {
    let Surface::Plane { origin, normal } = face.surface else {
        return None;
    };
    let helper = if normal[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let across = cross(helper, normal);
    let x = scale(across, norm(across).recip());
    let y = cross(normal, x);
    let at = |point: V3| {
        let offset = sub(point, origin);
        json!({"u": dot(offset, x), "v": dot(offset, y)})
    };
    let mut entities = Vec::new();
    for (index, edge) in face.edges.iter().enumerate() {
        let geometry = match &edge.curve {
            Curve::Line { start, end } => {
                json!({"kind": "line", "start": at(*start), "end": at(*end)})
            }
            Curve::Arc {
                center,
                u,
                v,
                from,
                to,
            } => {
                let radius = norm(*u);
                if (radius - norm(*v)).abs() > NEAR {
                    return None;
                }
                if to - from >= std::f64::consts::TAU - ANGLE {
                    json!({"kind": "circle", "center": at(*center), "radius": radius})
                } else {
                    let angle = |parameter: f64| {
                        let offset = sub(arc_point(*center, *u, *v, parameter), *center);
                        dot(offset, y).atan2(dot(offset, x))
                    };
                    // A sketch arc turns counter-clockwise about the sketch normal.
                    let (first, last) = if dot(cross(*u, *v), normal) > 0.0 {
                        (*from, *to)
                    } else {
                        (*to, *from)
                    };
                    let start = angle(first);
                    let mut end = angle(last);
                    if end < start {
                        end += std::f64::consts::TAU;
                    }
                    json!({"kind": "arc", "center": at(*center), "radius": radius,
                        "start_angle": start, "end_angle": end})
                }
            }
            Curve::Other(_) => return None,
        };
        entities.push(
            json!({"id": format!("face-edge-{index}"), "construction": false,
            "geometry": geometry}),
        );
    }
    (!entities.is_empty()).then_some(((origin, x, y), entities))
}

fn vector(value: &Value) -> Option<V3> {
    Some([
        value.get("x")?.as_f64()?,
        value.get("y")?.as_f64()?,
        value.get("z")?.as_f64()?,
    ])
}

/// The rows of one kind of a recorded body, by identity.
fn table<'a>(topology: &'a Value, kind: &str) -> BTreeMap<&'a str, &'a Value> {
    topology
        .get(kind)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| Some((row.get("id")?.as_str()?, row)))
        .collect()
}

struct Tables<'a> {
    loops: BTreeMap<&'a str, &'a Value>,
    coedges: BTreeMap<&'a str, &'a Value>,
    edges: BTreeMap<&'a str, &'a Value>,
    curves: BTreeMap<&'a str, &'a Value>,
    surfaces: BTreeMap<&'a str, &'a Value>,
    vertices: BTreeMap<&'a str, &'a Value>,
    points: BTreeMap<&'a str, &'a Value>,
}

impl<'a> Tables<'a> {
    fn linked(
        row: &Value,
        pointer: &str,
        in_table: &BTreeMap<&'a str, &'a Value>,
    ) -> Option<&'a Value> {
        in_table.get(row.pointer(pointer)?.as_str()?).copied()
    }

    fn surface(&self, face: &Value) -> Option<Surface> {
        let geometry = Self::linked(face, "/surface", &self.surfaces)?.get("geometry")?;
        let reversed = face.get("sense").and_then(Value::as_str) == Some("reversed");
        let other = || Surface::Other {
            stored: geometry.to_string(),
            inward: reversed,
        };
        let Some(value) = geometry.get("value") else {
            return Some(other());
        };
        let at = |name: &str| value.get(name).and_then(vector);
        let size = |name: &str| value.get(name).and_then(Value::as_f64);
        Some(match value.get("kind").and_then(Value::as_str) {
            Some("plane") => Surface::Plane {
                origin: at("origin")?,
                normal: scale(at("normal")?, if reversed { -1.0 } else { 1.0 }),
            },
            Some("cylinder") => Surface::Cylinder {
                origin: at("origin")?,
                axis: at("axis")?,
                radius: size("radius")?,
                inward: reversed,
            },
            Some("sphere") => Surface::Sphere {
                center: at("center")?,
                radius: size("radius")?,
                inward: reversed,
            },
            // A negative tube radius is how the source turns a torus inside out.
            Some("torus") => Surface::Torus {
                center: at("center")?,
                axis: at("axis")?,
                major: size("major_radius")?,
                minor: size("minor_radius")?.abs(),
                inward: reversed != (size("minor_radius")? < 0.0),
            },
            _ => other(),
        })
    }

    fn end(&self, edge: &Value, which: &str) -> Option<V3> {
        let vertex = Self::linked(edge, which, &self.vertices)?;
        Self::linked(vertex, "/point", &self.points)?
            .get("position")
            .and_then(vector)
    }

    fn curve(&self, edge: &Value) -> Option<Curve> {
        let geometry = Self::linked(edge, "/carrier/curve", &self.curves)?.get("geometry")?;
        let range = edge.pointer("/carrier/param_range");
        let other = || Curve::Other(format!("{geometry}{range:?}"));
        let Some(value) = geometry.get("value") else {
            return Some(other());
        };
        let at = |name: &str| value.get(name).and_then(vector);
        let size = |name: &str| value.get(name).and_then(Value::as_f64);
        let span = || {
            Some((
                range?.get(0).and_then(Value::as_f64)?,
                range?.get(1).and_then(Value::as_f64)?,
            ))
        };
        Some(match value.get("kind").and_then(Value::as_str) {
            Some("line") => Curve::Line {
                start: self.end(edge, "/ends/start")?,
                end: self.end(edge, "/ends/end")?,
            },
            Some(kind @ ("circle" | "ellipse")) => {
                let (from, to) = span()?;
                let (toward, major, minor) = if kind == "circle" {
                    (at("ref_direction")?, size("radius")?, size("radius")?)
                } else {
                    (
                        at("major_direction")?,
                        size("major_radius")?,
                        size("minor_radius")?,
                    )
                };
                Curve::Arc {
                    center: at("center")?,
                    u: scale(toward, major),
                    v: scale(cross(at("axis")?, toward), minor),
                    from,
                    to,
                }
            }
            _ => other(),
        })
    }

    fn face(&self, row: &Value) -> Option<Face> {
        let loops = row.get("loops")?;
        let listed = ["loops", "inner"]
            .iter()
            .filter_map(|key| loops.get(*key).and_then(Value::as_array))
            .flatten()
            .chain(loops.get("outer"));
        let mut edges = Vec::new();
        for id in listed {
            let ring = self.loops.get(id.as_str()?)?;
            for id in ring.pointer("/boundary/coedges")?.as_array()? {
                let coedge = self.coedges.get(id.as_str()?)?;
                let id = coedge.get("edge")?.as_str()?;
                edges.push(Edge {
                    id: id.to_owned(),
                    curve: self.curve(self.edges.get(id)?)?,
                });
            }
        }
        Some(Face {
            slot: super::recorded::slot(row.get("id")?.as_str()?)?,
            surface: self.surface(row)?,
            edges,
        })
    }
}

/// The faces of the recorded `bodies` (rows of `history_bodies`) of one side of a step. `None`
/// when a body is placed by a transform of its own or any face cannot be read in full: a step
/// is not judged on part of its bodies.
pub(super) fn shape(bodies: &[&Value]) -> Option<Shape> {
    let mut shape = Shape {
        bodies: bodies.len(),
        faces: Vec::new(),
    };
    for body in bodies {
        let topology = body.get("topology")?;
        if !super::recovered_profile::unmoved(topology.pointer("/body/transform")) {
            return None;
        }
        let tables = Tables {
            loops: table(topology, "loops"),
            coedges: table(topology, "coedges"),
            edges: table(topology, "edges"),
            curves: table(topology, "curves"),
            surfaces: table(topology, "surfaces"),
            vertices: table(topology, "vertices"),
            points: table(topology, "points"),
        };
        for row in topology.get("faces")?.as_array()? {
            if shape.faces.len() >= FACES {
                return None;
            }
            shape.faces.push(tables.face(row)?);
        }
    }
    (!shape.faces.is_empty()).then_some(shape)
}

#[cfg(test)]
#[path = "delete_rule_tests.rs"]
mod tests;
