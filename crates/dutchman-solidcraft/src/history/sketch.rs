//! Planar sketches, as SolidCraft sketch features.
//!
//! Geometry is written at its solved positions, so a sketch is exact whatever happens to its
//! constraints. Curves that meet share a SolidCraft point: by the source's endpoint records
//! where it gives them, else by position.

use std::collections::BTreeMap;

use dutchman_core::{Report, Severity};
use serde_json::{json, Value};

use super::{constraints, name, Context};

/// Positions closer than this (mm) are one point.
pub(super) const COINCIDENT: f64 = 1e-6;

/// The widest gap between two source points that are still one point: Fusion's modeling
/// tolerance. An arc's end comes from its angles and can miss the line that meets it by this
/// much, and SolidCraft cannot extrude a profile left open there.
const GAP: f64 = 1e-4;

/// Directions closer than this are the same axis.
pub(super) const PARALLEL: f64 = 1e-9;

/// How many curves of zero size a report names before it says how many more there are.
const LISTED: usize = 4;

/// A 2D point in sketch coordinates.
pub(crate) type P2 = [f64; 2];
/// A conic: its start, the point its end tangents meet in, its end and its rho.
type Conic = (P2, P2, P2, f64);

/// A 3D vector.
pub(crate) type V3 = [f64; 3];

/// A mapped sketch, as later features refer to it.
#[derive(Clone)]
pub(crate) struct Mapped {
    /// The SolidCraft sketch feature's id.
    pub(crate) feature: u64,
    /// The sketch plane's unit normal, in model space.
    pub(crate) normal: V3,
    /// The sketch plane's origin, in model space.
    pub(crate) origin: V3,
    /// The sketch plane's unit x and y axes, in model space.
    pub(crate) x_dir: V3,
    pub(crate) y_dir: V3,
    /// The SolidCraft sketch's points, by index: their ids and positions in the sketch.
    pub(crate) points: Vec<(String, P2)>,
    /// Largest displacement of a defining point when reusing an emitted point (mm).
    pub(crate) point_displacement: f64,
    /// What each source entity became, by its id.
    pub(crate) shapes: BTreeMap<String, Shape>,
}

impl Mapped {
    /// Expand source boundaries into every exact emitted piece in traversal order.
    pub(crate) fn boundaries(
        &self,
        entities: Vec<Vec<String>>,
    ) -> Result<Vec<Vec<String>>, String> {
        entities
            .into_iter()
            .map(|ring| {
                ring.into_iter()
                    .map(|entity| {
                        self.curve(&entity).map(Curve::ids).ok_or_else(|| {
                            self.cannot_pick(&entity).unwrap_or_else(|| {
                                "its profile uses a curve the sketch does not carry".to_owned()
                            })
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(|chains| chains.into_iter().flatten().collect())
            })
            .collect()
    }

    /// Where the sketch point `at` is in model space.
    pub(crate) fn world(&self, at: P2) -> V3 {
        let [u, v] = at;
        [0, 1, 2].map(|i| {
            self.origin.get(i).copied().unwrap_or(0.0)
                + u * self.x_dir.get(i).copied().unwrap_or(0.0)
                + v * self.y_dir.get(i).copied().unwrap_or(0.0)
        })
    }
}

impl Mapped {
    /// Why the source entity `entity` cannot be picked: the sketch left it out for its zero
    /// size. `None` when it is not such a curve.
    pub(crate) fn cannot_pick(&self, entity: &str) -> Option<String> {
        matches!(self.shapes.get(entity), Some(Shape::Collapsed(_))).then(|| {
            format!(
                "\"{entity}\" has no length, sweep or radius and was left out of the sketch, so it cannot be picked; give it a size, or remove it, before converting"
            )
        })
    }

    /// The SolidCraft curve the source entity `entity` became.
    pub(crate) fn curve(&self, entity: &str) -> Option<&Curve> {
        match self.shapes.get(entity)? {
            Shape::Curve(curve) if curve.kind != "compound_conic" || !curve.pieces.is_empty() => {
                Some(curve)
            }
            Shape::Curve(_) => None,
            Shape::Point(_) | Shape::Collapsed(_) => None,
        }
    }
}

/// Maps a sketch feature whose operation is `definition`.
pub(crate) fn map(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
    report: &mut Report,
) -> Result<Value, String> {
    let binding = definition.get("sketch").unwrap_or(&Value::Null);
    if binding.get("kind").and_then(Value::as_str) != Some("planar") {
        return Err("only planar sketches are mapped".to_owned());
    }
    let sketch_id = binding
        .get("sketch")
        .and_then(Value::as_str)
        .ok_or("the sketch it binds is not resolved")?;
    let sketch = ctx
        .arena("sketches")
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(sketch_id))
        .ok_or("the sketch it binds is missing")?;
    let (plane, frame) = plane(sketch)?;
    let source_origin = frame.origin;
    let (plane, frame) = at_projected_origin(plane, frame, ctx);
    if source_origin
        .iter()
        .zip(frame.origin)
        .any(|(a, b)| (a - b).abs() > COINCIDENT)
    {
        report.push(
            Severity::Degraded,
            format!("sketch \"{}\"", name(feature).unwrap_or(sketch_id)),
            "the datum-plane anchor was replaced by the projected model origin; check the sketch placement before editing",
        );
    }
    let entities: Vec<&Value> = ctx
        .arena("sketch_entities")
        .iter()
        .filter(|row| row.get("sketch").and_then(Value::as_str) == Some(sketch_id))
        .collect();
    // A plane at the height an earlier sketch's dimensions reach is offset by them.
    let (plane, frame, turn) = match follow_plane(ctx, &frame, &entities) {
        Some((plane, frame, turn)) => (plane, frame, Some(turn)),
        None => (plane, frame, None),
    };
    let Frame {
        normal,
        origin,
        x,
        y,
    } = frame;
    let super::crossing::Demoted {
        mut crossing,
        stray,
        inner,
    } = super::crossing::demoted(
        sketch,
        &entities,
        ctx.arena("features"),
        crate::VersionGate::PinchedRegion.supported(ctx.target_version),
    );
    let stray_count = stray.difference(&crossing).count();
    let crossing_count = crossing.len();
    crossing.extend(stray);
    let inner_count = inner.len();
    crossing.extend(inner);
    let mut builder = Builder::default();
    for source in &entities {
        let moved = turn.and_then(|turn| turned(source, turn));
        let entity: &Value = moved.as_ref().unwrap_or(source);
        let is_crossing = entity
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| crossing.contains(id));
        let entity_name = entity
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("unnamed");
        let failure = |why| format!("sketch entity \"{entity_name}\": {why}");
        if is_crossing {
            let mut construction = entity.clone();
            if let Some(fields) = construction.as_object_mut() {
                fields.insert("construction".to_owned(), Value::Bool(true));
            }
            builder.entity(&construction, report).map_err(failure)?;
        } else {
            builder.entity(entity, report).map_err(failure)?;
        }
    }
    let id = ctx.id();
    let name = name(feature)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Sketch{id}"));
    builder.left_out(&format!("sketch \"{name}\""), report);
    if builder.point_displacement > 0.0 {
        report.push(
            Severity::Degraded,
            format!("sketch \"{name}\""),
            format!(
                "sharing sketch endpoints moved a defining point by up to {} mm; \
                 check the sketch's closed regions before editing",
                builder.point_displacement,
            ),
        );
    }
    if stray_count > 0 {
        report.push(
            Severity::Info,
            format!("sketch \"{name}\""),
            format!(
                "{stray_count} sketch curve{} bounding no profile a feature uses written as \
                 construction",
                if stray_count == 1 { "" } else { "s" },
            ),
        );
    }
    if crossing_count > 0 {
        report.push(
            Severity::Info,
            format!("sketch \"{name}\""),
            format!(
                "{} drawn across a profile the sketch takes whole written as construction: \
                 solid, {} would split it",
                if crossing_count == 1 {
                    "1 line".to_owned()
                } else {
                    format!("{crossing_count} lines")
                },
                if crossing_count == 1 { "it" } else { "they" },
            ),
        );
    }
    if inner_count > 0 {
        report.push(
            Severity::Info,
            format!("sketch \"{name}\""),
            format!(
                "{inner_count} sketch curve{} dividing only profiles the features take together \
                 written as construction",
                if inner_count == 1 { "" } else { "s" },
            ),
        );
    }
    let constraints = constraints::map(
        sketch_id,
        &format!("sketch \"{name}\""),
        ctx,
        &mut builder,
        report,
    );
    let mut constraints = constraints;
    for mut joint in builder.joints.clone() {
        if let Some(fields) = joint.as_object_mut() {
            fields.insert(
                "id".to_owned(),
                json!(format!("k{}", constraints.len() + 1)),
            );
        }
        constraints.push(joint);
    }
    let ties: Vec<&Value> = ctx
        .arena("sketch_constraints")
        .iter()
        .filter(|row| row.get("sketch").and_then(Value::as_str) == Some(sketch_id))
        .collect();
    if projected_origin(&entities) || origin_point_tied(&entities, &ties) {
        builder.anchor_at_origin(&mut constraints);
    }
    for place in super::dof::implied(&builder.points, &builder.curves, &constraints) {
        let Some(fields) = constraints.get_mut(place).and_then(Value::as_object_mut) else {
            continue;
        };
        fields.insert("driven".to_owned(), json!(true));
        let dimension = fields
            .get("param")
            .and_then(Value::as_str)
            .map_or_else(String::new, |param| format!(" {param}"));
        report.push(
            Severity::Info,
            format!("sketch \"{name}\""),
            format!("dimension{dimension} is implied by the others, so it is written as a driven dimension"),
        );
    }
    let mut held = Vec::new();
    for mut hold in super::dof::holds(&builder.points, &builder.curves, &constraints) {
        let name = format!("k{}", constraints.len() + 1);
        if let Some(fields) = hold.as_object_mut() {
            fields.insert("id".to_owned(), json!(name));
        }
        held.push(name);
        constraints.push(hold);
    }
    if !held.is_empty() {
        ctx.holds.push((id, held));
    }
    ctx.coordinates.insert(
        sketch_id.to_owned(),
        super::chain::coordinates(&builder.points, &builder.curves, &constraints),
    );

    let mut projected = super::projection::Pending {
        sketch: id,
        faces: Vec::new(),
        missing: 0,
        curves: Vec::new(),
        points: Vec::new(),
        held: Vec::new(),
        support: Vec::new(),
        traced: Vec::new(),
    };
    for projection in &ctx.projected {
        let mut curves = Vec::new();
        let before = projected.curves.len();
        for entity in &entities {
            let source = entity.get("id").and_then(Value::as_str);
            let point = entity.pointer("/geometry/kind").and_then(Value::as_str) == Some("point");
            if !source.is_some_and(|id| projection.entities.contains(id)) {
                continue;
            }
            let shape = source.and_then(|id| builder.shapes.get(id));
            match shape {
                Some(Shape::Curve(curve)) if curve.pieces.is_empty() => {
                    projected.curves.push(curve.id.clone());
                }
                Some(Shape::Curve(curve)) => {
                    let pieces = curve.pieces.iter().map(|piece| piece.id.clone());
                    projected.curves.extend(pieces);
                }
                Some(Shape::Point(index) | Shape::Collapsed(index)) => {
                    projected.points.extend(builder.point_id(*index));
                }
                None => {}
            }
            if point {
                continue;
            }
            match shape {
                Some(Shape::Curve(curve)) if curve.pieces.is_empty() => {
                    curves.push(curve.id.clone());
                }
                _ => projected.missing += 1,
            }
        }
        if !curves.is_empty() {
            projected.faces.push(curves);
        }
        if projection.of_support {
            // Those of other sketches wrote no curve here.
            let written = projected.curves.iter().skip(before).cloned();
            projected.support.extend(written);
        }
        if projection.of_sketch {
            let written = projected.curves.iter().skip(before).cloned();
            projected.traced.extend(written);
        }
    }
    if !projected.curves.is_empty() || !projected.points.is_empty() || projected.missing > 0 {
        ctx.projections.push(projected);
    }

    ctx.sketches.insert(
        sketch_id.to_owned(),
        Mapped {
            feature: id,
            normal,
            origin,
            x_dir: x,
            y_dir: y,
            points: builder
                .points
                .iter()
                .zip(&builder.positions)
                .map(|(point, at)| {
                    let id = point.get("id").and_then(Value::as_str).unwrap_or("");
                    (id.to_owned(), *at)
                })
                .collect(),
            point_displacement: builder.point_displacement,
            shapes: builder.shapes.clone(),
        },
    );
    let mut sketch = json!({
        "points": builder.points,
        "curves": builder.curves,
        "constraints": constraints,
    });
    if !builder.patterns.is_empty() {
        if let Some(fields) = sketch.as_object_mut() {
            fields.insert("patterns".to_owned(), json!(builder.patterns));
        }
    }
    if !builder.links.is_empty() {
        // The letters' own ids come after every id written here.
        let counter = |prefix: &str| builder.counters.get(prefix).copied().unwrap_or(0);
        if let Some(fields) = sketch.as_object_mut() {
            fields.insert("links".to_owned(), Value::Array(builder.links.clone()));
            fields.insert(
                "counters".to_owned(),
                json!({
                    "j": builder.links.len(),
                    "l": counter("l"),
                    "p": counter("p"),
                }),
            );
        }
    }
    Ok(json!({
        "id": id,
        "name": name,
        "type": "sketch",
        "suppressed": false,
        "plane": plane,
        "sketch": sketch,
    }))
}

/// A sketch made by the writer rather than read from the source: SolidCraft's feature, and the
/// mapped sketch later features refer to, for `entities` (CADIR sketch entity rows, in the
/// frame `origin`, `x`, `y`) on an explicit plane.
pub(crate) fn synthesized(
    id: u64,
    name: &str,
    frame: (V3, V3, V3),
    entities: &[Value],
) -> Result<(Value, Mapped), String> {
    let (origin, x, y) = frame;
    let normal = unit(cross(x, y)).ok_or("its plane's axes are parallel")?;
    let mut builder = Builder::default();
    let mut report = Report::default();
    for entity in entities {
        builder.entity(entity, &mut report)?;
    }
    if !builder.collapsed.is_empty() {
        return Err("its sketch of the picked curves has one of zero size, whose geometry cannot be written".to_owned());
    }
    let mapped = Mapped {
        feature: id,
        normal,
        origin,
        x_dir: x,
        y_dir: y,
        points: builder
            .points
            .iter()
            .zip(&builder.positions)
            .map(|(point, at)| {
                let id = point.get("id").and_then(Value::as_str).unwrap_or("");
                (id.to_owned(), *at)
            })
            .collect(),
        point_displacement: builder.point_displacement,
        shapes: builder.shapes.clone(),
    };
    let feature = json!({
        "id": id,
        "name": name,
        "type": "sketch",
        "suppressed": false,
        "plane": {"type": "custom", "plane": {"origin": origin, "x_dir": x, "y_dir": y}},
        "sketch": {
            "points": builder.points,
            "curves": builder.curves,
            "constraints": [],
        },
    });
    Ok((feature, mapped))
}

/// Whether a profile touching the sketch origin is tied to a point of the sketch's own there:
/// more point entities lie on it than line and arc ends do, so one is the projected origin.
fn projected_origin(entities: &[&Value]) -> bool {
    let at_origin = |p: Option<P2>| p.is_some_and(|p| distance(p, [0.0, 0.0]) <= COINCIDENT);
    let (mut points, mut ends) = (0usize, 0usize);
    for entity in entities {
        let geometry = entity.get("geometry").unwrap_or(&Value::Null);
        match geometry.get("kind").and_then(Value::as_str) {
            Some("point") => points += usize::from(at_origin(p2(geometry.get("position")))),
            Some("line") => {
                ends += usize::from(at_origin(p2(geometry.get("start"))))
                    + usize::from(at_origin(p2(geometry.get("end"))));
            }
            Some("arc") => {
                let (Some(c), Some(r), Some(a0), Some(a1)) = (
                    p2(geometry.get("center")),
                    geometry.get("radius").and_then(Value::as_f64),
                    geometry.get("start_angle").and_then(Value::as_f64),
                    geometry.get("end_angle").and_then(Value::as_f64),
                ) else {
                    continue;
                };
                for angle in [a0, a1] {
                    ends += usize::from(at_origin(Some([
                        c[0] + r * angle.cos(),
                        c[1] + r * angle.sin(),
                    ])));
                }
            }
            _ => {}
        }
    }
    ends > 0 && points > ends
}

/// Whether a point entity at the sketch origin is what two or more coincidences tie to: the
/// projected origin of a sketch whose profile touches it, which the end-point count in
/// `projected_origin` cannot tell from the profile's own points when each end has its own.
fn origin_point_tied(entities: &[&Value], constraints: &[&Value]) -> bool {
    entities.iter().any(|entity| {
        let geometry = entity.get("geometry").unwrap_or(&Value::Null);
        let at_origin = geometry.get("kind").and_then(Value::as_str) == Some("point")
            && p2(geometry.get("position")).is_some_and(|p| distance(p, [0.0, 0.0]) <= COINCIDENT);
        let Some(id) = entity
            .get("id")
            .and_then(Value::as_str)
            .filter(|_| at_origin)
        else {
            return false;
        };
        constraints
            .iter()
            .filter(|row| {
                let definition = row.get("definition").unwrap_or(&Value::Null);
                matches!(
                    definition.get("kind").and_then(Value::as_str),
                    Some("coincident" | "coincident_loci")
                ) && definition.to_string().contains(&format!("\"{id}\""))
            })
            .count()
            >= 2
    })
}

/// The origin planes, with their axes and normals in model space.
const ORIGIN_PLANES: [(&str, V3, V3, V3); 3] = [
    ("XY", [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ("XZ", [1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
    ("YZ", [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
];

/// The plane of a sketch lying parallel to an origin plane at the height of a point of an
/// earlier sketch whose position the earlier sketch's dimensions set: that origin plane,
/// offset by those dimensions, so the sketch moves with them. Also the frame it then has and
/// how the source sketch's axes turn into that plane's (`[x.X, x.Y, y.X, y.Y]`; a sketch
/// drawn with its axes turned, as a face sketch often is, is written turned back). `None`
/// when the plane is not so placed or a curve could not be turned.
fn follow_plane(
    ctx: &Context,
    frame: &Frame,
    entities: &[&Value],
) -> Option<(Value, Frame, [f64; 4])> {
    let (name, xs, ys, ns) = ORIGIN_PLANES
        .into_iter()
        .find(|(_, _, _, ns)| same(frame.normal, *ns))?;
    let turn = [
        dot(frame.x, xs),
        dot(frame.x, ys),
        dot(frame.y, xs),
        dot(frame.y, ys),
    ];
    if !turn
        .iter()
        .all(|v| v.abs() <= 1e-9 || (v.abs() - 1.0).abs() <= 1e-9)
    {
        return None;
    }
    let height = dot(frame.origin, ns);
    if height.abs() <= COINCIDENT
        || dot(frame.origin, xs).abs() > COINCIDENT
        || dot(frame.origin, ys).abs() > COINCIDENT
    {
        return None;
    }
    let identity = (turn[0] - 1.0).abs() <= 1e-9 && (turn[3] - 1.0).abs() <= 1e-9;
    if !identity && !entities.iter().all(|e| turned(e, turn).is_some()) {
        return None;
    }
    let distance = earlier_height(ctx, ns, height)?;
    Some((
        json!({"type": "offset", "base": {"type": "origin", "name": name}, "distance": distance}),
        Frame {
            normal: ns,
            origin: [ns[0] * height, ns[1] * height, ns[2] * height],
            x: xs,
            y: ys,
        },
        turn,
    ))
}

/// The expression for `height` along `normal` (a principal axis) as an earlier sketch's
/// dimensions give it: a point of that sketch lies there, at a distance they set.
fn earlier_height(ctx: &Context, normal: V3, height: f64) -> Option<String> {
    let k = (0..3).find(|k| normal.get(*k).is_some_and(|n| n.abs() > 0.5))?;
    let sign = *normal.get(k)?;
    let mut sketches: Vec<(&String, &Mapped)> = ctx.sketches.iter().collect();
    sketches.sort_by_key(|(_, mapped)| std::cmp::Reverse(mapped.feature));
    for (id, mapped) in sketches {
        let Some(coordinates) = ctx.coordinates.get(id) else {
            continue;
        };
        let (cx, cy) = (*mapped.x_dir.get(k)?, *mapped.y_dir.get(k)?);
        let base = *mapped.origin.get(k)?;
        let axis = if (cx.abs() - 1.0).abs() <= 1e-9 && cy.abs() <= 1e-9 {
            0
        } else if (cy.abs() - 1.0).abs() <= 1e-9 && cx.abs() <= 1e-9 {
            1
        } else {
            continue;
        };
        let coefficient = if axis == 0 { cx } else { cy };
        for (index, (_, at)) in mapped.points.iter().enumerate() {
            let world = base + at.get(axis)? * coefficient;
            let Some(coordinate) = coordinates
                .get(index)
                .and_then(|c| c.get(axis)?.as_ref())
                .filter(|c| c.symbolic)
            else {
                continue;
            };
            if (world - height * sign).abs() > COINCIDENT {
                continue;
            }
            let term = if coefficient > 0.0 {
                coordinate.expression.clone()
            } else {
                format!("-({})", coordinate.expression)
            };
            let along = if base.abs() <= COINCIDENT {
                term
            } else {
                format!("{base} mm + ({term})")
            };
            return Some(if sign > 0.0 {
                along
            } else {
                format!("-({along})")
            });
        }
    }
    None
}

/// A source sketch entity with its coordinates in another plane's axes: `turn` is
/// `[x.X, x.Y, y.X, y.Y]`. `None` for a kind that is not turned.
fn turned(entity: &Value, turn: [f64; 4]) -> Option<Value> {
    let [a, b, c, d] = turn;
    let at = |value: Option<&Value>| -> Option<Value> {
        let [u, v] = p2(value)?;
        Some(json!({"u": a * u + c * v, "v": b * u + d * v}))
    };
    let angle =
        |theta: f64| (b * theta.cos() + d * theta.sin()).atan2(a * theta.cos() + c * theta.sin());
    let mut out = entity.clone();
    let geometry = out.get_mut("geometry")?.as_object_mut()?;
    match geometry.get("kind")?.as_str()? {
        "point" => {
            let position = at(geometry.get("position"))?;
            geometry.insert("position".to_owned(), position);
        }
        "line" => {
            let (start, end) = (at(geometry.get("start"))?, at(geometry.get("end"))?);
            geometry.insert("start".to_owned(), start);
            geometry.insert("end".to_owned(), end);
        }
        "circle" => {
            let center = at(geometry.get("center"))?;
            geometry.insert("center".to_owned(), center);
        }
        "arc" => {
            let center = at(geometry.get("center"))?;
            let start = geometry.get("start_angle")?.as_f64()?;
            let end = geometry.get("end_angle")?.as_f64()?;
            let s = angle(start);
            let e = angle(end);
            // Keep the signed interval across the seam while preserving the independently
            // transformed endpoints whenever they already describe the right interval.
            let sweep = (end - start) * (a * d - b * c).signum();
            let turns = ((s + sweep - e) / std::f64::consts::TAU).round();
            let e = if turns == 0.0 {
                e
            } else {
                e + turns * std::f64::consts::TAU
            };
            geometry.insert("center".to_owned(), center);
            geometry.insert("start_angle".to_owned(), json!(s));
            geometry.insert("end_angle".to_owned(), json!(e));
        }
        _ => return None,
    }
    Some(out)
}

/// A sketch plane in model space: its origin and unit axes.
struct Frame {
    normal: V3,
    origin: V3,
    x: V3,
    y: V3,
}

/// The SolidCraft plane of a sketch, and its frame: an origin plane when the frame is one
/// exactly, else an explicit plane with the frame's axes.
fn plane(sketch: &Value) -> Result<(Value, Frame), String> {
    let placement = sketch.get("placement").unwrap_or(&Value::Null);
    if placement.get("kind").and_then(Value::as_str) != Some("resolved") {
        return Err("its plane is not resolved".to_owned());
    }
    let frame = placement.get("frame").unwrap_or(&Value::Null);
    let origin = v3(frame.get("origin")).ok_or("its plane has no origin")?;
    crate::container::validate_numbers(&json!({"origin": origin}), "sketch plane", "").map_err(
        |_| {
            "numeric-range guard: sketch plane origin exceeds the supported length range".to_owned()
        },
    )?;
    let normal = unit(v3(frame.get("normal")).ok_or("its plane has no normal")?)
        .ok_or("its plane's normal is zero")?;
    let x = unit(v3(frame.get("u_axis")).ok_or("its plane has no u axis")?)
        .ok_or("its plane's u axis is zero")?;
    if dot(x, normal).abs() > PARALLEL.sqrt() {
        return Err("its plane's u axis is not in the plane".to_owned());
    }
    let y = unit(cross(normal, x)).ok_or("its plane's axes are parallel")?;

    let at_origin = origin.iter().all(|c| c.abs() <= COINCIDENT);
    let named = [
        ("XY", [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ("XZ", [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        ("YZ", [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ]
    .into_iter()
    .find(|(_, px, py)| same(x, *px) && same(y, *py))
    .map(|(name, _, _)| name);
    let plane = match named {
        Some(name) if at_origin => json!({"type": "origin", "name": name}),
        _ => json!({
            "type": "custom",
            "plane": {"origin": origin, "x_dir": x, "y_dir": y},
        }),
    };
    Ok((
        plane,
        Frame {
            normal,
            origin,
            x,
            y,
        },
    ))
}

/// A Fusion sketch's coordinates start at the model origin projected onto its plane. The frame
/// of a sketch on a construction plane can carry the plane's own anchor point instead (a plane
/// offset from an origin plane whose anchor lies far along it), which moves every profile by the
/// anchor's in-plane part, so a cut through it misses its body. A frame that is exactly an
/// earlier datum plane's own anchor is put back at the projected origin; a moved sketch, whose
/// origin is its own, never matches one.
fn at_projected_origin(plane: Value, frame: Frame, ctx: &Context) -> (Value, Frame) {
    let height = dot(frame.origin, frame.normal);
    let projected = [
        frame.normal[0] * height,
        frame.normal[1] * height,
        frame.normal[2] * height,
    ];
    let anchored = frame
        .origin
        .iter()
        .zip(projected)
        .any(|(origin, projected)| (origin - projected).abs() > COINCIDENT)
        && ctx.planes.values().any(|datum| {
            dot(datum.normal, frame.normal).abs() > 1.0 - PARALLEL
                && datum
                    .origin
                    .iter()
                    .zip(frame.origin)
                    .all(|(a, b)| (a - b).abs() <= COINCIDENT)
        });
    if !anchored {
        return (plane, frame);
    }
    let named = plane.get("type").and_then(Value::as_str) == Some("origin");
    let plane = if named {
        plane
    } else {
        json!({"type": "custom", "plane": {"origin": projected, "x_dir": frame.x, "y_dir": frame.y}})
    };
    (
        plane,
        Frame {
            origin: projected,
            ..frame
        },
    )
}

/// Convert native sketch samples to model space before any emitted-plane rotation.
/// `follow_plane` may turn the written axes and coordinates together; native UV samples
/// must keep the original resolved frame when they are used for geometric ray proofs.
pub(super) fn source_points(sketch: &Value, points: &[P2]) -> Option<Vec<V3>> {
    let (_, Frame { origin, x, y, .. }) = plane(sketch).ok()?;
    Some(
        points
            .iter()
            .map(|&[u, v]| {
                let mut point = origin;
                for ((coordinate, x), y) in point.iter_mut().zip(x).zip(y) {
                    *coordinate += u * x + v * y;
                }
                point
            })
            .collect(),
    )
}

/// What a source sketch entity became.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shape {
    /// A point, by index.
    Point(usize),
    /// A curve.
    Curve(Curve),
    /// A curve of no length, sweep or radius that was left out: both ends are this point.
    Collapsed(usize),
}

/// A SolidCraft curve a source entity became.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Curve {
    /// Exact pieces, empty for a single curve. Aggregate endpoints belong to the whole chain.
    pub(crate) pieces: Vec<Curve>,
    /// Its index among the sketch's curves.
    pub(crate) index: usize,
    /// Its id.
    pub(crate) id: String,
    /// The SolidCraft curve family, including ellipses, splines and conics.
    pub(crate) kind: &'static str,
    /// Point indices of the source start, end and center, where it has them.
    pub(crate) start: Option<usize>,
    pub(crate) end: Option<usize>,
    pub(crate) center: Option<usize>,
}

impl Curve {
    /// All emitted ids in traversal order.
    pub(crate) fn ids(&self) -> Vec<String> {
        if self.pieces.is_empty() {
            vec![self.id.clone()]
        } else {
            self.pieces.iter().map(|piece| piece.id.clone()).collect()
        }
    }
}

/// SolidCraft sketch points and curves as they are built.
pub(crate) struct Builder {
    points: Vec<Value>,
    /// Positions of `points`, for sharing coincident ends.
    pub(crate) positions: Vec<P2>,
    /// Source endpoint records already placed, with their point index.
    endpoint_refs: Vec<(String, usize)>,
    curves: Vec<Value>,
    /// Continuity relations introduced between exact spline pieces.
    joints: Vec<Value>,
    /// Text links: SolidCraft sets the letters as outlines when it opens the sketch.
    links: Vec<Value>,
    /// Patterns of the sketch, each with the relations that place its instances.
    patterns: Vec<Value>,
    /// The last number used per point or curve id prefix (conics use `q` to avoid constraint ids).
    counters: BTreeMap<&'static str, u64>,
    /// Largest displacement of a defining point when reusing an emitted point (mm).
    pub(crate) point_displacement: f64,
    /// What each source entity became, by its id.
    pub(crate) shapes: BTreeMap<String, Shape>,
    /// The curves of zero size it left out, each as `kind "id"`, for the sketch's report.
    collapsed: Vec<String>,
}

impl Default for Builder {
    fn default() -> Self {
        Builder {
            points: vec![json!({"id": "origin", "pos": [0.0, 0.0], "fixed": true})],
            positions: vec![[0.0, 0.0]],
            endpoint_refs: Vec::new(),
            curves: Vec::new(),
            joints: Vec::new(),
            links: Vec::new(),
            patterns: Vec::new(),
            counters: BTreeMap::new(),
            point_displacement: 0.0,
            shapes: BTreeMap::new(),
            collapsed: Vec::new(),
        }
    }
}

impl Builder {
    /// Keeps `pattern` under an id of its own; its place among the patterns.
    pub(crate) fn pattern(&mut self, mut pattern: Value) -> usize {
        let place = self.patterns.len();
        if let Some(fields) = pattern.as_object_mut() {
            fields.insert("id".to_owned(), json!(format!("pat{}", place + 1)));
        }
        self.patterns.push(pattern);
        place
    }

    /// Records that relation `id` places the instance at `slot`, the places of its pattern and
    /// of the instance in it.
    pub(crate) fn pattern_relation(&mut self, slot: &Value, id: &str) {
        let at = |place: usize| {
            slot.get(place)
                .and_then(Value::as_u64)
                .and_then(|at| usize::try_from(at).ok())
        };
        let relations = at(0)
            .and_then(|pattern| self.patterns.get_mut(pattern))
            .and_then(|pattern| pattern.get_mut("instances")?.get_mut(at(1)?))
            .and_then(|instance| instance.get_mut("constraints")?.as_array_mut());
        if let Some(relations) = relations {
            relations.push(json!(id));
        }
    }

    /// The curve at `index`, as written.
    pub(crate) fn curve_json(&self, index: usize) -> Option<&Value> {
        self.curves.get(index)
    }

    fn fresh(&mut self, prefix: &'static str) -> String {
        let n = self.counters.entry(prefix).or_insert(0);
        *n = n.saturating_add(1);
        format!("{prefix}{n}")
    }

    /// The point at `pos`: the one already placed for `endpoint_ref` or at that position
    /// (never the fixed sketch origin), else a new one. Two source points stay two: a ref takes
    /// only a point that stands for no other one, else a new point exactly on it.
    fn point(&mut self, pos: P2, endpoint_ref: Option<&str>) -> usize {
        let by_ref = endpoint_ref.and_then(|r| {
            self.endpoint_refs
                .iter()
                .find(|(known, _)| known == r)
                .map(|(_, index)| *index)
        });
        let near = || {
            self.positions
                .iter()
                .enumerate()
                .skip(1)
                .map(|(index, at)| (index, distance(*at, pos)))
                .filter(|(_, away)| *away <= GAP)
        };
        let nearest = |a: &(usize, f64), b: &(usize, f64)| a.1.total_cmp(&b.1);
        let taken = |index: usize| {
            endpoint_ref.is_some() && self.endpoint_refs.iter().any(|(_, at)| *at == index)
        };
        let index = by_ref.or_else(|| {
            let free = near().filter(|(index, _)| !taken(*index));
            free.min_by(nearest).map(|(index, _)| index)
        });
        let index = match index {
            Some(index) => index,
            None => {
                let beside = near().min_by(nearest).map(|(index, _)| index);
                let at = beside.and_then(|index| self.positions.get(index).copied());
                self.own_point(at.unwrap_or(pos))
            }
        };
        if let Some(&written) = self.positions.get(index) {
            self.point_displacement = self.point_displacement.max(distance(pos, written));
        }
        if let Some(r) = endpoint_ref {
            if !self.endpoint_refs.iter().any(|(known, _)| known == r) {
                self.endpoint_refs.push((r.to_owned(), index));
            }
        }
        index
    }

    /// Moves a shared point onto an arc's end: the line that meets it can follow, while an
    /// arc end off its own radius makes SolidCraft's solver shift the rest of the sketch.
    fn settle(&mut self, index: usize, pos: P2) {
        let Some(written) = self.positions.get_mut(index).filter(|_| index != 0) else {
            return;
        };
        if distance(*written, pos) <= COINCIDENT {
            return;
        }
        *written = pos;
        if let Some(point) = self.points.get_mut(index).and_then(Value::as_object_mut) {
            point.insert("pos".to_owned(), json!(pos));
        }
    }

    /// A new point at `pos`, never shared with another curve's.
    pub(crate) fn own_point(&mut self, pos: P2) -> usize {
        let id = self.fresh("p");
        self.points
            .push(json!({"id": id, "pos": pos, "fixed": false}));
        self.positions.push(pos);
        self.positions.len() - 1
    }

    /// Adds the conics `parts`, each from the end of the one before, as the one curve the source
    /// `entity` became. `ends` are the references of its two ends.
    fn conic_chain(
        &mut self,
        entity: Option<&str>,
        construction: bool,
        parts: &[Conic],
        ends: &[&str],
        center: Option<P2>,
    ) {
        let first = self.curves.len();
        let mut pieces = Vec::with_capacity(parts.len());
        for (k, (start, apex, end, rho)) in parts.iter().enumerate() {
            let reference = |at: usize, here: bool| ends.get(at).copied().filter(|_| here);
            let a = self.point(*start, reference(0, k == 0));
            let b = self.point(*end, reference(1, k + 1 == parts.len()));
            let apex = self.own_point(*apex);
            let index = self.curves.len();
            let kind = json!({"type": "conic", "a": a, "b": b, "apex": apex, "rho": rho});
            self.curve(None, "q", construction, kind, &[]);
            let id = self.curves.last().and_then(|curve| curve.get("id"));
            let id = id.and_then(Value::as_str).unwrap_or_default().to_owned();
            pieces.push(Curve {
                pieces: Vec::new(),
                index,
                id,
                kind: "conic",
                start: Some(a),
                end: Some(b),
                center: None,
            });
        }
        let center = center.map(|at| self.point(at, None));
        if let (Some(entity), Some(one), Some(last)) = (entity, pieces.first(), pieces.last()) {
            let whole = Curve {
                index: first,
                id: one.id.clone(),
                kind: "compound_conic",
                start: one.start,
                end: last.end,
                center,
                pieces: pieces.clone(),
            };
            self.shapes.insert(entity.to_owned(), Shape::Curve(whole));
        }
    }

    /// Adds a curve, recording it as the one the source `entity` became. Its start, end and
    /// center are the `a`, `b` and `c` points of `kind`.
    pub(crate) fn curve(
        &mut self,
        entity: Option<&str>,
        prefix: &'static str,
        construction: bool,
        kind: Value,
        extra: &[(&str, Value)],
    ) {
        let id = self.fresh(prefix);
        if let Some(entity) = entity {
            let point = |key: &str| {
                kind.get(key)
                    .and_then(Value::as_u64)
                    .and_then(|i| usize::try_from(i).ok())
            };
            let curve = Curve {
                pieces: Vec::new(),
                index: self.curves.len(),
                id: id.clone(),
                kind: match kind.get("type").and_then(Value::as_str) {
                    Some("line") => "line",
                    Some("circle") => "circle",
                    Some("arc") => "arc",
                    Some("ellipse") => "ellipse",
                    Some("spline") => "spline",
                    Some("conic") => "conic",
                    _ => "",
                },
                start: point("a"),
                end: point("b"),
                center: point("c"),
            };
            self.shapes.insert(entity.to_owned(), Shape::Curve(curve));
        }
        let mut curve = json!({"id": id, "construction": construction});
        if let (Some(fields), Some(kind)) = (curve.as_object_mut(), kind.as_object()) {
            fields.extend(kind.clone());
            for (key, value) in extra {
                fields.insert((*key).to_owned(), value.clone());
            }
        }
        self.curves.push(curve);
    }

    /// Pins a sketch that nothing anchors to the origin its geometry touches. A source sketch
    /// is solved in place, so a profile that meets the sketch origin is tied to it there; the
    /// tie is a projected origin point that is not carried over, and without it a dimension
    /// edit slides the whole profile sideways (across a revolve axis, say). Only a sketch with
    /// no fixed point or curve, no reference line and no constraint on the origin gains the
    /// tie, to the first point lying exactly on it.
    pub(crate) fn anchor_at_origin(&self, constraints: &mut Vec<Value>) {
        let fixed = self
            .points
            .iter()
            .skip(1)
            .any(|p| p.get("fixed").and_then(Value::as_bool) == Some(true))
            || self.curves.iter().any(|c| {
                c.get("fixed").and_then(Value::as_bool) == Some(true)
                    || c.get("infinite").and_then(Value::as_bool) == Some(true)
            });
        let on_origin = constraints.iter().any(|c| {
            ["p", "q"]
                .iter()
                .any(|key| c.get(key).and_then(Value::as_u64) == Some(0))
                || c.get("type").and_then(Value::as_str) == Some("fix")
        });
        if fixed || on_origin {
            return;
        }
        let Some(point) = self
            .positions
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, at)| distance(**at, [0.0, 0.0]) <= COINCIDENT)
            .map(|(index, _)| index)
        else {
            return;
        };
        constraints.push(json!({
            "id": format!("k{}", constraints.len() + 1),
            "type": "coincident",
            "p": point,
            "q": 0,
        }));
    }

    /// Locks a complete curve, including its independent radius or conic shape.
    pub(crate) fn fix_curve(&mut self, index: usize) -> Option<()> {
        self.curves
            .get_mut(index)?
            .as_object_mut()?
            .insert("fixed".to_owned(), json!(true));
        Some(())
    }

    /// The id of the point at `index`.
    pub(super) fn point_id(&self, index: usize) -> Option<String> {
        Some(self.points.get(index)?.get("id")?.as_str()?.to_owned())
    }

    /// The index a newly appended helper curve will have.
    pub(crate) fn curve_count(&self) -> usize {
        self.curves.len()
    }

    /// Leaves out the `kind` entity `source` of zero size, whose ends are both `point`. A
    /// constraint on one of its ends moves to `point`; any other constraint on it is dropped
    /// with its own loss.
    fn collapse(&mut self, source: Option<&str>, point: usize, kind: &str) {
        let id = source.unwrap_or("unnamed");
        self.shapes.insert(id.to_owned(), Shape::Collapsed(point));
        self.collapsed.push(format!("{kind} \"{id}\""));
    }

    /// Says in `report`, under `label`, which curves of zero size it left out and how many.
    pub(crate) fn left_out(&self, label: &str, report: &mut Report) {
        let count = self.collapsed.len();
        if count == 0 {
            return;
        }
        let named = self
            .collapsed
            .iter()
            .take(LISTED)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let more = count.saturating_sub(LISTED);
        let listed = match more {
            0 => named,
            more => format!("{named}, and {more} more"),
        };
        let (verb, ends) = match count {
            1 => ("was", "its ends use the point where it sits"),
            _ => ("were", "their ends use the point where they sit"),
        };
        report.push(
            Severity::Degraded,
            label,
            format!(
                "{count} sketch {} with no length, sweep or radius {verb} left out ({listed}); constraints on {ends}",
                match count {
                    1 => "curve",
                    _ => "curves",
                }
            ),
        );
    }

    /// Adds one CADIR sketch entity.
    pub(crate) fn entity(&mut self, entity: &Value, report: &mut Report) -> Result<(), String> {
        let construction = entity
            .get("construction")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let refs: Vec<&str> = entity
            .get("endpoint_refs")
            .and_then(Value::as_array)
            .map(|refs| refs.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let middle = entity.get("center_ref").and_then(Value::as_str);
        let source = entity.get("id").and_then(Value::as_str);
        if let Some(id) = source {
            if self.shapes.contains_key(id) {
                return Err(format!(
                    "sketch entity \"{id}\" occurs more than once; resolve its duplicate identity before converting"
                ));
            }
        }
        let geometry = entity.get("geometry").unwrap_or(&Value::Null);
        let kind = geometry
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let bad = || format!("its {kind} sketch curve is malformed");
        match kind {
            "point" => {
                let at = p2(geometry.get("position")).ok_or_else(bad)?;
                let index = self.point(at, refs.first().copied().or(source));
                if let Some(source) = source {
                    self.shapes.insert(source.to_owned(), Shape::Point(index));
                }
            }
            "line" => {
                let start = p2(geometry.get("start")).ok_or_else(bad)?;
                let end = p2(geometry.get("end")).ok_or_else(bad)?;
                let mut a = self.point(start, refs.first().copied());
                let mut b = self.point(end, refs.get(1).copied());
                if a == b {
                    // A line of no length has no curve to write: it is left out and said so, and
                    // a later feature that picks it is refused there.
                    if distance(start, end) <= COINCIDENT {
                        self.collapse(source, a, "line");
                        return Ok(());
                    }
                    // A line shorter than the sharing gap still has two ends: the shared
                    // point stays with the nearer one, the other gets its own.
                    let nearer_end = self
                        .positions
                        .get(a)
                        .is_some_and(|at| distance(*at, end) < distance(*at, start));
                    if nearer_end {
                        a = self.own_point(start);
                    } else {
                        b = self.own_point(end);
                    }
                }
                self.curve(
                    source,
                    "l",
                    construction,
                    json!({"type": "line", "a": a, "b": b}),
                    &[],
                );
            }
            "reference_line" => {
                // Infinite reference geometry is retained as a construction carrier,
                // including for driven dimensions. It was never profile geometry.
                let origin = p2(geometry.get("origin")).ok_or_else(bad)?;
                let direction = p2(geometry.get("direction")).ok_or_else(bad)?;
                let length = direction[0].hypot(direction[1]);
                if length <= PARALLEL {
                    return Err(bad());
                }
                let along = [
                    origin[0] + direction[0] / length,
                    origin[1] + direction[1] / length,
                ];
                let a = self.point(origin, None);
                let b = self.point(along, None);
                self.curve(
                    source,
                    "l",
                    true,
                    json!({"type": "line", "a": a, "b": b}),
                    &[("infinite", json!(true))],
                );
            }
            "circle" => {
                let center = p2(geometry.get("center")).ok_or_else(bad)?;
                let radius = number(geometry.get("radius")).ok_or_else(bad)?;
                if radius < 0.0 {
                    return Err("a sketch circle has a negative radius; repair the circle before converting".to_owned());
                }
                let c = self.point(center, middle);
                if radius <= COINCIDENT {
                    self.collapse(source, c, "circle");
                    return Ok(());
                }
                self.curve(
                    source,
                    "c",
                    construction,
                    json!({"type": "circle", "c": c, "r": radius}),
                    &[],
                );
            }
            "arc" => {
                let center = p2(geometry.get("center")).ok_or_else(bad)?;
                let radius = number(geometry.get("radius")).ok_or_else(bad)?;
                let start = number(geometry.get("start_angle")).ok_or_else(bad)?;
                let end = number(geometry.get("end_angle")).ok_or_else(bad)?;
                let sweep = (end - start).abs();
                if radius < 0.0 {
                    return Err(
                        "a sketch arc has a negative radius; repair the arc before converting"
                            .to_owned(),
                    );
                }
                // An arc of no radius or no sweep has no curve to write, as a line of no length:
                // it is left out and said so, and a later feature that picks it is refused there.
                if radius <= COINCIDENT || sweep <= PARALLEL {
                    let here = [
                        center[0] + radius * start.cos(),
                        center[1] + radius * start.sin(),
                    ];
                    let a = self.point(here, refs.first().copied());
                    self.point(here, refs.get(1).copied());
                    self.collapse(source, a, "arc");
                    return Ok(());
                }
                if sweep >= std::f64::consts::TAU {
                    return Err("a sketch arc of at least one full turn is not supported yet, use a circle for a full turn".to_owned());
                }
                let at = |angle: f64| {
                    [
                        center[0] + radius * angle.cos(),
                        center[1] + radius * angle.sin(),
                    ]
                };
                let c = self.point(center, middle);
                let a = self.point(at(start), refs.first().copied());
                let b = self.point(at(end), refs.get(1).copied());
                self.settle(a, at(start));
                self.settle(b, at(end));
                self.curve(
                    source,
                    "a",
                    construction,
                    json!({"type": "arc", "c": c, "a": a, "b": b}),
                    &[],
                );
                // CADIR angles retain their signed sweep in sketch coordinates. SolidCraft
                // arcs always run CCW from a to b. Reverse only the emitted endpoints:
                // source endpoint references and constraint loci still name the original ends.
                if end < start {
                    if let Some(fields) = self.curves.last_mut().and_then(Value::as_object_mut) {
                        fields.insert("a".to_owned(), json!(b));
                        fields.insert("b".to_owned(), json!(a));
                    }
                }
            }
            "nurbs" if rational_conic(geometry.get("curve")).is_some() => {
                let (start, apex, end, rho) = rational_conic(geometry.get("curve"))
                    .ok_or("its rational quadratic cannot be expressed by a SolidCraft conic")?;
                let a = self.point(start, refs.first().copied());
                let b = self.point(end, refs.get(1).copied());
                let apex = self.own_point(apex);
                self.curve(
                    source,
                    "q",
                    construction,
                    json!({"type": "conic", "a": a, "b": b, "apex": apex, "rho": rho}),
                    &[],
                );
            }
            "nurbs" if rational_conics(geometry.get("curve")).is_some() => {
                let parts = rational_conics(geometry.get("curve"))
                    .ok_or("its rational quadratic cannot be expressed by SolidCraft conics")?;
                self.conic_chain(source, construction, &parts, &refs, None);
            }
            "nurbs" => match spline(geometry.get("curve")) {
                Ok(Spline {
                    degree,
                    knots,
                    pieces,
                    smooth,
                }) => {
                    let mut chain = Vec::new();
                    let mut previous_end = None;
                    let count = pieces.len();
                    for (piece_index, poles) in pieces.iter().enumerate() {
                        let last = poles.len().saturating_sub(1);
                        let points: Vec<usize> = poles
                            .iter()
                            .enumerate()
                            .map(|(i, pole)| {
                                if i == 0 {
                                    previous_end
                                        .unwrap_or_else(|| self.point(*pole, refs.first().copied()))
                                } else if i == last {
                                    if piece_index + 1 == count {
                                        self.point(*pole, refs.get(1).copied())
                                    } else {
                                        self.own_point(*pole)
                                    }
                                } else {
                                    self.own_point(*pole)
                                }
                            })
                            .collect();
                        let mut row = json!({"type": "spline", "pts": points, "control": true, "degree": degree});
                        if let (Some(knots), Some(fields)) = (&knots, row.as_object_mut()) {
                            fields.insert("nurbs".to_owned(), json!({"knots": knots}));
                        }
                        self.curve(source, "s", construction, row, &[]);
                        previous_end = points.last().copied();
                        if let Some(Shape::Curve(curve)) =
                            source.and_then(|id| self.shapes.get_mut(id))
                        {
                            curve.start = points.first().copied();
                            curve.end = previous_end;
                            chain.push(curve.clone());
                        }
                        if piece_index > 0 {
                            let before = pieces
                                .get(piece_index - 1)
                                .ok_or("its spline piece is missing")?;
                            let tangent = before.iter().rev().take(2).copied().collect::<Vec<_>>();
                            if let (Some(&end), Some(&a), Some(&start), Some(&b)) =
                                (tangent.first(), tangent.get(1), poles.first(), poles.get(1))
                            {
                                let u = [end[0] - a[0], end[1] - a[1]];
                                let v = [b[0] - start[0], b[1] - start[1]];
                                let scale = u[0].hypot(u[1]) * v[0].hypot(v[1]);
                                if smooth.get(piece_index - 1).copied().unwrap_or(false)
                                    || scale > 0.0
                                        && (u[0] * v[1] - u[1] * v[0]).abs() <= 1e-12 * scale
                                        && u[0] * v[0] + u[1] * v[1] > 0.0
                                {
                                    let index = self.curves.len() - 1;
                                    self.joints.push(
                                        json!({"type": "tangent", "a": index - 1, "b": index}),
                                    );
                                }
                            }
                        }
                    }
                    if chain.len() > 1 {
                        let mut whole = chain.first().cloned().ok_or("its spline has no pieces")?;
                        whole.kind = "compound_spline";
                        whole.end = chain.last().and_then(|piece| piece.end);
                        whole.pieces = chain;
                        if let Some(source) = source {
                            self.shapes.insert(source.to_owned(), Shape::Curve(whole));
                        }
                    }
                }
                Err(why) if construction => report.push(
                    Severity::Degraded,
                    "sketch",
                    format!("a construction spline is not carried: {why}"),
                ),
                Err(why) => return Err(why),
            },
            "ellipse" if geometry.get("bounds").is_none_or(Value::is_null) => {
                let center = p2(geometry.get("center")).ok_or_else(bad)?;
                let angle = number(geometry.get("major_angle")).ok_or_else(bad)?;
                let major = number(geometry.get("major_radius")).ok_or_else(bad)?;
                let minor = number(geometry.get("minor_radius")).ok_or_else(bad)?;
                if !(major > 0.0 && minor > 0.0) {
                    return Err(bad());
                }
                let end = [
                    center[0] + major * angle.cos(),
                    center[1] + major * angle.sin(),
                ];
                let c = self.point(center, middle);
                let m = self.point(end, None);
                self.curve(
                    source,
                    "e",
                    construction,
                    json!({"type": "ellipse", "c": c, "m": m, "r": minor}),
                    &[],
                );
            }
            "ellipse"
                if geometry
                    .get("bounds")
                    .and_then(Value::as_array)
                    .is_some_and(|bounds| {
                        number(bounds.first())
                            .zip(number(bounds.get(1)))
                            .is_some_and(|(a, b)| (b - a).abs() >= std::f64::consts::PI - PARALLEL)
                    }) =>
            {
                let bounds = geometry
                    .get("bounds")
                    .and_then(Value::as_array)
                    .ok_or_else(bad)?;
                let first = number(bounds.first()).ok_or_else(bad)?;
                let last = number(bounds.get(1)).ok_or_else(bad)?;
                let span = last - first;
                if span.abs() > std::f64::consts::TAU + PARALLEL {
                    let why = "an elliptical arc spanning more than one turn is not supported yet";
                    if construction {
                        report.push(Severity::Degraded, "sketch", why);
                        return Ok(());
                    }
                    return Err(why.to_owned());
                }
                // Keep every exact piece under the source curve's identity so a region
                // selects the whole arc, rather than just its first conic.
                let count = 4usize;
                let mut parts = Vec::with_capacity(count);
                for piece in 0..count {
                    let start = first + span * piece as f64 / count as f64;
                    let end = first + span * (piece + 1) as f64 / count as f64;
                    let mut part = geometry.clone();
                    part.as_object_mut()
                        .ok_or_else(bad)?
                        .insert("bounds".to_owned(), json!([start, end]));
                    parts.push(conic(&part)?);
                }
                let center = p2(geometry.get("center")).ok_or_else(bad)?;
                self.conic_chain(source, construction, &parts, &refs, Some(center));
            }
            "ellipse" | "hyperbola" | "parabola" => match conic(geometry) {
                Ok((start, apex, end, rho)) => {
                    let a = self.point(start, refs.first().copied());
                    let b = self.point(end, refs.get(1).copied());
                    let apex = self.own_point(apex);
                    self.curve(
                        source,
                        "q",
                        construction,
                        json!({"type": "conic", "a": a, "b": b, "apex": apex, "rho": rho}),
                        &[],
                    );
                }
                Err(why) if construction => report.push(
                    Severity::Degraded,
                    "sketch",
                    format!("a construction {kind} is not carried: {why}"),
                ),
                Err(why) => return Err(why),
            },
            "text" => {
                if let Some(mut link) = text_link(geometry, report)? {
                    if let Some(fields) = link.as_object_mut() {
                        fields.insert("id".to_owned(), json!(format!("j{}", self.links.len() + 1)));
                    }
                    if construction {
                        report.push(
                            Severity::Degraded,
                            "sketch",
                            "a construction sketch text is written as solid text".to_owned(),
                        );
                    }
                    self.links.push(link);
                }
            }
            "external_reference" | "native" => {
                let why = match kind {
                    "external_reference" => {
                        "an external sketch reference has no solved sketch-space geometry"
                    }
                    _ => "source-native sketch geometry has no resolved neutral curve",
                };
                if construction {
                    report.push(
                        Severity::Degraded,
                        "sketch",
                        format!("a construction entity is not carried: {why}"),
                    );
                } else {
                    return Err(why.to_owned());
                }
            }
            other if construction => report.push(
                Severity::Degraded,
                "sketch",
                format!("a construction {other} curve is not carried"),
            ),
            other => return Err(format!("{other} sketch curves are not mapped yet")),
        }
        Ok(())
    }
}

/// A SolidCraft text link for a source sketch text, reporting what it cannot state.
///
/// SolidCraft sets the letters when it opens the sketch, from the text, the font, the height
/// (the capital height), the baseline start, the angle and the alignment. The source's
/// width scaling and weights other than regular and bold have no counterpart.
fn text_link(geometry: &Value, report: &mut Report) -> Result<Option<Value>, String> {
    let bad = || "its text sketch curve is malformed".to_owned();
    let text = geometry
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(bad)?;
    let height = number(geometry.get("height"))
        .filter(|height| *height > 0.0)
        .ok_or_else(bad)?;
    // A text laid out by references (along a curve, say) carries no placement of its own.
    let Some(placement) = geometry.get("placement").filter(|value| !value.is_null()) else {
        report.push(
            Severity::Degraded,
            "sketch",
            "a sketch text has no stored placement (it follows a reference the reader does not \
             resolve), so it is left out"
                .to_owned(),
        );
        return Ok(None);
    };
    let at = p2(placement.get("anchor")).ok_or_else(bad)?;
    let angle = number(placement.get("rotation")).unwrap_or(0.0);
    let mut style = serde_json::Map::new();
    let mut notes: Vec<&str> = Vec::new();
    // SolidCraft has the regular and the bold face; another weight takes the nearer one.
    if let Some(weight) = number(geometry.get("font_weight")) {
        if weight >= 550.0 {
            style.insert("bold".to_owned(), json!(true));
        }
        if weight != 400.0 && weight != 700.0 && weight != 750.0 {
            notes.push(if weight >= 550.0 {
                "its weight is set in the bold face"
            } else {
                "its weight is set in the regular face"
            });
        }
    }
    let kind_of = |key: &str| {
        geometry
            .get(key)
            .filter(|value| !value.is_null())
            .map(|value| value.get("kind").and_then(Value::as_str))
    };
    match kind_of("horizontal_alignment") {
        Some(Some(kind @ ("left" | "center" | "right"))) => {
            style.insert("align".to_owned(), json!(kind));
        }
        Some(_) => {
            notes.push("a source horizontal alignment with no neutral meaning is set from the left")
        }
        None => {}
    }
    match kind_of("vertical_alignment") {
        Some(Some(kind @ ("top" | "middle" | "bottom"))) => {
            if kind != "middle" {
                notes.push(
                    "the source's top or bottom anchoring is set at the capitals' top or the \
                     descenders' bottom, which can differ from the source's font box",
                );
            }
            style.insert("vertical_align".to_owned(), json!(kind));
        }
        Some(_) => {
            notes.push("a source vertical alignment with no neutral meaning is set on the baseline")
        }
        None => {}
    }
    if let Some(factor) = number(geometry.get("width_factor")) {
        if (factor - 1.0).abs() > 1e-9 {
            notes.push(
                "the source's width scaling is not carried; the letters keep their natural width",
            );
        }
    }
    for note in notes {
        report.push(Severity::Degraded, "sketch", format!("sketch text: {note}"));
    }
    let mut source = json!({
        "type": "text",
        "text": text,
        "at": at,
        "height": height,
        "angle": angle,
    });
    if let Some(font) = geometry
        .get("font_family")
        .and_then(Value::as_str)
        .filter(|font| !font.trim().is_empty())
    {
        if let Some(fields) = source.as_object_mut() {
            fields.insert("font".to_owned(), json!(font));
        }
    }
    if !style.is_empty() {
        if let Some(fields) = source.as_object_mut() {
            fields.insert("style".to_owned(), Value::Object(style));
        }
    }
    Ok(Some(json!({"kind": "text", "source": source})))
}

/// A single rational quadratic Bézier has the same locus after normalizing its
/// endpoint weights to one. Other weighted splines need knots or weights that
/// SolidCraft's control spline does not store.
fn rational_conic(curve: Option<&Value>) -> Option<Conic> {
    match rational_conics(curve)?.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// The pieces of a rational quadratic spline that is a chain of Béziers: every knot between
/// them counts twice.
fn rational_conics(curve: Option<&Value>) -> Option<Vec<Conic>> {
    let curve = curve?;
    if curve.get("degree")?.as_u64()? != 2 || curve.get("periodic")?.as_bool()? {
        return None;
    }
    let knots = curve.get("knots")?.as_array()?;
    let knots: Vec<f64> = knots
        .iter()
        .map(|k| number(Some(k)))
        .collect::<Option<_>>()?;
    let poles = curve.get("poles")?;
    if poles.get("kind")?.as_str()? != "rational" {
        return None;
    }
    let points = poles.get("points")?.as_array()?;
    let pieces = points.len().checked_sub(1)? / 2;
    if pieces == 0 || points.len() != 2 * pieces + 1 || knots.len() != points.len() + 3 {
        return None;
    }
    // All but the outermost two knots are in pairs, one pair at each end of a piece.
    let pairs = knots.get(1..knots.len() - 1)?.chunks(2);
    let ends: Vec<f64> = pairs
        .map(|pair| match pair {
            [a, b] if a == b => Some(*a),
            _ => None,
        })
        .collect::<Option<_>>()?;
    if !ends.windows(2).all(|two| two.first() < two.get(1))
        || knots.first() != ends.first()
        || knots.last() != ends.last()
    {
        return None;
    }
    (0..pieces)
        .map(|piece| {
            let pole = |k: usize| points.get(2 * piece + k);
            let (a, apex, b) = (pole(0)?, pole(1)?, pole(2)?);
            let [w0, w1, w2] = [
                number(a.get("weight"))?,
                number(apex.get("weight"))?,
                number(b.get("weight"))?,
            ];
            if w0.signum() != w1.signum() || w0.signum() != w2.signum() {
                return None;
            }
            let weight = (w1.abs() / w0.abs().sqrt()) / w2.abs().sqrt();
            let rho = weight / (1.0 + weight);
            if !(1e-6..1.0 - 1e-6).contains(&rho) || rho == 1e-6 {
                return None;
            }
            Some((
                p2(a.get("point"))?,
                p2(apex.get("point"))?,
                p2(b.get("point"))?,
                rho,
            ))
        })
        .collect()
}

/// A bounded analytic conic as a rational quadratic Bézier. The middle pole is
/// the intersection of the endpoint tangents; its weight determines SolidCraft's rho.
fn conic(geometry: &Value) -> Result<Conic, String> {
    let kind = geometry.get("kind").and_then(Value::as_str).unwrap_or("");
    let bounds = geometry
        .get("bounds")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            format!("an unbounded {kind} cannot be expressed by SolidCraft's bounded conic")
        })?;
    let first = number(bounds.first()).ok_or("its conic has no start parameter")?;
    let last = number(bounds.get(1)).ok_or("its conic has no end parameter")?;
    let middle = first * 0.5 + last * 0.5;
    let half = (last - first) * 0.5;
    if !half.is_finite() || half.abs() <= PARALLEL {
        return Err("its conic parameter span is zero or too large".to_owned());
    }
    let (origin, angle, start, apex, end, weight) = if kind == "parabola" {
        let origin = p2(geometry.get("vertex")).ok_or("its parabola has no vertex")?;
        let angle = number(geometry.get("axis_angle")).ok_or("its parabola has no axis angle")?;
        let focal = number(geometry.get("focal_length"))
            .filter(|f| *f > 0.0)
            .ok_or("its parabola has no positive focal length")?;
        let at = |y: f64| [y * y / (4.0 * focal), y];
        (
            origin,
            angle,
            at(first),
            [first * last / (4.0 * focal), middle],
            at(last),
            1.0,
        )
    } else {
        let origin = p2(geometry.get("center")).ok_or("its conic has no center")?;
        let angle = number(geometry.get("major_angle")).ok_or("its conic has no major angle")?;
        let major = number(geometry.get("major_radius")).ok_or("its conic has no major radius")?;
        let minor = number(geometry.get("minor_radius")).ok_or("its conic has no minor radius")?;
        if kind == "ellipse" {
            if half.abs() >= std::f64::consts::FRAC_PI_2 - PARALLEL {
                return Err("an elliptical arc spanning 180 degrees or more is not supported yet: it needs multiple SolidCraft conics".to_owned());
            }
            let weight = half.cos();
            let at = |t: f64| [major * t.cos(), minor * t.sin()];
            (
                origin,
                angle,
                at(first),
                [major * middle.cos() / weight, minor * middle.sin() / weight],
                at(last),
                weight,
            )
        } else {
            let weight = half.cosh();
            let at = |t: f64| [major * t.cosh(), minor * t.sinh()];
            (
                origin,
                angle,
                at(first),
                [
                    major * middle.cosh() / weight,
                    minor * middle.sinh() / weight,
                ],
                at(last),
                weight,
            )
        }
    };
    let rho = weight / (1.0 + weight);
    let transform = |[x, y]: P2| {
        [
            origin[0] + x * angle.cos() - y * angle.sin(),
            origin[1] + x * angle.sin() + y * angle.cos(),
        ]
    };
    let points = [transform(start), transform(apex), transform(end)];
    if !points
        .iter()
        .flatten()
        .all(|v| v.is_finite() && v.abs() < 1e9)
        || !(1e-6..1.0 - 1e-6).contains(&rho)
        || rho == 1e-6
    {
        return Err("its conic exceeds SolidCraft's finite point or rho range".to_owned());
    }
    let [start, apex, end] = points;
    Ok((start, apex, end, rho))
}

/// SolidCraft's highest spline degree.
const MAX_DEGREE: u64 = 9;

/// SolidCraft's most spline points.
const MAX_POLES: usize = 500;

/// How far apart (relative to the knot span) knots may be and still be evenly spaced.
const EVEN: f64 = 1e-9;

/// Exact target geometry and the source's continuity at the inserted joints.
#[derive(Debug)]
struct Spline {
    degree: u64,
    /// The knots of the one piece, where they are not evenly spaced.
    knots: Option<Vec<f64>>,
    pieces: Vec<Vec<P2>>,
    smooth: Vec<bool>,
}

/// A CADIR spline as one control spline, or as exact Bézier pieces where it is periodic or has
/// a corner. Periodic curves are clamped first; the knots of pieces are inserted to full degree
/// multiplicity.
fn spline(curve: Option<&Value>) -> Result<Spline, String> {
    spline_parts(curve, false)
}

fn spline_parts(curve: Option<&Value>, bezier: bool) -> Result<Spline, String> {
    let curve = curve.ok_or("its spline is malformed")?;
    let periodic = curve.get("periodic").and_then(Value::as_bool) == Some(true);
    let poles = curve.get("poles").ok_or("its spline is malformed")?;
    let rows = poles
        .get("points")
        .and_then(Value::as_array)
        .ok_or("its spline is malformed")?;
    if rows.len() > MAX_POLES {
        return Err("its spline has more than SolidCraft's 500 control points".to_owned());
    }
    let rational = poles.get("kind").and_then(Value::as_str) == Some("rational");
    if rational {
        let first = rows
            .first()
            .and_then(|p| number(p.get("weight")))
            .filter(|w| *w != 0.0)
            .ok_or("its spline has no nonzero weight")?;
        if !rows.iter().all(|p| number(p.get("weight")) == Some(first)) {
            if periodic {
                return Err("weighted periodic splines are not supported yet: SolidCraft control splines have no weights".to_owned());
            }
            return Err("weighted splines other than a positive-weight quadratic Bézier are not supported yet: SolidCraft control splines have no weights".to_owned());
        }
    }
    let mut points: Vec<P2> = rows
        .iter()
        .map(|p| p2(if rational { p.get("point") } else { Some(p) }))
        .collect::<Option<_>>()
        .ok_or("its spline is malformed")?;
    let degree = curve
        .get("degree")
        .and_then(Value::as_u64)
        .filter(|d| (1..=MAX_DEGREE).contains(d))
        .ok_or("its spline degree is out of SolidCraft's range")?;
    let order = usize::try_from(degree).map_err(|_| "its spline degree is malformed")? + 1;
    if points.len() < order || points.len() > MAX_POLES {
        return Err("its spline has too few or too many control points".to_owned());
    }
    let knot_values = curve
        .get("knots")
        .and_then(Value::as_array)
        .ok_or("its spline is malformed")?;
    if knot_values.len() != points.len() + order {
        return Err("its spline's knots do not fit its control points".to_owned());
    }
    let mut knots: Vec<f64> = knot_values
        .iter()
        .map(Value::as_f64)
        .collect::<Option<_>>()
        .ok_or("its spline is malformed")?;
    if periodic {
        (knots, points) = clamp_periodic(order - 1, knots, points)
            .ok_or("its periodic spline cannot be clamped on its active knot domain")?;
        if points.len() > MAX_POLES {
            return Err(
                "clamping its periodic spline needs more than SolidCraft's 500 control points"
                    .to_owned(),
            );
        }
    }
    let (Some(&first), Some(&last)) = (knots.first(), knots.last()) else {
        return Err("its spline is malformed".to_owned());
    };
    let span = last - first;
    if !span.is_finite() {
        return Err("its spline knot span is not finite".to_owned());
    }
    let clamped = span > 0.0
        && knots
            .iter()
            .take(order)
            .all(|k| (k - first).abs() <= EVEN * span)
        && knots
            .iter()
            .rev()
            .take(order)
            .all(|k| (k - last).abs() <= EVEN * span);
    let inner: Vec<f64> = knots
        .get(order..knots.len() - order)
        .unwrap_or_default()
        .to_vec();
    let pieces = inner.len() + 1;
    // Exact periodic conversion must not round nearly uniform source knots into shape.
    let tolerance = if periodic { 8.0 * f64::EPSILON } else { EVEN };
    let even = inner.iter().enumerate().all(|(i, k)| {
        let want = first + span * (i + 1) as f64 / pieces as f64;
        (k - want).abs() <= tolerance * span
    });
    if knots.iter().any(|k| !k.is_finite()) || knots.windows(2).any(|w| w.first() > w.get(1)) {
        return Err("its spline knots are not finite and nondecreasing".to_owned());
    }
    if clamped && even && !bezier {
        return Ok(Spline {
            degree,
            knots: None,
            pieces: vec![points],
            smooth: Vec::new(),
        });
    }
    // Decomposition requires actual clamping, without rounding endpoint knots.
    if !span.is_finite()
        || span <= 0.0
        || !knots.iter().take(order).all(|k| *k == first)
        || !knots.iter().rev().take(order).all(|k| *k == last)
    {
        return Err("its spline is not clamped; this knot layout is not supported yet".to_owned());
    }
    let mut interior = Vec::new();
    for knot in inner {
        if knot <= first || knot >= last {
            return Err("its spline interior knots are outside its active domain".to_owned());
        }
        if interior.last().is_none_or(|(value, _)| *value != knot) {
            interior.push((knot, 1usize));
        } else if let Some((_, count)) = interior.last_mut() {
            *count += 1;
        }
    }
    let degree_usize = order - 1;
    // Without a corner it stays the one curve it is, and sweeps one face.
    if !bezier && !periodic && interior.iter().all(|(_, count)| *count < degree_usize) {
        return Ok(Spline {
            degree,
            knots: Some(knots),
            pieces: vec![points],
            smooth: Vec::new(),
        });
    }
    if interior.len() + 1 > 200 {
        return Err(
            "its spline needs more than 200 exact pieces; this is not supported yet".to_owned(),
        );
    }
    let smooth = interior
        .iter()
        .map(|(_, multiplicity)| *multiplicity < degree_usize)
        .collect();
    for (knot, multiplicity) in interior {
        if multiplicity > degree_usize {
            return Err("disconnected spline pieces are not supported yet".to_owned());
        }
        for _ in multiplicity..degree_usize {
            insert_spline_knot(degree_usize, &mut knots, &mut points, knot)
                .ok_or("its spline cannot be split by exact knot insertion")?;
        }
    }
    let pieces = points
        .windows(order)
        .step_by(degree_usize)
        .map(<[P2]>::to_vec)
        .collect();
    Ok(Spline {
        degree,
        knots: None,
        pieces,
        smooth,
    })
}

/// Nesting-only polyline. Each Bézier span lies in its control hull; the
/// maximum pole distance to its chord bounds the entire span's chord error.
/// Subdivision preserves the curve and makes this bound tighter.
pub(super) fn spline_boundary(curve: Option<&Value>) -> Option<(Vec<P2>, f64)> {
    let converted = spline_parts(curve, true).ok()?;
    let mut pending: Vec<_> = converted.pieces.into_iter().rev().map(|p| (p, 0)).collect();
    let mut out = Vec::new();
    let mut error = 0.0_f64;
    while let Some((poles, depth)) = pending.pop() {
        let a = *poles.first()?;
        let b = *poles.last()?;
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let length2 = dx * dx + dy * dy;
        let bound = poles
            .iter()
            .map(|p| {
                let t = if length2 > 0.0 {
                    (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                distance(*p, [a[0] + t * dx, a[1] + t * dy])
            })
            .fold(0.0_f64, f64::max);
        if !bound.is_finite() {
            return None;
        }
        if bound <= 1e-4 {
            if out.is_empty() {
                out.push(a);
            }
            out.push(b);
            error = error.max(bound);
            if out.len() > 2048 {
                return None;
            }
        } else {
            if depth >= 20 || pending.len() > 2048 {
                return None;
            }
            let mut row = poles;
            let mut left = vec![a];
            let mut right = vec![b];
            while row.len() > 1 {
                row = row
                    .windows(2)
                    .map(|w| {
                        let a = w.first()?;
                        let b = w.get(1)?;
                        Some([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0])
                    })
                    .collect::<Option<Vec<_>>>()?;
                left.push(*row.first()?);
                right.push(*row.last()?);
            }
            right.reverse();
            pending.push((right, depth + 1));
            pending.push((left, depth + 1));
        }
    }
    Some((out, error + 2.0 * COINCIDENT))
}

/// Restrict the full CADIR knot vector to [U[p], U[pole_count]]. Repeating each
/// boundary knot p+1 times makes the first and last poles points on the curve;
/// discarding the outside knots and poles then leaves the same polynomial curve.
fn clamp_periodic(degree: usize, knots: Vec<f64>, points: Vec<P2>) -> Option<(Vec<f64>, Vec<P2>)> {
    if degree == 0
        || degree > MAX_DEGREE as usize
        || points.len() > MAX_POLES
        || points.len() <= degree
        || knots.len() != points.len() + degree + 1
        || knots.iter().any(|k| !k.is_finite())
        || knots.windows(2).any(|pair| pair.first() > pair.get(1))
    {
        return None;
    }
    let start = *knots.get(degree)?;
    let end = *knots.get(points.len())?;
    clamped_between(degree, knots, points, [start, end])
}

/// The part of a spline between two parameters inside its domain, with its ends clamped.
pub(super) fn clamped_between(
    degree: usize,
    mut knots: Vec<f64>,
    mut points: Vec<P2>,
    [start, end]: [f64; 2],
) -> Option<(Vec<f64>, Vec<P2>)> {
    if start >= end
        || !(end - start).is_finite()
        || start < *knots.get(degree)?
        || end > *knots.get(points.len())?
    {
        return None;
    }
    for boundary in [start, end] {
        let multiplicity = knots.iter().filter(|k| **k == boundary).count();
        if multiplicity > degree + 1 {
            return None;
        }
        for _ in multiplicity..=degree {
            insert_spline_knot(degree, &mut knots, &mut points, boundary)?;
        }
    }
    let first = knots.iter().position(|k| *k == start)?;
    let last = knots.iter().rposition(|k| *k == end)?;
    let count = (last + 1).checked_sub(first + degree + 1)?;
    Some((
        knots.get(first..=last)?.to_vec(),
        points.get(first..first + count)?.to_vec(),
    ))
}

/// One Boehm insertion: untouched poles on either side, affine blends between.
fn insert_spline_knot(
    degree: usize,
    knots: &mut Vec<f64>,
    points: &mut Vec<P2>,
    value: f64,
) -> Option<()> {
    let span = knots.iter().rposition(|k| *k <= value)?;
    let multiplicity = knots.iter().filter(|k| **k == value).count();
    let left = span.checked_sub(degree)?;
    let right = span.checked_sub(multiplicity)?;
    if left > right || right >= points.len() {
        return None;
    }
    let mut inserted = Vec::with_capacity(points.len() + 1);
    for i in 0..=points.len() {
        let point = if i <= left {
            *points.get(i)?
        } else if i > right {
            *points.get(i - 1)?
        } else {
            let low = *knots.get(i)?;
            let high = *knots.get(i + degree)?;
            let width = high - low;
            if !width.is_finite() || width <= 0.0 {
                return None;
            }
            let alpha = (value - low) / width;
            if !alpha.is_finite() || !(0.0..=1.0).contains(&alpha) {
                return None;
            }
            let [ax, ay] = *points.get(i - 1)?;
            let [bx, by] = *points.get(i)?;
            [
                (1.0 - alpha) * ax + alpha * bx,
                (1.0 - alpha) * ay + alpha * by,
            ]
        };
        if point.iter().any(|v| !v.is_finite()) {
            return None;
        }
        inserted.push(point);
    }
    knots.insert(span + 1, value);
    *points = inserted;
    Some(())
}

pub(crate) fn number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value
        .as_f64()
        .or_else(|| value.get("value").and_then(Value::as_f64))
        .filter(|n| n.is_finite())
}

pub(crate) fn p2(value: Option<&Value>) -> Option<P2> {
    let value = value?;
    Some([number(value.get("u"))?, number(value.get("v"))?])
}

pub(crate) fn v3(value: Option<&Value>) -> Option<V3> {
    let value = value?;
    Some([
        number(value.get("x"))?,
        number(value.get("y"))?,
        number(value.get("z"))?,
    ])
}

pub(crate) fn distance(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub(crate) fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn unit(v: V3) -> Option<V3> {
    let length = dot(v, v).sqrt();
    (length > PARALLEL && length.is_finite()).then(|| [v[0] / length, v[1] / length, v[2] / length])
}

fn same(a: V3, b: V3) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (x - y).abs() <= PARALLEL.sqrt())
}

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test allowances.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::Path;

    use super::*;

    fn frame(origin: V3, normal: V3, u: V3) -> Value {
        let v = |c: V3| json!({"x": c[0], "y": c[1], "z": c[2]});
        json!({"placement": {"kind": "resolved", "frame": {
            "origin": v(origin), "normal": v(normal), "u_axis": v(u)
        }}})
    }

    #[test]
    fn refuses_extreme_and_non_finite_plane_origins() {
        for value in [1e80, -1e80, f64::NAN, f64::INFINITY] {
            assert!(plane(&frame([value, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])).is_err());
        }
    }

    #[test]
    fn nesting_spline_boundary_bounds_the_exact_quadratic() {
        let curve = json!({"degree":2,"knots":[0,0,0,1,1,1],
            "poles":{"kind":"non_rational","points":[
                {"u":0,"v":0},{"u":2,"v":8},{"u":4,"v":0}]}});
        let (ring, error) = spline_boundary(Some(&curve)).unwrap();
        assert!(error > 0.0 && error < 0.00011);
        assert_eq!(ring.first(), Some(&[0.0, 0.0]));
        assert_eq!(ring.last(), Some(&[4.0, 0.0]));
        for i in 0..=1000 {
            let t = f64::from(i) / 1000.0;
            let p = [4.0 * t, 16.0 * t * (1.0 - t)];
            let distance_to_boundary = ring
                .windows(2)
                .map(|w| {
                    let a = w[0];
                    let b = w[1];
                    let dx = b[0] - a[0];
                    let dy = b[1] - a[1];
                    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy))
                        .clamp(0.0, 1.0);
                    distance(p, [a[0] + t * dx, a[1] + t * dy])
                })
                .fold(f64::INFINITY, f64::min);
            assert!(distance_to_boundary <= error);
        }
    }

    #[test]
    fn ray_samples_keep_the_native_frame_and_origin() {
        let sketch = frame([2.0, 3.0, 7.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]);
        assert_eq!(
            source_points(&sketch, &[[4.0, 5.0], [0.0, 0.0]]),
            Some(vec![[-3.0, 7.0, 7.0], [2.0, 3.0, 7.0]])
        );
    }

    #[test]
    fn principal_frames_become_origin_planes() {
        let o = [0.0; 3];
        let cases = [
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], "XY"),
            ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], "XZ"),
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], "YZ"),
        ];
        for (normal, u, name) in cases {
            let (plane, frame) = plane(&frame(o, normal, u)).unwrap();
            assert_eq!(plane, json!({"type": "origin", "name": name}));
            assert_eq!(frame.normal, normal);
        }
    }

    #[test]
    fn other_frames_become_explicit_planes() {
        let (offset, _) = plane(&frame([0.0, 0.0, 5.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0])).unwrap();
        assert_eq!(
            offset,
            json!({"type": "custom", "plane": {
                "origin": [0.0, 0.0, 5.0], "x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0]
            }})
        );
        // XY seen from below: the normal is reversed, so it is not the XY origin plane.
        let (below, _) = plane(&frame([0.0; 3], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0])).unwrap();
        assert_eq!(below["type"], "custom");
        assert_eq!(below["plane"]["y_dir"], json!([0.0, -1.0, 0.0]));
    }

    #[test]
    fn unresolved_or_degenerate_frames_are_refused() {
        assert!(plane(&json!({"placement": {"kind": "unresolved"}})).is_err());
        assert!(plane(&frame([0.0; 3], [0.0, 0.0, 1.0], [0.0, 0.0, 1.0])).is_err());
    }

    fn entity(geometry: Value) -> Value {
        json!({"construction": false, "geometry": geometry})
    }

    fn line(a: P2, b: P2) -> Value {
        entity(json!({"kind": "line",
            "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}))
    }

    fn point(key: &str, at: P2) -> Value {
        json!({"id": key, "construction": false, "geometry": {"kind": "point", "position": {"u": at[0], "v": at[1]}}})
    }

    #[test]
    fn duplicate_curve_identity_is_refused_before_emitting_another_curve() {
        let mut builder = Builder::default();
        let mut report = Report::default();
        let mut first = line([0.0, 0.0], [4.0, 0.0]);
        first["id"] = json!("projected-edge");
        builder.entity(&first, &mut report).unwrap();
        let mut second = line([4.0, 0.0], [4.0, 3.0]);
        second["id"] = json!("projected-edge");
        let why = builder.entity(&second, &mut report).unwrap_err();
        assert!(why.contains("projected-edge"));
        assert_eq!(builder.curves.len(), 1);
    }

    #[test]
    fn arcs_that_endpoint_output_cannot_preserve_are_refused() {
        // An arc of no radius or no sweep is left out like a line of no length.
        for (radius, sweep) in [(0.0, 1.0), (2.0, 0.0)] {
            let mut builder = Builder::default();
            let mut arc = entity(json!({"kind": "arc", "center": {"u": 0.0, "v": 0.0},
                "radius": radius, "start_angle": 0.0, "end_angle": sweep}));
            arc["id"] = json!("thin");
            assert!(builder.entity(&arc, &mut Report::default()).is_ok());
            assert!(builder.curves.is_empty());
        }
        for (radius, sweep) in [(-2.0, 1.0), (2.0, std::f64::consts::TAU), (2.0, -7.0)] {
            let mut builder = Builder::default();
            let arc = entity(json!({"kind": "arc", "center": {"u": 0.0, "v": 0.0},
                "radius": radius, "start_angle": 0.0, "end_angle": sweep}));
            assert!(builder.entity(&arc, &mut Report::default()).is_err());
            assert!(builder.curves.is_empty());
        }
        for sweep in [1.0, -1.0] {
            let mut builder = Builder::default();
            let arc = entity(json!({"kind": "arc", "center": {"u": 0.0, "v": 0.0},
                "radius": 2.0, "start_angle": 0.0, "end_angle": sweep}));
            builder.entity(&arc, &mut Report::default()).unwrap();
            assert_eq!(builder.curves.len(), 1);
        }
    }

    #[test]
    fn nonpositive_circles_are_refused() {
        // A circle of no radius is left out like a line of no length; a negative one is broken.
        let mut builder = Builder::default();
        let mut flat =
            entity(json!({"kind": "circle", "center": {"u": 0.0, "v": 0.0}, "radius": 0.0}));
        flat["id"] = json!("flat");
        assert!(builder.entity(&flat, &mut Report::default()).is_ok());
        assert!(builder.curves.is_empty());
        let mut builder = Builder::default();
        let broken =
            entity(json!({"kind": "circle", "center": {"u": 0.0, "v": 0.0}, "radius": -1.0}));
        assert!(builder.entity(&broken, &mut Report::default()).is_err());
        assert!(builder.curves.is_empty());
    }

    #[test]
    fn a_profile_tied_to_the_projected_origin_is_pinned_there() {
        let mut builder = Builder::default();
        let mut report = Report::default();
        // A revolve profile touching the origin: its two line ends plus the projected origin.
        let entities = [
            line([0.0, 0.0], [10.0, 0.0]),
            line([10.0, 0.0], [10.0, -30.0]),
            line([10.0, -30.0], [0.0, -30.0]),
            line([0.0, -30.0], [0.0, 0.0]),
        ];
        for e in &entities {
            builder.entity(e, &mut report).unwrap();
        }
        // The source also lists a point per curve end, then the projected origin itself.
        let mut with_origin: Vec<Value> = entities.to_vec();
        with_origin.push(point("end1", [0.0, 0.0]));
        with_origin.push(point("end2", [0.0, 0.0]));
        let refs: Vec<&Value> = with_origin.iter().collect();
        assert!(!projected_origin(&refs));
        with_origin.push(point("origin", [0.0, 0.0]));
        let refs: Vec<&Value> = with_origin.iter().collect();
        assert!(projected_origin(&refs));
        // A lone point at the origin with no curve there is not a tie.
        assert!(!projected_origin(&[&point("origin", [0.0, 0.0])]));

        let mut constraints = vec![json!({"id": "k1", "type": "vertical", "l": 3})];
        builder.anchor_at_origin(&mut constraints);
        assert_eq!(
            constraints[1],
            json!({"id": "k2", "type": "coincident", "p": 1, "q": 0})
        );
        // Anchored already, by a dimension from the origin: nothing is added.
        let mut anchored =
            vec![json!({"id": "k1", "type": "distance", "p": 0, "q": 2, "value": 5.0})];
        builder.anchor_at_origin(&mut anchored);
        assert_eq!(anchored.len(), 1);
        // A sketch that does not touch the origin gains nothing.
        let mut away = Builder::default();
        away.entity(&line([1.0, 1.0], [5.0, 1.0]), &mut report)
            .unwrap();
        let mut none = Vec::new();
        away.anchor_at_origin(&mut none);
        assert!(none.is_empty());
    }

    #[test]
    fn a_rectangle_shares_its_corners() {
        let mut builder = Builder::default();
        let mut report = Report::default();
        for (a, b) in [
            ([0.0, 0.0], [40.0, 0.0]),
            ([40.0, 0.0], [40.0, 30.0]),
            ([40.0, 30.0], [0.0, 30.0]),
            ([0.0, 30.0], [0.0, 0.0]),
        ] {
            builder.entity(&line(a, b), &mut report).unwrap();
        }
        // The origin, then four corners: the corner at (0, 0) is not the fixed origin.
        assert_eq!(builder.points.len(), 5);
        assert_eq!(
            builder.curves,
            [
                json!({"id": "l1", "type": "line", "a": 1, "b": 2, "construction": false}),
                json!({"id": "l2", "type": "line", "a": 2, "b": 3, "construction": false}),
                json!({"id": "l3", "type": "line", "a": 3, "b": 4, "construction": false}),
                json!({"id": "l4", "type": "line", "a": 4, "b": 1, "construction": false}),
            ]
        );
    }

    #[test]
    fn ends_the_source_keeps_apart_stay_two_points_at_one_place() {
        for (second, points) in [("b", 4), ("c", 5)] {
            let mut builder = Builder::default();
            let mut report = Report::default();
            for (from, to, refs) in [
                ([1.0, 1.0], [5.0, 1.0], ["a", "b"]),
                ([5.0, 1.0], [5.0, 4.0], [second, "d"]),
            ] {
                let mut row = line(from, to);
                row["endpoint_refs"] = json!(refs);
                builder.entity(&row, &mut report).unwrap();
            }
            assert_eq!(builder.points.len(), points);
            assert!(builder.positions[1..].contains(&[5.0, 1.0]));
        }
    }

    #[test]
    fn an_arc_end_just_short_of_its_line_shares_the_lines_point() {
        for (gap, shared) in [(7e-5, true), (1e-3, false)] {
            let mut builder = Builder::default();
            for row in [
                json!({"kind": "line", "start": {"u": 30.0, "v": 0.0},
                    "end": {"u": 10.0 + gap, "v": 0.0}}),
                json!({"kind": "arc", "center": {"u": 0.0, "v": 0.0},
                    "radius": 10.0, "start_angle": 0.0, "end_angle": 1.0}),
            ] {
                builder
                    .entity(&entity(row), &mut Report::default())
                    .unwrap();
            }
            let line = builder.curves.first().unwrap();
            let arc = builder.curves.last().unwrap();
            assert_eq!(line["b"] == arc["a"], shared, "gap {gap}");
            // The arc keeps its exact end; the line moves to it.
            let end = arc["a"].as_u64().unwrap() as usize;
            assert_eq!(builder.positions[end], [10.0, 0.0]);
        }
    }

    #[test]
    fn a_line_shorter_than_the_sharing_gap_keeps_both_ends() {
        // The neighbor is drawn first, so the short line's far end is already a point.
        for neighbor_first in [false, true] {
            let short = line([0.0, 0.0], [7.6e-5, 0.0]);
            let neighbor = line([7.6e-5, 0.0], [5.0, 0.0]);
            let mut rows = [short, neighbor];
            if neighbor_first {
                rows.reverse();
            }
            let mut builder = Builder::default();
            for row in &rows {
                builder.entity(row, &mut Report::default()).unwrap();
            }
            let (short, neighbor) = if neighbor_first { (1, 0) } else { (0, 1) };
            let (short, neighbor) = (&builder.curves[short], &builder.curves[neighbor]);
            assert_ne!(short["a"], short["b"]);
            assert_eq!(short["b"], neighbor["a"]);
        }
        let point = line([1.0, 1.0], [1.0, 1.0]);
        let mut builder = Builder::default();
        assert!(builder.entity(&point, &mut Report::default()).is_ok());
        assert!(builder.curves.is_empty());
    }

    #[test]
    fn a_zero_length_profile_line_is_left_out_with_its_point_and_cannot_be_picked() {
        let mut builder = Builder::default();
        let mut report = Report::default();
        let mut zero = line([2.0, 3.0], [2.0, 3.0]);
        zero["id"] = json!("flat");
        builder.entity(&zero, &mut report).unwrap();
        // The line has no curve, and the point it sat on is still there.
        assert!(builder.curves.is_empty());
        assert_eq!(builder.positions.len(), 2);
        assert_eq!(builder.positions[1], [2.0, 3.0]);
        builder.left_out("sketch \"Base\"", &mut report);
        let losses: Vec<String> = report.losses().iter().map(|l| l.detail.clone()).collect();
        assert_eq!(losses.len(), 1, "{losses:?}");
        assert!(
            losses[0].starts_with("1 sketch curve") && losses[0].contains("\"flat\""),
            "{losses:?}"
        );
        // A profile that picks it stops there, saying why.
        let mapped = Mapped {
            feature: 1,
            normal: [0.0, 0.0, 1.0],
            origin: [0.0; 3],
            x_dir: [1.0, 0.0, 0.0],
            y_dir: [0.0, 1.0, 0.0],
            points: Vec::new(),
            point_displacement: 0.0,
            shapes: builder.shapes.clone(),
        };
        assert!(mapped.curve("flat").is_none());
        let why = mapped
            .boundaries(vec![vec!["flat".to_owned()]])
            .unwrap_err();
        assert!(
            why.contains("\"flat\"") && why.contains("cannot be picked"),
            "{why}"
        );
    }

    #[test]
    fn arcs_run_counter_clockwise_between_their_angles() {
        let mut builder = Builder::default();
        let arc = entity(json!({"kind": "arc", "center": {"u": 10.0, "v": 20.0},
            "radius": 30.0, "start_angle": 0.0, "end_angle": std::f64::consts::PI}));
        builder.entity(&arc, &mut Report::default()).unwrap();
        let curve = builder.curves.first().unwrap();
        assert_eq!(curve["type"], "arc");
        let pos = |i: &Value| builder.positions[usize::try_from(i.as_u64().unwrap()).unwrap()];
        assert_eq!(pos(&curve["c"]), [10.0, 20.0]);
        assert_eq!(pos(&curve["a"]), [40.0, 20.0]);
        let end = pos(&curve["b"]);
        assert!(distance(end, [-20.0, 20.0]) < 1e-9, "{end:?}");
    }

    #[test]
    fn signed_quarter_arcs_keep_their_midpoints_and_source_endpoint_loci() {
        use std::f64::consts::{FRAC_PI_2, TAU};
        let mut builder = Builder::default();
        for (id, start, end) in [
            ("cw", 0.0, -FRAC_PI_2),
            ("ccw", 0.0, FRAC_PI_2),
            ("major", 0.0, -3.0 * FRAC_PI_2),
            ("seam", 7.0, 6.0),
        ] {
            let mut arc = entity(json!({"kind":"arc", "center":{"u":4.0,"v":5.0},
                "radius":3.0,"start_angle":start,"end_angle":end}));
            arc["id"] = json!(id);
            arc["endpoint_refs"] = json!([format!("{id}-start"), format!("{id}-end")]);
            builder.entity(&arc, &mut Report::default()).unwrap();
            let curve = builder.curves.last().unwrap();
            let at = |key: &str| builder.positions[curve[key].as_u64().unwrap() as usize];
            let a = at("a");
            let b = at("b");
            let angle = |p: P2| (p[1] - 5.0).atan2(p[0] - 4.0);
            let sweep = (angle(b) - angle(a)).rem_euclid(TAU);
            assert!((sweep - (end - start).abs()).abs() < 1e-9);
            let mid = angle(a) + sweep / 2.0;
            let source_mid = (start + end) / 2.0;
            assert!(distance([mid.cos(), mid.sin()], [source_mid.cos(), source_mid.sin()]) < 1e-9);
            let Shape::Curve(mapped) = &builder.shapes[id] else {
                panic!("missing curve")
            };
            let source_start = builder.positions[mapped.start.unwrap()];
            let source_end = builder.positions[mapped.end.unwrap()];
            assert!(
                distance(
                    source_start,
                    [4.0 + 3.0 * start.cos(), 5.0 + 3.0 * start.sin()]
                ) < 1e-9
            );
            assert!(distance(source_end, [4.0 + 3.0 * end.cos(), 5.0 + 3.0 * end.sin()]) < 1e-9);
        }
    }

    #[test]
    fn sketch_arc_plane_turns_preserve_signed_sweeps_across_the_seam() {
        let source = entity(json!({"kind":"arc","center":{"u":0.0,"v":0.0},
            "radius":2.0,"start_angle":3.0,"end_angle":4.0}));
        for (turn, sign) in [([0.0, 1.0, -1.0, 0.0], 1.0), ([1.0, 0.0, 0.0, -1.0], -1.0)] {
            let moved = turned(&source, turn).unwrap();
            let geometry = &moved["geometry"];
            let start = geometry["start_angle"].as_f64().unwrap();
            let end = geometry["end_angle"].as_f64().unwrap();
            assert!((end - start - sign).abs() < 1e-9);
            let mid = (start + end) / 2.0;
            let [a, b, c, d] = turn;
            let source_mid: f64 = 3.5;
            assert!((mid.cos() - (a * source_mid.cos() + c * source_mid.sin())).abs() < 1e-9);
            assert!((mid.sin() - (b * source_mid.cos() + d * source_mid.sin())).abs() < 1e-9);
        }
    }

    #[test]
    fn endpoint_records_join_curves_whatever_their_positions() {
        let mut builder = Builder::default();
        let mut first = line([0.0, 0.0], [10.0, 0.0]);
        first["endpoint_refs"] = json!(["s", "m"]);
        let mut second = line([10.0, 0.001], [10.0, 10.0]);
        second["endpoint_refs"] = json!(["m", "e"]);
        let mut report = Report::default();
        builder.entity(&first, &mut report).unwrap();
        builder.entity(&second, &mut report).unwrap();
        assert_eq!(builder.curves[0]["b"], builder.curves[1]["a"]);
    }

    fn nurbs(degree: u64, knots: &[f64], points: &[P2]) -> Value {
        json!({"degree": degree, "knots": knots, "periodic": false,
               "poles": {"kind": "polynomial", "points": points.iter().map(|p| json!({"u": p[0], "v": p[1]})).collect::<Vec<_>>()}})
    }

    #[test]
    fn clamped_splines_map_as_one_uniform_curve_or_exact_pieces() {
        let five = [[0.0, 0.0], [1.0, 1.0], [2.0, 0.0], [3.0, 1.0], [4.0, 0.0]];
        let uniform = nurbs(3, &[0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0], &five);
        assert_eq!(spline(Some(&uniform)).unwrap().degree, 3);
        assert_eq!(spline(Some(&uniform)).unwrap().pieces, vec![five.to_vec()]);
        let bezier = nurbs(2, &[0.0, 0.0, 0.0, 2.0, 2.0, 2.0], &five[..3]);
        assert!(spline(Some(&bezier)).is_ok());
        let knots = [0.0, 0.0, 0.0, 0.0, 0.3, 1.0, 1.0, 1.0, 1.0];
        let uneven = nurbs(3, &knots, &five);
        let whole = spline(Some(&uneven)).unwrap();
        assert_eq!(whole.knots.as_deref(), Some(&knots[..]));
        assert_eq!(whole.pieces, vec![five.to_vec()]);
        let mut builder = Builder::default();
        let source = json!({"id": "s", "geometry": {"kind": "nurbs", "curve": uneven}});
        builder.entity(&source, &mut Report::default()).unwrap();
        assert_eq!(builder.curves.len(), 1);
        assert_eq!(builder.curves[0]["nurbs"], json!({"knots": knots}));
        let Spline { pieces, smooth, .. } = spline_parts(Some(&uneven), true).unwrap();
        assert_eq!(smooth, vec![true]);
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0].last(), pieces[1].first());
        for (i, piece) in pieces.iter().enumerate() {
            let (low, high) = if i == 0 { (0.0, 0.3) } else { (0.3, 1.0) };
            for j in 0..=20 {
                let t = j as f64 / 20.0;
                let actual = evaluate(3, &[0., 0., 0., 0., 1., 1., 1., 1.], piece, t);
                let expected = evaluate(
                    3,
                    &[0., 0., 0., 0., 0.3, 1., 1., 1., 1.],
                    &five,
                    low + (high - low) * t,
                );
                assert!(
                    distance(actual, expected) < 1e-12,
                    "{actual:?} != {expected:?}"
                );
            }
        }
        let mut rational = uniform.clone();
        rational["poles"]["kind"] = json!("rational");
        assert!(spline(Some(&rational)).is_err());
        let wrong_count = nurbs(3, &[0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0], &five);
        assert!(spline(Some(&wrong_count)).is_err());
    }

    #[test]
    fn full_multiplicity_spline_pieces_keep_the_source_poles() {
        let poles: Vec<P2> = (0..10).map(|i| [i as f64, (i % 3) as f64]).collect();
        let curve = nurbs(
            3,
            &[0., 0., 0., 0., 0.2, 0.2, 0.2, 0.7, 0.7, 0.7, 1., 1., 1., 1.],
            &poles,
        );
        let Spline { pieces, smooth, .. } = spline(Some(&curve)).unwrap();
        assert_eq!(smooth, vec![false, false]);
        assert_eq!(
            pieces,
            vec![
                poles[0..4].to_vec(),
                poles[3..7].to_vec(),
                poles[6..10].to_vec()
            ]
        );
        let mut builder = Builder::default();
        let source = json!({"id": "chain", "construction": true, "geometry": {"kind": "nurbs", "curve": curve}});
        builder.entity(&source, &mut Report::default()).unwrap();
        assert_eq!(builder.curves.len(), 3);
        assert!(builder.curves.iter().all(|c| c["construction"] == true));
        for pair in builder.curves.windows(2) {
            assert_eq!(
                pair[0]["pts"].as_array().unwrap().last(),
                pair[1]["pts"].as_array().unwrap().first()
            );
        }
        let Shape::Curve(mapped) = &builder.shapes["chain"] else {
            panic!("missing chain");
        };
        assert_eq!(mapped.ids(), vec!["s1", "s2", "s3"]);
    }

    #[test]
    fn spline_decomposition_bounds_work_and_rejects_unequal_weights() {
        let poles: Vec<P2> = (0..204).map(|i| [i as f64, 0.0]).collect();
        let mut knots = vec![0.; 4];
        knots.extend((1..=200).map(|i| (i as f64 / 201.).powi(2)));
        knots.extend([1.; 4]);
        let curve = nurbs(3, &knots, &poles);
        assert_eq!(spline(Some(&curve)).unwrap().pieces.len(), 1);
        assert!(spline_parts(Some(&curve), true)
            .unwrap_err()
            .contains("200 exact pieces"));
        let mut curve = nurbs(3, &[0., 0., 0., 0., 0.3, 1., 1., 1., 1.], &poles[..5]);
        curve["poles"] = json!({"kind": "rational", "points": poles[..5].iter().enumerate().map(|(i,p)|
            json!({"point": {"u": p[0], "v": p[1]}, "weight": i+1})).collect::<Vec<_>>()});
        assert!(spline(Some(&curve))
            .unwrap_err()
            .contains("weighted splines"));
        for p in curve["poles"]["points"].as_array_mut().unwrap() {
            p["weight"] = json!(2.0);
        }
        assert_eq!(spline_parts(Some(&curve), true).unwrap().pieces.len(), 2);
    }

    // Cox–de Boor basis evaluation, independent of the insertion implementation.
    #[allow(clippy::indexing_slicing)]
    fn evaluate(degree: usize, knots: &[f64], points: &[P2], t: f64) -> P2 {
        let mut basis: Vec<f64> = knots
            .windows(2)
            .map(|pair| {
                if (pair[0] <= t && t < pair[1] && t != knots[points.len()])
                    || (t == knots[points.len()] && pair[0] < t && t <= pair[1])
                {
                    1.0
                } else {
                    0.0
                }
            })
            .collect();
        for p in 1..=degree {
            basis = (0..basis.len() - 1)
                .map(|i| {
                    let a = knots[i + p] - knots[i];
                    let b = knots[i + p + 1] - knots[i + 1];
                    (if a > 0.0 {
                        (t - knots[i]) / a * basis[i]
                    } else {
                        0.0
                    }) + (if b > 0.0 {
                        (knots[i + p + 1] - t) / b * basis[i + 1]
                    } else {
                        0.0
                    })
                })
                .collect();
        }
        points
            .iter()
            .zip(basis)
            .fold([0.0, 0.0], |[x, y], (p, b)| [x + p[0] * b, y + p[1] * b])
    }

    fn periodic_curve(degree: usize) -> (Vec<f64>, Vec<P2>) {
        let count = degree + 3;
        let mut points: Vec<P2> = (0..count)
            .map(|i| {
                let angle = std::f64::consts::TAU * i as f64 / count as f64;
                [10.0 * angle.cos(), 10.0 * angle.sin()]
            })
            .collect();
        points.extend_from_within(..degree);
        let knots = (0..points.len() + degree + 1)
            .map(|i| i as f64 - degree as f64)
            .collect();
        (knots, points)
    }

    #[test]
    fn periodic_clamping_preserves_sampled_positions() {
        for degree in 1..=9 {
            let (knots, points) = periodic_curve(degree);
            let (clamped, poles) = clamp_periodic(degree, knots.clone(), points.clone()).unwrap();
            let start = knots[degree];
            let end = knots[points.len()];
            assert!(clamped[..=degree].iter().all(|k| *k == start));
            assert!(clamped[clamped.len() - degree - 1..]
                .iter()
                .all(|k| *k == end));
            assert!(distance(poles[0], *poles.last().unwrap()) < 1e-12);
            for i in 0..=2000 {
                let t = start + (end - start) * i as f64 / 2000.0;
                let a = evaluate(degree, &knots, &points, t);
                let b = evaluate(degree, &clamped, &poles, t);
                assert!(
                    distance(a, b) < 1e-9,
                    "degree {degree}, t {t}: {a:?} != {b:?}"
                );
            }
            assert!(
                distance(
                    evaluate(degree, &knots, &points, end),
                    *poles.last().unwrap()
                ) < 1e-9
            );
            let mut curve = nurbs(degree as u64, &knots, &points);
            curve["periodic"] = json!(true);
            assert!(spline(Some(&curve)).is_ok());
        }
    }

    #[test]
    fn clamping_handles_repeated_nonuniform_knots_and_clamped_ends() {
        let degree = 3;
        let knots = vec![-2.0, -1.0, 0.0, 0.0, 0.2, 0.2, 0.7, 1.0, 1.0, 2.0, 3.0];
        let points: Vec<P2> = (0..7).map(|i| [i as f64, (i * i % 5) as f64]).collect();
        let (clamped, poles) = clamp_periodic(degree, knots.clone(), points.clone()).unwrap();
        for i in 0..1000 {
            let t = i as f64 / 1000.0;
            assert!(
                distance(
                    evaluate(degree, &knots, &points, t),
                    evaluate(degree, &clamped, &poles, t)
                ) < 1e-9
            );
        }
        let (again, same) = clamp_periodic(degree, clamped.clone(), poles.clone()).unwrap();
        assert_eq!((again, same), (clamped, poles));
        let mut curve = nurbs(degree as u64, &knots, &points);
        curve["periodic"] = json!(true);
        let pieces = spline(Some(&curve)).unwrap().pieces;
        assert_eq!(pieces.len(), 3);
        for (piece, (low, high)) in pieces.iter().zip([(0., 0.2), (0.2, 0.7), (0.7, 1.)]) {
            for i in 0..=20 {
                let t = i as f64 / 20.;
                assert!(
                    distance(
                        evaluate(3, &[0., 0., 0., 0., 1., 1., 1., 1.], piece, t),
                        evaluate(3, &knots, &points, low + (high - low) * t)
                    ) < 1e-12
                );
            }
        }
    }

    #[test]
    fn periodic_spline_refusals_name_the_missing_target_data() {
        let (knots, points) = periodic_curve(3);
        let mut curve = nurbs(3, &knots, &points);
        curve["periodic"] = json!(true);
        curve["poles"] = json!({"kind": "rational", "points": points.iter().enumerate()
            .map(|(i, p)| json!({"point": {"u": p[0], "v": p[1]}, "weight": i + 1})).collect::<Vec<_>>()});
        assert!(spline(Some(&curve))
            .unwrap_err()
            .contains("weighted periodic splines"));
        for point in curve["poles"]["points"].as_array_mut().unwrap() {
            point["weight"] = json!(2.0);
        }
        assert!(spline(Some(&curve)).is_ok());
        assert!(clamp_periodic(3, vec![], vec![]).is_none());
        assert!(clamp_periodic(3, vec![0.0; 11], points.clone()).is_none());
        let mut almost_uniform = nurbs(3, &knots, &points);
        almost_uniform["periodic"] = json!(true);
        almost_uniform["knots"][4] = json!(1.0 + 1e-10);
        assert!(spline(Some(&almost_uniform)).unwrap().pieces.len() > 1);
        let mut decreasing = knots.clone();
        decreasing[4] = -100.0;
        assert!(clamp_periodic(3, decreasing, points.clone()).is_none());
        let mut nonfinite = knots;
        nonfinite[0] = f64::NAN;
        assert!(clamp_periodic(3, nonfinite, points).is_none());
    }

    #[test]
    fn a_periodic_spline_shares_its_seam_point() {
        let (knots, points) = periodic_curve(3);
        let mut curve = nurbs(3, &knots, &points);
        curve["periodic"] = json!(true);
        let mut builder = Builder::default();
        builder
            .entity(
                &entity(json!({"kind": "nurbs", "curve": curve})),
                &mut Report::default(),
            )
            .unwrap();
        let spline = &builder.curves[0];
        assert_eq!(spline["control"], true);
        assert_eq!(spline["degree"], 3);
        let pts = spline["pts"].as_array().unwrap();
        assert_eq!(pts.first(), pts.last());
        assert_eq!(pts.len(), points.len());
    }

    #[test]
    fn a_spline_shares_only_its_ends() {
        let mut builder = Builder::default();
        let mut report = Report::default();
        builder
            .entity(&line([0.0, 0.0], [30.0, 0.0]), &mut report)
            .unwrap();
        let arch = json!({"id": "arch", "construction": false, "geometry": {"kind": "nurbs",
            "curve": nurbs(2, &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                           &[[0.0, 0.0], [15.0, 30.0], [30.0, 0.0]])}});
        builder.entity(&arch, &mut report).unwrap();
        let spline = builder.curves.last().unwrap();
        assert_eq!(spline["type"], "spline");
        assert_eq!(spline["control"], true);
        // The arch's ends are the line's; its middle control point is its own.
        assert_eq!(spline["pts"], json!([1, 3, 2]));
    }

    #[test]
    fn whole_ellipses_map_by_their_major_axis_end() {
        let mut builder = Builder::default();
        let ellipse = entity(json!({"kind": "ellipse", "center": {"u": 5.0, "v": 5.0},
            "major_angle": std::f64::consts::FRAC_PI_2, "major_radius": 4.0, "minor_radius": 2.0}));
        builder.entity(&ellipse, &mut Report::default()).unwrap();
        let curve = builder.curves.first().unwrap();
        assert_eq!(curve["type"], "ellipse");
        assert_eq!(curve["r"], 2.0);
        let m = builder.positions[usize::try_from(curve["m"].as_u64().unwrap()).unwrap()];
        assert!(distance(m, [5.0, 9.0]) < 1e-9, "{m:?}");
    }

    #[test]
    fn retained_construction_and_reference_curves_are_not_losses() {
        for construction in [false, true] {
            let mut builder = Builder::default();
            let mut report = Report::default();
            let reference = json!({"id": "axis", "construction": construction,
                "geometry": {"kind": "reference_line", "origin": {"u": 0.0, "v": 5.0},
                    "direction": {"u": 1.0, "v": 0.0}}});
            builder.entity(&reference, &mut report).unwrap();
            let Shape::Curve(curve) = builder.shapes.get("axis").unwrap() else {
                panic!("reference line must retain a curve carrier");
            };
            assert_eq!(builder.curves[curve.index]["construction"], true);
            assert_eq!(builder.curves[curve.index]["infinite"], true);
            assert!(report.losses().is_empty());
        }
        let mut builder = Builder::default();
        let mut report = Report::default();
        let mut retained = line([0.0, 0.0], [4.0, 0.0]);
        retained["id"] = json!("construction-edge");
        retained["construction"] = json!(true);
        builder.entity(&retained, &mut report).unwrap();
        let Shape::Curve(curve) = builder.shapes.get("construction-edge").unwrap() else {
            panic!("construction line must retain a curve carrier");
        };
        assert_eq!(builder.curves[curve.index]["construction"], true);
        assert!(report.losses().is_empty());
    }

    #[test]
    fn unresolved_curves_still_refuse_profiles_and_report_dropped_construction() {
        for kind in ["external_reference", "native"] {
            let mut builder = Builder::default();
            let mut report = Report::default();
            let mut unresolved = json!({"id": "missing-edge", "construction": false,
                "geometry": {"kind": kind}});
            assert!(builder.entity(&unresolved, &mut report).is_err());
            assert!(builder.curves.is_empty());
            assert!(!builder.shapes.contains_key("missing-edge"));
            unresolved["construction"] = json!(true);
            builder.entity(&unresolved, &mut report).unwrap();
            assert!(builder.curves.is_empty());
            assert!(!builder.shapes.contains_key("missing-edge"));
            assert_eq!(report.losses().len(), 1);
            assert!(report.losses()[0].detail.contains("not carried"));
        }
    }

    #[test]
    fn unsupported_curves_drop_only_as_construction() {
        let ellipse = json!({"kind": "hyperbola", "center": {"u": 0.0, "v": 0.0},
            "major_angle": 0.0, "major_radius": 2.0, "minor_radius": 1.0});
        let mut report = Report::default();
        let mut builder = Builder::default();
        let mut construction = entity(ellipse.clone());
        construction["construction"] = json!(true);
        builder.entity(&construction, &mut report).unwrap();
        assert_eq!(report.losses().len(), 1);
        assert_eq!(
            builder.entity(&entity(ellipse), &mut report).unwrap_err(),
            "an unbounded hyperbola cannot be expressed by SolidCraft's bounded conic"
        );
    }

    fn text(extra: Value) -> Value {
        let mut geometry = json!({"kind": "text", "text": "Hi", "font_family": "Arial",
            "font_weight": 400, "height": 5.0,
            "placement": {"anchor": {"u": 1.0, "v": 2.0}, "rotation": 0.5}});
        for (key, value) in extra.as_object().into_iter().flatten() {
            geometry[key] = value.clone();
        }
        entity(geometry)
    }

    #[test]
    fn sketch_text_becomes_a_text_link_with_its_stated_fields() {
        let mut report = Report::default();
        let mut builder = Builder::default();
        builder
            .entity(
                &text(json!({"font_weight": 750,
                    "horizontal_alignment": {"kind": "center"},
                    "vertical_alignment": {"kind": "middle"}})),
                &mut report,
            )
            .unwrap();
        assert_eq!(
            builder.links,
            vec![json!({"id": "j1", "kind": "text", "source": {
                "type": "text", "text": "Hi", "at": [1.0, 2.0], "height": 5.0, "angle": 0.5,
                "font": "Arial",
                "style": {"bold": true, "align": "center", "vertical_align": "middle"}}})]
        );
        assert!(builder.curves.is_empty());
        assert!(report.losses().is_empty());
    }

    #[test]
    fn sketch_text_width_scaling_and_medium_weight_are_noted_not_refused() {
        let mut report = Report::default();
        let mut builder = Builder::default();
        builder
            .entity(
                &text(json!({"width_factor": 0.8, "font_weight": 500,
                    "vertical_alignment": {"kind": "top"}})),
                &mut report,
            )
            .unwrap();
        assert_eq!(builder.links.len(), 1);
        let notes: Vec<&str> = report.losses().iter().map(|l| l.detail.as_str()).collect();
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("width scaling")));
        assert!(notes.iter().any(|n| n.contains("regular face")));
        assert!(notes.iter().any(|n| n.contains("top or bottom anchoring")));
        assert!(report
            .losses()
            .iter()
            .all(|loss| loss.severity == Severity::Degraded));
        // A width factor of one states nothing the target cannot.
        let mut quiet = Report::default();
        Builder::default()
            .entity(&text(json!({"width_factor": 1.0})), &mut quiet)
            .unwrap();
        assert!(quiet.losses().is_empty());
    }

    #[test]
    fn sketch_text_without_a_placement_is_left_out_with_a_note() {
        let mut geometry = text(json!({}));
        geometry["geometry"]
            .as_object_mut()
            .unwrap()
            .remove("placement");
        let mut report = Report::default();
        let mut builder = Builder::default();
        builder.entity(&geometry, &mut report).unwrap();
        assert!(builder.links.is_empty());
        assert_eq!(report.losses().len(), 1);
        assert!(report.losses()[0].detail.contains("no stored placement"));
    }

    /// The sketch of cadmpeg's synthetic `design_sketch_constraints.f3d`, compared with a
    /// golden copy. Set `UPDATE_GOLDEN=1` to rewrite it after an intended change.
    #[test]
    fn a_decoded_fusion_sketch_matches_its_golden_copy() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let model = dutchman_core::read(
            dutchman_core::Format::FusionArchive,
            &root.join("../dutchman-core/tests/fixtures/design_sketch_constraints.f3d"),
            &mut Report::default(),
        )
        .unwrap();
        let wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap()["model"].clone();
        let mut ctx = Context::testing(&wire);
        ctx.params = super::super::params::map(&model, &mut Report::default()).1;
        let feature = ctx.arena("features").first().unwrap();
        let sketch = map(
            feature,
            super::super::operation(feature),
            &mut ctx,
            &mut Report::default(),
        )
        .unwrap();

        let pretty = serde_json::to_string_pretty(&sketch).unwrap() + "\n";
        let golden = root.join("tests/golden/design_sketch_constraints.sketch.json");
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(&golden, &pretty).unwrap();
        }
        assert_eq!(pretty, std::fs::read_to_string(&golden).unwrap());
    }
    #[test]
    fn a_chain_of_weighted_quadratics_keeps_every_piece() {
        let pole =
            |u: f64, v: f64, weight: f64| json!({"point": {"u": u, "v": v}, "weight": weight});
        let half = std::f64::consts::FRAC_1_SQRT_2;
        // Half an ellipse in two quarters.
        let row = |knots: [f64; 8]| {
            let mut row = entity(
                json!({"kind": "nurbs", "curve": {"degree": 2, "periodic": false,
                "knots": knots, "poles": {"kind": "rational", "points": [pole(6.0, 0.0, 1.0),
                    pole(6.0, 2.0, half), pole(0.0, 2.0, 1.0), pole(-6.0, 2.0, half),
                    pole(-6.0, 0.0, 1.0)]}}}),
            );
            row["id"] = json!("half");
            row
        };
        let mut builder = Builder::default();
        let whole = row([0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 2.0]);
        builder.entity(&whole, &mut Report::default()).unwrap();
        let Some(Shape::Curve(curve)) = builder.shapes.get("half") else {
            panic!("the chain is one curve")
        };
        assert_eq!((curve.kind, curve.ids().len()), ("compound_conic", 2));
        let [first, last] = curve.pieces.as_slice() else {
            panic!("a piece per quadratic")
        };
        assert_eq!(
            (curve.start, first.end, curve.end),
            (first.start, last.start, last.end)
        );
        for conic in &builder.curves {
            assert_eq!(conic["type"], "conic");
            assert!((conic["rho"].as_f64().unwrap() - half / (1.0 + half)).abs() < 1e-12);
        }
        // Single inner knots make it one smooth spline with weights, which has no such pieces.
        let smooth = row([0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 3.0, 3.0]);
        assert!(builder.entity(&smooth, &mut Report::default()).is_err());
    }

    #[test]
    fn long_elliptical_arcs_keep_every_exact_piece_for_profile_selection() {
        let mut builder = Builder::default();
        let mut arc = entity(json!({"kind":"ellipse","center":{"u":0.0,"v":0.0},
            "major_angle":0.0,"major_radius":6.0,"minor_radius":2.0,"bounds":[0.0,4.0]}));
        arc["id"] = json!("oval-arc");
        builder.entity(&arc, &mut Report::default()).unwrap();
        let Shape::Curve(curve) = builder.shapes.get("oval-arc").unwrap() else {
            return;
        };
        assert_eq!(curve.kind, "compound_conic");
        assert_eq!(curve.ids().len(), 4);
        assert_eq!(curve.pieces.len(), 4);
        assert_eq!(curve.start, curve.pieces.first().unwrap().start);
        assert_eq!(curve.end, curve.pieces.last().unwrap().end);
        assert!(curve
            .ids()
            .iter()
            .all(|id| builder.curves.iter().any(|c| c["id"] == *id)));
    }
}
