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
        segments.push((at(from)?, at(to)?));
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
    let side = |wanted: &dyn Fn(&((f64, f64), (f64, f64))) -> bool| {
        segments.iter().filter(|segment| wanted(segment)).count() == 1
    };
    let bottom = |s: &((f64, f64), (f64, f64))| {
        near(s.0 .1, v0) && near(s.1 .1, v0) && near((s.0 .0 - s.1 .0).abs(), u1 - u0)
    };
    let top = |s: &((f64, f64), (f64, f64))| {
        near(s.0 .1, v1) && near(s.1 .1, v1) && near((s.0 .0 - s.1 .0).abs(), u1 - u0)
    };
    let left = |s: &((f64, f64), (f64, f64))| {
        near(s.0 .0, u0) && near(s.1 .0, u0) && near((s.0 .1 - s.1 .1).abs(), v1 - v0)
    };
    let right = |s: &((f64, f64), (f64, f64))| {
        near(s.0 .0, u1) && near(s.1 .0, u1) && near((s.0 .1 - s.1 .1).abs(), v1 - v0)
    };
    (u1 > u0 && v1 > v0 && side(&bottom) && side(&top) && side(&left) && side(&right))
        .then_some((u0, u1, v0, v1))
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
    let rectangle = rectangle(
        face,
        &rows(topology, "loops").ok()?,
        &rows(topology, "coedges").ok()?,
        &rows(topology, "pcurves").ok()?,
    )?;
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

/// What a face on a cylinder adds, from its boundary, when that has ellipses: the face is
/// `r (cos p, sin p)` about the axis and `z` along it, and by Green's theorem in `(p, z)` the
/// integral of `g(p)` over it is minus the integral of `z g(p) dp` around its loops. Lines
/// have to run along the axis, where `p` does not change; circles and ellipses are integrated,
/// each with the two-level agreement check, and must lie on the cylinder.
pub(super) fn cylinder_face(body: &Value, face: &Value, surface: &Value, base: V3) -> Option<Term> {
    let origin = v3(surface.get("origin"))?;
    let axis = super::unit(v3(surface.get("axis"))?)?;
    let radius = surface.get("radius")?.as_f64()?;
    let q = sub(origin, base);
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
    let (mut flux, mut vector) = (0.0, [0.0; 3]);
    let size = radius * radius * (1.0 + norm(q) + radius);
    for id in face.pointer("/loops/loops")?.as_array()? {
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
            let (start, end) = (end_point(edge, "start")?, end_point(edge, "end")?);
            if curve.get("kind")?.as_str()? == "line" {
                let along = sub(end, start);
                if norm(cross(along, axis)) > super::ANGLE * norm(along) {
                    return None;
                }
                continue;
            }
            let range = floats(edge.pointer("/carrier/param_range"))?;
            let [t0, t1] = range.as_slice() else {
                return None;
            };
            let conic = Conic::read(curve, (*t0, *t1), start, end)?;
            // Every sample has to lie on the cylinder, or the edge is not on this face.
            for k in 0..=8 {
                let (point, _) = conic.at(conic.from + (conic.to - conic.from) * k as f64 / 8.0);
                let d = sub(point, origin);
                let across = sub(d, scale(axis, dot(d, axis)));
                if (norm(across) - radius).abs() > super::NEAR {
                    return None;
                }
            }
            let term = conic.integrate(size, &|point, tangent| {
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
    }
    Some(Term { flux, vector })
}

/// The loops of a face whose edges are all circles or ellipses: each edge as a [`Conic`], with
/// the way the loop runs along it (`1` or `-1`).
fn round_loops(body: &Value, face: &Value) -> Option<Vec<Vec<(Conic, f64)>>> {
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
            let conic = Conic::read(
                curve,
                (*t0, *t1),
                end_point(edge, "start")?,
                end_point(edge, "end")?,
            )?;
            ring.push((conic, way));
        }
        result.push(ring);
    }
    Some(result)
}

/// The points of an edge at nine evenly spaced parameters, for the checks on where it runs.
fn samples(conic: &Conic) -> impl Iterator<Item = V3> + '_ {
    (0..=8).map(|k| {
        conic
            .at(conic.from + (conic.to - conic.from) * k as f64 / 8.0)
            .0
    })
}

/// What a face on a sphere adds. In longitude `t` and latitude `p` about an axis the face is
/// `c + R (cos p cos t, cos p sin t, sin p)`, its outward area element is `R^2 cos p` times the
/// outward direction, and by Green's theorem the integral over it of anything is minus the
/// integral around its loops of the antiderivative in `p` times `dt`. That needs a frame in
/// which no loop turns about the axis, so that no pole lies inside the face; frames are tried
/// until one has that, and a face that is not smaller than a hemisphere is refused.
pub(super) fn sphere_face(body: &Value, face: &Value, surface: &Value, base: V3) -> Option<Term> {
    let center = v3(surface.get("center"))?;
    let radius = surface.get("radius")?.as_f64()?;
    let q = sub(center, base);
    let loops = round_loops(body, face)?;
    let mut mean = [0.0; 3];
    for (conic, _) in loops.iter().flatten() {
        for point in samples(conic) {
            mean = add(mean, sub(point, center));
        }
        if samples(conic).any(|p| (norm(sub(p, center)) - radius).abs() > super::NEAR) {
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
                if samples(conic).any(|p| {
                    let d = sub(p, center);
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
    let minor = surface.get("minor_radius")?.as_f64()?;
    if !(minor > 0.0 && major >= minor - super::NEAR) {
        return None;
    }
    let q = sub(center, base);
    let loops = round_loops(body, face)?;
    // Where a point is about the tube: its distance from the centre line outwards, and height.
    let place = |point: V3| {
        let d = sub(point, center);
        let h = dot(d, axis);
        let across = sub(d, scale(axis, h));
        let s = norm(across);
        (across, s, h)
    };
    let (first, _) = loops.first()?.first()?;
    let (_, s0, h0) = place(first.at(first.from).0);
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
        });
        let term = term?;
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
