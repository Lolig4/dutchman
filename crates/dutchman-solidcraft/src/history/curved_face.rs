//! A point inside a face of a feature's input topology, from the face's surface and the exact
//! carriers of its boundary edges.
//!
//! SolidCraft picks a face by a point on it. The sampled reading in [`super::face_profile`]
//! knows each boundary edge only by its ends, a midpoint and a tangent, so it takes planar faces
//! bounded by lines and circular arcs. Here the face is laid out in its surface's own
//! parameters, whatever the surface is; each boundary edge is sampled along its carrier; and the
//! point is taken in the middle of the widest stretch of the face along a line of constant
//! second parameter through its middle. The edges need not be ordered: a scan line crosses the
//! outline the same number of times whatever order its pieces come in.
//!
//! A parameter that closes on itself is cut open in the widest gap the outline leaves, so a
//! ring of a torus or a sphere is read as the shorter of the two bands between its rims. The
//! caller compares the rebuilt body with the recorded one, which shows a wrong reading.

use cadmpeg_ir::eval::{self, admission::EvaluationAdmission as Admission};
use cadmpeg_ir::geometry::{SolvedCurveGeometry, SolvedSurfaceGeometry};
use cadmpeg_ir::math::Point3;
use serde_json::{json, Value};

use super::sketch::{cross, dot, unit, v3, V3};
use super::Context;

/// Samples along each edge. The outline only has to put the chosen point inside the face; the
/// point is then placed exactly on the surface.
const SAMPLES: usize = 48;
/// The most edges one face may have here.
const EDGES: usize = 512;
/// The most poles of a free-form surface laid out here.
const POLES: usize = 4096;
/// How far (mm) a boundary may run beside the stated surface.
const BESIDE: f64 = 2e-3;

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
    let edges: Vec<&Value> = list(state.get("edge_geometry"))
        .iter()
        .filter(|row| list(row.get("faces")).contains(id))
        .collect();
    if edges.is_empty() || edges.len() > EDGES {
        return Err("its face has no boundary edges, or too many".to_owned());
    }
    let runs = edges
        .iter()
        .map(|edge| sample(edge))
        .collect::<Result<Vec<_>, _>>()?;
    let surface = surface.get("surface").ok_or("its face has no surface")?;
    point_inside(&Chart::read(surface, &runs)?, &runs)
}

/// The middle of the widest stretch of the face `runs` bound on the chart's surface.
fn point_inside(chart: &Chart, runs: &[Vec<V3>]) -> Result<V3, String> {
    let mut outline = runs
        .iter()
        .map(|run| run.iter().map(|p| chart.parameters(*p)).collect())
        .collect::<Result<Vec<Vec<[f64; 2]>>, String>>()?;
    let periods = chart
        .domains
        .map(|domain| domain.map(|[low, high]| high - low));
    let mut seam = [0.0; 2];
    for (axis, period) in periods.iter().enumerate() {
        let Some(period) = *period else { continue };
        let values: Vec<f64> = outline.iter().flatten().map(|uv| uv[axis]).collect();
        seam[axis] = widest_gap(values, period);
        for uv in outline.iter_mut().flatten() {
            uv[axis] = (uv[axis] - seam[axis]).rem_euclid(period);
        }
    }
    let segments: Vec<Segment> = outline
        .iter()
        .flat_map(|run| run.iter().copied().zip(run.iter().copied().skip(1)))
        .flat_map(|segment| cut(segment, 0, periods[0]))
        .flat_map(|segment| cut(segment, 1, periods[1]))
        .collect();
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
            .filter_map(|segment| crossed(*segment, 1, v))
            .collect();
        // A face that runs all the way round starts inside at the seam: an odd number of its
        // rims pass below the scan line there.
        if let Some(period) = periods[0] {
            let below = segments
                .iter()
                .filter_map(|segment| crossed(*segment, 0, 0.0))
                .filter(|at| *at < v)
                .count();
            if !below.is_multiple_of(2) {
                crossings.extend([0.0, period]);
            }
        }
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
    let (width, [u, v]) = best.ok_or("no point inside its face was found")?;
    if width <= 1e-6 {
        return Err("its face is too narrow to pick".to_owned());
    }
    chart
        .point([u + seam[0], v + seam[1]])
        .ok_or_else(|| "no point inside its face was found".to_owned())
}

type Segment = ([f64; 2], [f64; 2]);

/// The middle of the widest gap `values` leave on a parameter that closes after `period`.
fn widest_gap(mut values: Vec<f64>, period: f64) -> f64 {
    values.iter_mut().for_each(|v| *v = v.rem_euclid(period));
    values.sort_by(f64::total_cmp);
    // Past the last value comes the first one, a turn on.
    let turn = values.first().map(|first| first + period);
    let mut widest = (-1.0, 0.0);
    for (value, next) in values
        .iter()
        .zip(values.iter().copied().skip(1).chain(turn))
    {
        if next - value > widest.0 {
            widest = (next - value, (value + next) / 2.0);
        }
    }
    widest.1
}

/// `segment` in two where it runs over the seam of its parameter `axis`.
fn cut((a, b): Segment, axis: usize, period: Option<f64>) -> Vec<Segment> {
    let Some(period) = period.filter(|period| (b[axis] - a[axis]).abs() > period / 2.0) else {
        return vec![(a, b)];
    };
    let (edge, over) = if a[axis] > b[axis] {
        (period, 0.0)
    } else {
        (0.0, period)
    };
    let left = (edge - a[axis]).abs();
    let right = (b[axis] - over).abs();
    let t = if left + right > 0.0 {
        left / (left + right)
    } else {
        0.0
    };
    let other = 1 - axis;
    let mut out = [a; 2];
    out[0][axis] = edge;
    out[1][axis] = over;
    for at in &mut out {
        at[other] = a[other] + t * (b[other] - a[other]);
    }
    vec![(a, out[0]), (out[1], b)]
}

/// Where `segment` meets the line on which the parameter `axis` is `at`. Half-open, so a vertex
/// on the line counts once.
fn crossed((a, b): Segment, axis: usize, at: f64) -> Option<f64> {
    let other = 1 - axis;
    let (a, b) = if a[axis] <= b[axis] { (a, b) } else { (b, a) };
    (a[axis] <= at && at < b[axis])
        .then(|| a[other] + (at - a[axis]) / (b[axis] - a[axis]) * (b[other] - a[other]))
}

fn list(value: Option<&Value>) -> &[Value] {
    value
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

fn point3([x, y, z]: V3) -> Point3 {
    Point3 { x, y, z }
}

/// Points along an edge's carrier over its range, ends included.
fn sample(edge: &Value) -> Result<Vec<V3>, String> {
    const BAD: &str = "a boundary edge of its face has no readable carrier";
    let ends = [edge.get("start"), edge.get("end")].map(v3);
    let along = || -> Option<Vec<V3>> {
        let carrier = edge.get("carrier")?;
        let curve: SolvedCurveGeometry =
            serde_json::from_value(carrier.get("curve")?.clone()).ok()?;
        let range = carrier.get("range")?.as_array()?;
        let (from, to) = (range.first()?.as_f64()?, range.get(1)?.as_f64()?);
        (0..=SAMPLES)
            .map(|i| {
                let t = if i == SAMPLES {
                    to
                } else {
                    from + (to - from) * i as f64 / SAMPLES as f64
                };
                let p = eval::decode::curve_point_solved(Admission::Standard, &curve, t)
                    .ok()?
                    .get();
                Some([p.x, p.y, p.z])
            })
            .collect()
    };
    let points = match guarded(along) {
        Some(points) => points,
        // No carrier this reads: its stated ends and interior point.
        None => [ends[0], v3(edge.get("interior")), ends[1]]
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or(BAD)?,
    };
    // The carrier must pass through the edge's stated ends, else the reading is wrong.
    for (end, point) in ends.into_iter().zip([points.first(), points.last()]) {
        if let (Some(end), Some(point)) = (end, point) {
            if norm(sub(end, *point)) > 1e-4 {
                return Err("a boundary edge's carrier does not meet its stated ends".to_owned());
            }
        }
    }
    Ok(points)
}

/// What `read` gives, or nothing where the evaluation of a malformed carrier panics.
fn guarded<T>(read: impl FnOnce() -> Option<T>) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read))
        .ok()
        .flatten()
}

/// A face's surface with its two parameters.
struct Chart {
    surface: SolvedSurfaceGeometry,
    /// One period of each parameter that closes on itself.
    domains: [Option<[f64; 2]>; 2],
}

impl Chart {
    fn read(surface: &Value, runs: &[Vec<V3>]) -> Result<Self, String> {
        const BAD: &str = "its face's surface is not readable";
        let mut stated = surface.clone();
        if surface.get("kind").and_then(Value::as_str) == Some("sphere") {
            face_on(&mut stated, runs);
        }
        let surface: SolvedSurfaceGeometry = serde_json::from_value(stated).map_err(|_| BAD)?;
        if let SolvedSurfaceGeometry::Nurbs(free) = &surface {
            let poles = free.u_count().checked_mul(free.v_count());
            if poles.is_none_or(|poles| poles > POLES) {
                return Err("its face's surface has too many poles to be laid out".to_owned());
            }
        }
        let domains = surface.periodic_domains();
        Ok(Self { surface, domains })
    }

    fn parameters(&self, point: V3) -> Result<[f64; 2], String> {
        let at = point3(point);
        let uv = guarded(|| match &self.surface {
            SolvedSurfaceGeometry::Nurbs(free) => {
                eval::nurbs_surface_parameter_near_point(Admission::Standard, free, at, None)
                    .ok()?
            }
            analytic => eval::analytic_surface_parameters_solved(analytic, at),
        })
        .map(|uv| [uv.get().u, uv.get().v])
        .ok_or("its face's surface is not readable where its boundary runs")?;
        match self.point(uv) {
            Some(on) if norm(sub(on, point)) <= BESIDE => Ok(uv),
            _ => Err("its face's boundary does not run on its stated surface".to_owned()),
        }
    }

    fn point(&self, mut uv: [f64; 2]) -> Option<V3> {
        for (at, domain) in uv.iter_mut().zip(self.domains) {
            if let Some([low, high]) = domain.filter(|[low, high]| !(*low..=*high).contains(at)) {
                *at = low + (*at - low).rem_euclid(high - low);
            }
        }
        let [u, v] = uv;
        let p = guarded(|| {
            eval::decode::surface_point_solved(Admission::Standard, &self.surface, u, v).ok()
        })?
        .get();
        Some([p.x, p.y, p.z])
    }
}

/// Turns a sphere's own frame so that the middle of the face's boundary lies on its equator,
/// opposite the seam: the face then keeps clear of both poles unless it is over half the sphere.
fn face_on(sphere: &mut Value, runs: &[Vec<V3>]) {
    let Some(center) = v3(sphere.get("center")) else {
        return;
    };
    let middle = runs.iter().flatten().fold([0.0; 3], |sum: V3, p| {
        let arm = sub(*p, center);
        [sum[0] + arm[0], sum[1] + arm[1], sum[2] + arm[2]]
    });
    let count = runs.iter().map(Vec::len).sum::<usize>().max(1) as f64;
    let radius = sphere.get("radius").and_then(Value::as_f64).unwrap_or(0.0);
    // A band about the center has no middle; its own frame lays it out.
    if norm(middle) / count <= 1e-3 * radius.abs() {
        return;
    }
    let least = [0, 1, 2]
        .into_iter()
        .min_by(|a, b| middle[*a].abs().total_cmp(&middle[*b].abs()))
        .unwrap_or(0);
    let mut beside = [0.0; 3];
    beside[least] = 1.0;
    let (Some(x), Some(axis)) = (unit(middle), unit(cross(middle, beside))) else {
        return;
    };
    let vector = |v: V3| json!({"x": v[0], "y": v[1], "z": v[2]});
    if let Some(fields) = sphere.as_object_mut() {
        fields.insert("axis".to_owned(), vector(axis));
        fields.insert("ref_direction".to_owned(), vector(x));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Z: [f64; 3] = [0.0, 0.0, 1.0];

    fn xyz([x, y, z]: V3) -> Value {
        json!({"x": x, "y": y, "z": z})
    }

    /// An arc about the z axis, or about `axis`, from `reference` on.
    fn arc(center: V3, axis: V3, reference: V3, radius: f64, to: f64) -> Value {
        let side = cross(axis, reference);
        let at = |t: f64| {
            xyz([0, 1, 2]
                .map(|i| center[i] + radius * (t.cos() * reference[i] + t.sin() * side[i])))
        };
        json!({"start": at(0.0), "interior": at(to / 2.0), "end": at(to),
            "carrier": {"range": [0.0, to], "curve": {"kind": "circle", "center": xyz(center),
                "axis": xyz(axis), "ref_direction": xyz(reference), "radius": radius}}})
    }

    fn picked(surface: Value, edges: Vec<Value>) -> Result<V3, String> {
        let rows: Vec<Value> = edges
            .into_iter()
            .enumerate()
            .map(|(i, mut edge)| {
                edge["edge"] = json!(format!("e{i}"));
                edge["faces"] = json!(["f"]);
                edge
            })
            .collect();
        let model = json!({"feature_input_topologies": [{"id": "s", "input_of": "x",
            "faces": ["f"], "edge_geometry": rows,
            "face_geometry": [{"face": "f", "surface": surface, "reversed": false}]}]});
        interior_point(
            &json!({"id": "x"}),
            &json!({"state": "s", "faces": ["f"]}),
            &Context::testing(&model),
        )
    }

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} instead of {b}");
    }

    const TURN: f64 = std::f64::consts::TAU;
    const X: [f64; 3] = [1.0, 0.0, 0.0];

    #[test]
    fn a_cone_between_two_whole_rims_is_picked_halfway_up() {
        let cone = json!({"kind": "cone", "origin": xyz([0.0; 3]), "axis": xyz(Z),
            "ref_direction": xyz(X), "radius": 3.0, "ratio": 1.0,
            "half_angle": std::f64::consts::FRAC_PI_4});
        let rim = |z: f64| arc([0.0, 0.0, z], Z, X, 3.0 + z, TURN);
        let [x, y, z] = picked(cone, vec![rim(0.0), rim(2.0)]).unwrap();
        close(z, 1.0);
        close(x.hypot(y), 4.0);
    }

    #[test]
    fn a_ring_of_a_torus_is_the_shorter_band_between_its_rims() {
        // The inner quarter, from the plane through the tube's top to its innermost circle.
        let torus = json!({"kind": "torus", "center": xyz([0.0; 3]), "axis": xyz(Z),
            "ref_direction": xyz(X), "major_radius": 5.0, "minor_radius": 1.0});
        let rims = vec![
            arc([0.0, 0.0, 1.0], Z, X, 5.0, TURN),
            arc([0.0; 3], Z, X, 4.0, TURN),
        ];
        let [x, y, z] = picked(torus, rims).unwrap();
        let h = std::f64::consts::FRAC_1_SQRT_2;
        close(x.hypot(y), 5.0 - h);
        close(z, h);
    }

    #[test]
    fn a_rolled_corner_keeps_clear_of_the_pole_of_its_sphere() {
        let sphere = json!({"kind": "sphere", "center": xyz([0.0; 3]), "axis": xyz(Z),
            "ref_direction": xyz(X), "radius": 2.0});
        let y = [0.0, 1.0, 0.0];
        let quarter = TURN / 4.0;
        let sides = vec![
            arc([0.0; 3], Z, X, 2.0, quarter),
            arc([0.0; 3], X, y, 2.0, quarter),
            arc([0.0; 3], y, Z, 2.0, quarter),
        ];
        let at = picked(sphere, sides).unwrap();
        close(norm(at), 2.0);
        assert!(at.iter().all(|c| *c > 0.2), "{at:?}");
    }

    #[test]
    fn a_boundary_beside_the_stated_surface_is_refused() {
        let cylinder = json!({"kind": "cylinder", "origin": xyz([0.0; 3]), "axis": xyz(Z),
            "ref_direction": xyz(X), "radius": 3.0});
        let rim = |z: f64| arc([0.0, 0.0, z], Z, X, 3.1, TURN);
        let reason = picked(cylinder, vec![rim(0.0), rim(2.0)]).unwrap_err();
        assert!(reason.contains("does not run on"), "{reason}");
    }
}
