//! A profile cut from pieces of 3D sketch curves: each pick is an interval of its curve's own
//! parameter, or the whole curve where it states none, and the pieces the source picks, in its
//! order, bound planar loops one after the other.
//!
//! SolidCraft extrudes a planar sketch, so the loop is written as a planar copy of those exact
//! pieces. Nothing here infers a plane the source does not prove: an arc or circle states the
//! plane it lies in, and otherwise three of the pieces' points that are not on one line do. A
//! piece the source leaves open is refused, never closed.
use super::json::{kind, payload, text, vector, xyz};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Positions closer than this (mm) are one point, as the sketch mappers read them.
const COINCIDENT: f64 = 1e-6;

/// Directions closer than this are the same axis, as the sketch mappers read them.
const PARALLEL: f64 = 1e-9;

/// The most pieces one profile may be cut into.
const MAX_PIECES: usize = 2000;

type Point = [f64; 3];

/// One piece of a 3D sketch curve, cut from the curve's own parameter interval.
#[derive(Debug)]
struct Piece {
    /// The piece's exact curve, in the carrier's own direction.
    geometry: Value,
    /// Where the piece begins and ends in that direction.
    ends: (Point, Point),
}

impl Piece {
    /// The plane the piece states by itself, if it states one.
    fn stated_plane(&self) -> Option<(Point, Point)> {
        match kind(&self.geometry) {
            Some("circle" | "arc") => {
                let center = vector(self.geometry.get("center")?)?;
                let normal = unit(vector(self.geometry.get("normal")?)?)?;
                Some((center, normal))
            }
            Some("nurbs") => through(&poles(&self.geometry).ok()?),
            _ => None,
        }
    }

    /// Whether the whole piece lies in the plane `origin`, `normal`.
    fn lies_in(&self, origin: Point, normal: Point) -> Result<bool, String> {
        match kind(&self.geometry) {
            Some("line") => Ok([self.ends.0, self.ends.1]
                .iter()
                .all(|point| off_plane(origin, normal, *point) <= COINCIDENT)),
            Some("circle" | "arc") => {
                let center = self
                    .geometry
                    .get("center")
                    .and_then(vector)
                    .ok_or("its 3D profile arc has no center")?;
                let axis = self
                    .geometry
                    .get("normal")
                    .and_then(vector)
                    .and_then(unit)
                    .ok_or("its 3D profile arc has no normal")?;
                Ok(off_plane(origin, normal, center) <= COINCIDENT
                    && dot(axis, normal).abs() >= 1.0 - PARALLEL)
            }
            Some("nurbs") => Ok(poles(&self.geometry)?
                .iter()
                .all(|point| off_plane(origin, normal, *point) <= COINCIDENT)),
            _ => Err("its 3D profile piece is not a curve".into()),
        }
    }
}

/// The profile an extrude takes from pieces of one 3D sketch's curves, and the sketch they are
/// drawn in. `None` where the selection names no such pieces.
pub(super) fn profile(
    design: &Value,
    selection: &Value,
) -> Option<Result<(String, Value), String>> {
    let picks: &[Value] = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    if !picks.iter().any(|pick| pick.get("domain").is_some()) {
        return None;
    }
    Some(read(design, selection, picks))
}

/// Whether the selection names curves of 3D sketches and nothing else.
pub(super) fn names_curves(selection: &Value) -> bool {
    selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .is_some_and(|picks| {
            !picks.is_empty()
                && picks.iter().all(|pick| {
                    pick.pointer("/target/kind").and_then(Value::as_str)
                        == Some("spatial_sketch_entity")
                })
        })
}

/// [`profile`] of a selection that may also name nothing but whole curves, which then lie in
/// the plane they state themselves.
pub(super) fn bounded(design: &Value, selection: &Value) -> Result<(String, Value), String> {
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    read(design, selection, picks)
}

fn read(design: &Value, selection: &Value, picks: &[Value]) -> Result<(String, Value), String> {
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
        || selection.get("native").is_some()
        || selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
    {
        return Err("its spatial profile is not a bounded input chain".into());
    }
    if picks.is_empty() || picks.len() > MAX_PIECES {
        return Err("its spatial profile has no pieces or too many".into());
    }
    let mut cut = Vec::with_capacity(picks.len());
    for pick in picks {
        let target = pick
            .get("target")
            .ok_or("its spatial profile piece has no target")?;
        if kind(target) != Some("spatial_sketch_entity")
            || pick.as_object().is_none_or(|pick| {
                pick.keys()
                    .any(|key| !matches!(key.as_str(), "target" | "domain"))
            })
            || pick
                .get("domain")
                .is_some_and(|domain| kind(domain) != Some("edge_interval"))
        {
            return Err(
                "its spatial profile pieces are not parameter intervals of 3D sketch curves".into(),
            );
        }
        let entity = payload(target)
            .as_str()
            .ok_or("its spatial profile piece identity is missing")?;
        // A pick without an interval takes its whole curve.
        let interval = match pick.get("domain") {
            Some(domain) => Some([
                number(domain.pointer("/value/start"))?,
                number(domain.pointer("/value/end"))?,
            ]),
            None => None,
        };
        cut.push((entity, interval));
    }
    // Every piece is a curve of the one sketch the profile belongs to.
    let rows: BTreeMap<&str, &Value> = super::json::rows(design, "spatial_sketch_entities")
        .filter_map(|row| Some((text(row, "id")?, row)))
        .collect();
    let mut sketch = None;
    for (entity, _) in &cut {
        let row = rows
            .get(entity)
            .ok_or("its spatial profile piece curve is missing")?;
        let of = text(row, "sketch").ok_or("its spatial profile piece has no sketch")?;
        if sketch.is_some_and(|sketch| sketch != of) {
            return Err("its spatial profile pieces span several 3D sketches".into());
        }
        sketch = Some(of);
    }
    let sketch = sketch.ok_or("its spatial profile has no sketch")?;
    let (_, projected, _) = super::spatial::project(design, sketch)?;
    let projected: BTreeMap<&str, &Value> = projected
        .iter()
        .filter_map(|row| Some((text(row, "id")?, row)))
        .collect();
    let mut pieces = Vec::with_capacity(cut.len());
    for (entity, interval) in &cut {
        let geometry = projected
            .get(entity)
            .and_then(|row| row.get("geometry"))
            .ok_or_else(|| format!("its spatial profile curve {entity} has no geometry"))?;
        let interval = match interval {
            Some(interval) => *interval,
            None => whole(geometry)?,
        };
        pieces.push(piece(geometry, interval)?);
    }
    let (origin, normal) = plane(&pieces)?;
    for piece in &pieces {
        if !piece.lies_in(origin, normal)? {
            return Err("its spatial profile pieces do not lie in one plane".into());
        }
    }
    let uses = loops(&pieces)?;
    let u_axis = u_axis(&pieces, origin, normal)?;
    let pieces: Vec<Value> = pieces
        .iter()
        .zip(uses)
        .zip(&cut)
        .map(|((piece, (ring, reversed)), (entity, _))| {
            json!({"entity":entity,"loop":ring,"reversed":reversed,"geometry":piece.geometry})
        })
        .collect();
    Ok((
        sketch.to_owned(),
        json!({"kind":"spatial_sketch_pieces","value":{
            "sketch":sketch,
            "plane":{"origin":xyz(origin),"normal":xyz(normal),"u_axis":xyz(u_axis)},
            "pieces":pieces}}),
    ))
}

/// The loop each piece belongs to, and whether that loop runs it backward. The loops run through
/// the pieces in the source's order: each piece is turned whichever way makes it meet the piece
/// before it, and the piece after the one that closes a loop begins the next. A closed loop has
/// two directions; it takes the one its first piece has, unless the second only meets its start.
fn loops(pieces: &[Piece]) -> Result<Vec<(usize, bool)>, String> {
    let meets = |a: Point, b: Point| distance(a, b) <= COINCIDENT;
    let mut uses = Vec::with_capacity(pieces.len());
    let mut ring = 0;
    // Where the open loop began, and where it has come to.
    let mut open: Option<(Point, Point)> = None;
    for (index, piece) in pieces.iter().enumerate() {
        let (from, to) = piece.ends;
        let (begin, reversed) = match open {
            Some((begin, at)) if meets(at, from) => (begin, false),
            Some((begin, at)) if meets(at, to) => (begin, true),
            Some(_) => {
                return Err(
                    "its spatial profile pieces do not join in the order the source picks them"
                        .into(),
                )
            }
            None => {
                let next = pieces.get(index + 1).map(|next| next.ends);
                let joins = |at: Point| next.is_some_and(|(a, b)| meets(at, a) || meets(at, b));
                let reversed = !meets(from, to) && !joins(to) && joins(from);
                (if reversed { to } else { from }, reversed)
            }
        };
        let end = if reversed { from } else { to };
        uses.push((ring, reversed));
        open = if meets(end, begin) {
            ring += 1;
            None
        } else {
            Some((begin, end))
        };
    }
    match open {
        None => Ok(uses),
        Some(_) => Err("its spatial profile pieces do not close".into()),
    }
}

/// The parameter interval a whole curve runs over.
fn whole(geometry: &Value) -> Result<[f64; 2], String> {
    match kind(geometry) {
        Some("line") => Ok([
            number(geometry.pointer("/range/0"))?,
            number(geometry.pointer("/range/1"))?,
        ]),
        Some("arc") => Ok([
            number(geometry.get("start_angle"))?,
            number(geometry.get("end_angle"))?,
        ]),
        Some("circle") => Ok([0.0, std::f64::consts::TAU]),
        Some("nurbs") => spline_interval(geometry),
        other => Err(format!(
            "a {} 3D sketch curve is not mapped as a profile piece",
            other.unwrap_or("kindless")
        )),
    }
}

/// The parameter interval a spline states by its degree, knots and poles.
fn spline_interval(geometry: &Value) -> Result<[f64; 2], String> {
    let curve = geometry
        .get("curve")
        .ok_or("its 3D profile spline has no curve")?;
    let degree = curve
        .get("degree")
        .and_then(Value::as_u64)
        .and_then(|degree| usize::try_from(degree).ok())
        .filter(|degree| *degree >= 1)
        .ok_or("its 3D profile spline has no degree")?;
    let knots: Vec<f64> = curve
        .get("knots")
        .and_then(Value::as_array)
        .ok_or("its 3D profile spline has no knots")?
        .iter()
        .map(|knot| knot.as_f64().filter(|knot| knot.is_finite()))
        .collect::<Option<_>>()
        .ok_or("its 3D profile spline has a malformed knot")?;
    match (knots.get(degree), knots.get(poles(geometry)?.len())) {
        (Some(first), Some(second)) if first < second => Ok([*first, *second]),
        _ => Err("its 3D profile spline has no stated parameter interval".into()),
    }
}

/// One curve of the profile, cut from `interval` of its own parameter. The interval's own order
/// says nothing about the loop: a piece is the curve between its two parameters.
fn piece(geometry: &Value, [first, second]: [f64; 2]) -> Result<Piece, String> {
    if first == second {
        return Err("its spatial profile piece has no length".into());
    }
    let (low, high) = if first < second {
        (first, second)
    } else {
        (second, first)
    };
    match kind(geometry) {
        Some("line") => {
            let range = geometry
                .get("range")
                .and_then(Value::as_array)
                .filter(|range| range.len() == 2)
                .and_then(|range| {
                    let mut values = range.iter().map(Value::as_f64);
                    Some([values.next()??, values.next()??])
                })
                .filter(|[from, to]| from < to)
                .ok_or("its 3D sketch line has no stated parameter interval")?;
            let (start, end) = (
                geometry
                    .get("start")
                    .and_then(vector)
                    .ok_or("its 3D sketch line has no start")?,
                geometry
                    .get("end")
                    .and_then(vector)
                    .ok_or("its 3D sketch line has no end")?,
            );
            let length = range[1] - range[0];
            let at = |along: f64| -> Result<Point, String> {
                let fraction = (along - range[0]) / length;
                if !(-COINCIDENT / length..=1.0 + COINCIDENT / length).contains(&fraction) {
                    return Err("its spatial profile piece runs past the end of its curve".into());
                }
                Ok([0, 1, 2].map(|axis| start[axis] + fraction * (end[axis] - start[axis])))
            };
            let (from, to) = (at(low)?, at(high)?);
            Ok(Piece {
                geometry: json!({"kind":"line","start":xyz(from),"end":xyz(to)}),
                ends: (from, to),
            })
        }
        Some("circle" | "arc") => {
            let center = geometry
                .get("center")
                .and_then(vector)
                .ok_or("its 3D profile arc has no center")?;
            let normal = geometry
                .get("normal")
                .and_then(vector)
                .and_then(unit)
                .ok_or("its 3D profile arc has no normal")?;
            let reference = geometry
                .get("reference_direction")
                .and_then(vector)
                .and_then(unit)
                .ok_or("its 3D profile arc has no reference direction")?;
            let across = unit(cross(normal, reference)).ok_or("its 3D profile arc has no plane")?;
            let radius = geometry
                .get("radius")
                .and_then(Value::as_f64)
                .filter(|radius| *radius > 0.0 && radius.is_finite())
                .ok_or("its 3D profile arc has no radius")?;
            let turn = std::f64::consts::TAU;
            let slack = COINCIDENT.max(turn * PARALLEL);
            // A whole circle runs from its reference direction, so any angle is one of its
            // own; an arc runs from its stated start to its stated end.
            if kind(geometry) == Some("arc") {
                let (start, end) = (
                    number(geometry.get("start_angle"))?,
                    number(geometry.get("end_angle"))?,
                );
                if low < start - slack || high > end + slack {
                    return Err("its spatial profile piece runs past the end of its curve".into());
                }
            }
            if high - low > turn + slack {
                return Err("its spatial profile piece spans more than one turn".into());
            }
            let at = |angle: f64| -> Point {
                let (sin, cos) = angle.sin_cos();
                [0, 1, 2].map(|axis| {
                    center[axis] + radius * (cos * reference[axis] + sin * across[axis])
                })
            };
            if (high - low - turn).abs() <= slack {
                return Ok(Piece {
                    geometry: json!({"kind":"circle","center":xyz(center),"normal":xyz(normal),
                        "reference_direction":xyz(reference),"radius":radius}),
                    ends: (at(low), at(high)),
                });
            }
            Ok(Piece {
                geometry: json!({"kind":"arc","center":xyz(center),"normal":xyz(normal),
                    "reference_direction":xyz(reference),"radius":radius,
                    "start_angle":low,"end_angle":high}),
                ends: (at(low), at(high)),
            })
        }
        Some("nurbs") => {
            let points = poles(geometry)?;
            let domain = spline_interval(geometry)?;
            // A part of a spline is another spline: only the whole curve is its own piece.
            let whole = |value: f64, end: f64| (value - end).abs() <= COINCIDENT.max(PARALLEL);
            if !(whole(low, domain[0]) && whole(high, domain[1])) {
                return Err("a part of a spline in a 3D sketch profile is not mapped yet".into());
            }
            let (Some(from), Some(to)) = (points.first().copied(), points.last().copied()) else {
                return Err("its 3D profile spline has no poles".into());
            };
            Ok(Piece {
                geometry: geometry.clone(),
                ends: (from, to),
            })
        }
        Some(other) => Err(format!(
            "a {other} 3D sketch curve is not mapped as a profile piece"
        )),
        None => Err("its 3D profile piece has no kind".into()),
    }
}

/// The plane the pieces lie in: the one an arc or circle states, else the one through three of
/// their points that are not on one line.
fn plane(pieces: &[Piece]) -> Result<(Point, Point), String> {
    for piece in pieces {
        if let Some(found) = piece.stated_plane() {
            return Ok(found);
        }
    }
    let points: Vec<Point> = pieces
        .iter()
        .flat_map(|piece| [piece.ends.0, piece.ends.1])
        .collect();
    through(&points)
        .ok_or_else(|| "its spatial profile pieces state no plane: they lie on one line".to_owned())
}

/// A direction of the profile's own plane, for the copy's sketch axes.
fn u_axis(pieces: &[Piece], origin: Point, normal: Point) -> Result<Point, String> {
    let points: Vec<Point> = pieces
        .iter()
        .flat_map(|piece| [piece.ends.0, piece.ends.1])
        .collect();
    if let Some(along) = points
        .iter()
        .filter(|point| distance(**point, origin) > COINCIDENT)
        .find_map(|point| unit(sub(*point, origin)))
    {
        return Ok(along);
    }
    let stated = pieces
        .iter()
        .find_map(|piece| piece.geometry.get("reference_direction").and_then(vector))
        .and_then(unit);
    let along = stated
        .and_then(|reference| unit(sub(reference, flat(normal, reference))))
        .ok_or("its spatial profile has no direction in its plane")?;
    Ok(along)
}

/// The plane through the first three of `points` that are not on one line.
fn through(points: &[Point]) -> Option<(Point, Point)> {
    let origin = *points.first()?;
    let first = points
        .iter()
        .find(|point| distance(**point, origin) > COINCIDENT)?;
    let along = sub(*first, origin);
    let reach = dot(along, along).sqrt();
    for point in points {
        let normal = cross(along, sub(*point, origin));
        let area = dot(normal, normal).sqrt();
        if area > COINCIDENT * reach {
            return Some((origin, unit(normal)?));
        }
    }
    None
}

/// The poles of a spline's curve, as points in model space.
fn poles(geometry: &Value) -> Result<Vec<Point>, String> {
    let points = geometry
        .pointer("/curve/poles/points")
        .and_then(Value::as_array)
        .filter(|points| points.len() >= 2)
        .ok_or("its 3D profile spline has no poles")?;
    points
        .iter()
        .map(|pole| {
            let at = pole.get("point").unwrap_or(pole);
            vector(at).ok_or_else(|| "its 3D profile spline has a malformed pole".to_owned())
        })
        .collect()
}

fn number(value: Option<&Value>) -> Result<f64, String> {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .ok_or_else(|| "its spatial profile piece interval is not a number".to_owned())
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn distance(a: Point, b: Point) -> f64 {
    dot(sub(a, b), sub(a, b)).sqrt()
}

fn unit(value: Point) -> Option<Point> {
    let length = dot(value, value).sqrt();
    (length > 0.0 && length.is_finite()).then(|| value.map(|part| part / length))
}

/// The part of `value` along `normal`.
fn flat(normal: Point, value: Point) -> Point {
    normal.map(|part| part * dot(value, normal))
}

/// How far `point` lies from the plane with `origin` and `normal`.
fn off_plane(origin: Point, normal: Point, point: Point) -> f64 {
    dot(sub(point, origin), normal).abs()
}

#[cfg(test)]
mod tests;
