//! The volume terms of the faces of a recorded body that the exact reader in the parent
//! module cannot take: a NURBS face over a rectangle of its parameters, and the boundary of a
//! planar face that runs along NURBS curves.
//!
//! By the divergence theorem a body's volume is a third of the flux of the position through its
//! faces. Over a NURBS face that is the integral of `(r - base) . (S_u x S_v)` over its
//! parameter domain; the area vector the closure test needs is the integral of
//! `S_u x S_v`. Both are taken by Gauss-Legendre quadrature span by span, at two refinements.
//! On a polynomial patch of low degree either one is exact; in general the two differ by the
//! quadrature error, and a face where they differ by more than [`AGREE`] of its scale is
//! refused, so the volume handed to the body check (which compares at 1e-4) is good to about
//! eight digits more than it needs.

use serde_json::Value;

use super::{add, cross, dot, norm, rows, scale, sub, v3, V3};

/// How closely the coarse and the fine quadrature have to agree, relative to the face's
/// scale (its area times its distance from the base point).
const AGREE: f64 = 1e-9;
/// Gauss points per knot span, coarse and fine.
const COARSE: usize = 8;
const FINE: usize = 16;
/// More knot spans than this in a direction are refused.
const SPANS: usize = 20_000;

/// What a face adds to the volume: the flux of `r - base`, and its area vector.
pub(super) struct Term {
    pub(super) flux: f64,
    pub(super) vector: V3,
}

/// The nodes and weights of the `n`-point Gauss-Legendre rule on [-1, 1].
pub(in crate::history) fn gauss(n: usize) -> Vec<(f64, f64)> {
    (0..n)
        .map(|i| {
            let mut x = (std::f64::consts::PI * (i as f64 + 0.75) / (n as f64 + 0.5)).cos();
            let mut derivative = 1.0;
            for _ in 0..100 {
                let (mut p0, mut p1) = (1.0, x);
                for k in 2..=n {
                    let k = k as f64;
                    (p0, p1) = (p1, ((2.0 * k - 1.0) * x * p1 - (k - 1.0) * p0) / k);
                }
                derivative = n as f64 * (x * p1 - p0) / (x * x - 1.0);
                let step = p1 / derivative;
                x -= step;
                if step.abs() < 1e-15 {
                    break;
                }
            }
            (x, 2.0 / ((1.0 - x * x) * derivative * derivative))
        })
        .collect()
}

/// The values of the `degree + 1` basis functions that do not vanish on span `s` at `t`.
fn basis(knots: &[f64], s: usize, degree: usize, t: f64) -> Option<Vec<f64>> {
    let mut n = vec![0.0; degree + 1];
    let mut left = vec![0.0; degree + 1];
    let mut right = vec![0.0; degree + 1];
    *n.first_mut()? = 1.0;
    for j in 1..=degree {
        *left.get_mut(j)? = t - knots.get(s + 1 - j)?;
        *right.get_mut(j)? = knots.get(s + j)? - t;
        let mut saved = 0.0;
        for r in 0..j {
            let denominator = right.get(r + 1)? + left.get(j - r)?;
            let temp = if denominator == 0.0 {
                0.0
            } else {
                n.get(r)? / denominator
            };
            *n.get_mut(r)? = saved + right.get(r + 1)? * temp;
            saved = left.get(j - r)? * temp;
        }
        *n.get_mut(j)? = saved;
    }
    Some(n)
}

/// The basis functions of span `s` and their first derivatives.
fn basis_and_derivative(
    knots: &[f64],
    s: usize,
    degree: usize,
    t: f64,
) -> Option<(Vec<f64>, Vec<f64>)> {
    let values = basis(knots, s, degree, t)?;
    let lower = basis(knots, s, degree - 1, t)?;
    // `lower[k]` is the degree-1 function of index `s - degree + 1 + k`.
    let mut derivative = Vec::with_capacity(degree + 1);
    for k in 0..=degree {
        let i = s - degree + k;
        let denominator = |a: usize, b: usize| knots.get(b).zip(knots.get(a)).map(|(b, a)| b - a);
        let part = |index: Option<usize>, a: usize, b: usize| -> Option<f64> {
            let Some(index) = index else { return Some(0.0) };
            let value = *lower.get(index)?;
            let width = denominator(a, b)?;
            Some(if width == 0.0 { 0.0 } else { value / width })
        };
        // N_{i,p-1} is `lower[k - 1]` and N_{i+1,p-1} is `lower[k]`.
        let first = part(k.checked_sub(1), i, i + degree)?;
        let second = part((k < degree).then_some(k), i + 1, i + degree + 1)?;
        derivative.push(degree as f64 * (first - second));
    }
    Some((values, derivative))
}

/// The knot spans of `knots` of this `degree` that meet `[from, to]`, each cut to it.
fn spans(knots: &[f64], degree: usize, from: f64, to: f64) -> Option<Vec<(usize, f64, f64)>> {
    let poles = knots.len().checked_sub(degree + 1)?;
    let mut out = Vec::new();
    for s in degree..poles {
        let (a, b) = (*knots.get(s)?, *knots.get(s + 1)?);
        let (a, b) = (a.max(from), b.min(to));
        if b > a {
            out.push((s, a, b));
        }
        if out.len() > SPANS {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn floats(value: Option<&Value>) -> Option<Vec<f64>> {
    value?.as_array()?.iter().map(Value::as_f64).collect()
}

fn degree(value: Option<&Value>) -> Option<usize> {
    usize::try_from(value?.as_u64()?)
        .ok()
        .filter(|d| (1..=12).contains(d))
}

/// A pole with its weight, from either way the IR writes one.
fn pole(value: &Value) -> Option<(V3, f64)> {
    match value.get("point") {
        Some(point) => Some((v3(Some(point))?, value.get("weight")?.as_f64()?)),
        None => Some((v3(Some(value))?, 1.0)),
    }
}

/// A NURBS surface: its knots, degrees, and rows of poles along `u`.
struct Surface {
    u_degree: usize,
    v_degree: usize,
    u_knots: Vec<f64>,
    v_knots: Vec<f64>,
    poles: Vec<Vec<(V3, f64)>>,
}

impl Surface {
    fn read(value: &Value) -> Option<Self> {
        if value.get("u_periodic")?.as_bool()? || value.get("v_periodic")?.as_bool()? {
            return None;
        }
        let poles: Vec<Vec<(V3, f64)>> = value
            .pointer("/poles/rows")?
            .as_array()?
            .iter()
            .map(|row| row.as_array()?.iter().map(pole).collect())
            .collect::<Option<_>>()?;
        let surface = Self {
            u_degree: degree(value.get("u_degree"))?,
            v_degree: degree(value.get("v_degree"))?,
            u_knots: floats(value.get("u_knots"))?,
            v_knots: floats(value.get("v_knots"))?,
            poles,
        };
        let columns = surface.poles.first()?.len();
        let fits = surface.poles.len() + surface.u_degree + 1 == surface.u_knots.len()
            && columns + surface.v_degree + 1 == surface.v_knots.len()
            && surface.poles.iter().all(|row| row.len() == columns)
            && surface
                .poles
                .iter()
                .flatten()
                .all(|(_, w)| *w > 0.0 && w.is_finite());
        fits.then_some(surface)
    }

    /// The point and its two partial derivatives at `(u, v)`, inside spans `su` and `sv`.
    fn at(&self, su: usize, sv: usize, u: f64, v: f64) -> Option<(V3, V3, V3)> {
        let (nu, du) = basis_and_derivative(&self.u_knots, su, self.u_degree, u)?;
        let (nv, dv) = basis_and_derivative(&self.v_knots, sv, self.v_degree, v)?;
        let (mut a, mut a_u, mut a_v) = ([0.0; 3], [0.0; 3], [0.0; 3]);
        let (mut w, mut w_u, mut w_v) = (0.0, 0.0, 0.0);
        for (i, (nu, du)) in nu.iter().zip(&du).enumerate() {
            let row = self.poles.get(su - self.u_degree + i)?;
            for (j, (nv, dv)) in nv.iter().zip(&dv).enumerate() {
                let (point, weight) = row.get(sv - self.v_degree + j)?;
                let homogeneous = scale(*point, *weight);
                a = add(a, scale(homogeneous, nu * nv));
                a_u = add(a_u, scale(homogeneous, du * nv));
                a_v = add(a_v, scale(homogeneous, nu * dv));
                w += weight * nu * nv;
                w_u += weight * du * nv;
                w_v += weight * nu * dv;
            }
        }
        let point = scale(a, 1.0 / w);
        let s_u = scale(sub(a_u, scale(point, w_u)), 1.0 / w);
        let s_v = scale(sub(a_v, scale(point, w_v)), 1.0 / w);
        Some((point, s_u, s_v))
    }
}

/// The span of `knots` that holds `t`: the last one at the end of the domain.
fn span_at(knots: &[f64], degree: usize, t: f64) -> Option<usize> {
    let n = knots.len().checked_sub(degree + 1)?;
    let spans = || {
        let ends = knots.iter().skip(1);
        let spans = knots.iter().zip(ends).enumerate();
        spans.skip(degree).take(n.saturating_sub(degree))
    };
    let found = spans().find(|(_, (from, to))| **from <= t && t < **to);
    let mut ends = spans().rev();
    let last = || ends.find(|(_, (from, to))| from < to && t == **to);
    found.or_else(last).map(|(span, _)| span)
}

impl Surface {
    /// The domain of the parameters, `(u0, u1, v0, v1)`.
    fn domain(&self) -> Option<(f64, f64, f64, f64)> {
        let (ud, vd) = (self.u_degree, self.v_degree);
        Some((
            *self.u_knots.get(ud)?,
            *self.u_knots.get(self.u_knots.len().checked_sub(ud + 1)?)?,
            *self.v_knots.get(vd)?,
            *self.v_knots.get(self.v_knots.len().checked_sub(vd + 1)?)?,
        ))
    }

    fn eval(&self, u: f64, v: f64) -> Option<(V3, V3, V3)> {
        let su = span_at(&self.u_knots, self.u_degree, u)?;
        let sv = span_at(&self.v_knots, self.v_degree, v)?;
        self.at(su, sv, u, v)
    }

    /// The parameters of the point of the surface at `point`, when there is one: the nearest
    /// of a grid, refined by Gauss-Newton, and within `NEAR` of the point.
    fn project(&self, point: V3) -> Option<(f64, f64)> {
        let (u0, u1, v0, v1) = self.domain()?;
        let grid = 24;
        let mut best = (f64::INFINITY, u0, v0);
        for i in 0..=grid {
            for j in 0..=grid {
                let (u, v) = (
                    u0 + (u1 - u0) * i as f64 / grid as f64,
                    v0 + (v1 - v0) * j as f64 / grid as f64,
                );
                let (p, _, _) = self.eval(u, v)?;
                let d = norm(sub(p, point));
                if d < best.0 {
                    best = (d, u, v);
                }
            }
        }
        let (_, mut u, mut v) = best;
        for _ in 0..60 {
            let (p, s_u, s_v) = self.eval(u, v)?;
            let r = sub(p, point);
            let (a, b, c) = (dot(s_u, s_u), dot(s_u, s_v), dot(s_v, s_v));
            let (g, h) = (dot(s_u, r), dot(s_v, r));
            let damp = 1e-12 * (a + c);
            let det = (a + damp) * (c + damp) - b * b;
            if det.is_nan() || det == 0.0 {
                break;
            }
            let du = -(g * (c + damp) - h * b) / det;
            let dv = -(h * (a + damp) - g * b) / det;
            u = (u + du).clamp(u0, u1);
            v = (v + dv).clamp(v0, v1);
            if du.abs() <= 1e-15 * (u1 - u0) && dv.abs() <= 1e-15 * (v1 - v0) {
                break;
            }
        }
        let (p, _, _) = self.eval(u, v)?;
        (norm(sub(p, point)) <= super::NEAR).then_some((u, v))
    }
}

/// The rectangle of a surface's parameters that a face covers when it has no parameter-space
/// edges: its one loop is four edges, two along lines of constant `u` and two of constant
/// `v`, found by projecting points of the edges onto the surface, and their ends are the
/// corners of the rectangle.
fn rectangle_by_edges(
    body: &Value,
    face: &Value,
    surface: &Surface,
) -> Option<(f64, f64, f64, f64)> {
    let loops = round_loops(body, face, true)?;
    let [ring] = loops.as_slice() else {
        return None;
    };
    if ring.len() != 4 {
        return None;
    }
    let (d0, d1, e0, e1) = surface.domain()?;
    let (tu, tv) = (1e-7 * (d1 - d0), 1e-7 * (e1 - e0));
    // Each edge: its parameters at the samples, and which of them stays put.
    let (mut us, mut vs) = (Vec::new(), Vec::new());
    for (run, _) in ring {
        let mut uv = Vec::new();
        for point in run.samples() {
            uv.push(surface.project(point)?);
        }
        let (first, last) = (*uv.first()?, *uv.last()?);
        let same_u = uv.iter().all(|p| (p.0 - first.0).abs() <= tu);
        let same_v = uv.iter().all(|p| (p.1 - first.1).abs() <= tv);
        match (same_u, same_v) {
            (true, false) => us.push((first.0, first.1, last.1)),
            (false, true) => vs.push((first.1, first.0, last.0)),
            _ => return None,
        }
    }
    let (&[a, b], &[c, d]) = (us.as_slice(), vs.as_slice()) else {
        return None;
    };
    let (u0, u1) = (a.0.min(b.0), a.0.max(b.0));
    let (v0, v1) = (c.0.min(d.0), c.0.max(d.0));
    if !(u1 - u0 > 1e3 * tu && v1 - v0 > 1e3 * tv) {
        return None;
    }
    // Each side runs the whole way between the other two.
    let spans_v = |s: &(f64, f64, f64)| {
        (s.1 - v0).abs().min((s.1 - v1).abs()) <= tv
            && (s.2 - v0).abs().min((s.2 - v1).abs()) <= tv
            && (s.1 - s.2).abs() > 0.5 * (v1 - v0)
    };
    let spans_u = |s: &(f64, f64, f64)| {
        (s.1 - u0).abs().min((s.1 - u1).abs()) <= tu
            && (s.2 - u0).abs().min((s.2 - u1).abs()) <= tu
            && (s.1 - s.2).abs() > 0.5 * (u1 - u0)
    };
    (spans_v(&a) && spans_v(&b) && spans_u(&c) && spans_u(&d)).then_some((u0, u1, v0, v1))
}

/// The flux, area vector and area of a rectangle of the surface, `points` Gauss points a span.
fn patch(
    surface: &Surface,
    (u0, u1, v0, v1): (f64, f64, f64, f64),
    base: V3,
    points: usize,
) -> Option<(f64, V3, f64)> {
    let nodes = gauss(points);
    let (mut flux, mut vector, mut area) = (0.0, [0.0; 3], 0.0);
    for (su, ua, ub) in spans(&surface.u_knots, surface.u_degree, u0, u1)? {
        for (sv, va, vb) in spans(&surface.v_knots, surface.v_degree, v0, v1)? {
            let (hu, hv) = (0.5 * (ub - ua), 0.5 * (vb - va));
            for (x, wx) in &nodes {
                for (y, wy) in &nodes {
                    let (u, v) = (ua + hu * (x + 1.0), va + hv * (y + 1.0));
                    let (point, s_u, s_v) = surface.at(su, sv, u, v)?;
                    let normal = cross(s_u, s_v);
                    let weight = wx * wy * hu * hv;
                    flux += weight * dot(sub(point, base), normal);
                    vector = add(vector, scale(normal, weight));
                    area += weight * norm(normal);
                }
            }
        }
    }
    Some((flux, vector, area))
}

/// A straight run between two points of a surface's parameters.
type Segment = ((f64, f64), (f64, f64));

/// The rectangle of the surface's parameters a face covers, when its one loop is exactly that
/// rectangle drawn by straight parameter-space edges; `None` for any other trim.
fn rectangle(
    face: &Value,
    loops: &super::Rows,
    coedges: &super::Rows,
    pcurves: &super::Rows,
) -> Option<(f64, f64, f64, f64)> {
    let ids = face.pointer("/loops/loops")?.as_array()?;
    let [id] = ids.as_slice() else { return None };
    let ring = loops
        .get(id.as_str()?)?
        .pointer("/boundary/coedges")?
        .as_array()?;
    let mut segments = Vec::new();
    for coedge in ring {
        let coedge = coedges.get(coedge.as_str()?)?;
        let [reference] = coedge.get("pcurves")?.as_array()?.as_slice() else {
            return None;
        };
        let curve = pcurves
            .get(reference.get("pcurve")?.as_str()?)?
            .get("geometry")?;
        if curve.get("degree")?.as_u64()? != 1 {
            return None;
        }
        let points = curve.pointer("/poles/points")?.as_array()?;
        let [from, to] = points.as_slice() else {
            return None;
        };
        let at = |p: &Value| Some((p.get("u")?.as_f64()?, p.get("v")?.as_f64()?));
        let (from, to) = (at(from)?, at(to)?);
        // The face may use only a stretch of the line: its ends are the use's parameters.
        let Some(range) = reference.get("parameter_range") else {
            segments.push((from, to));
            continue;
        };
        let knots = floats(curve.get("knots"))?;
        let [_, k0, k1, _] = knots.as_slice() else {
            return None;
        };
        let along = |t: f64| {
            let k = (t - k0) / (k1 - k0);
            ((-1e-9..=1.0 + 1e-9).contains(&k))
                .then_some((from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k))
        };
        let range = floats(Some(range))?;
        let [t0, t1] = range.as_slice() else {
            return None;
        };
        segments.push((along(*t0)?, along(*t1)?));
    }
    let [_, _, _, _] = segments.as_slice() else {
        return None;
    };
    let (mut u0, mut u1, mut v0, mut v1) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for ((a, b), (c, d)) in &segments {
        u0 = u0.min(*a).min(*c);
        u1 = u1.max(*a).max(*c);
        v0 = v0.min(*b).min(*d);
        v1 = v1.max(*b).max(*d);
    }
    let near = |a: f64, b: f64| (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()));
    // One side of the rectangle each, drawn end to end across it.
    let side = |wanted: &dyn Fn(&Segment) -> bool| {
        segments.iter().filter(|segment| wanted(segment)).count() == 1
    };
    let bottom = |s: &Segment| {
        near(s.0 .1, v0) && near(s.1 .1, v0) && near((s.0 .0 - s.1 .0).abs(), u1 - u0)
    };
    let top = |s: &Segment| {
        near(s.0 .1, v1) && near(s.1 .1, v1) && near((s.0 .0 - s.1 .0).abs(), u1 - u0)
    };
    let left = |s: &Segment| {
        near(s.0 .0, u0) && near(s.1 .0, u0) && near((s.0 .1 - s.1 .1).abs(), v1 - v0)
    };
    let right = |s: &Segment| {
        near(s.0 .0, u1) && near(s.1 .0, u1) && near((s.0 .1 - s.1 .1).abs(), v1 - v0)
    };
    (u1 > u0 && v1 > v0 && side(&bottom) && side(&top) && side(&left) && side(&right))
        .then_some((u0, u1, v0, v1))
}

/// Whether any coedge of the face states a parameter-space curve.
fn has_pcurves(topology: &Value, face: &Value) -> Option<bool> {
    let loops = rows(topology, "loops").ok()?;
    let coedges = rows(topology, "coedges").ok()?;
    for id in face.pointer("/loops/loops")?.as_array()? {
        for coedge in loops
            .get(id.as_str()?)?
            .pointer("/boundary/coedges")?
            .as_array()?
        {
            let pcurves = coedges.get(coedge.as_str()?)?.get("pcurves");
            if pcurves
                .and_then(Value::as_array)
                .is_some_and(|p| !p.is_empty())
            {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// What a NURBS face adds, oriented outward; `None` when its trim is not a rectangle of its
/// parameters, or the two quadratures disagree.
pub(super) fn nurbs_face(body: &Value, face: &Value, base: V3) -> Option<Term> {
    let topology = body.get("topology")?;
    let surfaces = rows(topology, "surfaces").ok()?;
    let value = surfaces
        .get(face.get("surface")?.as_str()?)?
        .pointer("/geometry/value")?;
    let surface = Surface::read(value)?;
    let rectangle = rows(topology, "pcurves")
        .ok()
        .and_then(|pcurves| {
            rectangle(
                face,
                &rows(topology, "loops").ok()?,
                &rows(topology, "coedges").ok()?,
                &pcurves,
            )
        })
        .or_else(|| {
            // Parameter-space edges that are not a rectangle say the face is trimmed; only a
            // face without any is read from its edges in space.
            (!has_pcurves(topology, face)?).then(|| rectangle_by_edges(body, face, &surface))?
        })?;
    let (coarse, fine) = (
        patch(&surface, rectangle, base, COARSE)?,
        patch(&surface, rectangle, base, FINE)?,
    );
    let extent = fine.2 * (1.0 + fine.0.abs() / fine.2.max(f64::MIN_POSITIVE));
    let agree = (coarse.0 - fine.0).abs() <= AGREE * extent
        && norm(sub(coarse.1, fine.1)) <= AGREE * fine.2.max(f64::MIN_POSITIVE);
    if !agree || !fine.0.is_finite() {
        return None;
    }
    // The surface's own normal is S_u x S_v, turned round by `normal_reversed`; the face
    // turns it round again when it is the reverse side of the surface.
    let mut sign = 1.0;
    if value.get("normal_reversed").and_then(Value::as_bool) == Some(true) {
        sign = -sign;
    }
    if face.get("sense").and_then(Value::as_str) == Some("reversed") {
        sign = -sign;
    }
    Some(Term {
        flux: sign * fine.0,
        vector: scale(fine.1, sign),
    })
}

/// A NURBS curve.
struct Curve {
    degree: usize,
    knots: Vec<f64>,
    poles: Vec<(V3, f64)>,
}

impl Curve {
    fn read(value: &Value) -> Option<Self> {
        if value.get("periodic")?.as_bool()? {
            return None;
        }
        let poles: Vec<(V3, f64)> = value
            .pointer("/poles/points")?
            .as_array()?
            .iter()
            .map(pole)
            .collect::<Option<_>>()?;
        let curve = Self {
            degree: degree(value.get("degree"))?,
            knots: floats(value.get("knots"))?,
            poles,
        };
        (curve.poles.len() + curve.degree + 1 == curve.knots.len()
            && curve.poles.iter().all(|(_, w)| *w > 0.0 && w.is_finite()))
        .then_some(curve)
    }

    /// The point and its derivative at `t` inside span `s`.
    fn at(&self, s: usize, t: f64) -> Option<(V3, V3)> {
        let (n, d) = basis_and_derivative(&self.knots, s, self.degree, t)?;
        let (mut a, mut a_t, mut w, mut w_t) = ([0.0; 3], [0.0; 3], 0.0, 0.0);
        for (i, (n, d)) in n.iter().zip(&d).enumerate() {
            let (point, weight) = self.poles.get(s - self.degree + i)?;
            let homogeneous = scale(*point, *weight);
            a = add(a, scale(homogeneous, *n));
            a_t = add(a_t, scale(homogeneous, *d));
            w += weight * n;
            w_t += weight * d;
        }
        let point = scale(a, 1.0 / w);
        Some((point, scale(sub(a_t, scale(point, w_t)), 1.0 / w)))
    }

    /// The curve's point at `t`.
    fn point(&self, t: f64) -> Option<V3> {
        let (s, _, _) = spans(&self.knots, self.degree, t, t.next_up())
            .or_else(|| spans(&self.knots, self.degree, t.next_down(), t))?
            .into_iter()
            .next()?;
        Some(self.at(s, t)?.0)
    }

    /// `half` of the integral of `(r - base) x dr` from `t0` to `t1`, with `points` Gauss
    /// points a span, and the curve's points at the two ends.
    fn moment(&self, (t0, t1): (f64, f64), base: V3, points: usize) -> Option<(V3, V3, V3)> {
        let (low, high) = (t0.min(t1), t0.max(t1));
        let nodes = gauss(points);
        let mut sum = [0.0; 3];
        for (s, a, b) in spans(&self.knots, self.degree, low, high)? {
            let half = 0.5 * (b - a);
            for (x, w) in &nodes {
                let (point, derivative) = self.at(s, a + half * (x + 1.0))?;
                sum = add(
                    sum,
                    scale(cross(sub(point, base), derivative), 0.5 * w * half),
                );
            }
        }
        let direction = if t1 >= t0 { 1.0 } else { -1.0 };
        let end = |t: f64| {
            let (s, _, _) = spans(&self.knots, self.degree, t, t.next_up())
                .or_else(|| spans(&self.knots, self.degree, t.next_down(), t))?
                .into_iter()
                .next()?;
            Some(self.at(s, t)?.0)
        };
        Some((scale(sum, direction), end(t0)?, end(t1)?))
    }
}

/// The length of the NURBS curve `curve` over the parameters `range`, and the curve's points at
/// the two ends of the range: the integral of its speed, span by span, at the coarse and the fine
/// Gauss-Legendre rule. `None` when the curve is not read or the two rules differ by more than
/// [`AGREE`] of the length.
pub(in crate::history) fn nurbs_length(curve: &Value, range: (f64, f64)) -> Option<(f64, V3, V3)> {
    let read = Curve::read(curve)?;
    let (low, high) = (range.0.min(range.1), range.0.max(range.1));
    let spans = spans(&read.knots, read.degree, low, high)?;
    let integrate = |points: usize| -> Option<f64> {
        let nodes = gauss(points);
        let mut sum = 0.0;
        for (s, a, b) in &spans {
            let half = 0.5 * (b - a);
            for (x, w) in &nodes {
                let (_, derivative) = read.at(*s, a + half * (x + 1.0))?;
                sum += w * half * norm(derivative);
            }
        }
        Some(sum)
    };
    let (coarse, fine) = (integrate(COARSE)?, integrate(FINE)?);
    if !(fine.is_finite() && fine > 0.0 && (coarse - fine).abs() <= AGREE * fine) {
        return None;
    }
    let end = |t: f64| {
        let (s, _, _) = spans.iter().find(|(_, a, b)| *a <= t && t <= *b).copied()?;
        Some(read.at(s, t)?.0)
    };
    Some((fine, end(range.0)?, end(range.1)?))
}

/// The points of a NURBS curve over `range`, 65 per knot span.
pub(in crate::history) fn nurbs_points(curve: &Value, (from, to): (f64, f64)) -> Option<Vec<V3>> {
    let curve = Curve::read(curve)?;
    Run::Nurbs { curve, from, to }.dense()
}

/// How far `point` lies from the NURBS curve `curve` between the parameters of `range`: the
/// nearest of a fine sampling of each span, narrowed by ternary search. `None` when the curve
/// is not read.
pub(in crate::history) fn nurbs_distance(
    curve: &Value,
    range: (f64, f64),
    point: V3,
) -> Option<f64> {
    const SAMPLES: usize = 64;
    let read = Curve::read(curve)?;
    let (low, high) = (range.0.min(range.1), range.0.max(range.1));
    let mut best = f64::INFINITY;
    for (s, a, b) in spans(&read.knots, read.degree, low, high)? {
        let away = |t: f64| Some(norm(sub(read.at(s, t)?.0, point)));
        let width = (b - a) / SAMPLES as f64;
        let mut nearest = (a, away(a)?);
        for sample in 1..=SAMPLES {
            let t = a + width * sample as f64;
            let distance = away(t)?;
            if distance < nearest.1 {
                nearest = (t, distance);
            }
        }
        let (mut from, mut to) = ((nearest.0 - width).max(a), (nearest.0 + width).min(b));
        for _ in 0..100 {
            let third = (to - from) / 3.0;
            if away(from + third)? <= away(to - third)? {
                to -= third;
            } else {
                from += third;
            }
        }
        best = best.min(nearest.1).min(away(from)?);
    }
    best.is_finite().then_some(best)
}

/// A circle or an ellipse as `center + a cos t U + b sin t V`, drawn from `from` to `to`.
struct Conic {
    center: V3,
    u: V3,
    v: V3,
    a: f64,
    b: f64,
    from: f64,
    to: f64,
}

impl Conic {
    /// The edge of `curve` between the vertices `start` and `end` over `range`; `None` for any
    /// other curve, or when its parameter does not run between the vertices.
    fn read(curve: &Value, range: (f64, f64), start: V3, end: V3) -> Option<Self> {
        let center = v3(curve.get("center"))?;
        let axis = super::unit(v3(curve.get("axis"))?)?;
        let (u, a, b, from, to, way) = match curve.get("kind")?.as_str()? {
            // An ellipse is drawn from its major direction towards `axis x major`.
            "ellipse" => (
                super::unit(v3(curve.get("major_direction"))?)?,
                curve.get("major_radius")?.as_f64()?,
                curve.get("minor_radius")?.as_f64()?,
                range.0,
                range.1,
                1.0,
            ),
            // A circle starts at its first vertex and turns about `axis` as the sweep does.
            "circle" => {
                let radius = curve.get("radius")?.as_f64()?;
                let sweep = range.1 - range.0;
                let side = if sweep >= 0.0 { 1.0 } else { -1.0 };
                (
                    super::unit(sub(start, center))?,
                    radius,
                    radius,
                    0.0,
                    sweep.abs(),
                    side,
                )
            }
            _ => return None,
        };
        if a <= 0.0 || b <= 0.0 || dot(u, axis).abs() > super::ANGLE {
            return None;
        }
        let conic = Self {
            center,
            u,
            v: scale(cross(axis, u), way),
            a,
            b,
            from,
            to,
        };
        let (p, _) = conic.at(from);
        let (q, _) = conic.at(to);
        (norm(sub(p, start)) <= super::NEAR && norm(sub(q, end)) <= super::NEAR).then_some(conic)
    }

    fn at(&self, t: f64) -> (V3, V3) {
        let (sin, cos) = t.sin_cos();
        let point = add(
            self.center,
            add(scale(self.u, self.a * cos), scale(self.v, self.b * sin)),
        );
        let tangent = add(scale(self.u, -self.a * sin), scale(self.v, self.b * cos));
        (point, tangent)
    }

    /// The integral over the edge of `f(point, tangent)` with respect to the parameter, at the
    /// coarse and the fine quadrature; `None` when they differ by more than `AGREE` of `size`.
    fn integrate<const N: usize>(
        &self,
        size: f64,
        f: &dyn Fn(V3, V3) -> [f64; N],
    ) -> Option<[f64; N]> {
        let pieces = ((self.to - self.from).abs() / (std::f64::consts::PI / 4.0))
            .ceil()
            .max(1.0);
        let run = |points: usize| {
            let nodes = gauss(points);
            let mut sum = [0.0; N];
            let step = (self.to - self.from) / pieces;
            for k in 0..pieces as usize {
                let a = self.from + step * k as f64;
                for (x, w) in &nodes {
                    let (point, tangent) = self.at(a + 0.5 * step * (x + 1.0));
                    for (total, term) in sum.iter_mut().zip(f(point, tangent)) {
                        *total += term * w * 0.5 * step;
                    }
                }
            }
            sum
        };
        let (coarse, fine) = (run(COARSE), run(FINE));
        let differ = coarse
            .iter()
            .zip(&fine)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        (differ <= AGREE * size && fine.iter().all(|v| v.is_finite())).then_some(fine)
    }
}

/// One edge of a loop: a line, a circle or ellipse, or a NURBS curve.
enum Run {
    Line(V3, V3),
    Conic(Conic),
    Nurbs { curve: Curve, from: f64, to: f64 },
}

impl Run {
    /// The edge of `curve` between the vertices `start` and `end` over `range`; `None` for any
    /// other curve, or when its parameter does not run between the vertices.
    fn read(curve: &Value, range: (f64, f64), start: V3, end: V3) -> Option<Self> {
        match curve.get("kind")?.as_str()? {
            "line" => Some(Self::Line(start, end)),
            "nurbs" => {
                let curve = Curve::read(curve)?;
                let (_, from, to) = curve.moment(range, [0.0; 3], COARSE)?;
                (norm(sub(from, start)) <= super::NEAR && norm(sub(to, end)) <= super::NEAR)
                    .then_some(Self::Nurbs {
                        curve,
                        from: range.0,
                        to: range.1,
                    })
            }
            _ => Conic::read(curve, range, start, end).map(Self::Conic),
        }
    }

    fn start(&self) -> V3 {
        match self {
            Self::Line(start, _) => *start,
            Self::Conic(conic) => conic.at(conic.from).0,
            Self::Nurbs { curve, from, .. } => curve.point(*from).unwrap_or([f64::INFINITY; 3]),
        }
    }

    /// The points of the edge at nine evenly spaced parameters, for the checks on where it
    /// runs; a point that cannot be evaluated is at infinity, which every check refuses.
    fn samples(&self) -> Vec<V3> {
        (0..=8)
            .map(|k| {
                let k = k as f64 / 8.0;
                match self {
                    Self::Line(a, b) => add(scale(*a, 1.0 - k), scale(*b, k)),
                    Self::Conic(conic) => conic.at(conic.from + (conic.to - conic.from) * k).0,
                    Self::Nurbs { curve, from, to } => curve
                        .point(from + (to - from) * k)
                        .unwrap_or([f64::INFINITY; 3]),
                }
            })
            .collect()
    }

    /// The points of the edge, 65 per knot span of a NURBS curve and 257 along a conic, for
    /// measuring how far it runs from a surface.
    fn dense(&self) -> Option<Vec<V3>> {
        let along = |a: f64, b: f64, n: u32| {
            (0..=n).map(move |k| a + (b - a) * f64::from(k) / f64::from(n))
        };
        match self {
            Self::Line(start, end) => Some(vec![*start, *end]),
            Self::Conic(conic) => Some(
                along(conic.from, conic.to, 256)
                    .map(|t| conic.at(t).0)
                    .collect(),
            ),
            Self::Nurbs { curve, from, to } => {
                let mut points = Vec::new();
                for (s, a, b) in spans(&curve.knots, curve.degree, from.min(*to), from.max(*to))? {
                    for t in along(a, b, 64) {
                        points.push(curve.at(s, t)?.0);
                    }
                }
                Some(points)
            }
        }
    }

    /// The integral over the edge, in the way it is drawn, of `f(point, tangent)` with
    /// respect to the parameter, at the coarse and the fine quadrature; `None` for a line, or
    /// when they differ by more than `AGREE` of `size`.
    fn integrate<const N: usize>(
        &self,
        size: f64,
        f: &dyn Fn(V3, V3) -> [f64; N],
    ) -> Option<[f64; N]> {
        match self {
            Self::Line(..) => None,
            Self::Conic(conic) => conic.integrate(size, f),
            Self::Nurbs { curve, from, to } => {
                let (low, high) = (from.min(*to), from.max(*to));
                let direction = if to >= from { 1.0 } else { -1.0 };
                let run = |points: usize| -> Option<[f64; N]> {
                    let nodes = gauss(points);
                    let mut sum = [0.0; N];
                    for (s, a, b) in spans(&curve.knots, curve.degree, low, high)? {
                        let half = 0.5 * (b - a);
                        for (x, w) in &nodes {
                            let (point, tangent) = curve.at(s, a + half * (x + 1.0))?;
                            for (total, term) in sum.iter_mut().zip(f(point, tangent)) {
                                *total += direction * term * w * half;
                            }
                        }
                    }
                    Some(sum)
                };
                let (coarse, fine) = (run(COARSE)?, run(FINE)?);
                let differ = coarse
                    .iter()
                    .zip(&fine)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f64::max);
                (differ <= AGREE * size && fine.iter().all(|v| v.is_finite())).then_some(fine)
            }
        }
    }
}

/// The farthest an edge of a cylinder face may run from its cylinder. Up to the position
/// tolerance it is on it; beyond that, and up to here, the face is read with an error bound.
const OFF_CAP_MM: f64 = 1e-3;

/// What a face on a cylinder adds, from its boundary, when that has ellipses or NURBS curves:
/// the face is `r (cos p, sin p)` about the axis and `z` along it, and by Green's theorem in
/// `(p, z)` the integral of `g(p)` over it is minus the integral of `z g(p) dp` around its
/// loops. Lines have to run along the axis, where `p` does not change; every other edge is
/// integrated, with the two-level agreement check. Returns the term and a bound in mm³ on
/// what it may add wrongly to the volume, zero when every edge lies on the cylinder.
///
/// An edge `E(s)` that runs up to `d` off the cylinder (`d` at most [`OFF_CAP_MM`]) has its
/// patch end at its radial projection `P(s)`, while the neighbouring face ends at `E`. The
/// ruled strip from `P` to `E` is added, so the surface is closed and the flux
/// `(P - base) . ((P' + E') / 2 x (E - P))` of the strip is exact. Which surface within that
/// strip is the body's is not known. With `L` the length of the edge and `R` the farthest it
/// is from `base`, the strip's area is at most `d L`, so it changes the volume by at most
/// `d L R / 3` whether it counts or not; and the wedge between cylinder, neighbour and strip,
/// where the two surfaces really meet, holds at most `d L` times 1 mm as long as they meet
/// within 2 mm of the recorded edge. The bound is `d L (1 + R / 3)`, with `d` taken a
/// quarter larger than the largest of the dense samples, for the points between them.
pub(super) fn cylinder_face(
    body: &Value,
    face: &Value,
    surface: &Value,
    base: V3,
) -> Option<(Term, f64)> {
    let origin = v3(surface.get("origin"))?;
    let axis = super::unit(v3(surface.get("axis"))?)?;
    let radius = surface.get("radius")?.as_f64()?;
    let q = sub(origin, base);
    let loops = round_loops(body, face, true)?;
    let (mut flux, mut vector, mut bound) = (0.0, [0.0; 3], 0.0);
    let size = radius * radius * (1.0 + norm(q) + radius);
    // The part of `d` square to the axis.
    let square_to = |d: V3| sub(d, scale(axis, dot(d, axis)));
    for (run, way) in loops.iter().flatten() {
        if let Run::Line(start, end) = run {
            let along = sub(*end, *start);
            if norm(cross(along, axis)) > super::ANGLE * norm(along) {
                return None;
            }
        }
        let (mut off, mut lever) = (0.0_f64, 0.0_f64);
        for point in run.dense()? {
            let distance = (norm(square_to(sub(point, origin))) - radius).abs();
            if distance.is_nan() || distance > OFF_CAP_MM {
                return None;
            }
            off = off.max(distance);
            lever = lever.max(norm(sub(point, base)));
        }
        // A line along the axis adds nothing to the patch.
        if !matches!(run, Run::Line(..)) {
            let term = run.integrate(size, &|point, tangent| {
                let d = sub(point, origin);
                let height = dot(d, axis);
                let across = sub(d, scale(axis, height));
                let square = dot(across, across);
                let turn = dot(cross(across, tangent), axis) / square;
                let radial = scale(across, 1.0 / square.sqrt());
                let g = radius + dot(q, radial);
                let weight = -height * turn;
                [
                    weight * g,
                    weight * radial[0],
                    weight * radial[1],
                    weight * radial[2],
                ]
            })?;
            flux += way * radius * term[0];
            vector = add(vector, scale([term[1], term[2], term[3]], way * radius));
        }
        if off <= super::NEAR {
            continue;
        }
        // The strip from the edge's projection to the edge, and the edge's length.
        let strip = |point: V3, tangent: V3| {
            let across = square_to(sub(point, origin));
            let out = 1.0 / norm(across);
            let radial = scale(across, out);
            let gap = scale(radial, norm(across) - radius);
            let foot = sub(point, gap);
            // The derivative of the projection.
            let sideways = square_to(tangent);
            let turning = scale(
                sub(sideways, scale(radial, dot(radial, sideways))),
                radius * out,
            );
            let moving = add(sub(tangent, sideways), turning);
            let area = cross(scale(add(moving, tangent), 0.5), gap);
            [
                dot(sub(foot, base), area),
                area[0],
                area[1],
                area[2],
                norm(tangent),
            ]
        };
        let (term, length) = match run {
            // A straight strip of one width along the axis.
            Run::Line(start, end) => {
                let along = sub(*end, *start);
                let half = add(*start, scale(along, 0.5));
                (strip(half, along), norm(along))
            }
            _ => {
                let term = run.integrate(size, &strip)?;
                (term, term[4])
            }
        };
        // The strip is bounded by the edge against the way of the face's own patch.
        flux -= way * term[0];
        vector = sub(vector, scale([term[1], term[2], term[3]], *way));
        bound += 1.25 * off * length * (1.0 + (lever + off) / 3.0);
    }
    Some((Term { flux, vector }, bound))
}

/// The loops of a face, each edge as a [`Run`] with the way the loop runs along it (`1` or
/// `-1`); a line is let through only when `lines` says so.
fn round_loops(body: &Value, face: &Value, lines: bool) -> Option<Vec<Vec<(Run, f64)>>> {
    let topology = body.get("topology")?;
    let loops = rows(topology, "loops").ok()?;
    let coedges = rows(topology, "coedges").ok()?;
    let edges = rows(topology, "edges").ok()?;
    let curves = rows(topology, "curves").ok()?;
    let vertices = rows(topology, "vertices").ok()?;
    let points = rows(topology, "points").ok()?;
    let end_point = |edge: &Value, end: &str| -> Option<V3> {
        let vertex = vertices.get(edge.pointer(&format!("/ends/{end}"))?.as_str()?)?;
        v3(points.get(vertex.get("point")?.as_str()?)?.get("position"))
    };
    let mut result = Vec::new();
    for id in face.pointer("/loops/loops")?.as_array()? {
        let mut ring = Vec::new();
        for coedge in loops
            .get(id.as_str()?)?
            .pointer("/boundary/coedges")?
            .as_array()?
        {
            let coedge = coedges.get(coedge.as_str()?)?;
            let way = match coedge.get("sense").and_then(Value::as_str) {
                None | Some("forward") => 1.0,
                Some("reversed") => -1.0,
                Some(_) => return None,
            };
            let edge = edges.get(coedge.get("edge")?.as_str()?)?;
            let curve = curves
                .get(edge.pointer("/carrier/curve")?.as_str()?)?
                .pointer("/geometry/value")?;
            let range = floats(edge.pointer("/carrier/param_range"))?;
            let [t0, t1] = range.as_slice() else {
                return None;
            };
            let run = Run::read(
                curve,
                (*t0, *t1),
                end_point(edge, "start")?,
                end_point(edge, "end")?,
            )?;
            if matches!(run, Run::Line(..)) && !lines {
                return None;
            }
            ring.push((run, way));
        }
        result.push(ring);
    }
    Some(result)
}

/// The points of an edge at nine evenly spaced parameters, for the checks on where it runs.
fn samples(run: &Run) -> Vec<V3> {
    run.samples()
}

/// What a face on a sphere adds. In longitude `t` and latitude `p` about an axis the face is
/// `c + R (cos p cos t, cos p sin t, sin p)`, its outward area element is `R^2 cos p` times the
/// outward direction, and by Green's theorem the integral over it of anything is minus the
/// integral around its loops of the antiderivative in `p` times `dt`. That needs a frame in
/// which no loop turns about the axis, so that no pole lies inside the face; frames are tried
/// until one has that, and a face that is not smaller than a hemisphere is refused.
pub(super) fn sphere_face(body: &Value, face: &Value, surface: &Value, base: V3) -> Option<Term> {
    let center = v3(surface.get("center"))?;
    // A negative radius only turns the surface's own normal round, which the loops replace.
    let radius = surface.get("radius")?.as_f64()?.abs();
    let q = sub(center, base);
    let loops = round_loops(body, face, false)?;
    let mut mean = [0.0; 3];
    for (conic, _) in loops.iter().flatten() {
        for point in samples(conic) {
            mean = add(mean, sub(point, center));
        }
        if samples(conic)
            .iter()
            .map(|p| (norm(sub(*p, center)) - radius).abs())
            .any(|off| off.is_nan() || off > super::NEAR)
        {
            return None;
        }
    }
    let size = radius * radius * (radius + norm(q));
    let mut frames = vec![super::unit(v3(surface.get("axis"))?)?];
    if let Some(mean) = super::unit(mean) {
        // Axes across the face's middle: a face under a hemisphere has neither pole in it.
        let first = if mean[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        if let Some(across) = super::unit(cross(mean, first)) {
            frames.push(across);
            frames.push(cross(mean, across));
        }
    }
    'frames: for axis in frames {
        let (mut flux, mut vector, mut area) = (0.0, [0.0; 3], 0.0);
        for ring in &loops {
            let mut turned = 0.0;
            for (conic, way) in ring {
                if samples(conic).iter().any(|p| {
                    let d = sub(*p, center);
                    let h = dot(d, axis);
                    // Within a degree of a pole the longitude is not usable.
                    norm(sub(d, scale(axis, h))) < 0.01 * radius
                }) {
                    continue 'frames;
                }
                let term = conic.integrate(size, &|point, tangent| {
                    let d = sub(point, center);
                    let h = dot(d, axis);
                    let across = sub(d, scale(axis, h));
                    let square = dot(across, across);
                    let turn = dot(cross(across, tangent), axis) / square;
                    let rho = scale(across, 1.0 / square.sqrt());
                    let sin = (h / radius).clamp(-1.0, 1.0);
                    let lat = sin.asin();
                    let half = 0.5 * lat + 0.25 * (2.0 * lat).sin();
                    let g = radius
                        * radius
                        * (radius * sin + dot(q, rho) * half + dot(q, axis) * 0.5 * sin * sin);
                    let along = scale(
                        add(scale(rho, half), scale(axis, 0.5 * sin * sin)),
                        radius * radius,
                    );
                    let flat = -radius * radius * sin;
                    [
                        -g * turn,
                        -along[0] * turn,
                        -along[1] * turn,
                        -along[2] * turn,
                        flat * turn,
                        turn,
                    ]
                });
                let Some(term) = term else { continue 'frames };
                flux += way * term[0];
                vector = add(vector, scale([term[1], term[2], term[3]], *way));
                area += way * term[4];
                turned += way * term[5];
            }
            if turned.abs() > 1e-6 {
                continue 'frames;
            }
        }
        // A face that turns its inside towards the body runs the loops the other way, and
        // its area comes out negative; either way it has to be under a hemisphere.
        if !(area.abs() > 0.0 && area.abs() <= 2.0 * std::f64::consts::PI * radius * radius) {
            continue;
        }
        return Some(Term { flux, vector });
    }
    None
}

/// What a face on a torus adds, by the same Green's theorem on the angle `t` about the axis
/// and the angle `p` about the tube: the outward area element is `r (R + r cos p)` times the
/// outward direction from the tube's centre line. Loops may run about the axis, but one that
/// goes round the tube, or reaches the opposite side of the tube from where the face starts,
/// is refused. A torus that crosses itself is refused; one that only touches its axis (a horn)
/// is measured when the face keeps clear of the touching point.
pub(super) fn torus_face(body: &Value, face: &Value, surface: &Value, base: V3) -> Option<Term> {
    let center = v3(surface.get("center"))?;
    let axis = super::unit(v3(surface.get("axis"))?)?;
    let major = surface.get("major_radius")?.as_f64()?;
    // As for a sphere's radius, the sign of the tube's radius is only the surface's normal.
    let minor = surface.get("minor_radius")?.as_f64()?.abs();
    if !(minor > 0.0 && major >= minor - super::NEAR) {
        return None;
    }
    let q = sub(center, base);
    let loops = round_loops(body, face, false)?;
    // Where a point is about the tube: its distance from the centre line outwards, and height.
    let place = |point: V3| {
        let d = sub(point, center);
        let h = dot(d, axis);
        let across = sub(d, scale(axis, h));
        let s = norm(across);
        (across, s, h)
    };
    let (first, _) = loops.first()?.first()?;
    let (_, s0, h0) = place(first.start());
    let reference = h0.atan2(s0 - major);
    let angle = |s: f64, h: f64| {
        let turn = h.atan2(s - major) - reference;
        reference + (turn + std::f64::consts::PI).rem_euclid(super::TAU) - std::f64::consts::PI
    };
    for (conic, _) in loops.iter().flatten() {
        for point in samples(conic) {
            let (_, s, h) = place(point);
            let off = ((s - major).powi(2) + h * h).sqrt();
            // Not on the torus, or too near the side opposite the start, where the angle wraps.
            if (off - minor).abs() > super::NEAR
                || s < super::NEAR
                || (angle(s, h) - reference).abs() > std::f64::consts::PI - 0.1
            {
                return None;
            }
        }
    }
    let size = minor * (major + minor) * (major + minor + norm(q));
    let (mut flux, mut vector, mut area) = (0.0, [0.0; 3], 0.0);
    for (conic, way) in loops.iter().flatten() {
        let term = conic.integrate(size, &|point, tangent| {
            let (across, s, h) = place(point);
            let turn = dot(cross(across, tangent), axis) / (s * s);
            let rho = scale(across, 1.0 / s);
            let p = angle(s, h);
            let (sin, cos) = p.sin_cos();
            let i0 = major * p + minor * sin;
            let i1 = major * sin + minor * (0.5 * p + 0.25 * (2.0 * p).sin());
            let i2 = major * (1.0 - cos) + minor * 0.5 * sin * sin;
            let g = minor * (dot(q, rho) * i1 + dot(q, axis) * i2 + major * i1 + minor * i0);
            let along = scale(add(scale(rho, i1), scale(axis, i2)), minor);
            [
                -g * turn,
                -along[0] * turn,
                -along[1] * turn,
                -along[2] * turn,
                -minor * i0 * turn,
            ]
        })?;
        flux += way * term[0];
        vector = add(vector, scale([term[1], term[2], term[3]], *way));
        area += way * term[4];
    }
    let whole = 4.0 * std::f64::consts::PI * std::f64::consts::PI * major * minor;
    (area.abs() > 0.0 && area.abs() <= whole).then_some(Term { flux, vector })
}

/// The area vector of a planar face, `1/2` the integral of `(r - base) x dr` around its loops,
/// for a boundary that runs along lines, circles and NURBS curves; `None` for any other, or
/// when a NURBS edge does not run between its vertices, or its two quadratures disagree.
pub(super) fn boundary_vector(body: &Value, face: &Value, base: V3) -> Option<V3> {
    let topology = body.get("topology")?;
    let loops = rows(topology, "loops").ok()?;
    let coedges = rows(topology, "coedges").ok()?;
    let edges = rows(topology, "edges").ok()?;
    let curves = rows(topology, "curves").ok()?;
    let vertices = rows(topology, "vertices").ok()?;
    let points = rows(topology, "points").ok()?;
    let end_point = |edge: &Value, end: &str| -> Option<V3> {
        let vertex = vertices.get(edge.pointer(&format!("/ends/{end}"))?.as_str()?)?;
        v3(points.get(vertex.get("point")?.as_str()?)?.get("position"))
    };
    let surface = rows(topology, "surfaces")
        .ok()?
        .get(face.get("surface")?.as_str()?)?
        .pointer("/geometry/value")?;
    let origin = v3(surface.get("origin"))?;
    let normal = super::unit(v3(surface.get("normal"))?)?;
    let mut vector = [0.0; 3];
    for id in face.pointer("/loops/loops")?.as_array()? {
        let ring = loops
            .get(id.as_str()?)?
            .pointer("/boundary/coedges")?
            .as_array()?;
        for coedge in ring {
            let coedge = coedges.get(coedge.as_str()?)?;
            let way = match coedge.get("sense").and_then(Value::as_str) {
                None | Some("forward") => 1.0,
                Some("reversed") => -1.0,
                Some(_) => return None,
            };
            let edge = edges.get(coedge.get("edge")?.as_str()?)?;
            let curve = curves
                .get(edge.pointer("/carrier/curve")?.as_str()?)?
                .pointer("/geometry/value")?;
            let (start, end) = (end_point(edge, "start")?, end_point(edge, "end")?);
            let range = floats(edge.pointer("/carrier/param_range"))?;
            let [t0, t1] = range.as_slice() else {
                return None;
            };
            // The flux of a planar face is taken from its plane, so its curved edges have to
            // run in that plane.
            if matches!(curve.get("kind")?.as_str()?, "ellipse" | "nurbs") {
                let off = Run::read(curve, (*t0, *t1), start, end)?
                    .samples()
                    .into_iter()
                    .map(|p| dot(sub(p, origin), normal).abs())
                    .fold(0.0, f64::max);
                if off > super::NEAR {
                    return None;
                }
            }
            let part = match curve.get("kind")?.as_str()? {
                "line" => scale(cross(sub(start, base), sub(end, base)), 0.5),
                "circle" => {
                    let center = sub(v3(curve.get("center"))?, base);
                    let axis = super::unit(v3(curve.get("axis"))?)?;
                    let radius = curve.get("radius")?.as_f64()?;
                    let sweep = t1 - t0;
                    if (sweep.abs() - super::TAU).abs() <= 1e-9 {
                        scale(
                            axis,
                            std::f64::consts::PI * radius * radius * sweep.signum(),
                        )
                    } else if sweep > 0.0 && sweep < super::TAU {
                        let moment = cross(center, sub(end, start));
                        let turn = scale(axis, radius * radius * sweep);
                        scale(add(moment, turn), 0.5)
                    } else {
                        return None;
                    }
                }
                "ellipse" => {
                    let conic = Conic::read(curve, (*t0, *t1), start, end)?;
                    let size = (norm(sub(conic.center, base)) + conic.a + conic.b).powi(2);
                    conic.integrate(size, &|point, tangent| {
                        scale(cross(sub(point, base), tangent), 0.5)
                    })?
                }
                "nurbs" => {
                    let curve = Curve::read(curve)?;
                    let (coarse, from, to) = curve.moment((*t0, *t1), base, COARSE)?;
                    let (fine, _, _) = curve.moment((*t0, *t1), base, FINE)?;
                    let size = norm(sub(start, base)).max(norm(sub(end, base))) + super::NEAR;
                    let reach = norm(sub(from, start)).max(norm(sub(to, end)));
                    if reach > super::NEAR || norm(sub(coarse, fine)) > AGREE * size * size {
                        return None;
                    }
                    fine
                }
                _ => return None,
            };
            vector = add(vector, scale(part, way));
        }
    }
    Some(vector)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gauss_rules_integrate_polynomials_exactly() {
        for n in 1..12 {
            let rule = gauss(n);
            // x^(2n - 1) is odd, x^(2n - 2) has integral 2 / (2n - 1).
            let even: f64 = rule.iter().map(|(x, w)| w * x.powi(2 * n as i32 - 2)).sum();
            assert!((even - 2.0 / (2.0 * n as f64 - 1.0)).abs() < 1e-12, "{n}");
        }
    }

    #[test]
    fn basis_functions_add_up_to_one_and_derivatives_to_nothing() {
        let knots = [0.0, 0.0, 0.0, 1.0, 2.0, 2.0, 2.0];
        let (values, derivative) = basis_and_derivative(&knots, 3, 2, 1.4).unwrap();
        assert!((values.iter().sum::<f64>() - 1.0).abs() < 1e-14);
        assert!(derivative.iter().sum::<f64>().abs() < 1e-13);
    }

    /// A rational quadratic quarter of a cylinder of radius `r` and height `h`.
    fn quarter(r: f64, h: f64) -> Value {
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let corner = |x: f64, y: f64, weight: f64| {
            [
                json!({"point": {"x": x, "y": y, "z": 0.0}, "weight": weight}),
                json!({"point": {"x": x, "y": y, "z": h}, "weight": weight}),
            ]
        };
        json!({
            "kind": "nurbs", "normal_reversed": false, "u_degree": 2, "v_degree": 1,
            "u_periodic": false, "v_periodic": false,
            "u_knots": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0], "v_knots": [0.0, 0.0, 1.0, 1.0],
            "poles": {"kind": "rational", "rows": [
                corner(r, 0.0, 1.0), corner(r, r, w), corner(0.0, r, 1.0)]}
        })
    }

    #[test]
    fn a_nurbs_quarter_cylinder_has_the_flux_and_area_of_a_cylinder() {
        let (r, h) = (3.0, 5.0);
        let surface = Surface::read(&quarter(r, h)).unwrap();
        let (flux, vector, area) = patch(&surface, (0.0, 1.0, 0.0, 1.0), [0.0; 3], FINE).unwrap();
        let wanted_area = std::f64::consts::FRAC_PI_2 * r * h;
        assert!((area - wanted_area).abs() < 1e-9, "{area} {wanted_area}");
        // The radius times the area: r . n = r on a cylinder about the z axis.
        assert!((flux.abs() - r * wanted_area).abs() < 1e-9, "{flux}");
        // The area vector of a quarter of a tube: r h along (1, 1) / sqrt 2 times sqrt 2.
        assert!((vector[0].abs() - r * h).abs() < 1e-9 && (vector[1].abs() - r * h).abs() < 1e-9);
        assert!(vector[2].abs() < 1e-9);
    }

    #[test]
    fn a_nurbs_quarter_circle_has_the_length_of_a_quarter_circle() {
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let r = 3.0;
        let curve = json!({
            "periodic": false, "degree": 2,
            "knots": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            "poles": {"points": [
                {"point": {"x": r, "y": 0.0, "z": 0.0}, "weight": 1.0},
                {"point": {"x": r, "y": r, "z": 0.0}, "weight": w},
                {"point": {"x": 0.0, "y": r, "z": 0.0}, "weight": 1.0}]}
        });
        let (length, start, end) = nurbs_length(&curve, (0.0, 1.0)).expect("length");
        assert!(
            (length - std::f64::consts::FRAC_PI_2 * r).abs() < 1e-9,
            "{length}"
        );
        assert!((start[0] - r).abs() < 1e-12 && (end[1] - r).abs() < 1e-12);
        let mut bad = curve.clone();
        bad["knots"] = json!([0.0, 0.0, 1.0, 1.0]);
        assert!(nurbs_length(&bad, (0.0, 1.0)).is_none());
    }

    #[test]
    fn a_surface_with_a_bad_knot_vector_is_not_read() {
        let mut surface = quarter(1.0, 1.0);
        surface["u_knots"] = json!([0.0, 0.0, 1.0, 1.0]);
        assert!(Surface::read(&surface).is_none());
    }
}
