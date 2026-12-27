//! Edge sampling over the geometry of stored intermediate results.

use cadmpeg_core::decode::{DecodeArena, DecodeContext, DecodePolicy};
use cadmpeg_ir::geometry::SolvedCurveGeometry;
use serde_json::{json, Value};

/// How far (mm) a stored curve's trimmed ends may lie from its own vertices. CAD kernels fit
/// intersection curves to about this, so an exact match would refuse ordinary edges.
const END_MM: f64 = 1e-3;

/// The records an edge is sampled from, by id; the first of an id counts.
pub(crate) struct Carriers<'a> {
    bodies: HashMap<&'a str, &'a cadmpeg_ir::topology::Body>,
    edges: HashMap<&'a str, &'a cadmpeg_ir::topology::Edge>,
    curves: HashMap<&'a str, &'a cadmpeg_ir::geometry::Curve>,
    vertices: HashMap<&'a str, &'a cadmpeg_ir::topology::Vertex>,
    points: HashMap<&'a str, &'a cadmpeg_ir::topology::Point>,
}

fn by_id<'a, T>(rows: &'a [T], id: impl Fn(&'a T) -> &'a str) -> HashMap<&'a str, &'a T> {
    let mut found = HashMap::with_capacity(rows.len());
    for row in rows {
        found.entry(id(row)).or_insert(row);
    }
    found
}

impl<'a> Carriers<'a> {
    pub(crate) fn new(geometry: &'a cadmpeg_ir::document::Topology) -> Self {
        Self {
            bodies: by_id(&geometry.bodies, |row| row.id.as_str()),
            edges: by_id(&geometry.edges, |row| row.id.as_str()),
            curves: by_id(&geometry.curves, |row| row.id.as_str()),
            vertices: by_id(&geometry.vertices, |row| row.id.as_str()),
            points: by_id(&geometry.points, |row| row.id.as_str()),
        }
    }

    fn position(
        &self,
        vertex: &cadmpeg_ir::ids::VertexId,
    ) -> Option<cadmpeg_ir::units::FinitePoint3> {
        let vertex = self.vertices.get(vertex.as_str())?;
        Some(self.points.get(vertex.point.as_str())?.position())
    }
}

pub(crate) fn sample(ir: &Carriers<'_>, id: &str, body: &str) -> Option<Value> {
    // Evaluation is third-party code on file-controlled geometry, with the decoder's guard
    // and resource policy. Unsupported carriers leave a missing sample, never a guessed one.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let transform = ir
            .bodies
            .get(body)?
            .transform
            .unwrap_or_else(cadmpeg_ir::transform::Transform::identity);
        if !rigid(transform) {
            return None;
        }
        let placed = |point: cadmpeg_ir::units::FinitePoint3| transform.apply_point(point.get());
        let edge = ir.edges.get(id)?;
        let curve = ir.curves.get(edge.curve()?.as_str())?;
        let kind = curve_kind(curve.geometry.solved()?)?;
        let curved = matches!(kind, "ellipse" | "nurbs");
        if edge.param_range().is_none() && kind == "line" {
            let start = placed(ir.position(edge.start()?)?)?;
            let end = placed(ir.position(edge.end()?)?)?;
            // A line's two vertices bound it even without a parameter interval.
            // Prove they lie on the stored carrier before deriving a midpoint.
            let carrier = serde_json::to_value(curve.geometry.solved()?).ok()?;
            let carrier = line_carrier(&carrier)?;
            let [x, y, z] = carrier.0;
            let carrier_origin = transform
                .apply_point(cadmpeg_ir::math::Point3::new(x, y, z))?
                .get();
            let [x, y, z] = carrier.1;
            let carrier_direction = transform
                .apply_vector(cadmpeg_ir::math::Vector3::new(x, y, z))?
                .get();
            let start = start.get();
            let end = end.get();
            return line_sample(
                id,
                [start.x, start.y, start.z],
                [end.x, end.y, end.z],
                [carrier_origin.x, carrier_origin.y, carrier_origin.z],
                [
                    carrier_direction.x,
                    carrier_direction.y,
                    carrier_direction.z,
                ],
            );
        }
        let [a, b] = edge.param_range()?.get();
        if matches!(kind, "circle" | "ellipse") && b - a > std::f64::consts::TAU {
            return None;
        }
        let mid = a * 0.5 + b * 0.5;
        let arena = DecodeArena::new();
        let policy = DecodePolicy::desktop();
        let (ctx, _) = DecodeContext::from_root_bytes(&[], &arena, &policy).ok()?;
        let interior = cadmpeg_ir::eval::decode::curve_point(&ctx, &curve.geometry, mid).ok()?;
        let tangent = cadmpeg_ir::eval::decode::curve_tangent(&ctx, &curve.geometry, mid).ok()?;
        let along = transform.apply_vector(tangent.get())?.get();
        let (x, y, z) = (along.x, along.y, along.z);
        let mut tangent = cadmpeg_ir::units::UnitVector3::normalized(along)?;
        let start = placed(ir.position(edge.start()?)?)?;
        let end = placed(ir.position(edge.end()?)?)?;
        if curved {
            if a >= b {
                return None;
            }
            let first =
                placed(cadmpeg_ir::eval::decode::curve_point(&ctx, &curve.geometry, a).ok()?)?;
            let last =
                placed(cadmpeg_ir::eval::decode::curve_point(&ctx, &curve.geometry, b).ok()?)?;
            let close = |a: cadmpeg_ir::units::FinitePoint3, b: cadmpeg_ir::units::FinitePoint3| {
                let (a, b) = (a.get(), b.get());
                (a.x - b.x).abs() <= END_MM
                    && (a.y - b.y).abs() <= END_MM
                    && (a.z - b.z).abs() <= END_MM
            };
            if !(close(first, start) && close(last, end)) {
                if !(close(first, end) && close(last, start)) {
                    return None;
                }
                tangent = cadmpeg_ir::units::UnitVector3::normalized(
                    cadmpeg_ir::math::Vector3::new(-x, -y, -z),
                )?;
            }
        }
        let mut sample = json!({"edge": id, "interior": placed(interior)?, "tangent": tangent,
            "curve_kind": kind, "faces": [], "supports": [], "start": start, "end": end});
        // Keep the exact carrier beside its samples: closed blends must prove
        // circularity from the source curve, not from three coincident samples.
        if let Some(carrier) =
            cadmpeg_ir::geometry::placement::placed_curve(transform, curve.geometry.solved()?)
                .and_then(|curve| serde_json::to_value(curve).ok())
        {
            if let Some(fields) = sample.as_object_mut() {
                fields.insert("carrier".into(), json!({"curve": carrier, "range": [a, b]}));
            }
        }
        ctx.finish_session().ok()?;
        Some(sample)
    }))
    .ok()
    .flatten()
}

fn curve_kind(mut geometry: &SolvedCurveGeometry) -> Option<&'static str> {
    for _ in 0..64 {
        match geometry {
            SolvedCurveGeometry::Line(_) => return Some("line"),
            SolvedCurveGeometry::Circle(_) => return Some("circle"),
            SolvedCurveGeometry::Ellipse(_) => return Some("ellipse"),
            SolvedCurveGeometry::Nurbs(_) => return Some("nurbs"),
            SolvedCurveGeometry::Transformed(placed) if rigid(*placed.transform()) => {
                geometry = placed.basis();
            }
            _ => return None,
        }
    }
    None
}

/// Reflections preserve lines and circles too; neither scale nor shear does in general.
fn rigid(transform: cadmpeg_ir::transform::Transform) -> bool {
    if transform.is_proper_rigid() {
        return true;
    }
    let mut rows = transform.affine_rows();
    for row in &mut rows {
        if let Some(x) = row.first_mut() {
            *x = -*x;
        }
    }
    cadmpeg_ir::transform::Transform::affine(rows).is_some_and(|t| t.is_proper_rigid())
}

/// Only a directly stated analytic line may replace an absent parameter range.
fn line_carrier(value: &Value) -> Option<([f64; 3], [f64; 3])> {
    if value.get("kind")?.as_str()? != "line" {
        return None;
    }
    let xyz = |key| {
        let v = value.get(key)?;
        Some([
            v.get("x")?.as_f64()?,
            v.get("y")?.as_f64()?,
            v.get("z")?.as_f64()?,
        ])
    };
    Some((xyz("origin")?, xyz("direction")?))
}

fn line_sample(
    id: &str,
    start: [f64; 3],
    end: [f64; 3],
    origin: [f64; 3],
    direction: [f64; 3],
) -> Option<Value> {
    if start
        .iter()
        .chain(&end)
        .chain(&origin)
        .chain(&direction)
        .any(|v| !v.is_finite())
    {
        return None;
    }
    let length = |v: [f64; 3]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    let delta = std::array::from_fn(|i| {
        end.get(i).copied().unwrap_or(0.0) - start.get(i).copied().unwrap_or(0.0)
    });
    let chord = length(delta);
    let scale = length(direction);
    if !chord.is_finite() || chord <= 1e-9 || !scale.is_finite() || scale <= 1e-12 {
        return None;
    }
    let unit = direction.map(|x| x / scale);
    for point in [start, end] {
        let offset: [f64; 3] = std::array::from_fn(|i| {
            point.get(i).copied().unwrap_or(0.0) - origin.get(i).copied().unwrap_or(0.0)
        });
        let parameter = offset.iter().zip(unit).map(|(a, b)| a * b).sum::<f64>();
        let residual: [f64; 3] = std::array::from_fn(|i| {
            offset.get(i).copied().unwrap_or(0.0) - parameter * unit.get(i).copied().unwrap_or(0.0)
        });
        if !parameter.is_finite() || length(residual) > 1e-7 {
            return None;
        }
    }
    let midpoint: [f64; 3] = std::array::from_fn(|i| {
        start.get(i).copied().unwrap_or(0.0) * 0.5 + end.get(i).copied().unwrap_or(0.0) * 0.5
    });
    let xyz = |p: [f64; 3]| json!({"x":p.first(),"y":p.get(1),"z":p.get(2)});
    Some(
        json!({"edge":id,"start":xyz(start),"end":xyz(end),"interior":xyz(midpoint),
        "tangent":xyz(delta.map(|v|v/chord)),"curve_kind":"line","faces":[],"supports":[]}),
    )
}

const LIMIT: usize = 10_000;
use std::collections::{BTreeMap, BTreeSet, HashMap};
pub(crate) fn reachable<'a>(
    body: &'a Value,
    rows: &BTreeMap<&'a str, &'a Value>,
    children: &BTreeMap<&'a str, Vec<&'a Value>>,
    remaining: &mut usize,
) -> Option<BTreeSet<&'a str>> {
    let mut reached = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut queue = vec![(body, 0)];
    while let Some((row, level)) = queue.pop() {
        *remaining = remaining.checked_sub(1)?;
        if level == 5 {
            reached.insert(row.get("edge")?.as_str()?);
            continue;
        }
        let mut ids = Vec::new();
        if level == 0 || level == 2 {
            let id = row.get("id")?.as_str()?;
            for candidate in children.get(id).into_iter().flatten() {
                *remaining = remaining.checked_sub(1)?;
                ids.push(candidate.get("id")?.as_str()?);
            }
            if level == 2 {
                for member in row.get("members")?.as_array()? {
                    if member.get("kind").and_then(Value::as_str) == Some("wire_edge") {
                        reached.insert(member.get("id")?.as_str()?);
                    }
                }
            }
        } else {
            let path = match level {
                1 => "/shells",
                3 => "/loops/loops",
                4 => "/boundary/coedges",
                _ => return None,
            };
            for member in row.pointer(path)?.as_array()? {
                ids.push(member.as_str()?);
            }
        }
        if ids.len() > LIMIT || reached.len() > LIMIT {
            return None;
        }
        for id in ids {
            *remaining = remaining.checked_sub(1)?;
            if visited.insert(id) {
                if visited.len() > LIMIT {
                    return None;
                }
                queue.push((*rows.get(id)?, level + 1));
            }
        }
    }
    Some(reached)
}

/// Retain a resolved design pick from a standalone stored dependency evaluation.
/// The caller must still prove the sampled edge on the rebuilt body.
pub fn resolved_blend_input(
    ir: &cadmpeg_ir::CadIr,
    feature: &str,
) -> Result<Option<Value>, String> {
    let design = serde_json::to_value(&ir.design)
        .map_err(|_| "its stored design could not be read".to_owned())?;
    let resolved = design
        .get("features")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.get("id").and_then(Value::as_str) == Some(feature))
        .filter_map(|row| {
            row.pointer("/definition/operation/value/sets")
                .and_then(Value::as_array)
        })
        .flatten()
        .filter_map(|set| set.pointer("/edges/picks/value").and_then(Value::as_array))
        .flatten()
        .any(|pick| {
            pick.get("resolved")
                .and_then(Value::as_array)
                .is_some_and(|edges| !edges.is_empty())
        });
    if !resolved {
        return Ok(None);
    }
    resolved_blend_state(ir, &design, feature).map(Some).ok_or_else(|| {
        "its native edge pick carries a resolved edge, but Dutchman could not bind it to a unique stored dependency edge; this selection is not supported yet".to_owned()
    })
}

fn resolved_blend_state(ir: &cadmpeg_ir::CadIr, design: &Value, id: &str) -> Option<Value> {
    let features = design
        .get("features")?
        .as_array()
        .filter(|rows| rows.len() <= LIMIT)?;
    let unique = |id: &str| {
        let mut found = features
            .iter()
            .filter(|row| row.get("id").and_then(Value::as_str) == Some(id));
        let row = found.next()?;
        found.next().is_none().then_some(row)
    };
    let feature = unique(id)?;
    let operation = feature.pointer("/definition/operation")?;
    if !matches!(operation.get("kind")?.as_str()?, "fillet" | "chamfer") {
        return None;
    }
    let sets = operation.pointer("/value/sets")?.as_array()?;
    let [set] = sets.as_slice() else { return None };
    let selection = set.get("edges")?;
    if selection.pointer("/at/kind")?.as_str()? != "input"
        || selection.pointer("/picks/kind")?.as_str()? != "named"
    {
        return None;
    }
    let picks = selection
        .pointer("/picks/value")?
        .as_array()
        .filter(|p| !p.is_empty() && p.len() <= 256)?;
    let mut producer = None;
    let mut edges = Vec::new();
    for pick in picks {
        if pick
            .as_object()?
            .keys()
            .any(|key| !matches!(key.as_str(), "target" | "native" | "resolved"))
            || pick.pointer("/target/value")?.as_object()?.len() != 1
        {
            return None;
        }
        if pick.pointer("/target/kind")?.as_str()? != "native"
            || pick.pointer("/target/value/within/kind")?.as_str()? != "feature"
        {
            return None;
        }
        let owner = pick.pointer("/target/value/within/value")?.as_str()?;
        unique(owner)?;
        if producer.is_some_and(|previous| previous != owner) || owner == id {
            return None;
        }
        producer = Some(owner);
        let resolved = pick.get("resolved")?.as_array()?;
        let [edge] = resolved.as_slice() else {
            return None;
        };
        if edge.get("kind")?.as_str()? != "edge" {
            return None;
        }
        let edge = edge.get("value")?.as_str()?;
        if edges.contains(&edge) {
            return None;
        }
        edges.push(edge);
    }
    let producer = producer?;
    // Dependencies and timeline order are independently retained in the projected rows.
    let wire = crate::ir_wire::to_value(ir).ok()?;
    let rows = wire.pointer("/model/features")?.as_array()?;
    let consumer = rows
        .iter()
        .find(|f| f.get("id").and_then(Value::as_str) == Some(id))?;
    let previous = rows
        .iter()
        .find(|f| f.get("id").and_then(Value::as_str) == Some(producer))?;
    if previous.get("ordinal")?.as_u64()? >= consumer.get("ordinal")?.as_u64()?
        || !consumer
            .get("dependencies")?
            .as_array()?
            .iter()
            .any(|d| d.as_str() == Some(producer))
    {
        return None;
    }
    let evaluations = design
        .get("evaluations")?
        .as_array()
        .filter(|rows| rows.len() <= LIMIT)?;
    let mut evaluations = evaluations.iter().filter(|row| {
        row.pointer("/of/kind").and_then(Value::as_str) == Some("state")
            && row.pointer("/of/value/kind").and_then(Value::as_str) == Some("after")
            && row.pointer("/of/value/value/kind").and_then(Value::as_str) == Some("feature")
            && row.pointer("/of/value/value/value").and_then(Value::as_str) == Some(producer)
    });
    let evaluation = evaluations.next()?;
    let scopes = design.get("scopes")?.as_array()?;
    let [scope] = scopes.as_slice() else {
        return None;
    };
    if scope.get("definition")? != evaluation.get("scope")? {
        return None;
    }
    if evaluations.next().is_some()
        || evaluation.get("status")?.as_str()? != "current"
        || evaluation.get("configuration").is_some()
        || evaluation.pointer("/content/base/kind")?.as_str()? != "empty"
    {
        return None;
    }
    let delta = evaluation.pointer("/content/delta")?;
    // Composed, removed or separately posed records need the state composer.
    for key in ["removed", "poses", "instance_bodies", "names"] {
        if !delta.get(key)?.as_array()?.is_empty() {
            return None;
        }
    }
    for key in ["members", "owners"] {
        if !delta.get(key)?.as_object()?.is_empty() {
            return None;
        }
    }
    let records = delta.get("records")?;
    let count = records
        .as_object()?
        .values()
        .try_fold(0usize, |n, rows| n.checked_add(rows.as_array()?.len()))?;
    if count > LIMIT {
        return None;
    }
    let mut stored = ir.clone();
    stored.geometry = serde_json::from_value(records.clone()).ok()?;
    let rows: BTreeMap<&str, &Value> = records
        .as_object()?
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|row| Some((row.get("id")?.as_str()?, row)))
        .collect();
    if rows.len() != count {
        return None;
    }
    let mut children: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    for (arena, key) in [("regions", "body"), ("faces", "shell")] {
        for row in records.get(arena)?.as_array()? {
            children
                .entry(row.get(key)?.as_str()?)
                .or_default()
                .push(row);
        }
    }
    let mut work = 100_000;
    let mut owners = Vec::new();
    for body in records.get("bodies")?.as_array()? {
        let reached = reachable(body, &rows, &children, &mut work)?;
        if edges.iter().all(|edge| reached.contains(edge)) {
            owners.push(body.get("id")?.as_str()?);
        }
    }
    let [body] = owners.as_slice() else {
        return None;
    };
    let carriers = Carriers::new(&stored.geometry);
    let geometry: Option<Vec<_>> = edges
        .iter()
        .map(|edge| sample(&carriers, edge, body))
        .collect();
    Some(json!({"input_of": id, "edges": edges, "edge_geometry": geometry?, "bodies": []}))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    #[test]
    fn unranged_lines_require_two_distinct_endpoints_on_the_carrier() {
        let carrier = json!({"kind":"line","origin":{"x":1.,"y":2.,"z":3.},"direction":{"x":0.,"y":0.,"z":1.}});
        let (origin, direction) = line_carrier(&carrier).unwrap();
        let start = [1., 2., 4.];
        let end = [1., 2., 8.];
        let sample = line_sample("edge", start, end, origin, direction).unwrap();
        assert_eq!(sample["interior"], json!({"x":1.,"y":2.,"z":6.}));
        assert_eq!(sample["tangent"], json!({"x":0.,"y":0.,"z":1.}));
        assert!(line_sample("edge", start, start, origin, direction).is_none());
        assert!(line_sample("edge", start, [2., 2., 8.], origin, direction).is_none());
        assert!(line_sample("edge", start, end, origin, [0.; 3]).is_none());
        assert!(line_carrier(&json!({"kind":"circle"})).is_none());
    }
}

#[cfg(test)]
mod curved_tests {
    use super::*;
    use crate::{Format, Report};
    use std::path::Path;

    fn point(x: f64, y: f64) -> Value {
        json!({"x": x, "y": y, "z": 0.0})
    }

    fn ellipse() -> Value {
        json!({"kind":"ellipse","center":point(0.,0.),
            "axis":{"x":0.,"y":0.,"z":1.},"major_direction":point(1.,0.),
            "major_radius":4.,"minor_radius":2.})
    }

    fn spline(rational: bool, closed: bool) -> Value {
        let points = if closed {
            vec![point(0., 0.), point(2., 4.), point(-2., 4.), point(0., 0.)]
        } else {
            vec![point(0., 0.), point(2., 4.), point(4., 0.)]
        };
        let poles = if rational {
            json!({"kind":"rational","points":points.iter().enumerate().map(|(i,p)|
                json!({"point":p,"weight":if i == 1 { 2. } else { 1. }})).collect::<Vec<_>>()})
        } else {
            json!({"kind":"polynomial","points":points})
        };
        json!({"kind":"nurbs","degree":if closed { 3 } else { 2 },"knots":if closed { vec![0.,0.,0.,0.,1.,1.,1.,1.] } else { vec![0.,0.,0.,1.,1.,1.] },
            "poles":poles,"periodic":false})
    }

    fn model(curve: Value, range: Value, ends: [Value; 2]) -> cadmpeg_ir::CadIr {
        let mut ir = cadmpeg_ir::examples::unit_cube().unwrap();
        let mut rows = serde_json::to_value(&ir.geometry).unwrap();
        let edge = rows["edges"][0].clone();
        let curve_id = edge["carrier"]["curve"].clone();
        for row in rows["curves"].as_array_mut().unwrap() {
            if row["id"] == curve_id {
                row["geometry"] = json!({"kind":"solved","value":curve});
            }
        }
        rows["edges"][0]["carrier"]["param_range"] = range;
        for (key, position) in ["start", "end"].into_iter().zip(ends) {
            let vertex = rows["vertices"]
                .as_array()
                .unwrap()
                .iter()
                .find(|v| v["id"] == edge["ends"][key])
                .unwrap();
            let id = vertex["point"].clone();
            for row in rows["points"].as_array_mut().unwrap() {
                if row["id"] == id {
                    row["position"] = position.clone();
                }
            }
        }
        ir.geometry = serde_json::from_value(rows).unwrap();
        ir.geometry.bodies[0].transform = Some(cadmpeg_ir::transform::Transform::identity());
        ir
    }

    fn sampled(ir: &cadmpeg_ir::CadIr) -> Option<Value> {
        sample(
            &Carriers::new(&ir.geometry),
            ir.geometry.edges[0].id.as_str(),
            ir.geometry.bodies[0].id.as_str(),
        )
    }

    #[test]
    fn closed_circle_samples_retain_the_analytic_carrier() {
        let circle = json!({"kind":"circle","center":point(0.,0.),
            "axis":{"x":0.,"y":0.,"z":1.},"ref_direction":point(1.,0.),"radius":4.});
        let range = json!([0., std::f64::consts::TAU]);
        let ir = model(
            circle.clone(),
            range.clone(),
            [point(4., 0.), point(4., 0.)],
        );
        let sample = sampled(&ir).unwrap();
        assert_eq!(sample["carrier"]["curve"], circle);
        assert_eq!(sample["carrier"]["range"], range);
    }

    #[test]
    fn curved_edges_forward_reversed_and_closed() {
        let mut cases = vec![(
            ellipse(),
            json!([0., std::f64::consts::PI]),
            [point(4., 0.), point(-4., 0.)],
            point(0., 2.),
        )];
        cases.push((
            ellipse(),
            json!([0., std::f64::consts::TAU]),
            [point(4., 0.), point(4., 0.)],
            point(-4., 0.),
        ));
        for rational in [false, true] {
            // Open polynomial and rational quadratics have different interior points.
            cases.push((
                spline(rational, false),
                json!([0., 1.]),
                [point(0., 0.), point(4., 0.)],
                point(2., if rational { 8. / 3. } else { 2. }),
            ));
        }
        for (curve, range, ends, interior) in cases {
            for reversed in [false, true] {
                let ends = if reversed {
                    [ends[1].clone(), ends[0].clone()]
                } else {
                    ends.clone()
                };
                let ir = model(curve.clone(), range.clone(), ends);
                let sample = sampled(&ir).unwrap();
                assert_eq!(sample["carrier"]["range"], range);
                let carrier = ir
                    .geometry
                    .curves
                    .iter()
                    .find(|curve| Some(&curve.id) == ir.geometry.edges[0].curve())
                    .unwrap();
                assert_eq!(
                    sample["carrier"]["curve"],
                    serde_json::to_value(carrier.geometry.solved().unwrap()).unwrap()
                );
                for axis in ["x", "y", "z"] {
                    assert!(
                        (sample["interior"][axis].as_f64().unwrap()
                            - interior[axis].as_f64().unwrap())
                        .abs()
                            < 1e-8
                    );
                }
                let tangent = &sample["tangent"];
                let norm: f64 = ["x", "y", "z"]
                    .iter()
                    .map(|a| tangent[a].as_f64().unwrap().powi(2))
                    .sum();
                assert!((norm - 1.).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn curved_edges_use_body_placement_and_refuse_scale() {
        for curve in [ellipse(), spline(false, false), spline(true, false)] {
            let is_ellipse = curve["kind"] == "ellipse";
            let mut ir = model(
                curve,
                if is_ellipse {
                    json!([0., std::f64::consts::PI])
                } else {
                    json!([0., 1.])
                },
                if is_ellipse {
                    [point(4., 0.), point(-4., 0.)]
                } else {
                    [point(0., 0.), point(4., 0.)]
                },
            );
            let original = sampled(&ir).unwrap();
            ir.geometry.bodies[0].transform = cadmpeg_ir::transform::Transform::affine([
                [0., -1., 0., 10.],
                [1., 0., 0., 20.],
                [0., 0., 1., 30.],
            ]);
            let placed = sampled(&ir).unwrap();
            assert!(
                (placed["interior"]["x"].as_f64().unwrap()
                    - (10. - original["interior"]["y"].as_f64().unwrap()))
                .abs()
                    < 1e-8
            );
            assert!(
                (placed["interior"]["y"].as_f64().unwrap()
                    - (20. + original["interior"]["x"].as_f64().unwrap()))
                .abs()
                    < 1e-8
            );
            ir.geometry.bodies[0].transform = cadmpeg_ir::transform::Transform::affine([
                [2., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., 1., 0.],
            ]);
            assert!(sampled(&ir).is_none());
        }
    }

    #[test]
    fn curved_edges_refuse_unproven_facts() {
        for curve in [ellipse(), spline(false, false), spline(true, false)] {
            let ellipse = curve["kind"] == "ellipse";
            let range = if ellipse {
                json!([0., std::f64::consts::PI])
            } else {
                json!([0., 1.])
            };
            let ends = if ellipse {
                [point(4., 0.), point(-4., 0.)]
            } else {
                [point(0., 0.), point(4., 0.)]
            };
            let ir = model(curve, range, ends);
            assert!(sampled(&ir).is_some());
            // A body that states no placement is not moved.
            let mut unplaced = ir.clone();
            unplaced.geometry.bodies[0].transform = None;
            assert_eq!(sampled(&unplaced), sampled(&ir));
            let mut missing = ir.clone();
            missing.geometry.edges[0].set_param_range(None);
            assert!(sampled(&missing).is_none());
            missing = ir.clone();
            missing.geometry.edges[0].ends = None;
            assert!(sampled(&missing).is_none());
            let wrong = model(
                if ellipse {
                    self::ellipse()
                } else {
                    spline(false, false)
                },
                if ellipse {
                    json!([0., 1.])
                } else {
                    json!([0., 0.5])
                },
                [point(4., 0.), point(-4., 0.)],
            );
            assert!(sampled(&wrong).is_none());
        }
        for rational in [false, true] {
            let ir = model(
                spline(rational, true),
                json!([0., 1.]),
                [point(0., 0.), point(0., 0.)],
            );
            assert!(sampled(&ir).is_some());
        }
        for weight in [Value::Null, json!(0.)] {
            let mut curve = spline(true, false);
            curve["poles"]["points"][0]["weight"] = weight;
            assert!(serde_json::from_value::<SolvedCurveGeometry>(curve).is_err());
        }
        let mut curve = ellipse();
        curve["major_radius"] = Value::Null;
        assert!(serde_json::from_value::<SolvedCurveGeometry>(curve).is_err());
        for (field, value) in [
            ("knots", json!([0., 1.])),
            ("knots", json!([0., 0., 1., 0., 1., 1.])),
            (
                "poles",
                json!({"kind":"rational","points":[{"point":point(0.,0.)}]}),
            ),
        ] {
            let mut curve = spline(true, false);
            curve[field] = value;
            assert!(serde_json::from_value::<SolvedCurveGeometry>(curve).is_err());
        }
    }
    pub(super) fn cube() -> cadmpeg_ir::CadIr {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/synthetic_cube.ipt");
        crate::read(Format::InventorPart, &path, &mut Report::default())
            .unwrap()
            .ir
    }

    pub(super) fn selection(ir: &cadmpeg_ir::CadIr) -> Value {
        let mut wire = crate::ir_wire::to_value(ir).unwrap();
        let body = wire["geometry"]["bodies"][0]["id"].clone();
        let edge = wire["geometry"]["edges"][0]["id"].clone();
        wire["geometry"].get_mut("bodies").unwrap()[0]["visible"] = json!(false);
        wire["model"].as_object_mut().unwrap().insert(
            "features".to_owned(),
            json!([
                {"id": "test:model:feature#base", "ordinal": 0, "outputs": [body]},
                {"id": "test:model:feature#blend", "ordinal": 1, "dependencies": ["test:model:feature#base"], "definition": {"kind": "operation", "value": {"kind": "fillet", "value": {"groups": [{"edges": {
                        "kind": "resolved", "value": {"edges": [edge], "native": "base edges"}}}]}}}, "source_properties": {}, "source_content": [], "outputs": []}
            ]),
        );
        wire
    }

    fn sample_edge(ir: &cadmpeg_ir::CadIr, edge: &str) -> Option<Value> {
        sample(
            &Carriers::new(&ir.geometry),
            edge,
            ir.geometry.bodies.first()?.id.as_str(),
        )
    }
    fn preserve(wire: &mut Value, ir: &cadmpeg_ir::CadIr) {
        let changes = legacy::plan(wire, ir);
        legacy::apply_json(wire, &changes);
    }
    mod legacy {
        use super::super::{reachable, sample, Carriers, LIMIT};
        use serde_json::{json, Value};
        use std::collections::{BTreeMap, BTreeSet};
        /// One feature's stored input edges: its position in the feature list and the feature, the
        /// input state that holds them, the selection that now names them, and whether the feature
        /// is a sweep (its path) rather than a blend.
        pub(crate) struct Change {
            index: usize,
            #[allow(dead_code)]
            feature: String,
            state: Value,
            selection: Value,
            path: bool,
        }

        /// The features whose resolved blend edges or sweep path become stored input edges.
        pub(crate) fn plan(document: &Value, ir: &cadmpeg_ir::CadIr) -> Vec<Change> {
            let Some(wire) = document.get("model").and_then(Value::as_object) else {
                return Vec::new();
            };
            let Some(features) = wire.get("features").and_then(Value::as_array) else {
                return Vec::new();
            };
            if features.len() > LIMIT {
                return Vec::new();
            }
            let available = LIMIT.saturating_sub(
                wire.get("feature_input_topologies")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len),
            );
            let rows: BTreeMap<&str, &Value> = wire
                .values()
                .chain(
                    document
                        .get("geometry")
                        .and_then(Value::as_object)
                        .into_iter()
                        .flat_map(|home| home.values()),
                )
                .filter_map(Value::as_array)
                .flatten()
                .filter_map(|row| Some((row.get("id")?.as_str()?, row)))
                .collect();
            let mut children: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
            for (arena, key) in [("regions", "body"), ("faces", "shell")] {
                for row in document
                    .pointer(&format!("/geometry/{arena}"))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(parent) = row.get(key).and_then(Value::as_str) {
                        children.entry(parent).or_default().push(row);
                    }
                }
            }
            let mut changes = Vec::new();
            let mut remaining_edges = LIMIT;
            let mut remaining_work = 100_000usize;
            for (index, feature) in features.iter().enumerate() {
                if remaining_work == 0 || changes.len() == available {
                    break;
                }
                let Some(id) = feature.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(ordinal) = feature.get("ordinal").and_then(Value::as_u64) else {
                    continue;
                };
                let state_id = format!("{id}:stored-input-edges");
                if rows.contains_key(state_id.as_str()) {
                    continue;
                }
                let Some((edges, native, path)) = selection(feature) else {
                    continue;
                };
                if edges.is_empty() || edges.len() > 256 {
                    continue;
                }
                if edges
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<BTreeSet<_>>()
                    .len()
                    != edges.len()
                {
                    continue;
                }
                if edges.len() > remaining_edges {
                    continue;
                }
                let dependencies = feature.get("dependencies").and_then(Value::as_array);
                let Some(dependencies) = dependencies.filter(|d| d.len() <= LIMIT) else {
                    continue;
                };
                let mut owners = BTreeSet::new();
                let mut bounded = true;
                for dependency in dependencies {
                    let Some(remaining) = remaining_work.checked_sub(1) else {
                        bounded = false;
                        break;
                    };
                    remaining_work = remaining;
                    let Some(base) = dependency.as_str().and_then(|id| rows.get(id)).copied()
                    else {
                        continue;
                    };
                    if base
                        .get("ordinal")
                        .and_then(Value::as_u64)
                        .is_none_or(|base| base >= ordinal)
                    {
                        continue;
                    }
                    let Some(outputs) = base
                        .get("outputs")
                        .and_then(Value::as_array)
                        .filter(|o| o.len() <= LIMIT)
                    else {
                        bounded = false;
                        break;
                    };
                    for body in outputs {
                        let Some(remaining) = remaining_work.checked_sub(1) else {
                            bounded = false;
                            break;
                        };
                        remaining_work = remaining;
                        let Some(body) =
                            body.as_str()
                                .and_then(|id| rows.get(id))
                                .copied()
                                .filter(|body| {
                                    body.get("visible").and_then(Value::as_bool) == Some(false)
                                })
                        else {
                            continue;
                        };
                        if let Some(reached) =
                            reachable(body, &rows, &children, &mut remaining_work)
                        {
                            if edges
                                .iter()
                                .all(|edge| edge.as_str().is_some_and(|id| reached.contains(id)))
                            {
                                if let Some(id) = body.get("id").and_then(Value::as_str) {
                                    owners.insert(id);
                                }
                            }
                        } else {
                            bounded = false;
                        }
                    }
                }
                if !bounded || owners.len() != 1 {
                    continue;
                }
                let Some(body) = owners.first().copied() else {
                    continue;
                };
                remaining_edges = remaining_edges.saturating_sub(edges.len());
                let geometry: Vec<Value> = edges
                    .iter()
                    .filter_map(|edge| sample(&Carriers::new(&ir.geometry), edge.as_str()?, body))
                    .collect();
                let bodies: Vec<&str> = if path { vec![body] } else { Vec::new() };
                let state = json!({"id": state_id, "input_of": id, "edges": edges, "edge_geometry": geometry, "bodies": bodies, "faces": [], "face_owners": [], "face_geometry": [], "body_writers": [], "vertices": []});
                let selection = json!({"kind": if path { "historical_edges" } else { "historical" }, "value": {
            "state": state_id, "edges": edges, "native": native}});
                changes.push(Change {
                    index,
                    feature: id.to_owned(),
                    state,
                    selection,
                    path,
                });
            }
            changes
        }

        #[cfg(test)]
        pub(crate) fn apply_json(document: &mut Value, changes: &[Change]) {
            let Some(wire) = document.get_mut("model").and_then(Value::as_object_mut) else {
                return;
            };
            for Change {
                index,
                state,
                selection,
                path,
                ..
            } in changes
            {
                let (index, state, selection, path) =
                    (*index, state.clone(), selection.clone(), *path);
                if let Some(feature) = wire
                    .get_mut("features")
                    .and_then(Value::as_array_mut)
                    .and_then(|f| f.get_mut(index))
                {
                    let wrapped = feature.pointer("/definition/kind").and_then(Value::as_str)
                        == Some("post_process");
                    let root = if wrapped {
                        "/definition/value/operation/value"
                    } else {
                        "/definition/value/value"
                    };
                    let path = format!("{root}/{}", if path { "path" } else { "groups/0/edges" });
                    if let Some(edges) = feature.pointer_mut(&path) {
                        *edges = selection;
                    }
                }
                if let Some(states) = wire
                    .entry("feature_input_topologies")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                {
                    states.push(state);
                }
            }
        }

        /// A resolved blend selection or an ordered topological sweep path. These refer only
        /// to CADIR geometry; no source-native bytes or edge numbers are interpreted here.
        fn selection(feature: &Value) -> Option<(&[Value], &str, bool)> {
            let definition = operation(feature);
            match operation_kind(feature)? {
                "fillet" | "chamfer" => {
                    let groups = definition
                        .get("groups")?
                        .as_array()
                        .filter(|g| g.len() == 1)?;
                    let selection = groups.first()?.get("edges")?;
                    if selection.get("kind")?.as_str()? != "resolved" {
                        return None;
                    }
                    let native = selection
                        .pointer("/value/native")?
                        .as_str()
                        .filter(|native| !native.trim().is_empty())?;
                    Some((
                        selection.pointer("/value/edges")?.as_array()?,
                        native,
                        false,
                    ))
                }
                "sweep" => {
                    let path = definition.get("path")?;
                    if path.get("kind")?.as_str()? != "edges" {
                        return None;
                    }
                    // PathRef::Edges already names neutral edge identities in order. The
                    // consuming feature id records provenance for the temporary input state.
                    Some((
                        path.get("value")?.as_array()?,
                        feature.get("id")?.as_str()?,
                        true,
                    ))
                }
                _ => None,
            }
        }

        fn operation_enum(feature: &Value) -> &Value {
            match feature.pointer("/definition/kind").and_then(Value::as_str) {
                Some("operation") => feature.pointer("/definition/value").unwrap_or(&Value::Null),
                Some("post_process") => feature
                    .pointer("/definition/value/operation")
                    .unwrap_or(&Value::Null),
                _ => &Value::Null,
            }
        }
        fn operation_kind(feature: &Value) -> Option<&str> {
            operation_enum(feature).get("kind").and_then(Value::as_str)
        }
        fn operation(feature: &Value) -> &Value {
            operation_enum(feature).get("value").unwrap_or(&Value::Null)
        }
    }
    #[test]
    fn design_resolved_native_picks_require_unique_dependency_geometry() {
        use crate::design_history::tests::{design_only, feature, sketch_id, square_sketch};
        let first = square_sketch(1, 1);
        let mut second = square_sketch(2, 2);
        // State the dependency in the design frame: model rows are only a view.
        second.0["plane"]["inputs"] = json!([{
            "role": {"subject": "whole", "relation": {"kind": "coincident"}},
            "reference": {"kind": "picks", "value": {"at": {"kind": "input"},
                "picks": {"kind": "named", "value": [{"target": {"kind": "native",
                    "value": {"within": {"kind": "feature", "value": "test:design:feature#1"}}}}]}}}
        }]);
        let mut ir = design_only(
            vec![
                feature(1, "Base", json!({"kind":"sketch","value":sketch_id(1)})),
                feature(2, "Consumer", json!({"kind":"sketch","value":sketch_id(2)})),
            ],
            vec![first, second],
            None,
        );
        let wire = crate::ir_wire::to_value(&ir).unwrap();
        let edge = wire["geometry"]["edges"][0]["id"].clone();
        let mut design = json!({"scopes": [{"definition": "test:model:product_definition#root"}], "features": [
            {"id": "test:design:feature#1"},
            {"id": "test:design:feature#2", "definition": {"operation": {
                "kind": "fillet", "value": {"sets": [{"edges": {
                    "at": {"kind": "input"}, "picks": {"kind": "named", "value": [{
                        "target": {"kind": "native", "value": {"within": {"kind": "feature", "value": "test:design:feature#1"}}},
                        "resolved": [{"kind": "edge", "value": edge}]
                    }]}
                }}]}
            }}}
        ], "evaluations": [{
            "status": "current", "scope": "test:model:product_definition#root",
            "of": {"kind": "state", "value": {"kind": "after", "value": {"kind": "feature", "value": "test:design:feature#1"}}},
            "content": {"base": {"kind": "empty"}, "delta": {
                "removed": [], "poses": [], "instance_bodies": [], "names": [],
                "members": {}, "owners": {}, "records": wire["geometry"]
            }}
        }]});
        let state = resolved_blend_state(&ir, &design, "test:design:feature#2").unwrap();
        assert_eq!(state["edges"], json!([edge]));
        assert_eq!(state["edge_geometry"].as_array().unwrap().len(), 1);
        let baseline = design.clone();
        design["features"][1]["definition"]["operation"]["value"]["sets"][0]["edges"]["picks"]
            ["value"][0]["resolved"][0]["value"] = json!("test:model:edge#missing");
        assert!(resolved_blend_state(&ir, &design, "test:design:feature#2").is_none());
        design = baseline.clone();
        design["evaluations"]
            .as_array_mut()
            .unwrap()
            .push(baseline["evaluations"][0].clone());
        assert!(resolved_blend_state(&ir, &design, "test:design:feature#2").is_none());
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        wire["design"]["sketches"][1]["plane"]["inputs"] = json!([]);
        ir = crate::ir_wire::from_value(wire).unwrap();
        assert!(resolved_blend_state(&ir, &baseline, "test:design:feature#2").is_none());
    }

    #[test]
    fn final_later_missing_and_repeated_edges_do_not_become_input_edges() {
        let ir = cube();
        let base = selection(&ir);
        let changed = |edit: fn(&mut Value)| {
            let mut wire = base.clone();
            edit(&mut wire);
            preserve(&mut wire, &ir);
            assert_eq!(
                wire["model"]["features"][1]["definition"]["value"]["value"]["groups"][0]["edges"]
                    ["kind"],
                "resolved"
            );
            assert!(wire["model"]
                .get("feature_input_topologies")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty));
        };
        changed(|wire| wire["geometry"].get_mut("bodies").unwrap()[0]["visible"] = json!(true));
        changed(|wire| wire["model"].get_mut("features").unwrap()[0]["ordinal"] = json!(2));
        changed(|wire| wire["model"].get_mut("features").unwrap()[1]["dependencies"] = json!([]));
        changed(|wire| wire["model"].get_mut("features").unwrap()[0]["outputs"] = json!([]));
        changed(|wire| {
            let edge = wire["geometry"]["edges"][0]["id"].clone();
            wire["geometry"]["regions"] = json!([]);
            wire["geometry"].get_mut("bodies").unwrap()[0]["name"] = edge;
        });
        changed(|wire| {
            wire["model"].get_mut("features").unwrap()[1]["definition"]["value"]["value"]
                ["groups"][0]["edges"]["value"]["edges"] = json!(["missing"])
        });
        changed(|wire| {
            let edges = &mut wire["model"].get_mut("features").unwrap()[1]["definition"]["value"]
                ["value"]["groups"][0]["edges"]["value"]["edges"];
            *edges = json!([edges[0], edges[0]]);
        });
        changed(|wire| {
            let mut body = wire["geometry"]["bodies"][0].clone();
            body["id"] = json!("test:model:body#other");
            wire["geometry"]
                .get_mut("bodies")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .push(body);
            let mut region = wire["geometry"]["regions"][0].clone();
            region["id"] = json!("test:model:region#other");
            region["body"] = json!("test:model:body#other");
            wire["geometry"]["regions"]
                .as_array_mut()
                .unwrap()
                .push(region);
            wire["model"].get_mut("features").unwrap()[0]["outputs"]
                .as_array_mut()
                .unwrap()
                .push(json!("test:model:body#other"));
        });
        changed(|wire| {
            let edge = wire["geometry"]["edges"][0]["id"].clone();
            wire["geometry"]
                .get_mut("bodies")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .push(json!({"id": "test:model:body#wire", "kind": "wire", "visible": false}));
            wire["geometry"]
                .get_mut("regions")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .push(json!({
                "id": "test:model:region#wire", "body": "test:model:body#wire",
                "shells": ["test:model:shell#wire"]}));
            wire["geometry"]
                .get_mut("shells")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .push(json!({
                "id": "test:model:shell#wire", "region": "test:model:region#wire",
                "members": [{"kind": "wire_edge", "id": edge}]}));
            wire["model"].get_mut("features").unwrap()[0]["outputs"]
                .as_array_mut()
                .unwrap()
                .push(json!("test:model:body#wire"));
        });
    }

    #[test]
    fn sweep_paths_preserve_only_edges_of_an_earlier_stored_result() {
        let ir = cube();
        let base = selection(&ir);
        for refusal in [
            None,
            Some("visible"),
            Some("later"),
            Some("foreign"),
            Some("repeated"),
        ] {
            let mut wire = base.clone();
            let edge = wire["geometry"]["edges"][0]["id"].clone();
            wire["model"]["features"][1]["definition"]["value"] = json!({"kind": "sweep", "value": {
                "path": {"kind": "edges", "value": [edge]}}});
            match refusal {
                Some("visible") => wire["geometry"]["bodies"][0]["visible"] = json!(true),
                Some("later") => wire["model"]["features"][0]["ordinal"] = json!(2),
                Some("foreign") => wire["model"]["features"][1]["dependencies"] = json!([]),
                Some("repeated") => {
                    wire["model"]["features"][1]["definition"]["value"]["value"]["path"]["value"] =
                        json!([edge, edge])
                }
                _ => {}
            }
            preserve(&mut wire, &ir);
            let path = &wire["model"]["features"][1]["definition"]["value"]["value"]["path"];
            if refusal.is_some() {
                assert_eq!(path["kind"], "edges");
            } else {
                assert_eq!(path["kind"], "historical_edges");
                assert_eq!(path["value"]["edges"], json!([edge]));
                let state = &wire["model"]["feature_input_topologies"][0];
                assert_eq!(state["input_of"], "test:model:feature#blend");
                assert_eq!(state["edge_geometry"][0]["edge"], edge);
                assert_eq!(
                    state["bodies"],
                    json!([wire["geometry"]["bodies"][0]["id"]])
                );
            }
        }
    }

    #[test]
    fn stored_circular_arcs_keep_the_parameter_midpoint_and_tangent() {
        let ir = cube();
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        let geometry = json!({"kind": "circle", "center": {"x": 0.0, "y": 0.0, "z": 0.0},
            "axis": {"x": 0.0, "y": 0.0, "z": 1.0},
            "ref_direction": {"x": 1.0, "y": 0.0, "z": 0.0}, "radius": 2.0});
        let arc = json!({
            "bodies": [{"id": "test:arc:body#1", "kind": "wire"}],
            "regions": [{"id": "test:arc:region#1", "body": "test:arc:body#1", "shells": ["test:arc:shell#1"]}],
            "shells": [{"id": "test:arc:shell#1", "region": "test:arc:region#1", "members": [{"kind": "wire_edge", "id": "test:arc:edge#1"}]}],
            "edges": [{"id": "test:arc:edge#1", "carrier": {
                "curve": "test:arc:curve#1", "param_range": [0.0, std::f64::consts::FRAC_PI_2]}, "ends": {"start": "test:arc:vertex#0", "end": "test:arc:vertex#1"}}],
            "vertices": [{"id": "test:arc:vertex#0", "point": "test:arc:point#0"}, {"id": "test:arc:vertex#1", "point": "test:arc:point#1"}],
            "points": [{"id": "test:arc:point#0", "position": {"x": 2.0, "y": 0.0, "z": 0.0}},
                {"id": "test:arc:point#1", "position": {"x": 0.0, "y": 2.0, "z": 0.0}}],
            "curves": [{"id": "test:arc:curve#1", "geometry": {"kind":"solved", "value": geometry}}]
        });
        let model = wire["geometry"].as_object_mut().unwrap();
        for rows in model.values_mut() {
            if let Some(rows) = rows.as_array_mut() {
                rows.clear();
            }
        }
        model.extend(arc.as_object().unwrap().clone());
        let ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        let sampled = sample_edge(&ir, "test:arc:edge#1").unwrap();
        let root = 2.0_f64.sqrt();
        assert!((sampled["interior"]["x"].as_f64().unwrap() - root).abs() < 1e-12);
        assert!((sampled["interior"]["y"].as_f64().unwrap() - root).abs() < 1e-12);
        assert!((sampled["tangent"]["x"].as_f64().unwrap() + 1.0 / root).abs() < 1e-12);
        assert!((sampled["tangent"]["y"].as_f64().unwrap() - 1.0 / root).abs() < 1e-12);
        assert_eq!(sampled["start"], json!({"x": 2.0, "y": 0.0, "z": 0.0}));
        assert_eq!(sampled["end"], json!({"x": 0.0, "y": 2.0, "z": 0.0}));
        let curve = &mut wire["geometry"]["curves"][0];
        let basis = curve["geometry"]["value"].clone();
        curve["geometry"]["value"] = json!({"kind": "transformed", "basis": basis,
            "transform": [[1.0, 0.0, 0.0, 3.0], [0.0, 1.0, 0.0, -4.0], [0.0, 0.0, 1.0, 2.0]]});
        wire["geometry"]["points"][0]["position"] = json!({"x": 5.0, "y": -4.0, "z": 2.0});
        wire["geometry"]["points"][1]["position"] = json!({"x": 3.0, "y": -2.0, "z": 2.0});
        let placed = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        let sampled = sample_edge(&placed, "test:arc:edge#1").unwrap();
        assert!((sampled["interior"]["x"].as_f64().unwrap() - root - 3.0).abs() < 1e-12);
        assert!((sampled["interior"]["y"].as_f64().unwrap() - root + 4.0).abs() < 1e-12);
        assert_eq!(sampled["interior"]["z"], 2.0);
        wire["geometry"]["edges"][0]["carrier"]["param_range"] =
            json!([0.0, 2.0 * std::f64::consts::TAU]);
        wire["geometry"]["edges"][0]["ends"]["end"] = json!("test:arc:vertex#0");
        let ir = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        assert!(sample_edge(&ir, "test:arc:edge#1").is_none());
        wire["geometry"]["edges"][0]["carrier"]["param_range"] =
            json!([0.0, std::f64::consts::TAU]);
        wire["geometry"]["edges"][0]
            .as_object_mut()
            .unwrap()
            .remove("ends");
        let ring = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        assert!(ring.geometry.edges[0].vertices().next().is_none());
        assert!(sample_edge(&ring, "test:arc:edge#1").is_none());
    }

    #[test]
    fn missing_or_unsupported_carriers_are_not_sampled() {
        let ir = cube();
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        let edge = wire["geometry"]["edges"][0].clone();
        wire["geometry"]["curves"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["id"] == edge["carrier"]["curve"])
            .unwrap()["geometry"] = json!({"kind": "solved", "value": {"kind": "unknown"}});
        let unsupported = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        assert!(sample_edge(&unsupported, edge["id"].as_str().unwrap()).is_none());
        wire["geometry"]["edges"][0]["carrier"] = json!({});
        let missing = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        assert!(sample_edge(&missing, edge["id"].as_str().unwrap()).is_none());
    }

    #[test]
    fn samples_follow_the_stored_body_placement() {
        let ir = cube();
        let id = ir.geometry.edges.first().unwrap().id.as_str();
        let before = sample_edge(&ir, id).unwrap();
        let mut wire = crate::ir_wire::to_value(&ir).unwrap();
        wire["geometry"]["bodies"][0]["transform"] = json!([
            [0.0, -1.0, 0.0, 3.0],
            [1.0, 0.0, 0.0, -4.0],
            [0.0, 0.0, 1.0, 2.0]
        ]);
        let placed = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        let after = sample_edge(&placed, id).unwrap();
        for key in ["interior", "start", "end"] {
            assert_eq!(
                after[key]["x"].as_f64().unwrap(),
                3.0 - before[key]["y"].as_f64().unwrap()
            );
            assert_eq!(
                after[key]["y"].as_f64().unwrap(),
                before[key]["x"].as_f64().unwrap() - 4.0
            );
            assert_eq!(
                after[key]["z"].as_f64().unwrap(),
                before[key]["z"].as_f64().unwrap() + 2.0
            );
        }
        assert_eq!(
            after["tangent"]["x"].as_f64().unwrap(),
            -before["tangent"]["y"].as_f64().unwrap()
        );
        assert_eq!(
            after["tangent"]["y"].as_f64().unwrap(),
            before["tangent"]["x"].as_f64().unwrap()
        );
        wire["geometry"]["bodies"][0]["transform"] = json!([
            [-1.0, 0.0, 0.0, 3.0],
            [0.0, 1.0, 0.0, -4.0],
            [0.0, 0.0, 1.0, 2.0]
        ]);
        let mirrored = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        let after = sample_edge(&mirrored, id).unwrap();
        assert_eq!(
            after["interior"]["x"].as_f64().unwrap(),
            3.0 - before["interior"]["x"].as_f64().unwrap()
        );
        assert_eq!(
            after["tangent"]["x"].as_f64().unwrap(),
            -before["tangent"]["x"].as_f64().unwrap()
        );
        wire["geometry"]["bodies"][0]["transform"][0][0] = json!(2.0);
        let scaled = crate::ir_wire::from_str(&wire.to_string()).unwrap();
        assert!(sample_edge(&scaled, id).is_none());
    }

    #[test]
    fn post_processed_blends_preserve_the_wrapped_selection() {
        let ir = cube();
        let mut wire = selection(&ir);
        let blend = &mut wire["model"].get_mut("features").unwrap()[1];
        let operation = blend["definition"]["value"].clone();
        blend["definition"] = json!({"kind": "post_process", "value": {"operation": operation}});
        preserve(&mut wire, &ir);
        assert_eq!(
            wire["model"]["features"][1]["definition"]["value"]["operation"]["value"]["groups"][0]
                ["edges"]["kind"],
            "historical"
        );
        assert_eq!(
            wire["model"]["feature_input_topologies"][0]["input_of"],
            "test:model:feature#blend"
        );
    }
}
