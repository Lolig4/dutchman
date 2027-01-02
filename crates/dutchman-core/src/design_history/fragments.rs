//! Conservative analytic reconstruction of design fragment references.
use super::{scalar, text};
use serde_json::{json, Value};
use std::{collections::BTreeMap, f64::consts::TAU};
#[path = "separate_loops.rs"]
mod separate;
const EPS: f64 = 1e-7;
type P = (f64, f64);
fn sub(a: P, b: P) -> P {
    (a.0 - b.0, a.1 - b.1)
}
fn dot(a: P, b: P) -> f64 {
    a.0 * b.0 + a.1 * b.1
}
fn cross(a: P, b: P) -> f64 {
    a.0 * b.1 - a.1 * b.0
}
fn near(a: P, b: P) -> bool {
    let d = sub(a, b);
    dot(d, d) <= EPS * EPS
}
fn point(v: &Value) -> Result<P, String> {
    Ok((scalar(v, "u")?, scalar(v, "v")?))
}
#[derive(Clone, Copy, PartialEq)]
struct Ellipse {
    center: P,
    axis: P,
    radii: P,
    start: f64,
    end: f64,
    closed: bool,
}
impl Ellipse {
    fn local(self, p: P) -> P {
        let d = sub(p, self.center);
        (
            dot(d, self.axis) / self.radii.0,
            cross(self.axis, d) / self.radii.1,
        )
    }
    fn world(self, p: P) -> P {
        let (x, y) = (p.0 * self.radii.0, p.1 * self.radii.1);
        (
            self.center.0 + self.axis.0 * x - self.axis.1 * y,
            self.center.1 + self.axis.1 * x + self.axis.0 * y,
        )
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Curve {
    Line(P, P),
    Round(P, f64, f64, f64, bool),
    Oval(Ellipse),
}
impl Curve {
    fn read(v: &Value) -> Result<Self, String> {
        let p = |k| point(v.get(k).unwrap_or(&Value::Null));
        match text(v, "kind") {
            Some("line") => Ok(Self::Line(p("start")?, p("end")?)),
            Some("circle" | "arc") => {
                let closed = text(v, "kind") == Some("circle");
                let a = if closed {
                    0.
                } else {
                    scalar(v, "start_angle")?
                };
                let b = if closed {
                    TAU
                } else {
                    a + (scalar(v, "end_angle")? - a).rem_euclid(TAU)
                };
                let r = scalar(v, "radius")?;
                if r <= EPS {
                    return Err("fragment circle radius is too small".into());
                }
                Ok(Self::Round(p("center")?, r, a, b, closed))
            }
            Some("ellipse") => {
                let angle = scalar(v, "major_angle")?;
                let radii = (scalar(v, "major_radius")?, scalar(v, "minor_radius")?);
                if radii.0 <= EPS || radii.1 <= EPS || radii.1 > radii.0 {
                    return Err("fragment ellipse radii are not supported yet".into());
                }
                let (start, end, closed) = match v.get("bounds") {
                    None => (0., TAU, true),
                    Some(bounds) => {
                        let [start, end] = bounds
                            .as_array()
                            .map(Vec::as_slice)
                            .ok_or("fragment ellipse bounds are missing")?
                        else {
                            return Err("fragment ellipse bounds are missing".into());
                        };
                        let start = start.as_f64().ok_or("fragment ellipse start is missing")?;
                        let end = end.as_f64().ok_or("fragment ellipse end is missing")?;
                        if end <= start || end - start > TAU {
                            return Err("fragment ellipse interval is not supported yet".into());
                        }
                        (start, end, false)
                    }
                };
                Ok(Self::Oval(Ellipse {
                    center: p("center")?,
                    axis: (angle.cos(), angle.sin()),
                    radii,
                    start,
                    end,
                    closed,
                }))
            }
            other => Err(format!(
                "fragment intersections with {} are not supported yet",
                other.unwrap_or("unstated curves")
            )),
        }
    }
    // Only equivalent bounded carriers can share fragment numbering.
    fn same_carrier(self, other: Self) -> bool {
        match (self, other) {
            (Self::Line(a, b), Self::Line(c, d)) => {
                !near(a, b) && ((near(a, c) && near(b, d)) || (near(a, d) && near(b, c)))
            }
            // CADIR angles need not share a parameter origin. A full-turn
            // offset describes the same bounded arc, including its direction.
            // Require exact periodic equality here; nearby arcs are not duplicates.
            (Self::Round(c, r, a, b, closed), Self::Round(d, s, x, y, other_closed)) => {
                c == d
                    && r == s
                    && closed == other_closed
                    && (a - x).rem_euclid(TAU) == 0.
                    && (b - y).rem_euclid(TAU) == 0.
            }
            _ => self == other,
        }
    }
    // Whether two lines on one line, or two arcs on one circle, run together
    // over some length. Meeting end to end is not sharing.
    fn shares_stretch(self, other: Self) -> bool {
        match (self, other) {
            (Self::Line(p, q), Self::Line(r, s)) => {
                let d = sub(q, p);
                let length = dot(d, d);
                if length <= EPS * EPS || cross(d, sub(s, r)).abs() >= EPS {
                    return false;
                }
                let off = EPS * length.sqrt().min(1.);
                if [r, s].iter().any(|x| cross(sub(*x, p), d).abs() >= off) {
                    return false;
                }
                let along = |x| dot(sub(x, p), d) / length;
                let (from, to) = (along(r), along(s));
                (from.max(to).min(1.) - from.min(to).max(0.)) * length.sqrt() > EPS
            }
            (Self::Round(c, r, a, b, closed), Self::Round(d, s, x, y, other_closed)) => {
                if !one_circle(c, r, d, s) {
                    return false;
                }
                if closed || other_closed {
                    return true;
                }
                // The other arc may run past a full turn and meet this one again.
                let (width, offset) = (b - a, (x - a).rem_euclid(TAU));
                let end = offset + (y - x);
                let shared = (end.min(width) - offset).max(0.) + (end - TAU).min(width).max(0.);
                shared * r > EPS
            }
            _ => false,
        }
    }
    // Curves on one carrier have no crossing: the ends of the other one cut this
    // one, and a full circle has none. `None` leaves the pair to `intersections`.
    fn cut_ends(self, other: Self) -> Option<Vec<P>> {
        let one_carrier = match (self, other) {
            (Self::Line(..), Self::Line(..)) => self.shares_stretch(other),
            (Self::Round(c, r, ..), Self::Round(d, s, ..)) => one_circle(c, r, d, s),
            _ => false,
        };
        one_carrier.then(|| {
            if other.closed() {
                return vec![];
            }
            let (a, b) = other.bounds();
            vec![other.at(a), other.at(b)]
        })
    }
    // The part of this curve between two parameters.
    fn span(self, a: f64, b: f64) -> Self {
        match self {
            Self::Line(..) => Self::Line(self.at(a), self.at(b)),
            Self::Round(c, r, ..) => Self::Round(c, r, a, b, false),
            Self::Oval(e) => Self::Oval(Ellipse {
                start: a,
                end: b,
                closed: false,
                ..e
            }),
        }
    }
    fn coincident_refusal(self) -> &'static str {
        match self {
            Self::Round(..) => "coincident fragment circles are not supported yet",
            _ => "coincident fragment carriers are not supported yet",
        }
    }
    fn bounds(self) -> (f64, f64) {
        match self {
            Self::Line(..) => (0., 1.),
            Self::Round(_, _, a, b, _) => (a, b),
            Self::Oval(e) => (e.start, e.end),
        }
    }
    fn closed(self) -> bool {
        matches!(
            self,
            Self::Round(_, _, _, _, true) | Self::Oval(Ellipse { closed: true, .. })
        )
    }
    fn at(self, t: f64) -> P {
        match self {
            Self::Line(a, b) => (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)),
            Self::Round(c, r, ..) => (c.0 + r * t.cos(), c.1 + r * t.sin()),
            Self::Oval(e) => e.world((t.cos(), t.sin())),
        }
    }
    fn parameter(self, p: P) -> Option<f64> {
        let (a, b) = self.bounds();
        let t = match self {
            Self::Line(x, y) => {
                let d = sub(y, x);
                if dot(d, d) <= EPS * EPS {
                    return None;
                }
                dot(sub(p, x), d) / dot(d, d)
            }
            Self::Round(c, _, start, ..) => start + (p.1 - c.1).atan2(p.0 - c.0).sub_angle(start),
            Self::Oval(e) => {
                let p = e.local(p);
                e.start + p.1.atan2(p.0).sub_angle(e.start)
            }
        };
        (t >= a - EPS && t <= b + EPS).then_some(t.clamp(a, b))
    }
}
// Fragment ends are in carrier parameter direction, independent of use direction.
fn stated_span(c: Curve, ends: &Value) -> Result<(f64, f64), String> {
    let pair = ends.as_array().ok_or("fragment ends are not stated")?;
    let [start, end] = pair.as_slice() else {
        return Err("fragment ends must state two points".into());
    };
    let start = point(start)?;
    let end = point(end)?;
    // An angle a rounding error below an open arc's start reads as almost a full turn, so an end
    // that is the carrier's own end is taken from the carrier.
    let (first, last) = c.bounds();
    let parameter = |p, own: f64| {
        if !c.closed() && near(c.at(own), p) {
            return Ok(own);
        }
        c.parameter(p)
            .filter(|t| near(c.at(*t), p))
            .ok_or("fragment ends do not lie on their carrier")
    };
    let a = parameter(start, first)?;
    let mut b = parameter(end, last)?;
    if near(start, end) {
        return Err("coincident fragment ends do not state a unique span yet".into());
    }
    if c.closed() && b < a {
        b += TAU;
    }
    if b <= a {
        return Err("fragment ends oppose their carrier parameter direction".into());
    }
    Ok((a, b))
}

trait Angle {
    fn sub_angle(self, a: f64) -> f64;
}
impl Angle for f64 {
    fn sub_angle(self, a: f64) -> f64 {
        (self - a).rem_euclid(TAU)
    }
}
fn one_circle(c: P, r: f64, d: P, s: f64) -> bool {
    let delta = sub(d, c);
    dot(delta, delta).sqrt() <= EPS && (r - s).abs() <= EPS
}
// Each ellipse lies inside its major-radius circle and contains its minor-radius
// disk. Strict separation of these disks proves that the boundaries cannot meet.
fn separated(c: P, radii: P, d: P, other: P) -> bool {
    let delta = sub(d, c);
    let distance = delta.0.hypot(delta.1);
    distance.is_finite()
        && (distance > radii.0 + other.0 + EPS
            || distance + other.0 < radii.1 - EPS
            || distance + radii.0 < other.1 - EPS)
}

fn intersections(a: Curve, b: Curve) -> Result<Vec<P>, String> {
    match (a, b) {
        (Curve::Line(p, q), Curve::Oval(e)) => {
            let p = e.local(p);
            let q = e.local(q);
            if ![p.0, p.1, q.0, q.1]
                .iter()
                .all(|n| n.is_finite() && n.abs() <= 1e50)
            {
                return Err("fragment ellipse intersection exceeds the supported size".into());
            }
            let points =
                intersections(Curve::Line(p, q), Curve::Round((0., 0.), 1., 0., TAU, true))?;
            let points: Vec<_> = points.into_iter().map(|p| e.world(p)).collect();
            if points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
                return Err("fragment ellipse intersection exceeds the supported size".into());
            }
            Ok(points)
        }
        (Curve::Oval(_), Curve::Line(..)) => intersections(b, a),
        (Curve::Oval(e), Curve::Oval(f)) if e.axis == f.axis && e.radii == f.radii => {
            let center = e.local(f.center);
            if ![center.0, center.1]
                .iter()
                .all(|n| n.is_finite() && n.abs() <= 1e50)
            {
                return Err("ellipse intersection exceeds the supported size".into());
            }
            let points = intersections(
                Curve::Round((0., 0.), 1., 0., TAU, true),
                Curve::Round(center, 1., 0., TAU, true),
            )
            .map_err(|reason| {
                if reason.contains("coincident") {
                    "coincident ellipse curves are not supported yet".to_owned()
                } else {
                    reason
                }
            })?;
            let points: Vec<_> = points.into_iter().map(|p| e.world(p)).collect();
            if points.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
                return Err("ellipse intersection exceeds the supported size".into());
            }
            Ok(points)
        }
        (Curve::Oval(e), Curve::Oval(f)) if separated(e.center, e.radii, f.center, f.radii) => {
            Ok(vec![])
        }
        (Curve::Oval(e), Curve::Oval(f))
            if e.center == f.center
                && e.axis == f.axis
                && ((e.radii.0 < f.radii.0 - EPS && e.radii.1 < f.radii.1 - EPS)
                    || (f.radii.0 < e.radii.0 - EPS && f.radii.1 < e.radii.1 - EPS)) =>
        {
            Ok(vec![])
        }
        (Curve::Oval(e), Curve::Round(c, r, ..)) | (Curve::Round(c, r, ..), Curve::Oval(e))
            if separated(e.center, e.radii, c, (r, r)) =>
        {
            Ok(vec![])
        }
        (Curve::Oval(_), _) | (_, Curve::Oval(_)) => {
            Err("intersections between these ellipse curves are not supported yet".into())
        }
        (Curve::Line(p, q), Curve::Line(r, s)) => {
            let d = sub(q, p);
            let e = sub(s, r);
            let det = cross(d, e);
            if det.abs() < EPS {
                let length = dot(d, d);
                if cross(sub(r, p), d).abs() < EPS {
                    // Collinear segments that are apart, or meet end to end, cut nothing.
                    let along = |point| dot(sub(point, p), d) / length;
                    let (from, to) = (along(r), along(s));
                    let shared = from.max(to).min(1.) - from.min(to).max(0.);
                    if length <= EPS * EPS || shared * length.sqrt() > EPS {
                        return Err("coincident fragment carriers are not supported yet".into());
                    }
                }
                return Ok(vec![]);
            }
            Ok(vec![a.at(cross(sub(r, p), e) / det)])
        }
        (Curve::Line(p, q), Curve::Round(c, r, ..)) => {
            let d = sub(q, p);
            let f = sub(p, c);
            let aa = dot(d, d);
            if aa <= EPS * EPS {
                return Err("a fragment carrier has zero length".into());
            }
            let bb = 2. * dot(f, d);
            let disc = bb * bb - 4. * aa * (dot(f, f) - r * r);
            if disc < 0. {
                return Ok(vec![]);
            }
            Ok(vec![
                a.at((-bb - disc.sqrt()) / (2. * aa)),
                a.at((-bb + disc.sqrt()) / (2. * aa)),
            ])
        }
        (Curve::Round(..), Curve::Line(..)) => intersections(b, a),
        (Curve::Round(c, r, ..), Curve::Round(d, s, ..)) => {
            let delta = sub(d, c);
            let length = dot(delta, delta).sqrt();
            if length <= EPS {
                if (r - s).abs() <= EPS {
                    return Err("coincident fragment circles are not supported yet".into());
                }
                return Ok(vec![]);
            }
            if length > r + s + EPS || length < (r - s).abs() - EPS {
                return Ok(vec![]);
            }
            let x = (r * r - s * s + length * length) / (2. * length);
            let h = (r * r - x * x).max(0.).sqrt();
            let base = (c.0 + x * delta.0 / length, c.1 + x * delta.1 / length);
            Ok(vec![
                (base.0 - h * delta.1 / length, base.1 + h * delta.0 / length),
                (base.0 + h * delta.1 / length, base.1 - h * delta.0 / length),
            ])
        }
    }
}
/// What one stated boundary means.
#[derive(Debug, PartialEq)]
pub(super) enum Loops {
    /// One closed loop.
    One(Value),
    /// One loop around all the others, which are its holes.
    Holed { outer: Value, holes: Vec<Value> },
    /// Loops side by side, each the outline of its own region.
    Several(Vec<Value>),
}

/// The curves a boundary of whole carriers names. `None` when it names another curve family,
/// which keeps its existing whole-loop representation.
fn whole_carriers(
    boundary: &Value,
    geometries: &BTreeMap<String, Value>,
) -> Result<Option<BTreeMap<String, Value>>, String> {
    let edges = boundary
        .as_array()
        .ok_or("the selected boundary is not stated")?;
    if edges.is_empty() {
        return Err("it selects a sketch profile that does not exist".into());
    }
    if edges.len() > 4096 {
        return Err("the selected boundary exceeds the supported size".into());
    }
    let mut selected = BTreeMap::new();
    for edge in edges {
        let id = text(edge, "entity").ok_or("a region boundary has no curve")?;
        let geometry = geometries
            .get(id)
            .ok_or("a region boundary curve is not stated")?;
        if !matches!(
            text(geometry, "kind"),
            Some("line" | "arc" | "circle" | "ellipse")
        ) {
            return Ok(None);
        }
        selected.insert(id.to_owned(), geometry.clone());
    }
    Ok(Some(selected))
}

fn without_intervals(mut ring: Value) -> Value {
    for edge in ring.as_array_mut().into_iter().flatten() {
        if let Some(fields) = edge.as_object_mut() {
            fields.remove("interval");
        }
    }
    ring
}

fn whole_result(ring: Value, selected: &BTreeMap<String, Value>, hole: bool) -> Value {
    let mut result = without_intervals(ring);
    let closed_hole = hole
        && selected.len() == 1
        && selected.values().next().is_some_and(|g| {
            text(g, "kind") == Some("circle")
                || (text(g, "kind") == Some("ellipse") && g.get("bounds").is_none())
        });
    // A single closed hole has no endpoint to determine its direction;
    // its interior lies on the opposite side from the outer boundary.
    if closed_hole {
        for edge in result.as_array_mut().into_iter().flatten() {
            if let Some(fields) = edge.as_object_mut() {
                fields.insert("reversed".into(), json!(true));
            }
        }
    }
    result
}

/// Whole CurveRefs omit direction. Recover it from a unique endpoint chain,
/// without turning whole carriers into trimmed operands or considering unpicked
/// curves. Other curve families retain their existing whole-loop representation.
pub(super) fn whole_ring(
    boundary: &Value,
    geometries: &BTreeMap<String, Value>,
    hole: bool,
) -> Result<Value, String> {
    let Some(selected) = whole_carriers(boundary, geometries)? else {
        return Ok(boundary.clone());
    };
    Ok(whole_result(ring(boundary, &selected)?, &selected, hole))
}

/// [`whole_ring`] for a boundary that may state several separate closed loops.
pub(super) fn whole_loops(
    boundary: &Value,
    geometries: &BTreeMap<String, Value>,
    hole: bool,
) -> Result<Loops, String> {
    let Some(selected) = whole_carriers(boundary, geometries)? else {
        return Ok(Loops::One(boundary.clone()));
    };
    Ok(match loops(boundary, &selected, false)? {
        Loops::One(ring) => Loops::One(whole_result(ring, &selected, hole)),
        Loops::Holed { outer, holes } => Loops::Holed {
            outer: without_intervals(outer),
            holes: holes.into_iter().map(without_intervals).collect(),
        },
        Loops::Several(rings) => Loops::Several(rings.into_iter().map(without_intervals).collect()),
    })
}

/// Two curves of one ring may meet this close to an end of both, in millimeters. Where a line
/// runs into an arc without a corner, a rounding of 1e-9 moves the computed point by up to 1e-4.
const JOINT: f64 = 1e-3;

/// Whether the curves of a ring meet only where their ends join. `whole_ring` follows the ends
/// and does not see two sides that cross, as in a bow tie. A pair with a curve of another
/// family, such as a spline, stays unchecked, as `whole_ring` leaves it.
pub(super) fn meets_only_at_ends(geometries: &BTreeMap<String, Value>) -> Result<(), String> {
    let mut curves = Vec::new();
    for geometry in geometries.values() {
        if !matches!(
            text(geometry, "kind"),
            Some("line" | "arc" | "circle" | "ellipse")
        ) {
            continue;
        }
        let curve = Curve::read(geometry)?;
        if matches!(curve, Curve::Line(a, b) if near(a, b)) {
            return Err("a boundary line has no length".into());
        }
        curves.push(curve);
    }
    let at_end = |curve: Curve, p: P| {
        let (a, b) = curve.bounds();
        !curve.closed()
            && [a, b].into_iter().any(|end| {
                let d = sub(curve.at(end), p);
                dot(d, d) <= JOINT * JOINT
            })
    };
    for (index, a) in curves.iter().enumerate() {
        for b in curves.iter().skip(index + 1) {
            if a.shares_stretch(*b) {
                return Err("two boundary curves run along each other".into());
            }
            // Two arcs of one circle that share no stretch meet only at their ends.
            if a.cut_ends(*b).is_some() {
                continue;
            }
            let crossed = intersections(*a, *b)?.into_iter().any(|p| {
                a.parameter(p).is_some()
                    && b.parameter(p).is_some()
                    && !(at_end(*a, p) && at_end(*b, p))
            });
            if crossed {
                return Err("two boundary curves cross or touch between their ends".into());
            }
        }
    }
    Ok(())
}

/// How far apart two loose ends of one boundary may lie, in millimeters: curves drawn onto each
/// other keep a rounding of the sketch's own solution between their ends.
const LOOSE: f64 = 10. * EPS;

/// Joins the ends no other use meets, where exactly two of them lie together: each is then the
/// only one the other can continue in.
fn join_loose_ends(uses: &mut [(Value, P, P)]) {
    let ends: Vec<(usize, bool, P)> = uses
        .iter()
        .enumerate()
        .filter(|(_, (_, a, b))| !near(*a, *b))
        .flat_map(|(i, (_, a, b))| [(i, false, *a), (i, true, *b)])
        .collect();
    let met = |i: usize, p: P| ends.iter().any(|(j, _, q)| *j != i && near(p, *q));
    let loose: Vec<_> = ends.iter().filter(|(i, _, p)| !met(*i, *p)).collect();
    let within = |p: P, q: P| {
        let d = sub(p, q);
        dot(d, d) <= LOOSE * LOOSE
    };
    for (i, _, p) in &loose {
        let close: Vec<_> = loose.iter().filter(|(_, _, q)| within(*p, *q)).collect();
        let [(j, _, _), (k, last, _)] = close.as_slice() else {
            continue;
        };
        // The later of the two moves onto the earlier, once.
        if j != i || j == k {
            continue;
        }
        if let Some((_, a, b)) = uses.get_mut(*k) {
            *(if *last { b } else { a }) = *p;
        }
    }
}

// Diagnose only after the existing chain proof fails. These counts never select
// a continuation or change the tolerance. Endpoint neighborhoods are not merged:
// tolerance proximity need not be transitive.
fn boundary_failure(uses: &[(Value, P, P)], duplicates: usize) -> String {
    let mut unmatched = 0;
    let mut close = 0;
    let mut junctions = Vec::new();
    let mut missing = 0;
    let mut degrees = Vec::new();
    for (i, (_, a, b)) in uses.iter().enumerate() {
        if ![a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()) {
            missing += 1;
        }
        let mut degree = 0;
        for p in [a, b] {
            let neighbors: Vec<_> = uses
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .flat_map(|(_, (_, c, d))| [c, d])
                .collect();
            let count = neighbors.iter().filter(|q| near(***q, *p)).count();
            degree += count;
            if count == 0 && !near(*a, *b) {
                unmatched += 1;
                if neighbors.iter().any(|q| {
                    let d = sub(**q, *p);
                    dot(d, d) <= 100. * EPS * EPS
                }) {
                    close += 1;
                }
            }
            if count > 1 && !junctions.iter().any(|q| near(*q, *p)) {
                junctions.push(*p);
            }
        }
        degrees.push(degree);
    }
    let mut visited = vec![false; uses.len()];
    let mut loops = 0;
    for (i, _) in uses.iter().enumerate() {
        if visited.get(i) == Some(&true) {
            continue;
        }
        let mut pending = vec![i];
        let mut closed = true;
        while let Some(j) = pending.pop() {
            if visited.get(j) == Some(&true) {
                continue;
            }
            let Some(seen) = visited.get_mut(j) else {
                continue;
            };
            *seen = true;
            let Some((_, c, d)) = uses.get(j) else {
                continue;
            };
            closed &= degrees.get(j) == Some(&2) || (near(*c, *d) && degrees.get(j) == Some(&0));
            for (k, (_, e, f)) in uses.iter().enumerate() {
                if k != j && (near(*c, *e) || near(*c, *f) || near(*d, *e) || near(*d, *f)) {
                    pending.push(k);
                }
            }
        }
        if closed {
            loops += 1;
        }
    }
    format!(
        "fragment boundary is not uniquely closed: unmatched ends={unmatched} (nearest other end within 10 times sketch tolerance={close}, farther={}); junctions with more than two incident ends={}; fragments with missing ends={missing}; duplicate fragments={duplicates}; separate closed loops={loops}; a stated use direction or guaranteed traversal order is not available to resolve ambiguity yet",
        unmatched - close,
        junctions.len()
    )
}

/// The boundary as one closed loop.
pub(super) fn ring(
    boundary: &Value,
    geometries: &BTreeMap<String, Value>,
) -> Result<Value, String> {
    let read = uses(boundary, geometries)?;
    chain(read.rows, read.duplicates)
}

/// [`ring`] for a boundary that may state several separate closed loops. With `rounding`, loose
/// ends that lie together within [`LOOSE`] close it too: only for a feature whose result is
/// compared with the bodies its source stores.
pub(super) fn loops(
    boundary: &Value,
    geometries: &BTreeMap<String, Value>,
    rounding: bool,
) -> Result<Loops, String> {
    let mut read = uses(boundary, geometries)?;
    if rounding {
        join_loose_ends(&mut read.rows);
    }
    match chain(read.rows.clone(), read.duplicates) {
        Ok(ring) => Ok(Loops::One(ring)),
        // Two picks of one piece leave no proof that every loop was meant once.
        Err(reason) if read.duplicates > 0 => Err(reason),
        Err(reason) => separate::read(&read.rows, &read.spans).unwrap_or(Err(reason)),
    }
}

/// The uses of a boundary, each with its ends in use direction.
struct Uses {
    rows: Vec<(Value, P, P)>,
    /// The carrier and the used part of it, for each entry of `rows`.
    spans: Vec<(Curve, Curve)>,
    duplicates: usize,
}

fn uses(boundary: &Value, geometries: &BTreeMap<String, Value>) -> Result<Uses, String> {
    let edges = boundary
        .as_array()
        .ok_or("the fragment boundary is not stated")?;
    if edges.is_empty() || edges.len() > 4096 || geometries.len() > 4096 {
        return Err("the fragment arrangement exceeds the supported size".into());
    }
    let missing_ends = geometries
        .values()
        .filter(|g| {
            text(g, "kind") == Some("line")
                && ["start", "end"]
                    .iter()
                    .any(|key| g.get(*key).and_then(|v| point(v).ok()).is_none())
        })
        .count();
    if missing_ends > 0 {
        return Err(format!(
            "fragment boundary has fragments with missing ends={missing_ends}"
        ));
    }
    // A curve of a kind not read here stops only what needs it: a piece of it, and a piece whose
    // ends are not stated, as it may cut that one.
    let (mut curves, mut unread) = (BTreeMap::new(), BTreeMap::new());
    for (id, geometry) in geometries {
        // Sketch points have no span and cannot split a profile carrier. A point
        // named by a boundary still fails the carrier lookup below.
        if text(geometry, "kind") == Some("point") {
            continue;
        }
        match Curve::read(geometry) {
            Ok(curve) => drop(curves.insert(id.clone(), curve)),
            Err(why) => drop(unread.insert(id.as_str(), format!("entity {id}: {why}"))),
        }
    }
    let mut uses = Vec::new();
    let mut spans: Vec<(Curve, Curve)> = Vec::new();
    let mut duplicates = 0;
    for edge in edges {
        let id = text(edge, "entity").ok_or("a fragment has no carrier")?;
        let c = *curves.get(id).ok_or_else(|| {
            let why = unread.get(id).cloned();
            why.unwrap_or_else(|| format!("fragment carrier {id} is not stated"))
        })?;
        let (mut a, mut b) = c.bounds();
        if let Some(f) = edge.get("fragment") {
            let k = f
                .get("index")
                .and_then(Value::as_u64)
                .ok_or("a fragment index is not stated")?;
            let n = f
                .get("count")
                .and_then(Value::as_u64)
                .ok_or("a fragment count is not stated")?;
            if n == 0 || n > 4096 || k >= n {
                return Err(format!("fragment {id} has an unsupported index or count"));
            }
            if let Some(ends) = f.get("ends") {
                (a, b) = stated_span(c, ends)?;
            } else {
                if let Some(why) = unread.values().next() {
                    return Err(why.clone());
                }
                let mut cuts = Vec::new();
                for (other, d) in &curves {
                    if other == id || c.same_carrier(*d) {
                        continue;
                    }
                    let points = match c.cut_ends(*d) {
                        Some(ends) => ends,
                        None => intersections(c, *d)?
                            .into_iter()
                            .filter(|p| d.parameter(*p).is_some())
                            .collect(),
                    };
                    for p in points {
                        if let Some(t) = c.parameter(p) {
                            // A cut at the seam of a closed curve is its origin,
                            // never the end of a full turn.
                            if c.closed() {
                                cuts.push(if near(c.at(t), c.at(a)) { a } else { t })
                            } else if t > a + EPS && t < b - EPS {
                                cuts.push(t)
                            }
                        }
                    }
                }
                cuts.sort_by(f64::total_cmp);
                cuts.dedup_by(|x, y| near(c.at(*x), c.at(*y)));
                // A single explicit fragment of an unsplit closed carrier starts at
                // its own parameter origin. Intersected carriers still need cut proof.
                if c.closed() && n == 1 && cuts.is_empty() {
                    cuts.push(a);
                }
                let expected = if c.closed() { n } else { n - 1 };
                if cuts.len() as u64 != expected {
                    if std::env::var_os("DUTCHMAN_REGION_COUNTS").is_some() {
                        eprintln!(
                        "REGION_COUNTS cut_proof closed={} index={} count={} expected={} found={}",
                        c.closed(),
                        k,
                        n,
                        expected,
                        cuts.len()
                    );
                    }
                    // With an overlap on this curve, the count is what proves the
                    // cuts, so the refusal keeps the overlap's name.
                    if curves.iter().any(|(other, d)| {
                        other != id && !c.same_carrier(*d) && c.shares_stretch(*d)
                    }) {
                        return Err(format!(
                        "{}: fragment {id} states a piece count the overlap does not give: expected {expected} cuts, found {}",
                        c.coincident_refusal(),
                        cuts.len()
                    ));
                    }
                    return Err(format!(
                        "fragment {id} cut count mismatch: expected {expected}, found {}",
                        cuts.len()
                    ));
                }
                if c.closed() {
                    let first = *cuts.first().ok_or("a closed fragment has no cuts")?;
                    cuts.push(first + TAU);
                } else {
                    cuts.insert(0, a);
                    cuts.push(b);
                }
                let i = usize::try_from(k).map_err(|_| "the fragment index is too large")?;
                a = *cuts.get(i).ok_or("the fragment start is missing")?;
                b = *cuts.get(i + 1).ok_or("the fragment end is missing")?;
            }
        }
        // Several picks can name the same bounded carrier and interval. Keep
        // one operand, but never collapse distinct spans merely by endpoints
        // (the two halves of a circle have the same endpoints).
        let duplicate = uses.iter().any(|(row, start, end): &(Value, P, P)| {
            let Some(other) = text(row, "entity").and_then(|id| curves.get(id)) else {
                return false;
            };
            let midpoint = row
                .get("interval")
                .and_then(Value::as_array)
                .and_then(|v| Some((v.first()?.as_f64()? + v.get(1)?.as_f64()?) / 2.));
            c.same_carrier(*other)
                && ((near(*start, c.at(a)) && near(*end, c.at(b)))
                    || (near(*end, c.at(a)) && near(*start, c.at(b))))
                && midpoint.is_some_and(|t| near(other.at(t), c.at((a + b) / 2.)))
        });
        if duplicate {
            duplicates += 1;
            continue;
        }
        // Two carriers offering one stretch of the boundary leave no proof of
        // which of them bounds it.
        let span = c.span(a, b);
        if spans
            .iter()
            .any(|(carrier, used)| !c.same_carrier(*carrier) && span.shares_stretch(*used))
        {
            return Err(format!(
                "{}: two picked pieces run along one stretch",
                c.coincident_refusal()
            ));
        }
        spans.push((c, span));
        let mut row = json!({"entity":id,"interval":[a,b]});
        let reversed = match edge.get("reversed") {
            Some(value) => {
                let reversed = value
                    .as_bool()
                    .ok_or("a fragment use direction is not stated")?;
                if let Some(fields) = row.as_object_mut() {
                    fields.insert("reversed".into(), json!(reversed));
                }
                reversed
            }
            None => false,
        };
        let (start, end) = if reversed {
            (c.at(b), c.at(a))
        } else {
            (c.at(a), c.at(b))
        };
        uses.push((row, start, end));
    }
    Ok(Uses {
        rows: uses,
        spans,
        duplicates,
    })
}

fn chain(mut uses: Vec<(Value, P, P)>, duplicates: usize) -> Result<Value, String> {
    if uses.is_empty() {
        return Err("the fragment boundary is not stated".into());
    }
    let original = uses.clone();
    let (row, start, mut end) = uses.remove(0);
    let mut ordered = vec![row];
    while !uses.is_empty() {
        let matches: Vec<_> = uses
            .iter()
            .enumerate()
            .flat_map(|(i, (row, a, b))| {
                [(i, false, *a), (i, true, *b)]
                    .into_iter()
                    .filter(move |(_, reverse, _)| !*reverse || row.get("reversed").is_none())
            })
            .filter(|(_, _, p)| near(*p, end))
            .collect();
        let [(i, reverse, _)] = matches.as_slice() else {
            return Err(boundary_failure(&original, duplicates));
        };
        let (mut row, a, b) = uses.remove(*i);
        if let Some(o) = row.as_object_mut() {
            if !o.contains_key("reversed") {
                o.insert("reversed".into(), json!(reverse));
            }
        }
        end = if *reverse { a } else { b };
        ordered.push(row);
    }
    if !near(start, end) {
        return Err(boundary_failure(&original, duplicates));
    }
    Ok(json!(ordered))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_fragment_ends_replace_arrangement_numbering_and_keep_direction() {
        let curves = BTreeMap::from([
            (
                "base".into(),
                json!({"kind":"line","start":{"u":0.,"v":0.},"end":{"u":8.,"v":0.}}),
            ),
            (
                "side".into(),
                json!({"kind":"line","start":{"u":4.,"v":0.},"end":{"u":0.,"v":3.}}),
            ),
            (
                "back".into(),
                json!({"kind":"line","start":{"u":0.,"v":0.},"end":{"u":0.,"v":3.}}),
            ),
        ]);
        let boundary = json!([
            {"entity":"base","fragment":{"index":2,"count":4,"ends":[{"u":0.,"v":0.},{"u":4.,"v":0.}]},"reversed":false},
            {"entity":"side","reversed":false},
            {"entity":"back","reversed":true}
        ]);
        let resolved = ring(&boundary, &curves).unwrap();
        assert_eq!(resolved[0]["interval"], json!([0., 0.5]));
        assert_eq!(resolved[2]["reversed"], true);
        let mut opposed = boundary.clone();
        opposed[2]["reversed"] = json!(false);
        assert!(ring(&opposed, &curves).is_err());
        let mut unstated = boundary;
        unstated[0]["fragment"]
            .as_object_mut()
            .unwrap()
            .remove("ends");
        assert!(ring(&unstated, &curves).is_err());
    }

    #[test]
    fn fragment_ends_validate_carrier_and_wrap_the_closed_seam() {
        let circle = Curve::Round((0., 0.), 3., 0., TAU, true);
        let (a, b) = stated_span(circle, &json!([{"u":0.,"v":-3.},{"u":3.,"v":0.}])).unwrap();
        assert!(b > a && b == TAU);
        for ends in [
            json!([{"u":0.,"v":0.},{"u":3.,"v":0.}]),
            json!([{"u":3.,"v":0.},{"u":3.,"v":0.}]),
            json!([]),
        ] {
            assert!(stated_span(circle, &ends).is_err());
        }
    }

    #[test]
    fn a_fragment_may_begin_and_end_at_its_own_arc_ends() {
        let mut rounded_below = 0;
        for degrees in 1..360_u32 {
            let start = f64::from(degrees).to_radians();
            let middle = start + 0.5;
            let arc = Curve::Round((7.3, -2.9), 4.7, start, start + 1., false);
            let ellipse = Curve::read(&json!({"kind":"ellipse","center":{"u":7.3,"v":-2.9},
                "major_angle":0.3,"major_radius":4.7,"minor_radius":2.1,
                "bounds":[start, start + 1.]}))
            .unwrap();
            for curve in [arc, ellipse] {
                let at = |t| {
                    let (u, v) = curve.at(t);
                    json!({"u":u,"v":v})
                };
                rounded_below += usize::from(curve.parameter(curve.at(start)).is_none());
                let (a, b) = stated_span(curve, &json!([at(start), at(middle)])).unwrap();
                assert!(a == start && (b - middle).abs() < 1e-9, "{degrees}");
                let (a, b) = stated_span(curve, &json!([at(middle), at(start + 1.)])).unwrap();
                assert!((a - middle).abs() < 1e-9 && b == start + 1., "{degrees}");
                assert!(stated_span(curve, &json!([at(middle), at(start)])).is_err());
            }
        }
        // Some of these starts must round down, or the test proves nothing.
        assert!(rounded_below > 0);
    }

    #[test]
    fn two_loose_ends_that_lie_together_continue_each_other() {
        let line =
            |a: P, b: P| json!({"kind":"line","start":{"u":a.0,"v":a.1},"end":{"u":b.0,"v":b.1}});
        let square = |gap: f64, spur: bool, rounding: bool| {
            let mut curves = BTreeMap::from([
                ("a".to_owned(), line((0., 0.), (4., 0.))),
                ("b".to_owned(), line((4., gap), (4., 4.))),
                ("c".to_owned(), line((4., 4.), (0., 0.))),
            ]);
            let mut picked = vec!["a", "b", "c"];
            if spur {
                curves.insert("d".to_owned(), line((4., -gap), (9., 0.)));
                picked.push("d");
            }
            let picked: Vec<Value> = picked.iter().map(|id| json!({"entity": id})).collect();
            loops(&json!(picked), &curves, rounding)
        };
        assert!(square(5. * EPS, false, true).is_ok());
        assert!(square(5. * EPS, false, false).is_err());
        assert!(square(20. * EPS, false, true).is_err());
        // Three ends together do not say which two belong to each other.
        assert!(square(5. * EPS, true, true).is_err());
    }

    #[test]
    fn boundary_refusals_report_counts_without_identifiers() {
        let row = json!({"entity":"private-name"});
        let gap = |distance| {
            vec![
                (row.clone(), (0., 0.), (1., 0.)),
                (row.clone(), (1. + distance, 0.), (0., 0.)),
            ]
        };
        let close = boundary_failure(&gap(5. * EPS), 0);
        assert!(close.contains("unmatched ends=2"));
        assert!(close.contains("tolerance=2, farther=0"));
        assert!(!close.contains("private-name"));
        assert!(boundary_failure(&gap(20. * EPS), 0).contains("tolerance=0, farther=2"));
        let junction = vec![
            (row.clone(), (0., 0.), (1., 0.)),
            (row.clone(), (0., 0.), (0., 1.)),
            (row.clone(), (0., 0.), (-1., 0.)),
        ];
        assert!(boundary_failure(&junction, 1).contains("incident ends=1"));
        assert!(boundary_failure(&junction, 1).contains("duplicate fragments=1"));
        let loops = vec![
            (row.clone(), (0., 0.), (0., 0.)),
            (row.clone(), (3., 0.), (3., 0.)),
        ];
        assert!(boundary_failure(&loops, 0).contains("separate closed loops=2"));
        let missing = BTreeMap::from([("a".into(), json!({"kind":"line"}))]);
        assert_eq!(
            ring(&json!([{"entity":"a"}]), &missing).unwrap_err(),
            "fragment boundary has fragments with missing ends=1"
        );
    }

    #[test]
    fn disconnected_closed_carriers_remain_refused() {
        let curves = BTreeMap::from([("a".into(), circle(0.)), ("b".into(), circle(4.))]);
        let error = ring(&json!([{"entity":"a"},{"entity":"b"}]), &curves).unwrap_err();
        assert!(error.contains("separate closed loops=2"));
        let single = ring(&json!([{"entity":"a"},{"entity":"a"}]), &curves).unwrap();
        assert_eq!(single.as_array().unwrap().len(), 1);
    }

    #[test]
    fn whole_carriers_recover_the_return_edge_without_trimming() {
        let geometries = BTreeMap::from([
            ("bottom".into(), line((0., 0.), (1., 0.))),
            ("diagonal".into(), line((1., 0.), (0., 1.))),
            ("return".into(), line((0., 0.), (0., 1.))),
            // Unselected geometry must not prevent the selected loop closing.
            ("unused".into(), json!({"kind":"nurbs"})),
        ]);
        let boundary = json!([{"entity":"bottom"},{"entity":"diagonal"},{"entity":"return"}]);
        let result = whole_ring(&boundary, &geometries, false).unwrap();
        assert_eq!(result[2]["reversed"], true);
        assert!(result
            .as_array()
            .unwrap()
            .iter()
            .all(|edge| edge.get("interval").is_none()));
    }

    #[test]
    fn whole_closed_hole_runs_opposite_to_the_outer_circle() {
        let geometries = BTreeMap::from([("circle".into(), circle(0.))]);
        let boundary = json!([{"entity":"circle"}]);
        let outer = whole_ring(&boundary, &geometries, false).unwrap();
        let hole = whole_ring(&boundary, &geometries, true).unwrap();
        assert_ne!(outer[0]["reversed"], true);
        assert_eq!(hole[0]["reversed"], true);
        assert_eq!(hole[0]["entity"], "circle");
        assert!(hole[0].get("interval").is_none());
    }

    #[test]
    fn whole_spline_boundaries_keep_the_existing_carrier_representation() {
        let geometries = BTreeMap::from([("spline".into(), json!({"kind":"nurbs"}))]);
        let boundary = json!([{"entity":"spline"}]);
        assert_eq!(whole_ring(&boundary, &geometries, false).unwrap(), boundary);
    }

    fn circle(x: f64) -> Value {
        json!({"kind":"circle","center":{"u":x,"v":0.},"radius":1.})
    }
    fn line(a: P, b: P) -> Value {
        json!({"kind":"line","start":{"u":a.0,"v":a.1},"end":{"u":b.0,"v":b.1}})
    }
    fn edge(id: &str, k: u64, n: u64) -> Value {
        json!({"entity":id,"fragment":{"index":k,"count":n}})
    }
    #[test]
    fn explicit_whole_fragments_keep_intervals_and_require_complete_cut_counts() {
        let curves = BTreeMap::from([("round".into(), circle(0.))]);
        let resolved = ring(&json!([edge("round", 0, 1)]), &curves).unwrap();
        assert_eq!(resolved[0]["interval"], json!([0., TAU]));
        let intersected = BTreeMap::from([
            ("round".into(), circle(0.)),
            ("across".into(), line((-2., 0.), (2., 0.))),
        ]);
        assert!(ring(&json!([edge("round", 0, 1)]), &intersected)
            .unwrap_err()
            .contains("cut count mismatch"));
        let square = BTreeMap::from([
            ("bottom".into(), line((0., 0.), (1., 0.))),
            ("right".into(), line((1., 0.), (1., 1.))),
            ("top".into(), line((1., 1.), (0., 1.))),
            ("left".into(), line((0., 1.), (0., 0.))),
        ]);
        let resolved = ring(
            &json!([
                edge("bottom", 0, 1),
                edge("right", 0, 1),
                edge("top", 0, 1),
                edge("left", 0, 1)
            ]),
            &square,
        )
        .unwrap();
        assert_eq!(resolved.as_array().unwrap().len(), 4);
        for edge in resolved.as_array().unwrap() {
            assert_eq!(edge["interval"], json!([0., 1.]));
        }
    }

    #[test]
    fn duplicate_reversed_carriers_preserve_cut_numbering() {
        let curves = BTreeMap::from([
            ("a".into(), line((0., 0.), (4., 0.))),
            ("b".into(), line((4., 0.), (0., 0.))),
            ("right".into(), line((2., 0.), (2., 2.))),
            ("top".into(), line((2., 2.), (0., 0.))),
        ]);
        // The duplicate selection runs backwards but names the same left half.
        let boundary = json!([edge("a", 0, 2), edge("b", 1, 2),
            {"entity":"right"}, {"entity":"top"}]);
        let resolved = ring(&boundary, &curves).unwrap();
        assert_eq!(resolved.as_array().unwrap().len(), 3);
        let mut mismatch = boundary;
        mismatch[1]["fragment"]["count"] = json!(3);
        assert!(ring(&mismatch, &curves)
            .unwrap_err()
            .contains("cut count mismatch"));
    }
    #[test]
    fn sketch_points_do_not_poison_fragment_arrangements() {
        let mut curves = BTreeMap::from([("a".into(), circle(0.)), ("b".into(), circle(1.))]);
        let boundary = json!([edge("a", 1, 2), edge("b", 0, 2)]);
        let expected = ring(&boundary, &curves).unwrap();
        curves.insert(
            "p".into(),
            json!({"kind":"point", "position":{"u":7.,"v":9.}}),
        );
        assert_eq!(ring(&boundary, &curves).unwrap(), expected);
        assert!(ring(&json!([{"entity":"p"}]), &curves).is_err());
    }
    #[test]
    fn a_curve_of_an_unread_kind_stops_only_pieces_it_may_cut() {
        let line = |a: [f64; 2], b: [f64; 2]| json!({"kind":"line","start":{"u":a[0],"v":a[1]},"end":{"u":b[0],"v":b[1]}});
        let mut curves = BTreeMap::from([
            ("base".to_owned(), line([0., 0.], [8., 0.])),
            ("side".to_owned(), line([4., 0.], [0., 3.])),
            ("back".to_owned(), line([0., 3.], [0., 0.])),
        ]);
        let boundary = |fragment: Value| {
            json!([{"entity":"base","fragment":fragment,"reversed":false},
                {"entity":"side","reversed":false}, {"entity":"back","reversed":false}])
        };
        let stated =
            boundary(json!({"index":0,"count":2,"ends":[{"u":0.,"v":0.},{"u":4.,"v":0.}]}));
        let counted = boundary(json!({"index":0,"count":2}));
        let expected = ring(&stated, &curves).unwrap();
        assert_eq!(ring(&counted, &curves).unwrap(), expected);
        curves.insert("free".into(), json!({"kind":"nurbs"}));
        assert_eq!(ring(&stated, &curves).unwrap(), expected);
        for refused in [counted, json!([{"entity":"free","reversed":false}])] {
            let why = ring(&refused, &curves).unwrap_err();
            assert!(why.contains("intersections with nurbs"), "{why}");
        }
    }
    #[test]
    fn overlapping_circles_prove_lens_and_crescent() {
        let curves = BTreeMap::from([("a".into(), circle(0.)), ("b".into(), circle(1.))]);
        // First cut after zero is the upper intersection on both circles.
        for b in [0, 1] {
            let resolved = ring(&json!([edge("a", 1, 2), edge("b", b, 2)]), &curves).unwrap();
            assert_eq!(resolved.as_array().unwrap().len(), 2);
            assert!(resolved[0]["interval"][1].as_f64().unwrap() > TAU);
        }
    }
    fn arc(start: f64, end: f64) -> Value {
        json!({"kind":"arc","center":{"u":0.,"v":0.},"radius":10.,
            "start_angle":start.to_radians(),"end_angle":end.to_radians()})
    }
    fn sketch(curves: &[(&str, Value)]) -> BTreeMap<String, Value> {
        curves
            .iter()
            .map(|(id, curve)| ((*id).to_owned(), curve.clone()))
            .collect()
    }
    // A square of side 10 without its bottom side, plus the given curves.
    fn open_square(curves: &[(&str, Value)]) -> BTreeMap<String, Value> {
        let mut all = sketch(curves);
        all.insert("right".into(), line((10., 0.), (10., 10.)));
        all.insert("top".into(), line((10., 10.), (0., 10.)));
        all.insert("left".into(), line((0., 10.), (0., 0.)));
        all
    }
    fn close(bottom: &[(&str, u64, u64)]) -> Value {
        let mut edges: Vec<_> = bottom.iter().map(|(id, k, n)| edge(id, *k, *n)).collect();
        edges.extend(["right", "top", "left"].map(|id| edge(id, 0, 1)));
        json!(edges)
    }
    fn assert_coincident(boundary: &Value, curves: &BTreeMap<String, Value>, what: &str) {
        let error = ring(boundary, curves).unwrap_err();
        let expected = format!("coincident fragment {what} are not supported yet");
        assert!(error.contains(&expected), "{error}");
    }
    fn assert_intervals(resolved: &Value, expected: &[(f64, f64)]) {
        for (i, (from, to)) in expected.iter().enumerate() {
            let interval = &resolved[i]["interval"];
            assert!((interval[0].as_f64().unwrap() - from).abs() < 1e-9, "{i}");
            assert!((interval[1].as_f64().unwrap() - to).abs() < 1e-9, "{i}");
        }
    }

    #[test]
    fn a_partial_overlap_cuts_both_lines() {
        let curves = open_square(&[
            ("bottom", line((0., 0.), (10., 0.))),
            ("extra", line((4., 0.), (14., 0.))),
        ]);
        let resolved = ring(&close(&[("bottom", 0, 2), ("bottom", 1, 2)]), &curves).unwrap();
        assert_intervals(&resolved, &[(0., 0.4), (0.4, 1.)]);
        let resolved = ring(&close(&[("bottom", 0, 2), ("extra", 0, 2)]), &curves).unwrap();
        assert_intervals(&resolved, &[(0., 0.4), (0., 0.6)]);
        for count in [1, 3] {
            let boundary = close(&[("bottom", 0, count)]);
            assert_coincident(&boundary, &curves, "carriers");
        }
        let both = close(&[("bottom", 0, 2), ("bottom", 1, 2), ("extra", 0, 2)]);
        assert_coincident(&both, &curves, "carriers");
    }

    #[test]
    fn a_line_inside_another_cuts_only_the_outer_one() {
        let curves = open_square(&[
            ("bottom", line((0., 0.), (10., 0.))),
            ("inner", line((7., 0.), (3., 0.))),
        ]);
        let boundary = close(&[("bottom", 0, 3), ("inner", 0, 1), ("bottom", 2, 3)]);
        let resolved = ring(&boundary, &curves).unwrap();
        assert_intervals(&resolved, &[(0., 0.3), (0., 1.), (0.7, 1.)]);
        assert_eq!(resolved[1]["reversed"], true);
    }

    #[test]
    fn three_overlapping_lines_in_a_row_make_one_side() {
        let curves = open_square(&[
            ("a", line((0., 0.), (4., 0.))),
            ("b", line((3., 0.), (7., 0.))),
            ("c", line((6., 0.), (10., 0.))),
        ]);
        let pieces = [
            ("a", 0, 2),
            ("b", 0, 3),
            ("b", 1, 3),
            ("c", 0, 2),
            ("c", 1, 2),
        ];
        let resolved = ring(&close(&pieces), &curves).unwrap();
        assert_eq!(resolved.as_array().unwrap().len(), 8);
        let both = close(&[("a", 0, 2), ("a", 1, 2), ("b", 0, 3)]);
        assert_coincident(&both, &curves, "carriers");
    }

    #[test]
    fn overlaps_away_from_the_boundary_do_not_stop_it() {
        let mut curves = open_square(&[
            ("bottom", line((0., 0.), (10., 0.))),
            ("far", line((20., 20.), (30., 20.))),
            ("farther", line((25., 20.), (35., 20.))),
            ("round", arc(0., 90.)),
            ("again", arc(45., 135.)),
        ]);
        for id in ["round", "again"] {
            curves.get_mut(id).unwrap()["center"] = json!({"u":50.,"v":50.});
        }
        assert!(ring(&close(&[("bottom", 0, 1)]), &curves).is_ok());
    }

    #[test]
    fn lines_that_touch_end_to_end_keep_one_piece_each() {
        let curves = open_square(&[
            ("a", line((0., 0.), (5., 0.))),
            ("b", line((5., 0.), (10., 0.))),
        ]);
        let resolved = ring(&close(&[("a", 0, 1), ("b", 0, 1)]), &curves).unwrap();
        assert_intervals(&resolved, &[(0., 1.), (0., 1.)]);
    }

    #[test]
    fn arcs_on_one_circle_cut_each_other_across_angle_zero() {
        let at = |degrees: f64| {
            let angle = degrees.to_radians();
            (10. * angle.cos(), 10. * angle.sin())
        };
        let curves = sketch(&[
            ("a", arc(270., 90.)),
            ("b", arc(330., 120.)),
            ("chord", line(at(120.), at(270.))),
        ]);
        let boundary = json!([
            edge("a", 0, 2),
            edge("b", 0, 2),
            edge("b", 1, 2),
            {"entity":"chord"}
        ]);
        let resolved = ring(&boundary, &curves).unwrap();
        let radians = |a: f64, b: f64| (a.to_radians(), b.to_radians());
        assert_intervals(
            &resolved,
            &[
                radians(270., 330.),
                radians(330., 450.),
                radians(450., 480.),
            ],
        );
        assert_coincident(&json!([edge("a", 0, 3)]), &curves, "circles");
        let both = json!([edge("a", 1, 2), edge("b", 0, 2)]);
        assert_coincident(&both, &curves, "circles");
    }

    #[test]
    fn an_arc_ending_at_the_seam_keeps_circle_piece_numbering() {
        let mut full = circle(0.);
        full["radius"] = json!(10.);
        let curves = sketch(&[("full", full), ("quarter", arc(270., 0.))]);
        let boundary = json!([edge("full", 0, 2), edge("quarter", 0, 1)]);
        let resolved = ring(&boundary, &curves).unwrap();
        assert_intervals(
            &resolved,
            &[(0., 270_f64.to_radians()), (270_f64.to_radians(), TAU)],
        );
    }

    #[test]
    fn identical_full_circles_have_no_cut_points() {
        let mut near_copy = circle(0.);
        near_copy["radius"] = json!(1. + EPS / 10.);
        let curves = sketch(&[("a", circle(0.)), ("b", near_copy)]);
        let resolved = ring(&json!([edge("a", 0, 1)]), &curves).unwrap();
        assert_eq!(resolved[0]["interval"], json!([0., TAU]));
        let both = json!([edge("a", 0, 1), edge("b", 0, 1)]);
        assert_coincident(&both, &curves, "circles");
    }

    #[test]
    fn rectangle_and_circle_on_right_edge() {
        let curves = BTreeMap::from([
            ("bottom".into(), line((-2., -2.), (0., -2.))),
            ("right".into(), line((0., -2.), (0., 2.))),
            ("top".into(), line((0., 2.), (-2., 2.))),
            ("left".into(), line((-2., 2.), (-2., -2.))),
            ("c".into(), circle(0.)),
        ]);
        let inside = json!([edge("right",0,3),edge("c",0,2),edge("right",2,3),{"entity":"top"},{"entity":"left"},{"entity":"bottom"}]);
        assert!(ring(&inside, &curves).is_ok());
        assert!(ring(&json!([edge("right", 1, 3), edge("c", 1, 2)]), &curves).is_ok());
        let err = ring(&json!([edge("right", 0, 2)]), &curves).unwrap_err();
        assert!(err.contains("cut count mismatch"));
    }
}

#[cfg(test)]
mod ellipse_tests {
    use super::*;
    fn ellipse(angle: f64, bounds: Option<[f64; 2]>) -> Value {
        let mut v = json!({"kind":"ellipse","center":{"u":17.,"v":-9.},
            "major_angle":angle,"major_radius":10.,"minor_radius":5.});
        if let Some(bounds) = bounds {
            v["bounds"] = json!(bounds);
        }
        v
    }
    fn line(a: P, b: P) -> Value {
        json!({"kind":"line","start":{"u":a.0,"v":a.1},"end":{"u":b.0,"v":b.1}})
    }
    #[test]
    fn rotated_ellipse_and_two_chords_preserve_both_seam_intervals() {
        let oval = ellipse(0.7, None);
        let Curve::Oval(e) = Curve::read(&oval).unwrap() else {
            panic!("ellipse")
        };
        let curves = BTreeMap::from([
            ("oval".into(), oval),
            (
                "upper".into(),
                line(e.world((-0.8, 0.6)), e.world((0.8, 0.6))),
            ),
            (
                "lower".into(),
                line(e.world((-0.8, -0.6)), e.world((0.8, -0.6))),
            ),
        ]);
        let boundary = json!([
            {"entity":"oval","fragment":{"index":3,"count":4}},
            {"entity":"upper"},
            {"entity":"oval","fragment":{"index":1,"count":4}},
            {"entity":"lower"}]);
        let resolved = ring(&boundary, &curves).unwrap();
        let edges = resolved.as_array().unwrap();
        assert_eq!(edges.len(), 4);
        let ranges: Vec<_> = edges
            .iter()
            .filter(|edge| edge["entity"] == "oval")
            .map(|edge| {
                (
                    edge["interval"][0].as_f64().unwrap(),
                    edge["interval"][1].as_f64().unwrap(),
                )
            })
            .collect();
        assert_eq!(ranges.len(), 2);
        let sweep: f64 = ranges.iter().map(|(a, b)| b - a).sum();
        assert!((sweep - 4. * 0.6_f64.asin()).abs() < 1e-12);
        assert!(ranges.iter().any(|(_, b)| *b > TAU));
        let mut missing = boundary.clone();
        missing[0]["fragment"]["count"] = json!(3);
        assert!(ring(&missing, &curves).is_err());
    }
    #[test]
    fn elliptical_arc_keeps_its_interval_and_closing_chord() {
        let oval = ellipse(0.3, Some([0., 4.]));
        let c = Curve::read(&oval).unwrap();
        let curves = BTreeMap::from([
            ("arc".into(), oval),
            ("chord".into(), line(c.at(4.), c.at(0.))),
        ]);
        let resolved = ring(&json!([{"entity":"arc"},{"entity":"chord"}]), &curves).unwrap();
        assert_eq!(resolved[0]["interval"], json!([0., 4.]));
        assert_eq!(resolved.as_array().unwrap().len(), 2);
    }
    #[test]
    fn translated_rotated_ellipses_keep_the_lens_intervals() {
        let left = ellipse(0.7, None);
        let Curve::Oval(e) = Curve::read(&left).unwrap() else {
            panic!("ellipse")
        };
        let mut right = left.clone();
        let center = e.world((1., 0.));
        right["center"] = json!({"u":center.0,"v":center.1});
        let curves = BTreeMap::from([("left".into(), left), ("right".into(), right)]);
        let boundary = json!([
            {"entity":"left","fragment":{"index":1,"count":2}},
            {"entity":"right","fragment":{"index":0,"count":2}}]);
        let resolved = ring(&boundary, &curves).unwrap();
        let edges = resolved.as_array().unwrap();
        assert_eq!(edges.len(), 2);
        for edge in edges {
            let start = edge["interval"][0].as_f64().unwrap();
            let end = edge["interval"][1].as_f64().unwrap();
            assert!((end - start - TAU / 3.).abs() < 1e-12);
        }
        let mut missing = boundary.clone();
        missing[0]["fragment"]["count"] = json!(3);
        assert!(ring(&missing, &curves).is_err());
        let c = Curve::read(&curves["left"]).unwrap();
        assert!(intersections(c, c)
            .unwrap_err()
            .contains("coincident ellipse"));
    }
    #[test]
    fn bounding_disks_prove_only_strictly_separated_conic_boundaries() {
        assert!(separated((0., 0.), (10., 5.), (20., 0.), (2., 2.)));
        assert!(separated((0., 0.), (10., 5.), (1., 0.), (2., 2.)));
        assert!(separated((0., 0.), (10., 5.), (1., 0.), (20., 20.)));
        assert!(!separated((0., 0.), (10., 5.), (12., 0.), (2., 2.)));
        assert!(!separated((0., 0.), (10., 5.), (0., 0.), (7., 7.)));
        assert!(!separated(
            (0., 0.),
            (10., 5.),
            (f64::MAX, f64::MAX),
            (2., 2.)
        ));
        let a = Curve::read(&ellipse(0.7, None)).unwrap();
        let far = Curve::Round((100., 100.), 1., 0., TAU, true);
        assert!(intersections(a, far).unwrap().is_empty());
        assert!(intersections(far, a).unwrap().is_empty());
    }
    #[test]
    fn a_ring_meets_only_at_its_ends() {
        let line =
            |a: P, b: P| json!({"kind":"line","start":{"u":a.0,"v":a.1},"end":{"u":b.0,"v":b.1}});
        let arc = |c: P, r: f64, from: f64, to: f64| {
            json!({"kind":"arc","center":{"u":c.0,"v":c.1},"radius":r,
                "start_angle":from,"end_angle":to})
        };
        let check = |curves: Vec<Value>| {
            let named = curves.into_iter().enumerate();
            meets_only_at_ends(&named.map(|(i, curve)| (i.to_string(), curve)).collect())
        };
        let quarter = TAU / 4.;
        // A square with one rounded corner: both lines run into the arc without a corner.
        let rounded = |radius: f64| {
            vec![
                line((0., 0.), (10., 0.)),
                line((10., 0.), (10., 10. - radius)),
                arc((10. - radius, 10. - radius), radius, 0., quarter),
                line((10. - radius, 10.), (0., 10.)),
                line((0., 10.), (0., 0.)),
            ]
        };
        for radius in [0.1, 1. / 3., 3., 9.7] {
            check(rounded(radius)).unwrap();
        }
        // Two half circles make one ring.
        check(vec![
            arc((0., 0.), 5., 0., 2. * quarter),
            arc((0., 0.), 5., 2. * quarter, 4. * quarter),
        ])
        .unwrap();
        let bow_tie = [(0., 0.), (10., 10.), (0., 10.), (10., 0.), (0., 0.)];
        let sides = bow_tie.iter().zip(bow_tie.iter().skip(1));
        assert!(check(sides.map(|(a, b)| line(*a, *b)).collect()).is_err());
        // The arc bulges through the opposite side.
        assert!(check(vec![
            line((-5., 0.), (-5., 3.)),
            line((-5., 3.), (5., 3.)),
            line((5., 3.), (5., 0.)),
            arc((0., 0.), 5., 0., 2. * quarter),
        ])
        .is_err());
        // A corner that touches the middle of another side.
        assert!(check(vec![
            line((0., 0.), (10., 0.)),
            line((10., 0.), (5., 5.)),
            line((5., 5.), (5., 0.)),
        ])
        .is_err());
        // One line there and back, and a line without length.
        assert!(check(vec![line((0., 0.), (9., 0.)), line((9., 0.), (0., 0.))]).is_err());
        assert!(check(vec![line((1., 1.), (1., 1.))]).is_err());
    }
    #[test]
    fn unproved_ellipse_intersections_are_refused() {
        let a = Curve::read(&ellipse(0., None)).unwrap();
        let b = Curve::read(&ellipse(0.5, None)).unwrap();
        assert!(intersections(a, b)
            .unwrap_err()
            .contains("not supported yet"));
        let mut malformed = ellipse(0., Some([4., 0.]));
        assert!(Curve::read(&malformed).is_err());
        malformed["bounds"] = json!([0., TAU + 1.]);
        assert!(Curve::read(&malformed).is_err());
    }
}
