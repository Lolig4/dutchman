const SPLINE_DOMAIN_TOLERANCE: f64 = 1e-9;
const POINT_U_TOLERANCE: f64 = 1e-6;
const POINT_V_TOLERANCE: f64 = 1e-6;
use std::collections::{BTreeMap, BTreeSet};

use super::{History, Row};
use serde_json::{json, Value};

use super::{
    coordinate, definition,
    features::{parameter, quantity, queries},
    id, number, optional_rows, push, query as compressed, rows, text, topology, Mapping,
};
use crate::Report;
const ORIGIN_ID: &str = "IB";
fn frame(
    feature: &Value,
    model: &History,
    face: &dyn Fn(&str) -> Mapping<Value>,
    stored: &Mapping<Option<&Value>>,
) -> Mapping<Value> {
    let [query] = queries(feature, "sketchPlane")? else {
        return Err("multiple sketch planes are not supported yet".into());
    };
    let deterministic = query
        .get("deterministicIds")
        .and_then(Value::as_array)
        .filter(|ids| !ids.is_empty());
    let face_frame = || -> Mapping<Value> {
        let [native] = deterministic.map(Vec::as_slice).unwrap_or_default() else {
            return Err("a sketch on more than one face is not supported yet".into());
        };
        let support = face(native.as_str().ok_or("a sketch face id is not a string")?)?;
        attachment_frame(feature, &support, *stored.as_ref().map_err(Clone::clone)?)
    };
    let plane = if query
        .get("queryString")
        .and_then(Value::as_str)
        .is_some_and(|s| s.contains("qCompressed("))
    {
        let resolved = compressed::resolved(query)?;
        if resolved.get("queryType").and_then(Value::as_str) == Some("CAP_FACE") {
            return cap_frame(&resolved, model).or_else(|reason| {
                if deterministic.is_some() {
                    face_frame()
                } else {
                    Err(reason)
                }
            });
        }
        if resolved.get("queryType").and_then(Value::as_str) != Some("DUMMY") {
            if resolved.get("entityType").and_then(Value::as_str) != Some("FACE") {
                return Err("the sketch plane query does not select a face".into());
            }
            return face_frame();
        }
        let [operation] = rows(&resolved, "operationId")? else {
            return Err("the sketch plane has multiple source operations".into());
        };
        if resolved.get("entityType").and_then(Value::as_str) != Some("FACE")
            || resolved.get("historyType").and_then(Value::as_str) != Some("CREATION")
            || resolved.get("queryType").and_then(Value::as_str) != Some("DUMMY")
            || resolved.get("disambiguationData").is_some()
        {
            return Err("this sketch-plane query has no resolved in-plane frame".into());
        }
        operation
            .as_str()
            .and_then(|s| s.strip_suffix(".planeOp"))
            .ok_or("this sketch plane has no resolved in-plane frame")?
            .to_owned()
    } else if deterministic.is_some() {
        return face_frame();
    } else if let Some(feature_id) = query.get("featureId").and_then(Value::as_str) {
        feature_id.to_owned()
    } else {
        let source_query = text(query, "queryString")?;
        let query_string = source_query
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>();
        ["Top", "Front", "Right"]
            .into_iter()
            .find(|name| {
                source_query.contains(&format!("\"{name}\""))
                    && query_string.trim_end_matches(';')
                        == format!("qCreatedBy(makeId(\"{name}\"),EntityType.FACE)")
            })
            .ok_or("the sketch plane query is not supported yet")?
            .to_owned()
    };
    let (normal, u_axis) = match plane.as_str() {
        "Top" => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        "Front" => ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0]),
        "Right" => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        _ => return Err("this sketch plane has no resolved in-plane frame".into()),
    };
    Ok(
        json!({"origin": topology::point([0.0; 3]), "normal": topology::point(normal), "u_axis": topology::point(u_axis)}),
    )
}
pub(super) fn built_in_frame(feature: &Value) -> bool {
    frame(
        feature,
        &History::default(),
        &|_| Err("historical face".into()),
        &Ok(None),
    )
    .is_ok()
}

fn cap_frame(_query: &Value, _model: &History) -> Mapping<Value> {
    Err("the cap face has no stored sketch attachment origin, normal, or x axis".into())
}

// Onshape's sketchMatrix is a row-major homogeneous sketch-to-world transform.
// Its translation is in meters; the columns give the stored x, y and normal axes.
fn information_plane(sketch: &Value) -> Mapping<Value> {
    if sketch.get("sketchMatrix").is_none() {
        let mut plane = sketch.clone();
        for key in ["origin", "normal", "x"] {
            if let Some(values) = sketch.get(key).and_then(Value::as_array) {
                let [x, y, z] = values.as_slice() else {
                    return Err("the stored sketch plane vector must contain three values".into());
                };
                plane
                    .as_object_mut()
                    .ok_or("the stored sketch plane is missing")?
                    .insert(key.to_owned(), json!({"x":x,"y":y,"z":z}));
            }
        }
        return Ok(plane);
    }
    let matrix = rows(sketch, "sketchMatrix")?;
    let [xx, yx, nx, ox, xy, yy, ny, oy, xz, yz, nz, oz, a, b, c, d] = matrix else {
        return Err("the stored sketch attachment matrix must contain sixteen values".into());
    };
    let value = |v: &Value| {
        v.as_f64()
            .filter(|v| v.is_finite())
            .ok_or("the stored sketch attachment matrix has a non-finite value")
    };
    if [value(a)?, value(b)?, value(c)?, value(d)?] != [0.0, 0.0, 0.0, 1.0] {
        return Err("the stored sketch attachment matrix is not affine".into());
    }
    let x = [value(xx)?, value(xy)?, value(xz)?];
    let y = [value(yx)?, value(yy)?, value(yz)?];
    let normal = [value(nx)?, value(ny)?, value(nz)?];
    let expected_y = topology::cross(normal, x);
    let roundoff = 64.0 * f64::EPSILON;
    if [x, y, normal]
        .into_iter()
        .any(|axis| (axis.into_iter().map(|v| v * v).sum::<f64>() - 1.0).abs() > roundoff)
        || y.into_iter()
            .zip(expected_y)
            .any(|(a, b)| (a - b).abs() > roundoff)
    {
        return Err("the stored sketch attachment matrix axes are not orthonormal".into());
    }
    Ok(
        json!({"origin":topology::point([value(ox)?, value(oy)?, value(oz)?]),
        "normal":topology::point(normal), "x":topology::point(x)}),
    )
}

pub(super) fn attachment_frame(
    feature: &Value,
    support: &Value,
    stored: Option<&Value>,
) -> Mapping<Value> {
    let stored_plane = stored.map(information_plane).transpose()?;
    // Legacy bundles may already carry an explicit plane in their feature response.
    let plane = stored_plane.as_ref().or_else(|| feature.get("plane"))
        .ok_or("the sketch attachment plane and stored x axis are missing; fetch a new bundle to capture sketches.json")?;
    let origin = topology::vector(
        plane
            .get("origin")
            .ok_or("the sketch attachment origin is missing")?,
        1000.0,
    )?;
    let normal = topology::unit(topology::vector(
        plane
            .get("normal")
            .ok_or("the sketch attachment normal is missing")?,
        1.0,
    )?)?;
    let x = topology::unit(topology::vector(
        plane
            .get("x")
            .ok_or("the sketch attachment stored x axis is missing")?,
        1.0,
    )?)?;
    let support_origin = topology::vector(
        support
            .get("origin")
            .ok_or("the attachment support origin is missing")?,
        1.0,
    )?;
    let support_normal = topology::unit(topology::vector(
        support
            .get("normal")
            .ok_or("the attachment support normal is missing")?,
        1.0,
    )?)?;
    let dot = |a: [f64; 3], b: [f64; 3]| a.into_iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let scale = origin
        .into_iter()
        .chain(support_origin)
        .map(f64::abs)
        .fold(1.0_f64, f64::max);
    let roundoff = 64.0 * f64::EPSILON;
    if dot(x, normal).abs() > roundoff
        || (dot(normal, support_normal).abs() - 1.0).abs() > roundoff
        || dot(topology::sub(origin, support_origin), support_normal).abs() > roundoff * scale
    {
        return Err("the stored sketch attachment frame contradicts its planar face".into());
    }
    Ok(
        json!({"origin":topology::point(origin),"normal":topology::point(normal),"u_axis":topology::point(x)}),
    )
}

fn point(u: f64, v: f64) -> Value {
    json!({"u": u, "v": v})
}

pub(super) fn geometry(entity: &Value) -> Mapping<Value> {
    if entity.get("btType").and_then(Value::as_str) == Some("BTMSketchPoint-158") {
        return Ok(
            json!({"kind": "point", "position": point(coordinate(entity, "x")? * 1000.0, coordinate(entity, "y")? * 1000.0)}),
        );
    }
    let geometry = entity
        .get("geometry")
        .ok_or("a sketch entity has no solved geometry")?;
    match text(geometry, "btType")? {
        "BTCurveGeometryLine-117" => {
            if entity.get("btType").and_then(Value::as_str) != Some("BTMSketchCurveSegment-155") {
                return Err("unbounded sketch lines are not supported yet".into());
            }
            let x = coordinate(geometry, "pntX")?;
            let y = coordinate(geometry, "pntY")?;
            let dx = coordinate(geometry, "dirX")?;
            let dy = coordinate(geometry, "dirY")?;
            let start = coordinate(entity, "startParam")?;
            let end = coordinate(entity, "endParam")?;
            Ok(
                json!({"kind": "line", "start": point((x + start * dx) * 1000.0, (y + start * dy) * 1000.0),
                "end": point((x + end * dx) * 1000.0, (y + end * dy) * 1000.0)}),
            )
        }
        "BTCurveGeometryCircle-115" => {
            let center = point(
                coordinate(geometry, "xCenter")? * 1000.0,
                coordinate(geometry, "yCenter")? * 1000.0,
            );
            let radius = number(geometry, "radius")? * 1000.0;
            if entity.get("btType").and_then(Value::as_str) == Some("BTMSketchCurve-4") {
                return Ok(json!({"kind": "circle", "center": center, "radius": radius}));
            }
            let direction = coordinate(geometry, "yDir")?.atan2(coordinate(geometry, "xDir")?);
            let sign = if super::boolean_field(geometry, "clockwise")? {
                -1.0
            } else {
                1.0
            };
            let a = direction + sign * coordinate(entity, "startParam")?;
            let b = direction + sign * coordinate(entity, "endParam")?;
            let (a, b) = if sign < 0.0 { (b, a) } else { (a, b) };
            Ok(
                json!({"kind": "arc", "center": center, "radius": radius, "start_angle": a, "end_angle": b}),
            )
        }
        "BTCurveGeometryEllipse-1189" => {
            let x = coordinate(geometry, "xDir")?;
            let y = coordinate(geometry, "yDir")?;
            if x == 0.0 && y == 0.0 {
                return Err("the ellipse axis has no resolved direction".into());
            }
            let (major, minor) = (
                number(geometry, "radius")?,
                number(geometry, "minorRadius")?,
            );
            if major <= 0.0 || minor <= 0.0 || minor > major {
                return Err(
                    "the ellipse radii must be positive with the major axis longest".into(),
                );
            }
            let mut curve = json!({"kind": "ellipse",
                "center": point(coordinate(geometry, "xCenter")? * 1000.0,
                    coordinate(geometry, "yCenter")? * 1000.0),
                "major_angle": y.atan2(x),
                "major_radius": number(geometry, "radius")? * 1000.0,
                "minor_radius": number(geometry, "minorRadius")? * 1000.0});
            if entity.get("btType").and_then(Value::as_str) != Some("BTMSketchCurve-4") {
                if entity.get("btType").and_then(Value::as_str) != Some("BTMSketchCurveSegment-155")
                {
                    return Err("this elliptical sketch curve is not supported yet".into());
                }
                let start = coordinate(entity, "startParam")?;
                let end = coordinate(entity, "endParam")?;
                let (start, end) = if super::boolean_field(geometry, "clockwise")? {
                    (-end, -start)
                } else {
                    (start, end)
                };
                if end <= start || end - start > std::f64::consts::TAU {
                    return Err(
                        "the elliptical arc must span a positive interval of at most one turn"
                            .into(),
                    );
                }
                curve
                    .as_object_mut()
                    .ok_or("ellipse is missing")?
                    .insert("bounds".into(), json!([start, end]));
            }
            Ok(curve)
        }
        "BTCurveGeometrySpline-118" | "BTCurveGeometryControlPointSpline-2197" => {
            let knots = rows(geometry, "knots")?;
            match entity.get("btType").and_then(Value::as_str) {
                Some("BTMSketchCurve-4") => {}
                Some("BTMSketchCurveSegment-155") => {
                    let first = knots.first().and_then(Value::as_f64);
                    let last = knots.last().and_then(Value::as_f64);
                    let (Some(first), Some(last)) = (first, last) else {
                        return Err("spline knots are missing".into());
                    };
                    let tolerance = SPLINE_DOMAIN_TOLERANCE * (last - first).abs().max(1.0);
                    if (coordinate(entity, "startParam")? - first).abs() > tolerance
                        || (coordinate(entity, "endParam")? - last).abs() > tolerance
                    {
                        return Err("trimmed sketch splines are not supported yet".into());
                    }
                }
                _ => return Err("trimmed sketch splines are not supported yet".into()),
            }
            if super::boolean_field(geometry, "isRational")?
                || super::boolean_field(geometry, "isPeriodic")?
                || geometry.get("dimension").and_then(Value::as_u64) != Some(2)
            {
                return Err(
                    "rational, periodic, or non-planar sketch splines are not supported yet".into(),
                );
            }
            let controls = rows(geometry, "controlPoints")?;
            if controls.len() % 2 != 0
                || geometry.get("controlPointCount").and_then(Value::as_u64)
                    != Some(cadmpeg_core::decode::u64_from_index(controls.len() / 2))
            {
                return Err("spline control point count does not match its coordinates".into());
            }
            let mut points = Vec::new();
            for [u, v] in controls.as_chunks::<2>().0 {
                points.push(point(
                    u.as_f64().ok_or("spline coordinate is missing")? * 1000.0,
                    v.as_f64().ok_or("spline coordinate is missing")? * 1000.0,
                ));
            }
            Ok(
                json!({"kind": "nurbs", "curve": {"degree": geometry.get("degree"), "knots": knots,
                "poles": {"kind": "polynomial", "points": points}, "periodic": false}}),
            )
        }
        other => Err(format!("{other} sketch geometry is not supported yet")),
    }
}

pub(super) fn map(
    feature: &Value,
    ordinal: usize,
    inputs: &topology::Inputs<'_>,
    model: &mut History,
    report: &mut Report,
    unresolved: &BTreeSet<String>,
) -> Mapping<Value> {
    if feature.get("btType").and_then(Value::as_str) != Some("BTMSketch-151") {
        return Err("only planar sketches are supported yet".into());
    }
    let native = text(feature, "featureId")?;
    let sketch_id = id("sketch", native);
    let plane = frame(
        feature,
        model,
        &|face| inputs.load(ordinal, feature)?.face_frame(face),
        &inputs.sketch_information(native),
    )?;
    let mut loci = BTreeMap::new();
    for entity in rows(feature, "entities")? {
        let native_entity = text(entity, "entityId")?;
        let entity_id = id("entity", &format!("{native}/{native_entity}"));
        if loci
            .insert(
                native_entity.to_owned(),
                json!({"kind": "entity", "value": entity_id}),
            )
            .is_some()
        {
            return Err("sketch entity ids repeat".into());
        }
        let clockwise =
            super::boolean_field(entity.get("geometry").unwrap_or(&Value::Null), "clockwise")?;
        for (key, kind) in [
            ("startPointId", if clockwise { "end" } else { "start" }),
            ("endPointId", if clockwise { "start" } else { "end" }),
            ("centerId", "center"),
        ] {
            if let Some(endpoint) = entity
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                if loci
                    .insert(
                        endpoint.to_owned(),
                        json!({"kind": kind, "value": entity_id}),
                    )
                    .is_some()
                {
                    return Err("sketch endpoint ids repeat".into());
                }
            }
        }
        push(
            &mut model.sketch_entities,
            json!({"id": entity_id, "sketch": sketch_id,
            "endpoint_refs": [], "construction": super::boolean_field(entity,"isConstruction")?, "geometry": geometry(entity)?}),
        )?;
    }
    let mut sketch =
        json!({"id": sketch_id, "placement": {"kind": "resolved", "frame": plane}, "profiles": []});
    if let Some(name) = feature.get("name").filter(|name| !name.is_null()) {
        sketch
            .as_object_mut()
            .ok_or("sketch is missing")?
            .insert("name".into(), name.clone());
    }
    push(&mut model.sketches, sketch)?;
    for constraint in optional_rows(feature, "constraints")? {
        let parameter_count = model.parameters.len();
        let entity_count = model.sketch_entities.len();
        let constraint_count = model.sketch_constraints.len();
        let result = constraint_row(
            constraint, native, &sketch_id, &plane, &loci, model, unresolved,
        )
        .and_then(|row| push(&mut model.sketch_constraints, row));
        if let Err(reason) = result {
            model.parameters.truncate(parameter_count);
            model.sketch_entities.truncate(entity_count);
            model.sketch_constraints.truncate(constraint_count);
            let kind = constraint
                .get("constraintType")
                .and_then(Value::as_str)
                .unwrap_or("Unknown");
            report.push_coded(
                crate::Severity::Degraded,
                feature
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(native),
                "onshape/sketch.constraint-not-supported",
                format!("{kind} sketch constraint is not supported yet: {reason}; kept the solved sketch geometry"),
            );
        }
    }
    Ok(definition(
        "sketch",
        json!({"sketch": {"kind": "planar", "sketch": sketch_id}}),
    ))
}

fn locus_position(locus: &Value, model: &History) -> Mapping<Value> {
    let entity_id = text(locus, "value")?;
    let entity = model
        .sketch_entities
        .iter()
        .find(|e| e.id().as_str() == entity_id)
        .ok_or("the sketch point's entity is missing")?;
    let geometry = entity
        .get("geometry")
        .ok_or("the sketch point's geometry is missing")?;
    let kind = text(locus, "kind")?;
    if text(geometry, "kind")? == "arc" && matches!(kind, "start" | "end") {
        let angle = number(
            geometry,
            if kind == "start" {
                "start_angle"
            } else {
                "end_angle"
            },
        )?;
        let center = geometry.get("center").ok_or("the arc center is missing")?;
        let radius = number(geometry, "radius")?;
        return Ok(point(
            number(center, "u")? + radius * angle.cos(),
            number(center, "v")? + radius * angle.sin(),
        ));
    }
    let key = match kind {
        "entity" if text(geometry, "kind")? == "point" => "position",
        "start" if text(geometry, "kind")? == "line" => "start",
        "end" if text(geometry, "kind")? == "line" => "end",
        "center" => "center",
        _ => return Err("this sketch point locus is not supported yet".into()),
    };
    geometry
        .get(key)
        .cloned()
        .ok_or("the sketch point's position is missing".into())
}
fn names_origin(query: &Value) -> bool {
    let source = query
        .get("queryString")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let by_id = source.is_empty()
        && query
            .get("deterministicIds")
            .and_then(Value::as_array)
            .is_some_and(|ids| ids.len() == 1 && ids.iter().all(|id| id == ORIGIN_ID));
    by_id
        || matches!(
            source.trim_end_matches(';'),
            "qOrigin(EntityType.VERTEX)" | "query=qOrigin(EntityType.VERTEX)"
        )
        || (query.get("featureId").and_then(Value::as_str) == Some("Origin")
            && query.get("btType").and_then(Value::as_str)
                == Some("BTMIndividualCreatedByQuery-137"))
}
fn projected_origin(plane: &Value) -> Mapping<[f64; 2]> {
    let origin = topology::vector(
        plane.get("origin").ok_or("the sketch frame is missing")?,
        1.0,
    )?;
    let normal = topology::unit(topology::vector(
        plane.get("normal").ok_or("the sketch frame is missing")?,
        1.0,
    )?)?;
    let u = topology::unit(topology::vector(
        plane.get("u_axis").ok_or("the sketch frame is missing")?,
        1.0,
    )?)?;
    let v = topology::cross(normal, u);
    let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    Ok([0.0 - dot(origin, u), 0.0 - dot(origin, v)])
}

pub(super) struct ConstraintOutput {
    pub entities: usize,
    pub constraints: usize,
    pub parameters: usize,
}

pub(super) fn constraint_output(constraint: &Value) -> Mapping<ConstraintOutput> {
    let (entities, constraints, parameters) = match text(constraint, "constraintType")? {
        "MIDPOINT" => (1, 3, 0),
        "LENGTH" | "DISTANCE" | "RADIUS" | "DIAMETER" | "ANGLE" => (0, 1, 1),
        "HORIZONTAL" | "VERTICAL" | "FIX" | "PARALLEL" | "PERPENDICULAR" | "TANGENT" | "EQUAL"
        | "CONCENTRIC" | "COINCIDENT" => (0, 1, 0),
        kind => return Err(format!("{kind} sketch constraints are not supported yet")),
    };
    Ok(ConstraintOutput {
        entities,
        constraints,
        parameters,
    })
}

fn constraint_row(
    constraint: &Value,
    native: &str,
    sketch_id: &str,
    plane: &Value,
    loci: &BTreeMap<String, Value>,
    model: &mut History,
    unresolved: &BTreeSet<String>,
) -> Mapping<Value> {
    constraint_output(constraint)?;
    let kind = text(constraint, "constraintType")?;
    let cid = id(
        "constraint",
        &format!("{native}/{}", text(constraint, "entityId")?),
    );
    let locus = |key: &str| -> Mapping<Value> {
        let operand = parameter(constraint, key)?
            .get("value")
            .and_then(Value::as_str)
            .ok_or("a constraint operand is missing")?;
        loci.get(operand)
            .cloned()
            .ok_or_else(|| format!("constraint operand {operand} has no local geometry"))
    };
    let entity = |key: &str| -> Mapping<Value> {
        let locus = locus(key)?;
        if locus.get("kind").and_then(Value::as_str) != Some("entity") {
            return Err("an endpoint constraint needs explicit loci".into());
        }
        locus
            .get("value")
            .cloned()
            .ok_or("constraint entity is missing".into())
    };
    let definition = match kind {
        "HORIZONTAL" | "VERTICAL" | "FIX" => {
            json!({"kind": if kind == "FIX" { "fixed" } else if kind == "HORIZONTAL" { "horizontal" } else { "vertical" }, "entity": entity("localFirst")?})
        }
        "PARALLEL" | "PERPENDICULAR" | "TANGENT" | "EQUAL" | "CONCENTRIC" => {
            json!({"kind": kind.to_ascii_lowercase(), "first": entity("localFirst")?, "second": entity("localSecond")?})
        }
        "COINCIDENT" if parameter(constraint, "externalSecond").is_ok() => {
            let [query] = queries(constraint, "externalSecond")? else {
                return Err("multiple external constraint references are not supported yet".into());
            };
            if !names_origin(query) {
                return Err("the external coincident reference does not identify the sketch origin; this constraint is not supported yet".into());
            }
            let point = locus("localFirst")?;
            let [u, v] = projected_origin(plane)?;
            let at = locus_position(&point, model)?;
            if (number(&at, "u")? - u).abs() > POINT_U_TOLERANCE
                || (number(&at, "v")? - v).abs() > POINT_V_TOLERANCE
            {
                return Err("the point coincident with the origin is not at the origin in the solved sketch; this constraint is not supported yet".into());
            }
            json!({"kind":"point_coordinate_values", "point":point,"values":[u, v]})
        }
        "COINCIDENT" => {
            json!({"kind": "coincident_loci", "loci": [locus("localFirst")?, locus("localSecond")?]})
        }
        "MIDPOINT" => {
            let midpoint = locus("localMidpoint")?;
            let first = locus("localEntity1")?;
            let second = locus("localEntity2")?;
            let a = locus_position(&first, model)?;
            let b = locus_position(&second, model)?;
            if a == b {
                return Err("a midpoint needs two distinct source points".into());
            }
            let carrier = id(
                "entity",
                &format!("{native}/midpoint/{}", text(constraint, "entityId")?),
            );
            push(
                &mut model.sketch_entities,
                json!({"id":carrier,"sketch":sketch_id,"endpoint_refs":[],"construction":true,
                "geometry":{"kind":"line","start":a,"end":b}}),
            )?;
            for (suffix, endpoint, source) in [("a", "start", first), ("b", "end", second)] {
                push(
                    &mut model.sketch_constraints,
                    json!({"id":format!("{cid}-{suffix}"),"sketch":sketch_id,
                    "definition":{"kind":"coincident_loci","loci":[{"kind":endpoint,"value":carrier},source]}}),
                )?;
            }
            json!({"kind":"midpoint","point":midpoint,"entity":carrier})
        }
        "LENGTH" | "DISTANCE" | "RADIUS" | "DIAMETER" | "ANGLE" => {
            if super::boolean_field(constraint, "drivenDimension")? {
                return Err("driven sketch dimensions are not supported yet".into());
            }
            let key = match kind {
                "LENGTH" => "length",
                "DISTANCE" => "distance",
                "RADIUS" => "radius",
                "DIAMETER" => "length",
                _ => "angle",
            };
            let dimension = parameter(constraint, key).or_else(|reason| {
                if kind == "DIAMETER"
                    && rows(constraint, "parameters").is_ok_and(|rows| {
                        rows.iter()
                            .all(|p| p.get("parameterId").and_then(Value::as_str) != Some("length"))
                    })
                {
                    parameter(constraint, "diameter")
                } else {
                    Err(reason)
                }
            })?;
            let value = quantity(dimension, kind == "ANGLE", model, unresolved)?;
            let pid = id(
                "parameter",
                &format!("{native}/{}", text(constraint, "entityId")?),
            );
            let parameter_ordinal = model.parameters.len();
            let owner = id("feature", native);
            let ordinal_in_owner = model
                .parameters
                .iter()
                .filter(|parameter| {
                    parameter.get("owner").and_then(Value::as_str) == Some(owner.as_str())
                })
                .count();
            let evaluated = dimension
                .get("expression")
                .and_then(Value::as_str)
                .filter(|s| s.contains('#'))
                .map(|source| {
                    super::expression::evaluate(
                        source,
                        if kind == "ANGLE" {
                            super::expression::Dimension::Angle
                        } else {
                            super::expression::Dimension::Length
                        },
                        model,
                        unresolved,
                    )
                })
                .transpose()?;
            let expression = evaluated.as_ref().map_or_else(
                || format!("{value} {}", if kind == "ANGLE" { "rad" } else { "mm" }),
                |v| v.expression.clone(),
            );
            let dependencies = evaluated.map(|v| v.dependencies).unwrap_or_default();
            push(
                &mut model.parameters,
                json!({"id": pid, "owner": owner, "ordinal": ordinal_in_owner, "name": format!("dimension{parameter_ordinal}"),
                "dependencies": dependencies, "properties": {}, "expression": expression,
                "value": {"kind": if kind == "ANGLE" { "angle" } else { "length" }, "value": value}}),
            )?;
            match kind {
                "LENGTH" => {
                    json!({"kind": "distance", "entities": [entity("localFirst")?], "parameter": pid})
                }
                "DISTANCE" => {
                    json!({"kind": "distance_loci", "first": locus("localFirst")?, "second": locus("localSecond")?, "parameter": pid})
                }
                "ANGLE" => {
                    json!({"kind": "angle", "first": entity("localFirst")?, "second": entity("localSecond")?, "parameter": pid})
                }
                _ => {
                    json!({"kind": kind.to_ascii_lowercase(), "entity": entity("localFirst")?, "parameter": pid})
                }
            }
        }
        _ => return Err(format!("{kind} sketch constraints are not supported yet")),
    };
    Ok(json!({"id": cid, "sketch": sketch_id, "definition": definition}))
}
