//! Extrudes whose profile sketch the source no longer has.
//!
//! Fusion keeps the result of every feature even when the sketch it was made from was deleted
//! afterwards: the profile selection then names no sketch and the decoded profile stays native.
//! The recorded bodies still show the profile of a straight extrude with blind ends. Its extent
//! is one-sided (it starts on its profile plane), symmetric (its length is the total, half
//! each way) or two-sided (a length each way, or both ends on one side of the plane). All three
//! sweep one slab; the plane the profile lies in is found from the slab, as far from its near
//! end as the extent puts it. Where the extent allows two planes (a two-sided one with unequal
//! sides) a plane in which the body before the feature has a face is taken, and otherwise the
//! way along the canonical axis; the solid is the same.
//!
//! A new body is a straight prism:
//!
//! - Exactly two planar faces face away from each other, the blind length apart; every other
//!   face is a plane parallel to the extrude axis or a cylinder around that axis.
//! - The two caps have the same boundary, one translated by the length along the axis, and
//!   that boundary is the profile. Both caps give the same solid.
//!
//! A join or a cut is read from the faces the body after it has and the body before it does
//! not. They share one extrude axis, and the rim of their walls in the plane where the
//! extrude ends is the profile. The start is the plane where the body before it has a face,
//! or lies the blind length behind the one new end face.
//!
//! A cut that runs through the material shows neither its start nor, where it runs out of the
//! side of the body, all of its profile: both lay in the air. Its walls still show everything
//! it removed. The profile is then closed along the side it runs out of, and the extrude starts
//! at the first wall rim from which it reaches the last one without meeting other material.
//! That gives the recorded body, though the deleted sketch may have been larger in the air.
//!
//! A cut or join can also leave no face of its own: its walls were the body's already, or it
//! ran into a void. What it removed or added is then bounded by faces that are gone from the
//! body before it and by the new rims of faces it reshaped. The rims of the walls among them
//! that lie in the slab are the profile when they close into loops (`from_changes`), tried
//! only when the faces the feature adds do not give it, and read for each axis that every
//! changed face fits; a profile is taken when exactly one axis and one slab close it.
//!
//! Every profile edge is a straight line or a circular arc or circle, and the loops close.
//! One arc alone is completed to its circle: the rest of it lay inside material.
//!
//! None of this is taken on trust. [`volume`] measures the recorded body, and the writer keeps
//! the feature only when SolidCraft's replay up to it gives that body
//! (`SolidCraftWriter::confirm_recovered`). Where the volume cannot be read from the record,
//! SolidCraft measures the recorded body itself; without either the feature is refused there.

use dutchman_core::design_history::profile_curves::{self, ProfileCurves};
use serde_json::{json, Value};

use super::sketch::{cross, dot, synthesized, unit, v3, Mapped, V3};
use super::Context;
use crate::memo::{Key, Memo};
use crate::verify::joined::{Surface, Used};

/// What the refusals say first.
const WHY: &str = "its profile is native because the source sketch is gone, and the recorded result body does not prove it";

/// What `Context::measured` says of a profile recovered this way.
pub(crate) const KIND: &str = "profile recovered from the recorded result body";

const NEAR: f64 = crate::tolerances::FACE_POSITION_MM;
const ANGLE: f64 = crate::tolerances::FACE_DIRECTION;
const TAU: f64 = std::f64::consts::TAU;
const ROWS: usize = 20_000;

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// One kind of rows of the body, by id.
fn rows<'a>(
    topology: &'a Value,
    kind: &str,
) -> Result<std::collections::HashMap<&'a str, &'a Value>, String> {
    let list = topology
        .get(kind)
        .and_then(Value::as_array)
        .filter(|list| list.len() <= ROWS)
        .ok_or("its recorded result body is malformed or too large")?;
    Ok(list
        .iter()
        .filter_map(|row| Some((row.get("id")?.as_str()?, row)))
        .collect())
}

/// A face as the profile search sees it.
struct Face<'a> {
    row: &'a Value,
    /// Its surface as recorded.
    recorded: &'a Value,
    /// Outward unit normal and a point of the plane, when planar.
    plane: Option<(V3, V3)>,
    /// Axis, when a cylinder.
    cylinder: Option<V3>,
    /// A point of the cylinder's axis, and its radius. For a sphere or a torus, the center
    /// and radius of a ball around the whole surface.
    round: Option<(V3, f64)>,
    /// A cone: no line meets it outside the box of its boundary.
    conical: bool,
    /// The direction a free curve was swept along to make it.
    swept: Option<V3>,
}

/// A ball around a whole sphere or torus: its center and radius.
fn ball(surface: &Value) -> Option<(V3, f64)> {
    let number = |key: &str| surface.get(key).and_then(Value::as_f64);
    let radius = match surface.get("kind")?.as_str()? {
        "sphere" => number("radius")?.abs(),
        "torus" => number("major_radius")?.abs() + number("minor_radius")?.abs(),
        _ => return None,
    };
    Some((v3(surface.get("center"))?, radius))
}

impl Face<'_> {
    /// Whether both faces lie on one surface with their material on the same side: what is
    /// left of a face that a feature split keeps its surface under a new identity.
    fn continues(&self, other: &Face) -> bool {
        let reversed = |row: &Value| row.get("sense").and_then(Value::as_str) == Some("reversed");
        match (self.plane, other.plane, self.cylinder, other.cylinder) {
            (Some((n, o)), Some((m, p)), _, _) => {
                norm(sub(n, m)) <= ANGLE && dot(sub(o, p), n).abs() <= NEAR
            }
            (_, _, Some(a), Some(b)) => {
                let (Some((o, r)), Some((p, s))) = (self.round, other.round) else {
                    return false;
                };
                let off = sub(o, p);
                norm(cross(a, b)) <= ANGLE
                    && (r - s).abs() <= NEAR
                    && norm(sub(off, scale(b, dot(off, b)))) <= NEAR
                    && reversed(self.row) == reversed(other.row)
            }
            (None, None, None, None) => {
                self.recorded == other.recorded && reversed(self.row) == reversed(other.row)
            }
            _ => false,
        }
    }

    /// Whether the face lies within the box of its boundary.
    fn ruled(&self) -> bool {
        self.plane.is_some() || self.cylinder.is_some() || self.swept.is_some() || self.conical
    }

    /// Its surface, when a plane or a cylinder.
    fn surface(&self) -> Option<Surface> {
        if let Some((normal, point)) = self.plane {
            return Some(Surface::Plane { normal, point });
        }
        let (axis, (origin, radius)) = self.cylinder.zip(self.round)?;
        Some(Surface::Cylinder {
            axis,
            origin,
            radius,
        })
    }

    /// Whether the face runs along `axis`: a plane square to it, a cylinder around it or a
    /// free curve swept along it.
    fn parallel_to(&self, axis: V3) -> bool {
        match (self.plane, self.cylinder.or(self.swept)) {
            (Some((normal, _)), _) => dot(normal, axis).abs() <= ANGLE,
            (_, Some(along)) => norm(cross(along, axis)) <= ANGLE,
            _ => false,
        }
    }
}

/// Whether `axis` is the one of the two directions along its line that has its first
/// significant component positive.
fn canonical(axis: V3) -> bool {
    axis.iter()
        .find(|c| c.abs() > ANGLE)
        .is_none_or(|c| *c > 0.0)
}

/// The slab an extrude sweeps, along the way its first side travels from the profile plane.
#[derive(Clone, Copy, Debug)]
struct Span {
    /// How far the slab reaches, end to end.
    total: f64,
    /// How far the profile plane lies from the slab's near end, in the first side's travel
    /// direction. Zero for a one-sided extrude, half the length for a symmetric one; the
    /// plane lies outside the slab, behind its near end, when both ends of a two-sided extrude
    /// are on one side of it.
    before: f64,
}

impl Span {
    /// Whether the extrude starts on its profile plane, so the body decides which way it ran.
    fn on_plane(self) -> bool {
        self.before.abs() <= NEAR
    }

    /// Whether the plane lies in the middle, so that running either way gives one extrude.
    fn centered(self) -> bool {
        (self.before - self.total / 2.0).abs() <= NEAR
    }
}

/// The span of a straight extrude: one-sided, symmetric (its length is the total distance) or
/// two-sided. A side ends at a length, or at a plane or a plane face square to the travel. The
/// extrude starts in the profile plane or in a plane square to the travel, whose distance from
/// the profile plane moves the whole span.
fn span(feature: &Value, definition: &Value, ctx: &Context) -> Result<Span, String> {
    const NOT_YET: &str = "recovering a deleted sketch's profile from the result body is not supported yet for an extrude that is not blind or up to a plane square to it, straight and from a plane parallel to its profile";
    let start = start_height(feature, definition, ctx).ok_or(NOT_YET)?;
    // A side's length; a draft on it is no straight prism.
    let side = |at: &str| -> Option<f64> {
        let side = definition.pointer(at)?;
        let straight = side
            .get("draft")
            .and_then(Value::as_f64)
            .is_none_or(|draft| draft == 0.0);
        let termination = side.get("termination")?;
        let length = match termination.get("kind").and_then(Value::as_str) {
            Some("blind") => termination.get("length").and_then(Value::as_f64),
            _ => distance_to_end(feature, definition, termination, ctx)
                .map(|end| {
                    if at == "/extent/second" {
                        start - end
                    } else {
                        end - start
                    }
                })
                .filter(|length| *length > NEAR),
        };
        length.filter(|length| straight && length.is_finite())
    };
    let kind = definition.pointer("/extent/kind").and_then(Value::as_str);
    let span = match kind {
        Some("one_sided") => side("/extent/side")
            .filter(|length| *length > 0.0)
            .map(|total| Span { total, before: 0.0 }),
        Some("symmetric") => side("/extent/side")
            .filter(|length| *length > 0.0)
            .map(|total| Span {
                total,
                before: total / 2.0,
            }),
        Some("two_sided") => match (side("/extent/first"), side("/extent/second")) {
            (Some(first), Some(second)) if first > 0.0 && second >= 0.0 => Some(Span {
                total: first + second,
                before: second,
            }),
            // A negative second length puts both ends on the first side's side of the plane.
            (Some(first), Some(second)) if first > 0.0 && second < 0.0 => {
                let (near, far) = (first.min(-second), first.max(-second));
                (far - near > NEAR).then_some(Span {
                    total: far - near,
                    before: -near,
                })
            }
            _ => None,
        },
        _ => None,
    };
    span.map(|span| Span {
        before: span.before - start,
        ..span
    })
    .ok_or_else(|| NOT_YET.to_owned())
}

/// The direction of the first side of an extrude along its profile normal.
fn travel(definition: &Value, normal: V3) -> Option<V3> {
    match definition
        .pointer("/direction/kind")
        .and_then(Value::as_str)
    {
        None | Some("profile_normal") => Some(normal),
        Some("reversed_profile_normal") => Some(scale(normal, -1.0)),
        Some(_) => None,
    }
}

/// How far the start of an extrude lies from its profile plane, along the travel of its first
/// side. `None` where the start is no plane square to the travel, or none that is placed.
fn start_height(feature: &Value, definition: &Value, ctx: &Context) -> Option<f64> {
    let start = definition.get("start").unwrap_or(&Value::Null);
    let as_end = match start.get("kind").and_then(Value::as_str) {
        None | Some("profile_plane") => return Some(0.0),
        // Measured along the profile normal, whatever the travel.
        Some("offset_profile_plane") => {
            let offset = start.get("offset")?.as_f64()?;
            let normal = [0.0, 0.0, 1.0];
            return Some(offset * dot(normal, travel(definition, normal)?));
        }
        Some("from_plane") => "to_plane",
        Some("from_face") => "to_face",
        Some(_) => return None,
    };
    let mut end = start.clone();
    *end.get_mut("kind")? = json!(as_end);
    distance_to_end(feature, definition, &end, ctx)
}

/// A point of `plane` where it is square to `normal`.
fn parallel_plane(plane: &Value, normal: V3) -> Option<V3> {
    let across = unit(v3(plane.get("normal"))?)?;
    (norm(cross(across, normal)) <= ANGLE)
        .then(|| v3(plane.get("origin")))
        .flatten()
}

/// How far the plane or plane face that `termination` names lies from the profile plane, along
/// the travel of the first side. `None` unless it is square to the travel.
fn distance_to_end(
    feature: &Value,
    definition: &Value,
    termination: &Value,
    ctx: &Context,
) -> Option<f64> {
    let (normal, origin) = drawn_in(feature, definition, ctx)?;
    let travel = travel(definition, normal)?;
    let end = match termination.get("kind").and_then(Value::as_str)? {
        "to_face" => super::faces::square_end(ctx, feature, termination.get("face"), normal)?,
        "to_shape" => super::faces::square_end(ctx, feature, termination.get("target"), normal)?,
        "to_plane" => parallel_plane(termination.get("plane")?, normal)?,
        _ => return None,
    };
    let offset = termination
        .get("offset")
        .filter(|offset| !offset.is_null())
        .map_or(Some(0.0), Value::as_f64)?;
    Some(dot(sub(end, origin), travel) + offset)
}

/// Whether cadmpeg stored a result body of `feature`, the one thing a recovery needs first.
pub(super) fn has_body(feature: &Value, ctx: &Context) -> bool {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return false;
    };
    ctx.arena("history_bodies")
        .iter()
        .any(|body| body.get("produced_by").and_then(Value::as_str) == Some(id))
}

/// How many profiles the recorded bodies of `feature` fit when more than one does: each is a
/// feature with a `recovered_choice` that [`map`] reads, for the replay to measure. Zero when the
/// profile is determined or cannot be read.
pub(super) fn choices(feature: &Value, definition: &Value, ctx: &Context) -> usize {
    let mut trial = ctx.clone();
    let _ = map(feature, definition, &mut trial);
    if trial.recovered_among > 1 {
        trial.recovered_among
    } else {
        0
    }
}

/// The bodies the source recorded for `feature`: after it, or `consumed` by it.
fn bodies<'a>(feature: &Value, ctx: &Context<'a>, id: &str, consumed: bool) -> Vec<&'a Value> {
    let mut found = super::recovered_pool::bodies(ctx, id, consumed);
    if let Some(piece) = feature
        .get(super::new_piece::RECOVER)
        .and_then(Value::as_u64)
    {
        found.retain(|body| super::recovered_pool::slot(body) == Some(piece));
    }
    found
}

/// Several recorded bodies as one, or `None` when there is none.
fn one_body(several: Vec<&Value>) -> Result<Option<std::borrow::Cow<'_, Value>>, String> {
    match several.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(std::borrow::Cow::Borrowed(*one))),
        several => super::recovered_pool::merged(several, WHY)
            .map(|body| Some(std::borrow::Cow::Owned(body))),
    }
}

/// The material a cut or join of `feature` started from.
fn material_before<'a>(
    feature: &Value,
    ctx: &Context<'a>,
    id: &str,
    op: &str,
) -> Result<std::borrow::Cow<'a, Value>, String> {
    let copied = super::new_piece::copied(feature, ctx)
        .or_else(|| super::new_piece::handed_on(feature, ctx));
    let recorded = copied.as_ref().map_or_else(
        || bodies(feature, ctx, id, true),
        |copied| vec![copied.body],
    );
    let before_body = match copied {
        // The slot was empty before: the material before is the body that was copied into
        // it, or that the join took in.
        Some(copied) => std::borrow::Cow::Borrowed(copied.body),
        None => one_body(bodies(feature, ctx, id, true))?.ok_or(
            "its profile sketch is gone and cadmpeg stored no body before the feature to recover it from",
        )?,
    };
    // The bodies the source says a join merged into its target were material before it.
    let consumed = super::infer::consumed_slots(feature);
    if op == "join" && !consumed.is_empty() {
        let others = siblings(ctx, &recorded, &consumed);
        if !others.is_empty() {
            let mut all: Vec<&Value> = vec![&*before_body];
            all.extend(others);
            return Ok(std::borrow::Cow::Owned(super::recovered_pool::merged(
                &all, WHY,
            )?));
        }
    }
    Ok(before_body)
}

/// For each of `points`, on the plane of a sketch with `normal`, whether the cut or join
/// `feature` took or added the material over it: the recorded bodies before and after differ
/// there along the extrude's whole reach. Refused when a point shows neither, as where the
/// bodies differ along part of the reach only.
pub(super) fn changed_over(
    feature: &Value,
    definition: &Value,
    ctx: &Context,
    normal: V3,
    points: &[V3],
) -> Result<Vec<bool>, String> {
    let (op, new) = match definition.get("op").and_then(Value::as_str) {
        Some(op @ ("join" | "cut")) => (op, false),
        // A new body is a join to nothing.
        Some("new_body") => ("join", true),
        _ => return Err("only a cut, a join or a new body takes a region".to_owned()),
    };
    let axis = match definition
        .pointer("/direction/kind")
        .and_then(Value::as_str)
    {
        None | Some("profile_normal") => normal,
        Some("reversed_profile_normal") => scale(normal, -1.0),
        Some(_) => return Err("an extrude in a direction of its own".to_owned()),
    };
    let span = span(feature, definition, ctx)?;
    let slab = (-span.before, span.total - span.before);
    let id = feature
        .get("id")
        .and_then(Value::as_str)
        .ok_or("it has no identity")?;
    let result = one_body(bodies(feature, ctx, id, false))?.ok_or("it has no result body")?;
    let now = Tables::new(&result, WHY)?;
    let faces = now.faces(WHY)?;
    let edges: Vec<Vec<Edge>> = faces
        .iter()
        .map(|face| now.boundary(face.row))
        .collect::<Result<_, _>>()?;
    let after = classify::Solid {
        faces: &faces,
        edges: &edges,
    };
    if new {
        let nothing = classify::Solid {
            faces: &[],
            edges: &[],
        };
        return classify::changed(points, axis, slab, op, nothing, after);
    }
    let before_body = material_before(feature, ctx, id, op)?;
    let then = Tables::new(&before_body, WHY)?;
    let before_faces = then.faces(WHY)?;
    let before_edges: Vec<Vec<Edge>> = before_faces
        .iter()
        .map(|face| then.boundary(face.row))
        .collect::<Result<_, _>>()?;
    classify::changed(
        points,
        axis,
        slab,
        op,
        classify::Solid {
            faces: &before_faces,
            edges: &before_edges,
        },
        after,
    )
}

/// Maps the profile of `feature` from its recorded result body: the sketch written for it,
/// left in `ctx`, its key in `ctx.sketches` and the selection of all its loops.
pub(super) fn map(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<(String, Value), String> {
    if definition.get("solid").and_then(Value::as_bool) == Some(false) {
        return Err(
            "recovering a deleted sketch's profile from the result body is not supported yet for a sheet extrude"
                .to_owned(),
        );
    }
    let op = match definition.get("op").and_then(Value::as_str) {
        Some(op @ ("new_body" | "join" | "cut")) => op,
        _ => {
            return Err(
                "recovering a deleted sketch's profile from the result body is not supported yet for an intersect extrude"
                    .to_owned(),
            )
        }
    };
    let reversed = match definition
        .pointer("/direction/kind")
        .and_then(Value::as_str)
    {
        None | Some("profile_normal") => false,
        Some("reversed_profile_normal") => true,
        Some(_) => {
            return Err(
                "recovering a deleted sketch's profile from the result body is not supported yet for an extrude in a direction of its own"
                    .to_owned(),
            )
        }
    };
    let span = span(feature, definition, ctx)?;
    let length = span.total;
    let id = feature
        .get("id")
        .and_then(Value::as_str)
        .ok_or("it has no identity")?;
    let pool = |consumed: bool| bodies(feature, ctx, id, consumed);
    let find = |consumed: bool| one_body(pool(consumed));
    let stated = ctx
        .source
        .zip(feature.get("native_ref").and_then(Value::as_str))
        .and_then(|(source, record)| profile_curves::of(&source.ir, record));
    let result = find(false)?
        .ok_or("its profile sketch is gone and cadmpeg stored no result body of the feature to recover it from")?;
    let tables = Tables::new(&result, WHY)?;
    let faces = tables.faces(WHY)?;
    // Where the profile lies, which way the extrude travels, and the cap whose boundary it is.
    let assumed = std::cell::Cell::new(false);
    let mut touching = false;
    let (boundary_cap, plane_origin, travel, shift) = if op == "new_body" {
        // Outlines apart from each other give one body each, all with the same two end planes.
        let mut ends: Option<(Vec<Edge>, V3, V3)> = None;
        let drawn = drawn_in(feature, definition, ctx);
        for body in pool(false) {
            let tables = Tables::new(body, WHY)?;
            let travel = ends.as_ref().map(|(.., travel)| *travel);
            let (outline, origin, travel) =
                end_face(&tables, span, length, travel, drawn, &assumed)?;
            match &mut ends {
                None => ends = Some((outline, origin, travel)),
                Some((outlines, first, _)) => {
                    if dot(sub(origin, *first), travel).abs() > NEAR {
                        return Err(format!(
                            "{WHY}: the recorded bodies do not start from one plane"
                        ));
                    }
                    outlines.extend(outline);
                }
            }
        }
        let (from, origin, travel) = ends.ok_or(WHY)?;
        // The profile plane is `before` from the cap the extrude starts from.
        (
            from,
            add(origin, scale(travel, span.before)),
            travel,
            [0.0; 3],
        )
    } else {
        let before_body = material_before(feature, ctx, id, op)?;
        ctx.recovered_among = 0;
        ctx.redrawn = None;
        let before = Tables::new(&before_body, WHY)?;
        let before_faces = before.faces(WHY)?;
        let given = Given {
            op,
            span,
            tables: &tables,
            faces: &faces,
            before: &before,
            before_faces: &before_faces,
            assumed: &assumed,
            // The change sorts loops out by a margin that has no room for an error bound, so
            // a body read with one is taken as unread here.
            change: volume(&before_body)
                .zip(volume(&result))
                .filter(|(before, after)| before.bound == 0.0 && after.bound == 0.0)
                .map(|(before, after)| (after.volume - before.volume).abs()),
        };
        let key = Key::new()
            .with(op.as_bytes())
            .number(span.total)
            .number(span.before)
            .json(result.as_ref())
            .and_then(|key| key.json(before_body.as_ref()));
        let (read, chosen) = READINGS.get(key, || (read(&given), assumed.get()));
        assumed.set(chosen);
        let read = read?;
        match read {
            Ok(found) => {
                ctx.recovered_among = 1;
                found
            }
            Err((first, (mut candidates, mut redrawn))) => {
                if let Some(known) = stated.as_ref().and_then(|stated| {
                    ctx.recovered_outlines
                        .values()
                        .find(|k| k.curves == *stated)
                }) {
                    known_first(&given, known, &mut candidates, &mut redrawn);
                }
                ctx.recovered_among = candidates.len();
                // Every candidate is one the faces fit; the replay's comparison with the
                // source tells them apart, so a feature offered without a choice is refused.
                let index = match (candidates.len(), feature.get("recovered_choice").and_then(Value::as_u64)) {
                    (1, _) => 0,
                    (_, Some(choice)) => usize::try_from(choice).unwrap_or(usize::MAX),
                    (_, None) if redrawn.iter().filter(|how| how.is_none()).count() == 1 => 0,
                    (many, None) => {
                        return Err(format!(
                            "{first}; read from the faces it changed instead, {many} profiles fit them, and only the replay's comparison with the source can tell them apart"
                        ))
                    }
                };
                let candidate = candidates
                    .get(index)
                    .ok_or("it has no such profile candidate")?;
                // Outlines that touch at points are each closed, though more than two edges
                // then end at those points.
                touching = even_ends(&candidate.3);
                ctx.redrawn = redrawn.get(index).copied().flatten();
                place(&given, candidate)?
            }
        }
    };
    // One circular arc alone is the visible part of a circle whose rest lay inside material
    // that was already there; the circle is the one profile that rest could be, and the
    // replay's comparison with the source decides whether it rebuilds the recorded body.
    let boundary_cap = match boundary_cap.as_slice() {
        [Edge::Arc {
            center,
            radius,
            axis,
            from,
            ..
        }] if op != "new_body" => vec![Edge::Circle {
            center: *center,
            radius: *radius,
            start: *from,
            axis: *axis,
        }],
        _ => boundary_cap,
    };
    if !(closed(&boundary_cap) || touching && even_ends(&boundary_cap)) {
        return Err(format!(
            "{WHY}: the boundary found in the recorded body does not close into loops; part of the profile lay inside material that was already there"
        ));
    }
    let normal = if reversed {
        scale(travel, -1.0)
    } else {
        travel
    };
    let helper = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
        .into_iter()
        .min_by(|p, q| dot(*p, normal).abs().total_cmp(&dot(*q, normal).abs()))
        .ok_or(WHY)?;
    let x = unit(cross(helper, normal)).ok_or(WHY)?;
    let y = unit(cross(normal, x)).ok_or(WHY)?;
    let at = |p: V3| {
        let d = sub(add(p, shift), plane_origin);
        json!({"u": dot(d, x), "v": dot(d, y)})
    };
    let mut entities = Vec::new();
    for (k, edge) in boundary_cap.iter().enumerate() {
        let geometry = match edge {
            Edge::Line { start, end } => {
                json!({"kind": "line", "start": at(*start), "end": at(*end)})
            }
            Edge::Circle { center, radius, .. } => {
                json!({"kind": "circle", "center": at(*center), "radius": radius})
            }
            Edge::Arc {
                center,
                radius,
                axis,
                from,
                to,
                sweep,
            } => {
                let angle = |p: V3| {
                    let d = sub(add(p, shift), add(*center, shift));
                    dot(d, y).atan2(dot(d, x))
                };
                // Counter-clockwise about the curve's axis runs from `from` to `to`;
                // seen from this sketch's side that is the same way only when the axes agree.
                let start = if dot(*axis, normal) > 0.0 {
                    angle(*from)
                } else {
                    angle(*to)
                };
                json!({
                    "kind": "arc",
                    "center": at(*center),
                    "radius": radius,
                    "start_angle": start,
                    "end_angle": start + sweep,
                })
            }
            Edge::Ellipse {
                center,
                major,
                minor,
                axis,
                start,
                sweep,
                ..
            } => {
                if norm(cross(*axis, normal)) > ANGLE {
                    return Err(format!(
                        "{WHY}: an elliptical edge of the profile does not lie in its plane"
                    ));
                }
                elliptical_entity(
                    at(*center),
                    [dot(*major, x), dot(*major, y)],
                    norm(*minor),
                    (*start, *sweep),
                    dot(*axis, normal) > 0.0,
                )
            }
            Edge::Free(curve) => {
                if curve.height(normal).is_none() {
                    return Err(format!(
                        "{WHY}: a free edge of the profile does not lie in its plane"
                    ));
                }
                curve.entity(at)
            }
        };
        entities.push(json!({
            "id": format!("recovered-edge-{k}"),
            "construction": false,
            "geometry": geometry,
        }));
    }
    let entities = super::solved::seat(entities, (plane_origin, x, y), ctx.solved.values());
    if let Some(curves) = stated {
        let edges = boundary_cap
            .iter()
            .map(|edge| {
                let off = dot(sub(plane_origin, add(edge.ends().0, shift)), normal);
                edge.clone().moved(add(shift, scale(normal, off)))
            })
            .collect();
        let outline = Outline {
            curves,
            edges,
            plane: (normal, plane_origin),
        };
        ctx.recovered_outlines.insert(id.to_owned(), outline);
    }
    let key = format!("recovered-profile:{id}");
    let sketch_id = ctx.id();
    let (sketch, mapped) = synthesized(
        sketch_id,
        &format!("Recovered Sketch{sketch_id}"),
        (plane_origin, x, y),
        &entities,
    )?;
    let selection = nested_selection(&entities, &mapped)?;
    ctx.sketches.insert(key.clone(), mapped);
    ctx.extra.push(sketch);
    ctx.measured = Some(KIND);
    ctx.assumed = assumed.get();
    Ok((key, selection))
}

/// The plane, by its normal and a point, of the sketch that the profile of `feature` still
/// names although its region can't be read there. `None` when it names none, or several that
/// don't lie in one plane.
fn drawn_in(feature: &Value, definition: &Value, ctx: &Context) -> Option<(V3, V3)> {
    let id = feature.get("id")?;
    let picks = ctx
        .design
        .get("features")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.get("id") == Some(id))
        .filter_map(|row| {
            row.pointer("/definition/operation/value/profile/picks/value")?
                .as_array()
        })
        .flatten()
        .filter_map(|pick| {
            let value = pick.pointer("/target/value")?;
            let within = value
                .get("within")
                .filter(|within| within.get("kind").and_then(Value::as_str) == Some("sketch"));
            match within {
                Some(within) => within.get("value"),
                None => value.get("sketch"),
            }
        });
    let mapped = definition
        .get("profile")
        .and_then(|profile| super::profile::planar(profile).pointer("/value/sketch"));
    let mut planes = picks
        .chain(mapped)
        .filter_map(Value::as_str)
        .filter_map(|sketch| ctx.sketches.get(sketch))
        .map(|sketch| (sketch.normal, sketch.origin));
    let (normal, origin) = planes.next()?;
    planes
        .all(|plane| lies_in(plane, normal, origin))
        .then_some((normal, origin))
}

/// Whether the plane through `at` across `normal` is `plane`.
fn lies_in(plane: (V3, V3), normal: V3, at: V3) -> bool {
    norm(cross(plane.0, normal)) <= ANGLE && dot(sub(at, plane.1), plane.0).abs() <= NEAR
}

/// The end face the extrude of a recorded body starts from: its boundary, a point on it, and the
/// direction the extrude travels, which is `travel` where another body of the extrude gave it.
/// `drawn` is the plane its profile was drawn in, where the source still names it.
fn end_face(
    tables: &Tables,
    span: Span,
    length: f64,
    travel: Option<V3>,
    drawn: Option<(V3, V3)>,
    assumed: &std::cell::Cell<bool>,
) -> Result<(Vec<Edge>, V3, V3), String> {
    let faces = tables.faces(WHY)?;
    // The two end caps: opposite outward normals, the extrude length apart.
    let mut caps = Vec::new();
    for (i, a) in faces.iter().enumerate() {
        for b in faces.iter().skip(i.saturating_add(1)) {
            let (Some((na, oa)), Some((nb, ob))) = (a.plane, b.plane) else {
                continue;
            };
            if norm(add(na, nb)) <= ANGLE && (dot(sub(ob, oa), na).abs() - length).abs() <= NEAR {
                caps.push((a, b, na));
            }
        }
    }
    let [(a, b, na)] = caps.as_slice() else {
        return Err(format!(
            "{WHY}: {} pairs of opposite planar faces lie the extrude length apart, not one",
            caps.len()
        ));
    };
    for face in &faces {
        if !face.parallel_to(*na)
            && !std::ptr::eq(face.row, a.row)
            && !std::ptr::eq(face.row, b.row)
        {
            return Err(format!(
                "{WHY}: a face of the recorded body is not parallel to the extrude axis"
            ));
        }
    }
    // Either cap can be the one the extrude starts from, with the same solid; where the
    // plane lies between them then tells the two apart only for an uncentered extrude,
    // which starts from the cap its travel along the axis is canonical from.
    // The plane of its sketch tells them apart when only one of the two profile planes is it.
    let starts = |cap: &Face| {
        let (out, at) = cap.plane?;
        let plane = add(at, scale(out, -span.before));
        Some(lies_in(drawn?, out, plane))
    };
    let known = match (starts(a), starts(b)) {
        (Some(true), Some(false)) => Some(false),
        (Some(false), Some(true)) => Some(true),
        _ => None,
    };
    assumed.set(known.is_none() && !span.centered() && !span.on_plane());
    let turned = match (travel, known) {
        (Some(travel), _) => dot(*na, travel) > 0.0,
        (None, Some(turned)) => turned,
        (None, None) => !span.centered() && !span.on_plane() && !canonical(scale(*na, -1.0)),
    };
    let (a, b) = if turned { (b, a) } else { (a, b) };
    let na = a.plane.map(|(normal, _)| normal).ok_or(WHY)?;
    let travel = scale(na, -1.0);
    let origin = a.plane.map(|(_, origin)| origin).ok_or(WHY)?;
    let (from, to) = (tables.boundary(a.row)?, tables.boundary(b.row)?);
    if !congruent(&from, &to, scale(travel, length)) {
        return Err(format!(
            "{WHY}: the two end faces do not have the same boundary"
        ));
    }
    Ok((from, origin, travel))
}

/// A face as the record states it: its surface, side and vertex positions, rounded.
fn face_print(tables: &Tables, face: &Face) -> Option<String> {
    fn round(value: &Value, out: &mut String) {
        match value {
            Value::Number(number) => {
                let number = number.as_f64().unwrap_or(f64::NAN);
                // Adding zero turns a negative zero into zero.
                out.push_str(&format!("{:.6},", (number * 1e6).round() / 1e6 + 0.0));
            }
            Value::Array(items) => items.iter().for_each(|item| round(item, out)),
            Value::Object(fields) => fields.iter().for_each(|(key, item)| {
                out.push_str(key);
                round(item, out);
            }),
            other => out.push_str(&other.to_string()),
        }
    }
    let surface = face.row.get("surface")?.as_str()?;
    let mut print = face
        .row
        .get("sense")
        .map(Value::to_string)
        .unwrap_or_default();
    round(
        tables.surfaces.get(surface)?.pointer("/geometry/value")?,
        &mut print,
    );
    let mut points = Vec::new();
    for id in face.row.pointer("/loops/loops")?.as_array()? {
        let coedges = tables
            .loops
            .get(id.as_str()?)?
            .pointer("/boundary/coedges")?;
        for coedge in coedges.as_array()? {
            let edge = tables
                .coedges
                .get(coedge.as_str()?)?
                .get("edge")?
                .as_str()?;
            let ends = tables.edges.get(edge)?.get("ends")?;
            for end in ["start", "end"] {
                let vertex = tables.vertices.get(ends.get(end)?.as_str()?)?;
                let point = tables.points.get(vertex.get("point")?.as_str()?)?;
                let mut at = String::new();
                round(point.get("position")?, &mut at);
                points.push(at);
            }
        }
    }
    points.sort();
    Some(format!("{print}|{}", points.join(";")))
}

/// Whether `after` is `body` with material added: more than half of the faces of `body` are in
/// `after` unchanged, and every other one is a flat face whose plane `after` still has, on the
/// same side. False when a face of either cannot be read.
pub(super) fn grown_from(body: &Value, after: &Value) -> bool {
    let read = || {
        let (old, new) = (Tables::new(body, "").ok()?, Tables::new(after, "").ok()?);
        let (old_faces, new_faces) = (old.faces("").ok()?, new.faces("").ok()?);
        let mut left = std::collections::BTreeMap::<String, usize>::new();
        for face in &new_faces {
            let held = left.entry(face_print(&new, face)?).or_default();
            *held = held.saturating_add(1);
        }
        let mut same = 0usize;
        for face in &old_faces {
            match left.get_mut(&face_print(&old, face)?) {
                Some(held) if *held > 0 => {
                    *held = held.saturating_sub(1);
                    same = same.saturating_add(1);
                }
                _ => {
                    if face.plane.is_none() || !new_faces.iter().any(|other| face.continues(other))
                    {
                        return None;
                    }
                }
            }
        }
        Some(same.saturating_mul(2) > old_faces.len())
    };
    let grew = volume(body)
        .zip(volume(after))
        .is_some_and(|(body, after)| after.volume > body.volume + body.bound + after.bound);
    grew && read() == Some(true)
}

/// The profile on a cap of the body, or why it is not there and the profiles that fit the faces
/// the feature changed.
type Reading = Result<(Vec<Edge>, V3, V3, V3), (String, (Vec<Candidate>, Vec<Option<Redrawn>>))>;

/// What [`read`] found for the operation, the span and the two recorded bodies, and whether a
/// side was assumed. That is all it reads: `change` comes from the bodies too.
static READINGS: Memo<(Result<Reading, String>, bool)> = Memo::new();

fn read(given: &Given<'_, '_>) -> Result<Reading, String> {
    // Walls that take nothing from the body are those of what a cut left standing: the
    // profile then surrounds them, which only the faces it changed show.
    Ok(match attached(given) {
        Ok(found) if removes_nothing(given, &found) => match from_changes(given) {
            Ok(changes) => Err((
                "the walls the feature made are those of what it left standing".to_owned(),
                changes,
            )),
            Err(_) => Ok(found),
        },
        Ok(found) => Ok(found),
        Err(first) => match from_changes(given) {
            Ok(changes) => Err((first, changes)),
            Err(second) => {
                return Err(format!(
                    "{first}; read from the faces it changed instead: {second}"
                ))
            }
        },
    })
}

/// What attaching an extrude to the body before it needs from both bodies.
#[derive(Clone, Copy)]
struct Given<'a, 'b> {
    op: &'a str,
    span: Span,
    tables: &'a Tables<'b>,
    faces: &'a [Face<'b>],
    before: &'a Tables<'b>,
    before_faces: &'a [Face<'b>],
    /// Set when the plane or side of a two-sided extrude was chosen, not proven.
    assumed: &'a std::cell::Cell<bool>,
    /// How much volume the feature added or took, read from the two recorded bodies.
    change: Option<f64>,
}

/// Which regions of the recovered sketch the extrude takes. Where loops lie inside others,
/// each loop inside an odd number of them is a hole: taking everything would fill the holes.
fn nested_selection(entities: &[Value], mapped: &Mapped) -> Result<Value, String> {
    let ends: Vec<Option<[[f64; 2]; 2]>> = entities
        .iter()
        .map(|entity| {
            let geometry = entity.get("geometry")?;
            let at = |key: &str| {
                let point = geometry.get(key)?;
                Some([point.get("u")?.as_f64()?, point.get("v")?.as_f64()?])
            };
            match geometry.get("kind")?.as_str()? {
                "line" => Some([at("start")?, at("end")?]),
                "arc" => {
                    let [u, v] = at("center")?;
                    let radius = geometry.get("radius")?.as_f64()?;
                    let end = |key: &str| {
                        let angle = geometry.get(key)?.as_f64()?;
                        Some([u + radius * angle.cos(), v + radius * angle.sin()])
                    };
                    Some([end("start_angle")?, end("end_angle")?])
                }
                "nurbs" => {
                    let poles = geometry.pointer("/curve/poles/points")?.as_array()?;
                    let at =
                        |pole: &Value| Some([pole.get("u")?.as_f64()?, pole.get("v")?.as_f64()?]);
                    Some([at(poles.first()?)?, at(poles.last()?)?])
                }
                _ => None,
            }
        })
        .collect();
    let meet = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) <= 1e-6;
    let id = |index: usize| {
        entities
            .get(index)
            .and_then(|entity| entity.get("id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let mut used = vec![false; entities.len()];
    // Each loop's entities in order around it, with whether it runs each one backwards.
    let mut loops: Vec<Vec<(usize, bool)>> = Vec::new();
    for first in 0..entities.len() {
        if used.get(first) != Some(&false) {
            continue;
        }
        let mut members = vec![(first, false)];
        if let Some(slot) = used.get_mut(first) {
            *slot = true;
        }
        if let Some(&Some([start, mut at])) = ends.get(first) {
            while !meet(at, start) {
                let next = ends.iter().enumerate().find_map(|(index, ends)| {
                    let [a, b] = (*ends)?;
                    let free = used.get(index) == Some(&false);
                    (free && (meet(at, a) || meet(at, b))).then(|| {
                        let backwards = !meet(at, a);
                        (index, backwards, if backwards { a } else { b })
                    })
                });
                let Some((index, backwards, other)) = next else {
                    break;
                };
                if let Some(slot) = used.get_mut(index) {
                    *slot = true;
                }
                members.push((index, backwards));
                at = other;
            }
        }
        loops.push(members);
    }
    let row = json!({"profiles": loops
        .iter()
        .map(|members| members
            .iter()
            .map(|&(index, backwards)| json!({"entity": id(index), "reversed": backwards}))
            .collect::<Vec<_>>())
        .collect::<Vec<_>>()});
    let wanted: Vec<usize> = (0..loops.len()).collect();
    let refs: Vec<&Value> = entities.iter().collect();
    // Loops that touch have no nesting tree. Those last in the list are then regions of
    // their own beside the tree of the others: an outline touching another at points is
    // written after it.
    let nested = (1..=wanted.len()).rev().find_map(|count| {
        let nesting = super::crossing::nesting(&row, &refs, wanted.get(..count)?)?;
        Some((nesting, wanted.get(count..)?.to_vec()))
    });
    let Some((nesting, apart)) = nested else {
        // A hole drilled up to a side of its region touches it. Taking everything would fill
        // it. The side is split where they touch, and SolidCraft names such a region by one
        // loop that runs along the outline and round the hole.
        if holds_touching(entities, &ends, &loops) {
            let ids = loops
                .iter()
                .flatten()
                .map(|&(member, _)| id(member).to_owned())
                .collect();
            let ring = mapped.boundaries(vec![ids])?.pop().unwrap_or_default();
            return Ok(json!({"type": "curves", "loops": [ring]}));
        }
        return Ok(json!({"type": "all"}));
    };
    let ring = |index: usize| -> Result<Vec<String>, String> {
        let members = loops
            .get(index)
            .ok_or("its recovered profile lost a loop")?;
        let ids = members
            .iter()
            .map(|&(member, _)| id(member).to_owned())
            .collect();
        let curves = mapped.boundaries(vec![ids])?.pop().unwrap_or_default();
        Ok(super::profile::canonical_loop(curves, mapped))
    };
    // Where an arc leaves a line a hair off tangent, SolidCraft does not take the region by
    // its whole boundaries; it does by the curves of its outer loop, its holes following.
    if grazes(entities) || !apart.is_empty() {
        let outers = nesting
            .iter()
            .map(|(outer, _)| *outer)
            .chain(apart.iter().copied());
        let loops = outers.map(&ring).collect::<Result<Vec<_>, _>>()?;
        return Ok(json!({"type": "curves", "loops": loops}));
    }
    let mut whole = Vec::with_capacity(nesting.len());
    for (outer, holes) in nesting {
        let holes = holes.into_iter().map(ring).collect::<Result<Vec<_>, _>>()?;
        whole.push(json!({"outer": ring(outer)?, "holes": holes}));
    }
    super::profile::sorted_whole(json!({"type": "whole_boundaries", "profiles": whole}))
}

/// Whether the first loop is a polygon of lines and arcs and every other a whole circle with
/// its centre inside it, as holes are inside the outline of their region.
fn holds_touching(
    entities: &[Value],
    ends: &[Option<[[f64; 2]; 2]>],
    loops: &[Vec<(usize, bool)>],
) -> bool {
    let Some((outer, holes)) = loops.split_first() else {
        return false;
    };
    let corners: Option<Vec<[f64; 2]>> = outer
        .iter()
        .map(|&(member, backwards)| {
            let [a, b] = (*ends.get(member)?)?;
            Some(if backwards { b } else { a })
        })
        .collect();
    let Some(corners) = corners.filter(|corners| corners.len() > 2) else {
        return false;
    };
    let inside = |[u, v]: [f64; 2]| {
        let next = corners.iter().cycle().skip(1);
        let crossings = corners
            .iter()
            .zip(next)
            .filter(|&(a, b)| {
                (a[1] > v) != (b[1] > v) && u < a[0] + (v - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
            })
            .count();
        crossings % 2 == 1
    };
    !holes.is_empty()
        && holes.iter().all(|hole| {
            let &[(member, _)] = hole.as_slice() else {
                return false;
            };
            let Some(geometry) = entities.get(member).and_then(|e| e.get("geometry")) else {
                return false;
            };
            let at = |key: &str| geometry.pointer(key).and_then(Value::as_f64);
            geometry.get("kind").and_then(Value::as_str) == Some("circle")
                && at("/center/u")
                    .zip(at("/center/v"))
                    .is_some_and(|(u, v)| inside([u, v]))
        })
}

/// Whether a line and an arc of `entities` meet at a point they both end at, running nearly
/// but not exactly the same way there.
fn grazes(entities: &[Value]) -> bool {
    const EXACT: f64 = 1e-6;
    const NEARLY: f64 = 2e-3;
    let at = |point: Option<&Value>| Some([point?.get("u")?.as_f64()?, point?.get("v")?.as_f64()?]);
    let mut lines: Vec<([f64; 2], [f64; 2])> = Vec::new();
    // Each end of an arc with the direction of the circle there.
    let mut ends: Vec<([f64; 2], [f64; 2])> = Vec::new();
    for geometry in entities.iter().filter_map(|entity| entity.get("geometry")) {
        match geometry.get("kind").and_then(Value::as_str) {
            Some("line") => lines.extend(at(geometry.get("start")).zip(at(geometry.get("end")))),
            Some("arc") => {
                let (Some([u, v]), Some(radius)) = (
                    at(geometry.get("center")),
                    geometry.get("radius").and_then(Value::as_f64),
                ) else {
                    continue;
                };
                for angle in ["start_angle", "end_angle"]
                    .iter()
                    .filter_map(|key| geometry.get(*key)?.as_f64())
                {
                    let (sin, cos) = angle.sin_cos();
                    ends.push(([u + radius * cos, v + radius * sin], [-sin, cos]));
                }
            }
            _ => {}
        }
    }
    lines.iter().any(|&(a, b)| {
        let (x, y) = (b[0] - a[0], b[1] - a[1]);
        let length = x.hypot(y);
        ends.iter().any(|&(point, way)| {
            let meets = [a, b]
                .iter()
                .any(|end| (end[0] - point[0]).hypot(end[1] - point[1]) <= EXACT);
            let sine = (x * way[1] - y * way[0]).abs() / length;
            meets && sine > EXACT && sine < NEARLY
        })
    })
}

/// The other bodies recorded in the state `bodies` were taken from, each once: a join can merge
/// several of them into the one body it leaves.
fn siblings<'a>(ctx: &Context<'a>, bodies: &[&Value], slots: &[&str]) -> Vec<&'a Value> {
    let state = bodies
        .first()
        .and_then(|body| body.pointer("/state/identifier"));
    let key = |body: &Value| super::recovered_pool::slot(body).map(|slot| slot.to_string());
    let mut seen: Vec<Option<String>> = bodies.iter().map(|body| key(body)).collect();
    let mut found = Vec::new();
    if state.is_none() {
        return found;
    }
    for other in ctx.arena("history_bodies") {
        if other.pointer("/state/identifier") != state {
            continue;
        }
        let id = key(other);
        if id.as_deref().is_none_or(|id| !slots.contains(&id)) || seen.contains(&id) {
            continue;
        }
        seen.push(id);
        found.push(other);
    }
    found
}

/// The profile of a join or cut from the faces the feature adds to the body before it.
fn attached(given: &Given<'_, '_>) -> Result<(Vec<Edge>, V3, V3, V3), String> {
    let Given {
        op,
        span,
        tables,
        faces,
        before,
        before_faces,
        assumed,
        ..
    } = *given;
    let length = span.total;
    let held = before.face_slots();
    let added: Vec<&Face> = faces
        .iter()
        .filter(|face| slot(face.row).is_none_or(|slot| !held.contains(&slot)))
        // What a cut leaves of a face it splits is no wall of the cut.
        .filter(|face| op != "cut" || !before_faces.iter().any(|old| face.continues(old)))
        .collect();
    // The axis: the one direction every added face runs along (a wall) or is square to
    // (a face the end of the feature leaves in a plane).
    let mut axes: Vec<V3> = Vec::new();
    for face in &added {
        if let Some(axis) = face.cylinder {
            axes.push(axis);
        }
    }
    let planes: Vec<V3> = added
        .iter()
        .filter_map(|face| face.plane.map(|(normal, _)| normal))
        .collect();
    for (i, p) in planes.iter().enumerate() {
        for q in planes.iter().skip(i.saturating_add(1)) {
            if let Some(axis) = unit(cross(*p, *q)) {
                axes.push(axis);
            }
        }
    }
    let fits_axis = |axis: V3| {
        added.iter().all(|face| {
            face.parallel_to(axis)
                || face
                    .plane
                    .is_some_and(|(normal, _)| norm(cross(normal, axis)) <= ANGLE)
        })
    };
    let mut found: Vec<V3> = Vec::new();
    for axis in axes {
        let axis = if axis
            .iter()
            .find(|c| c.abs() > ANGLE)
            .is_some_and(|c| *c < 0.0)
        {
            scale(axis, -1.0)
        } else {
            axis
        };
        if fits_axis(axis) && !found.iter().any(|known| norm(sub(*known, axis)) <= ANGLE) {
            found.push(axis);
        }
    }
    let [axis] = found.as_slice() else {
        return Err(format!(
            "{WHY}: the {} faces the feature adds do not share exactly one extrude axis",
            added.len()
        ));
    };
    let axis = *axis;
    // The rims of the walls: their edges that are not along the axis, which lie in the
    // two planes the extrude spans.
    let mut rims: Vec<(f64, Edge)> = Vec::new();
    let mut walls = 0usize;
    for face in added.iter().filter(|face| face.parallel_to(axis)) {
        walls += 1;
        for edge in tables.boundary(face.row)? {
            let height = match &edge {
                Edge::Line { start, end } => {
                    if norm(cross(sub(*end, *start), axis)) <= ANGLE * norm(sub(*end, *start)) {
                        // Along the axis: a side of the prism, no longer than it.
                        if dot(sub(*end, *start), axis).abs() > length + NEAR {
                            return Err(format!(
                                "{WHY}: a wall edge along the axis is longer than the extrude"
                            ));
                        }
                        continue;
                    }
                    let (h, k) = (dot(*start, axis), dot(*end, axis));
                    if (h - k).abs() > NEAR {
                        return Err(format!("{WHY}: a wall edge slants across the axis"));
                    }
                    h
                }
                Edge::Circle {
                    center, axis: a, ..
                }
                | Edge::Arc {
                    center, axis: a, ..
                } => {
                    if norm(cross(*a, axis)) > ANGLE {
                        return Err(format!("{WHY}: a wall edge is a circle about another axis"));
                    }
                    dot(*center, axis)
                }
                Edge::Ellipse {
                    center, axis: a, ..
                } => {
                    if norm(cross(*a, axis)) > ANGLE {
                        return Err(format!(
                            "{WHY}: a wall edge is an ellipse about another axis"
                        ));
                    }
                    dot(*center, axis)
                }
                Edge::Free(curve) => curve.height(axis).ok_or_else(|| {
                    format!("{WHY}: a free wall edge does not lie square to the axis")
                })?,
            };
            if !rims
                .iter()
                .any(|(h, known)| (h - height).abs() <= NEAR && same_edge(known, &edge))
            {
                rims.push((height, edge));
            }
        }
    }
    if walls == 0 {
        return Err(format!("{WHY}: the feature adds no wall along its axis"));
    }
    let mut heights: Vec<f64> = Vec::new();
    for (h, _) in &rims {
        if !heights.iter().any(|known| (known - h).abs() <= NEAR) {
            heights.push(*h);
        }
    }
    heights.sort_by(f64::total_cmp);
    let spanning = match heights.as_slice() {
        [low, high] if (high - low - length).abs() <= NEAR => Some((*low, *high)),
        _ => None,
    };
    let through = match heights.as_slice() {
        [low, .., high]
            if op == "cut"
                && spanning.is_none()
                && high - low < length
                && !added.iter().any(|face| !face.parallel_to(axis)) =>
        {
            Some((*low, *high))
        }
        _ => None,
    };
    let (start, end) = if let Some((low, high)) = through {
        // Both ends of the cut lay in the air. It has to pass every rim of its walls and
        // must not reach other material, which the recorded body would show cut too.
        let profile: Vec<V3> = rims.iter().flat_map(|(_, edge)| edge.extremes()).collect();
        let clear = |from: f64, to: f64| !tables.reaches(faces, &profile, axis, from, to);
        if clear(low - (length - (high - low)), low) || !clear(high, low + length) {
            (high, high - length)
        } else {
            (low, low + length)
        }
    } else if let Some((low, high)) = spanning {
        // The plane the extrude starts from has a face of the body before it that looks
        // into the extrude for a join (the new material stands on it) and away from it
        // for a cut (the extrude digs into its material); the other plane has none.
        let starts_at = |at: f64, other: f64| {
            before_faces.iter().any(|face| {
                face.plane.is_some_and(|(normal, origin)| {
                    norm(cross(normal, axis)) <= ANGLE
                        && (dot(origin, axis) - at).abs() <= NEAR
                        && {
                            let toward = dot(normal, axis) * (other - at) > 0.0;
                            toward == (op == "join")
                        }
                })
            })
        };
        match (starts_at(low, high), starts_at(high, low)) {
            // A symmetric or two-sided extrude does not start at an end of its slab.
            _ if !span.on_plane() => (low, high),
            (true, false) => (low, high),
            (false, true) => (high, low),
            // A cut as long as the material is thick, with no floor: it removes the same
            // from either side.
            (true, true) if op == "cut" && added.iter().all(|face| face.parallel_to(axis)) => {
                (high, low)
            }
            _ => {
                return Err(format!(
                    "{WHY}: the body before the feature does not show which of the two planes the extrude starts from"
                ))
            }
        }
    } else {
        // The extrude began inside material that was already there, so its walls do not
        // span its length. Its one new end face still says where it ended and which way
        // it travelled: a join's end face looks along the travel, a cut's floor back.
        let ends: Vec<(V3, V3)> = added
            .iter()
            .filter_map(|face| face.plane)
            .filter(|(normal, _)| norm(cross(*normal, axis)) <= ANGLE)
            .collect();
        let [(outward, point)] = ends.as_slice() else {
            return Err(format!(
                "{WHY}: the walls' rims lie in {} planes, not the two the extrude spans, and the feature adds {} end faces, not one",
                heights.len(),
                ends.len()
            ));
        };
        let end = dot(*point, axis);
        if !heights.iter().any(|h| (h - end).abs() <= NEAR) {
            return Err(format!("{WHY}: the end face is not on a rim of the walls"));
        }
        let along = if op == "join" {
            *outward
        } else {
            scale(*outward, -1.0)
        };
        let start = end - length * dot(along, axis).signum();
        (start, end)
    };
    // Which end the first side of a symmetric or two-sided extrude runs from.
    let (first, last) = orient(span, before_faces, axis, start, end, assumed);
    let sign = if last > first { 1.0 } else { -1.0 };
    let travel = scale(axis, sign);
    let mut rim: Vec<Edge> = Vec::new();
    for (h, edge) in rims {
        if through.is_some() {
            // Every rim of every wall, seen along the axis.
            let edge = edge.moved(scale(axis, end - h));
            if !rim.iter().any(|known| same_edge(known, &edge)) {
                rim.push(edge);
            }
        } else if (h - end).abs() <= NEAR {
            rim.push(edge);
        }
    }
    if op == "cut" && rim.len() > 1 && !closed(&rim) {
        let sides: Vec<(V3, V3)> = before_faces
            .iter()
            .filter(|face| face.parallel_to(axis))
            .filter_map(|face| face.plane)
            .collect();
        rim.extend(closing(&rim, &sides, axis).ok_or_else(|| {
            format!("{WHY}: the cut runs out of the body where its profile cannot be closed along one flat side")
        })?);
    }
    let corner = rim
        .first()
        .map(|edge| edge.ends().0)
        .ok_or("it has no profile edge")?;
    // The rim lies in the plane at `end`; the profile plane is `before` from the near end.
    let plane = first + sign * span.before;
    Ok((rim, add(corner, scale(axis, plane - end)), travel, [0.0; 3]))
}

/// The ends of a slab between `start` and `end` in the order the first side of the extrude
/// runs from one to the other. A one-sided extrude starts at its profile plane, which the
/// callers have found; a centered one is the same either way. Otherwise the same slab is
/// swept from a plane nearer to either end, and a plane in which the body before the feature
/// has a face is where a sketch was drawn. With no such evidence the way along the canonical
/// axis is taken, which rebuilds the same body.
fn orient(
    span: Span,
    before_faces: &[Face],
    axis: V3,
    start: f64,
    end: f64,
    assumed: &std::cell::Cell<bool>,
) -> (f64, f64) {
    if span.on_plane() || span.centered() {
        return (start, end);
    }
    let (low, high) = (start.min(end), start.max(end));
    let on_face = |plane: f64| {
        before_faces.iter().any(|face| {
            face.plane.is_some_and(|(normal, origin)| {
                norm(cross(normal, axis)) <= ANGLE && (dot(origin, axis) - plane).abs() <= NEAR
            })
        })
    };
    match (on_face(high - span.before), on_face(low + span.before)) {
        (true, false) => (high, low),
        (false, true) => (low, high),
        _ => {
            assumed.set(true);
            (low, high)
        }
    }
}

/// Whether `others` hold a face on the surface of `face` with the same boundary.
fn twin(face: &Face, edges: &[Edge], others: &[Face], other_edges: &[Vec<Edge>]) -> bool {
    others
        .iter()
        .zip(other_edges)
        .any(|(other, theirs)| face.continues(other) && same_boundary(edges, theirs))
}

/// Whether `others` hold `face` itself, with the same boundary. A face of a kind that is not
/// compared by its surface is the same where the source records the very same surface for it.
fn stays(face: &Face, edges: &[Edge], others: &[Face], other_edges: &[Vec<Edge>]) -> bool {
    let compared = face.plane.is_some() || face.cylinder.is_some();
    twin(face, edges, others, other_edges)
        || !compared
            && others.iter().zip(other_edges).any(|(other, theirs)| {
                let sense = |face: &Face| face.row.get("sense").cloned();
                face.recorded == other.recorded
                    && sense(face) == sense(other)
                    && same_boundary(edges, theirs)
            })
}

/// Whether the bodies cadmpeg recorded before and after `feature` hold the same faces with
/// the same boundaries: the feature changed nothing of the body, and no profile can be read
/// from it, nor is any needed to rebuild it. A face other than a plane or a cylinder is not
/// compared, so a body holding one is never taken for unchanged.
pub(super) fn leaves_body_unchanged(feature: &Value, definition: &Value, ctx: &Context) -> bool {
    // Only for the extrudes whose profile this module would otherwise have to recover.
    let native = definition
        .get("profile")
        .map(super::profile::planar)
        .and_then(|profile| profile.get("kind"))
        .and_then(Value::as_str)
        == Some("native");
    let solid = definition.get("solid").and_then(Value::as_bool) != Some(false);
    let Some(id) = feature
        .get("id")
        .and_then(Value::as_str)
        .filter(|_| native && solid)
    else {
        return false;
    };
    // The decoder may deliver the bodies of one slot only: a feature that affects several
    // bodies could have changed one it did not record, so only one affected body counts.
    let one_slot = feature
        .pointer("/source_properties/affected_bodies")
        .and_then(Value::as_str)
        .is_some_and(|slots| {
            let slots: Vec<&str> = slots.split(',').map(str::trim).collect();
            slots.len() == 1 && slots.iter().all(|slot| slot.parse::<u64>().is_ok())
        });
    if !one_slot {
        return false;
    }
    let bodies = ctx.arena("history_bodies");
    let named = |key: &str| {
        let mut found = bodies
            .iter()
            .filter(|body| body.get(key).and_then(Value::as_str) == Some(id));
        let one = found.next();
        one.filter(|_| found.next().is_none())
    };
    let (Some(after), Some(before)) = (named("produced_by"), named("consumed_by")) else {
        return false;
    };
    same_faces(before, after)
}

/// Whether two recorded bodies hold the same faces with the same boundaries. A body with a face
/// other than a plane or a cylinder is never taken for the same.
pub(super) fn same_faces(before: &Value, after: &Value) -> bool {
    /// The faces of a body and the boundary of each.
    fn read(body: &Value) -> Option<(Vec<Face<'_>>, Vec<Vec<Edge>>)> {
        let tables = Tables::new(body, "").ok()?;
        let faces = tables.faces("").ok()?;
        let edges: Vec<Vec<Edge>> = faces
            .iter()
            .map(|face| tables.boundary(face.row))
            .collect::<Result<_, _>>()
            .ok()?;
        Some((faces, edges))
    }
    let (Some((after_faces, after_edges)), Some((before_faces, before_edges))) =
        (read(after), read(before))
    else {
        return false;
    };
    !after_faces.is_empty()
        && after_faces.len() == before_faces.len()
        && after_faces
            .iter()
            .zip(&after_edges)
            .all(|(face, edges)| twin(face, edges, &before_faces, &before_edges))
        && before_faces
            .iter()
            .zip(&before_edges)
            .all(|(face, edges)| twin(face, edges, &after_faces, &after_edges))
}

/// Where a face a feature changed came from.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    /// Not in the body before it, and not any face of it.
    Added,
    /// In the body before it with another boundary.
    Reshaped,
    /// In the body before it and no longer in the body after.
    Gone,
}

/// Whether two boundaries hold the same edges.
fn same_boundary(a: &[Edge], b: &[Edge]) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|edge| b.iter().any(|other| same_edge(edge, other)))
        && b.iter()
            .all(|edge| a.iter().any(|other| same_edge(edge, other)))
}

/// The sketch entity of an elliptical edge whose major half axis is `major` in the sketch.
/// Seen from a side its axis points away from, it turns clockwise: the parameters are those
/// of the mirrored ellipse.
fn elliptical_entity(
    center: Value,
    major: [f64; 2],
    minor: f64,
    (start, sweep): (f64, f64),
    with_axis: bool,
) -> Value {
    let [u, v] = major;
    let first = if with_axis { start } else { -(start + sweep) };
    let bounds = if (sweep - TAU).abs() <= 1e-9 {
        Value::Null
    } else {
        json!([first, first + sweep])
    };
    json!({
        "kind": "ellipse",
        "center": center,
        "major_angle": v.atan2(u),
        "major_radius": u.hypot(v),
        "minor_radius": minor,
        "bounds": bounds,
    })
}

/// The height of a rim edge along `axis`: `None` for an edge along it, an error for an edge
/// that is neither along it nor square to it.
fn rim_height(edge: &Edge, axis: V3) -> Result<Option<f64>, String> {
    match edge {
        Edge::Line { start, end } => {
            if norm(cross(sub(*end, *start), axis)) <= ANGLE * norm(sub(*end, *start)) {
                return Ok(None);
            }
            let (h, k) = (dot(*start, axis), dot(*end, axis));
            if (h - k).abs() > NEAR {
                return Err("a wall edge slants across the axis".to_owned());
            }
            Ok(Some(h))
        }
        Edge::Circle {
            center, axis: a, ..
        }
        | Edge::Arc {
            center, axis: a, ..
        } => {
            if norm(cross(*a, axis)) <= ANGLE {
                Ok(Some(dot(*center, axis)))
            } else if dot(*a, axis).abs() <= ANGLE {
                // A circle in a plane along the axis is no rim, as a line along it is none.
                Ok(None)
            } else {
                Err("a wall edge is a circle about a slanted axis".to_owned())
            }
        }
        Edge::Ellipse {
            center, axis: a, ..
        } => {
            if norm(cross(*a, axis)) <= ANGLE {
                Ok(Some(dot(*center, axis)))
            } else if dot(*a, axis).abs() <= ANGLE {
                Ok(None)
            } else {
                Err("a wall edge is an ellipse about a slanted axis".to_owned())
            }
        }
        Edge::Free(curve) => curve
            .height(axis)
            .map(Some)
            .ok_or_else(|| "a free wall edge does not lie square to the axis".to_owned()),
    }
}

/// The profile of a cut or join from every face the feature changed, for a feature the faces
/// it adds do not explain: a cut or join whose walls the body before it already had, or that
/// ran into a void and left no face of its own. What it removed or added is bounded by faces
/// that are gone from the body before it (the feature consumed them) and by the new edges of
/// faces it reshaped.
///
/// The faces that changed fix the extrude axis. The rims of the walls among them, seen along
/// it and within the slab the extrude sweeps, are the profile when they close into loops. The
/// slab lies from the new end face the feature adds, or from a face of the body before it
/// that the feature consumed (the extrude starts where it dug in), by the extrude length.
fn from_changes(given: &Given<'_, '_>) -> Result<(Vec<Candidate>, Vec<Option<Redrawn>>), String> {
    let Given {
        op,
        span,
        tables,
        faces,
        before,
        before_faces,
        change,
        ..
    } = *given;
    let length = span.total;
    let own = |why: &str| format!("{WHY}: {why}");
    // Boundaries of every face of both bodies.
    // One that is not read is left without edges: it only matters on a face that changed.
    let after_edges: Vec<Vec<Edge>> = faces
        .iter()
        .map(|face| tables.boundary(face.row).unwrap_or_default())
        .collect();
    let before_edges: Vec<Vec<Edge>> = before_faces
        .iter()
        .map(|face| before.boundary(face.row).unwrap_or_default())
        .collect();
    let held = before.face_slots();
    let kept = tables.face_slots();
    let mut changed: Vec<(&Face, &[Edge], Change)> = Vec::new();
    for (face, edges) in faces.iter().zip(&after_edges) {
        if stays(face, edges, before_faces, &before_edges) {
            continue;
        }
        let known = slot(face.row).is_some_and(|slot| held.contains(&slot));
        changed.push((
            face,
            edges.as_slice(),
            if known {
                Change::Reshaped
            } else {
                Change::Added
            },
        ));
    }
    for (face, edges) in before_faces.iter().zip(&before_edges) {
        let known = slot(face.row).is_some_and(|slot| kept.contains(&slot));
        if !known && !stays(face, edges, faces, &after_edges) {
            changed.push((face, edges.as_slice(), Change::Gone));
        }
    }
    if changed.is_empty() {
        return Err(own("the feature changes no face of the body, so its recorded bodies show nothing of its profile"));
    }
    if let Some((face, ..)) = changed.iter().find(|(_, edges, _)| edges.is_empty()) {
        tables.boundary(face.row).and(before.boundary(face.row))?;
    }
    // What is left of a face that was there may have any surface: it is a round the feature
    // passes, or one it took away. Only what the feature made is a wall or an end of it.
    if changed.iter().any(|(face, _, change)| {
        *change == Change::Added
            && face.plane.is_none()
            && face.cylinder.is_none()
            && face.swept.is_none()
            && !before_faces.iter().any(|old| face.continues(old))
    }) {
        return Err(own(
            "a face the feature makes is neither a plane nor a cylinder nor swept straight",
        ));
    }
    // The axes every changed face runs along or is square to.
    let mut axes: Vec<V3> = Vec::new();
    for (face, ..) in &changed {
        axes.extend(face.cylinder.or(face.swept));
    }
    let normals: Vec<V3> = changed
        .iter()
        .filter_map(|(face, ..)| face.plane.map(|(normal, _)| normal))
        .collect();
    for (i, p) in normals.iter().enumerate() {
        for q in normals.iter().skip(i.saturating_add(1)) {
            if let Some(axis) = unit(cross(*p, *q)) {
                axes.push(axis);
            }
        }
    }
    // A feature may also run along the normal of one of the walls it changed, or along a
    // coordinate axis of the body, when no pair of its walls fixes the axis.
    axes.extend(normals.iter().copied());
    axes.extend([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    let mut fitting: Vec<V3> = Vec::new();
    for axis in axes {
        let axis = if canonical(axis) {
            axis
        } else {
            scale(axis, -1.0)
        };
        // Only a face the feature made has to run along the axis or lie square to it. One it
        // reshaped is bounded wherever the feature passes, and one that is gone was filled
        // or taken away, whatever its surface is. What is left of a face the feature split is
        // no face it made either, though the pieces have slots of their own.
        let fits = changed
            .iter()
            .filter(|(.., change)| *change == Change::Added)
            .all(|(face, ..)| {
                before_faces.iter().any(|old| face.continues(old))
                    || face.parallel_to(axis)
                    || face
                        .plane
                        .is_some_and(|(normal, _)| norm(cross(normal, axis)) <= ANGLE)
            });
        if fits && !fitting.iter().any(|known| norm(sub(*known, axis)) <= ANGLE) {
            fitting.push(axis);
        }
    }
    if fitting.is_empty() {
        return Err(own(&format!(
            "the {} faces the feature changes share no extrude axis",
            changed.len()
        )));
    }
    let pool: Vec<&Edge> = before_edges.iter().flatten().collect();
    let left: Vec<&Edge> = after_edges.iter().flatten().collect();
    let mut found: Vec<(V3, f64, f64, Vec<Edge>)> = Vec::new();
    // The outlines of the faces the feature left at an end of a slab.
    let mut capped: Vec<Candidate> = Vec::new();
    // Other readings of a cut that sweep the same solid, offered after the profiles as read.
    let mut wider: Vec<Candidate> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    let mut slants = false;
    for axis in fitting {
        // The rims of the walls the feature made or consumed, and the new rims of those it
        // reshaped, with their heights.
        let mut sure: Vec<(f64, Edge)> = Vec::new();
        let mut reshaped: Vec<(f64, Edge)> = Vec::new();
        let mut slanted = None;
        for (_, edges, change) in changed.iter().filter(|(face, ..)| face.parallel_to(axis)) {
            for edge in *edges {
                match rim_height(edge, axis) {
                    Ok(None) => {}
                    Ok(Some(h)) if *change == Change::Reshaped => {
                        if !pool.iter().any(|old| same_edge(old, edge)) {
                            reshaped.push((h, edge.clone()));
                        }
                    }
                    Ok(Some(h)) => sure.push((h, edge.clone())),
                    // An edge a reshaped face had before is no rim of this feature, whichever
                    // way it runs, and neither is one both bodies have: the feature did not
                    // make or take it, though the faces around it may be new.
                    Err(_)
                        if pool.iter().any(|old| same_edge(old, edge))
                            && (*change == Change::Reshaped
                                || left.iter().any(|new| same_edge(new, edge))) => {}
                    Err(why) => slanted = Some(why),
                }
            }
        }
        if let Some(why) = slanted {
            // A rim that slants about an axis the faces fit is not explained by their caps.
            slants = true;
            failures.push(why);
            continue;
        }
        // The new end faces and the consumed ones, which give the slab.
        let ends: Vec<(Change, V3, f64)> = changed
            .iter()
            .filter(|(_, _, change)| *change != Change::Reshaped)
            .filter_map(|(face, _, change)| {
                let (normal, origin) = face.plane?;
                (norm(cross(normal, axis)) <= ANGLE).then_some((*change, normal, dot(origin, axis)))
            })
            .collect();
        let mut slabs: Vec<(f64, f64)> = Vec::new();
        for (change, normal, height) in &ends {
            let way = |along: V3| if dot(along, axis) > 0.0 { 1.0 } else { -1.0 };
            let slab = if *change == Change::Added {
                // A face the end of the feature leaves: its normal looks along the travel
                // for a join and back for a cut.
                let along = if op == "join" {
                    *normal
                } else {
                    scale(*normal, -1.0)
                };
                (height - length * way(along), *height)
            } else {
                // A face the feature consumed: the extrude started on it, looking into the
                // extrude for a join and away from it for a cut.
                let along = if op == "join" {
                    *normal
                } else {
                    scale(*normal, -1.0)
                };
                (*height, height + length * way(along))
            };
            if !slabs
                .iter()
                .any(|(a, b)| (a - slab.0).abs() <= NEAR && (b - slab.1).abs() <= NEAR)
            {
                slabs.push(slab);
            }
        }
        // The faces it reshaped that are square to the axis give planes it may have started
        // from, to either side; the bodies' regions refuse those that are not its slab.
        {
            let mut heights: Vec<f64> = Vec::new();
            for (face, _, change) in &changed {
                let Some((normal, origin)) = face.plane else {
                    continue;
                };
                let h = dot(origin, axis);
                if *change == Change::Reshaped
                    && norm(cross(normal, axis)) <= ANGLE
                    && !heights.iter().any(|known| (known - h).abs() <= NEAR)
                {
                    heights.push(h);
                }
            }
            for h in heights {
                for slab in [(h, h + length), (h, h - length)] {
                    if !slabs
                        .iter()
                        .any(|(a, b)| (a - slab.0).abs() <= NEAR && (b - slab.1).abs() <= NEAR)
                    {
                        slabs.push(slab);
                    }
                }
            }
        }
        let mut rims: Vec<(f64, Edge)> = sure.clone();
        let spread = |rims: &[(f64, Edge)]| {
            rims.iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), (h, _)| {
                    (low.min(*h), high.max(*h))
                })
        };
        let mut solved: Vec<(f64, f64, Vec<Edge>)> = Vec::new();
        for with_reshaped in [false, true] {
            if with_reshaped {
                rims.extend(reshaped.iter().cloned());
            }
            let mut candidates = slabs.clone();
            let (low, high) = spread(&rims);
            if rims.is_empty() {
                continue;
            }
            if (high - low - length).abs() <= NEAR {
                // The walls reach from one end of the slab to the other: the plane the extrude
                // starts from is the one with a face of the body before it that fits.
                let at = |plane: f64, other: f64| {
                    before_faces.iter().any(|face| {
                        face.plane.is_some_and(|(normal, origin)| {
                            norm(cross(normal, axis)) <= ANGLE
                                && (dot(origin, axis) - plane).abs() <= NEAR
                                && (dot(normal, axis) * (other - plane) > 0.0) == (op == "join")
                        })
                    })
                };
                match (at(low, high), at(high, low)) {
                    (true, false) => candidates.push((low, high)),
                    (false, true) => candidates.push((high, low)),
                    // A cut as long as the material is thick, with no floor: it removes the
                    // same from either side.
                    (true, true)
                        if op == "cut" && !ends.iter().any(|(c, ..)| *c == Change::Added) =>
                    {
                        candidates.push((high, low));
                    }
                    _ => {}
                }
            }
            for (start, end) in candidates {
                let (lo, hi) = (start.min(end), start.max(end));
                let mut rim: Vec<Edge> = Vec::new();
                let (mut at_start, mut at_end) = (false, false);
                for (h, edge) in &rims {
                    if *h < lo - NEAR || *h > hi + NEAR {
                        continue;
                    }
                    at_start |= (h - start).abs() <= NEAR;
                    at_end |= (h - end).abs() <= NEAR;
                    let edge = edge.clone().moved(scale(axis, end - h));
                    if !rim.iter().any(|known| same_edge(known, &edge)) {
                        rim.push(edge);
                    }
                }
                // Where the bodies are readable, which regions the extrude took or added is
                // decided from them, region by region, and says whether the slab is the extrude's.
                if !rim.is_empty() {
                    let then = classify::Solid {
                        faces: before_faces,
                        edges: &before_edges,
                    };
                    let now = classify::Solid {
                        faces,
                        edges: &after_edges,
                    };
                    let outcome = classify::profile(&rim, axis, (start, end), op, then, now);
                    // A region that holds two kinds of material, or a rim that does not close,
                    // may only be a gap in the changed walls where the extrude's boundary runs
                    // along a face of the body that did not change. Every edge of both bodies
                    // seen along the axis closes such gaps, so the slab is read again with them.
                    let gap = !matches!(outcome, classify::Outcome::Profile(_));
                    let outcome = if gap {
                        let traced = classify::traces(
                            before_edges.iter().chain(&after_edges).flatten(),
                            axis,
                            end,
                        )
                        .map(|all| [rim.clone(), all].concat());
                        match traced
                            .map(|all| classify::profile(&all, axis, (start, end), op, then, now))
                        {
                            Some(found @ classify::Outcome::Profile(_)) => found,
                            _ => outcome,
                        }
                    } else {
                        outcome
                    };
                    match outcome {
                        classify::Outcome::Profile(edges) => {
                            if !solved
                                .iter()
                                .any(|known| same_sweep(known, start, end, &edges, axis))
                            {
                                solved.push((start, end, edges));
                            }
                            continue;
                        }
                        classify::Outcome::Refused(why) => {
                            failures.push(why);
                            continue;
                        }
                        classify::Outcome::Unsupported => {}
                    }
                }
                // The walls have to show an end of the slab; one that began elsewhere than on its
                // profile plane has to show both. Whether the length rebuilds the recorded body is
                // for the replay's comparison to decide.
                if rim.is_empty()
                    || !(at_end || at_start)
                    || !(span.on_plane() || (at_start && at_end))
                {
                    continue;
                }
                if op == "cut" && rim.len() > 1 && !closed(&rim) {
                    let sides: Vec<(V3, V3)> = before_faces
                        .iter()
                        .filter(|face| face.parallel_to(axis))
                        .filter_map(|face| face.plane)
                        .collect();
                    if let Some(more) = closing(&rim, &sides, axis) {
                        rim.extend(more);
                    }
                }
                // Overlapping collinear rims, as where a wall of the body before lies along a wall
                // of the feature, are split at each other's ends and read as one loop.
                let readings = if closed(&rim) {
                    vec![rim]
                } else {
                    loops(&rim, axis, length, change)
                };
                for reading in readings {
                    if !solved
                        .iter()
                        .any(|known| same_sweep(known, start, end, &reading, axis))
                    {
                        solved.push((start, end, reading));
                    }
                }
            }
            // The rims of the faces the feature added or consumed alone are the better
            // evidence; the new rims of reshaped faces are tried only when they do not close.
            if !solved.is_empty() {
                break;
            }
        }
        if solved.is_empty() {
            failures.push(format!(
                "the rims of its walls do not close into loops within any of the {} slabs the changed end faces give",
                slabs.len()
            ));
        }
        found.extend(
            solved
                .into_iter()
                .map(|(start, end, rim)| (axis, start, end, rim)),
        );
        for &(a, b) in &slabs {
            for (start, end) in [(a, b), (b, a)] {
                for edges in [false, true].into_iter().flat_map(|continued| {
                    caps_outlines(&changed, before_faces, op, axis, (start, end), continued)
                }) {
                    if !capped.iter().any(|(other, from, to, known)| {
                        norm(sub(*other, axis)) <= ANGLE
                            && same_sweep(&(*from, *to, known.clone()), start, end, &edges, axis)
                    }) {
                        capped.push((axis, start, end, edges));
                    }
                }
            }
        }
        if op == "cut" {
            let then = classify::Solid {
                faces: before_faces,
                edges: &before_edges,
            };
            let now = classify::Solid {
                faces,
                edges: &after_edges,
            };
            wider.extend(slabs.iter().filter_map(|&(start, end)| {
                classify::widened(axis, (start, end), then, now)
                    .map(|edges| (axis, start, end, edges))
            }));
        }
    }
    let seated: Vec<Candidate> = found
        .iter()
        .filter_map(|(axis, start, end, edges)| {
            seated(edges, *axis, before_faces).map(|edges| (*axis, *start, *end, edges))
        })
        .collect();
    // The profiles past the ones as read only draw one of them another way.
    let mut redrawn = vec![None; found.len()];
    let mut others = seated
        .into_iter()
        .map(|c| (c, Redrawn::Seated))
        .chain(wider.into_iter().map(|c| (c, Redrawn::Widened)));
    if found.is_empty() {
        if let Some((candidate, how)) = others.next() {
            found.push(candidate);
            redrawn.push(Some(how));
        }
    }
    // Where the walls give no profile, or more than can be measured, the faces left at the
    // ends of a slab give their outlines themselves.
    if (found.is_empty() || found.len() > CANDIDATES)
        && !slants
        && !capped.is_empty()
        && capped.len() <= CANDIDATES
    {
        redrawn = vec![None; capped.len()];
        found = capped;
    } else if op == "join" && found.len() > 1 && !slants {
        let first = caps_first(&mut found, capped);
        redrawn.splice(0..0, vec![None; first]);
    }
    if found.is_empty() {
        failures.dedup();
        return Err(own(&format!(
            "reading the faces it changed does not give its profile: {}",
            failures.join("; ")
        )));
    }
    let room = CANDIDATES.saturating_sub(found.len());
    for (candidate, how) in others.take(room) {
        found.push(candidate);
        redrawn.push(Some(how));
    }
    if found.len() > CANDIDATES {
        return Err(own(&format!(
            "the faces it changed fit {} profiles (axis, slab and region), more than the {CANDIDATES} the replay measures",
            found.len()
        )));
    }
    Ok((found, redrawn))
}

/// The profile with each straight side that runs along a flat face of the body before, within
/// the tolerance, set in that face's own plane, or `None` when every side is there already. Two
/// recorded vertices of one face can differ by nearly the tolerance, and a side drawn through
/// such a pair leaves a sliver against the face that a kernel may not close.
fn seated(edges: &[Edge], axis: V3, faces: &[Face]) -> Option<Vec<Edge>> {
    let mut held: Vec<(V3, V3, V3)> = Vec::new();
    for edge in edges {
        let Edge::Line { start, end } = edge else {
            continue;
        };
        let along = unit(sub(*end, *start))?;
        let off = |(normal, origin): (V3, V3)| {
            dot(normal, sub(*start, origin))
                .abs()
                .max(dot(normal, sub(*end, origin)).abs())
        };
        let best = faces
            .iter()
            .filter_map(|face| face.plane)
            .filter(|(normal, _)| {
                dot(*normal, axis).abs() <= ANGLE && dot(*normal, along).abs() <= ANGLE
            })
            .filter(|plane| off(*plane) <= NEAR)
            .min_by(|p, q| off(*p).total_cmp(&off(*q)));
        if let Some((normal, origin)) = best {
            held.push((*start, normal, origin));
            held.push((*end, normal, origin));
        }
    }
    let mut moved = false;
    let mut seat = |point: V3| {
        let mut at = point;
        // A corner lies in two planes: projecting onto each in turn settles on both.
        for _ in 0..8 {
            for (vertex, normal, origin) in &held {
                if norm(sub(*vertex, point)) <= NEAR {
                    at = sub(at, scale(*normal, dot(*normal, sub(at, *origin))));
                }
            }
        }
        moved |= norm(sub(at, point)) > NEAR / 100.0;
        at
    };
    let out = edges
        .iter()
        .map(|edge| match edge {
            Edge::Line { start, end } => Edge::Line {
                start: seat(*start),
                end: seat(*end),
            },
            Edge::Arc {
                center,
                radius,
                axis,
                from,
                to,
                sweep,
            } => Edge::Arc {
                center: *center,
                radius: *radius,
                axis: *axis,
                from: seat(*from),
                to: seat(*to),
                sweep: *sweep,
            },
            // The ends of an ellipse or a free curve stay on it, as those of a circle do not
            // move.
            curve @ (Edge::Circle { .. } | Edge::Ellipse { .. } | Edge::Free(_)) => curve.clone(),
        })
        .collect();
    moved.then_some(out)
}

/// An outline recovered for an extrude whose record still names the curves it was drawn with.
#[derive(Clone, Debug)]
pub(super) struct Outline {
    curves: ProfileCurves,
    /// The outline in its plane, given by its normal and a point.
    edges: Vec<Edge>,
    plane: (V3, V3),
}

/// Puts the outline `known` of an earlier extrude with the same profile first, for an extrude
/// that starts from the plane it was drawn in: the recorded bodies leave open which part of the
/// profile ran inside material that was already there, and that outline tells. The replay
/// measures it like every other candidate.
fn known_first(
    given: &Given<'_, '_>,
    known: &Outline,
    found: &mut Vec<Candidate>,
    redrawn: &mut Vec<Option<Redrawn>>,
) {
    // Only looking: which side was assumed is said of the candidate that is taken.
    let looking = std::cell::Cell::new(false);
    let given = Given {
        assumed: &looking,
        ..*given
    };
    let Some((axis, start, end)) = found.iter().find_map(|candidate| {
        let (_, origin, travel, _) = place(&given, candidate).ok()?;
        lies_in(known.plane, travel, origin).then_some((candidate.0, candidate.1, candidate.2))
    }) else {
        return;
    };
    let up = scale(axis, end - dot(known.plane.1, axis));
    let edges: Vec<Edge> = known.edges.iter().map(|e| e.clone().moved(up)).collect();
    let same = found.iter().position(|(other, from, to, rim)| {
        norm(sub(*other, axis)) <= ANGLE
            && same_sweep(&(*from, *to, rim.clone()), start, end, &edges, axis)
    });
    let (candidate, how) = match same {
        Some(at) => (found.remove(at), redrawn.remove(at)),
        None => ((axis, start, end, edges), None),
    };
    found.insert(0, candidate);
    redrawn.insert(0, how);
    found.truncate(CANDIDATES);
    redrawn.truncate(CANDIDATES);
}

/// Puts the outlines of a join's free end before the profiles its walls leave open: that end
/// shows the windows and separate regions that an outline traced along the walls can miss. Only
/// ends of slabs the walls gave count, and no more than can be measured with the profiles there
/// are. How many were put there.
fn caps_first(found: &mut Vec<Candidate>, mut capped: Vec<Candidate>) -> usize {
    capped.retain(|(axis, start, end, edges)| {
        let mut slab = found.iter().filter(|(other, from, to, _)| {
            norm(sub(*other, *axis)) <= ANGLE
                && (from - start).abs() <= NEAR
                && (to - end).abs() <= NEAR
        });
        slab.clone().next().is_some()
            && !slab.any(|(_, from, to, known)| {
                same_sweep(&(*from, *to, known.clone()), *start, *end, edges, *axis)
            })
    });
    capped.truncate(CANDIDATES.saturating_sub(found.len()));
    let first = capped.len();
    found.splice(0..0, capped);
    first
}

/// The edges around the faces a join or cut left at the `end` of the slab that began at
/// `start`, none of them on a surface the body already had; an edge two of them share is
/// inside what they cover and left out. Faces that share no edge may still touch at a point,
/// where no single profile runs round them: the outline of each connected group is given too.
fn caps_outlines(
    changed: &[(&Face, &[Edge], Change)],
    before: &[Face],
    op: &str,
    axis: V3,
    (start, end): (f64, f64),
    continued: bool,
) -> Vec<Vec<Edge>> {
    // A join's end looks along its travel, the floor of a cut back against it.
    let travel = (end - start).signum() * if op == "join" { 1.0 } else { -1.0 };
    let mut groups: Vec<Vec<&Edge>> = Vec::new();
    for (face, edges, change) in changed {
        let cap = *change != Change::Gone
            && (continued || !before.iter().any(|old| face.continues(old)))
            && face.plane.is_some_and(|(normal, origin)| {
                norm(sub(normal, scale(axis, travel))) <= ANGLE
                    && (dot(origin, axis) - end).abs() <= NEAR
            });
        if !cap {
            continue;
        }
        let (joined, apart): (Vec<_>, Vec<_>) = groups.into_iter().partition(|group| {
            group
                .iter()
                .any(|known| edges.iter().any(|edge| same_edge(known, edge)))
        });
        groups = apart;
        groups.push(joined.into_iter().flatten().chain(edges.iter()).collect());
    }
    let outline = |edges: &[&Edge]| -> Vec<Edge> {
        edges
            .iter()
            .filter(|edge| edges.iter().filter(|other| same_edge(edge, other)).count() == 1)
            .map(|edge| (*edge).clone())
            .collect()
    };
    // The largest first: where two outlines touch, the loops are walked in this order.
    let mut outlines: Vec<Vec<Edge>> = groups.iter().map(|group| outline(group)).collect();
    outlines.sort_by_key(|edges| std::cmp::Reverse(edges.len()));
    outlines.retain(|edges| !edges.is_empty() && closed(edges));
    if outlines.len() > 1 {
        outlines.insert(0, outlines.concat());
    }
    outlines
}

/// Whether the profile `edges`, swept from `start` to `end`, gives the solid `known` gives:
/// the same loops over the same slab, run from either end of it.
fn same_sweep(
    known: &(f64, f64, Vec<Edge>),
    start: f64,
    end: f64,
    edges: &[Edge],
    axis: V3,
) -> bool {
    let (a, b, other) = known;
    (a.min(*b) - start.min(end)).abs() <= NEAR
        && (a.max(*b) - start.max(end)).abs() <= NEAR
        && other.len() == edges.len()
        && edges.iter().all(|edge| {
            other
                .iter()
                .any(|o| same_edge(&o.clone().moved(scale(axis, end - b)), edge))
        })
}

/// The most profiles read from the changed faces that are offered to the replay's comparison,
/// as many as it measures regions for an inferred selection.
const CANDIDATES: usize = super::infer::MAX_CANDIDATES;

/// One profile read from the changed faces: its axis, the slab it sweeps (where it starts and
/// where it ends along the axis) and its loops in the plane the slab ends in.
type Candidate = (V3, f64, f64, Vec<Edge>);

/// How a candidate that draws a profile as read another way does so.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Redrawn {
    /// Straight sides set into the planes of the faces they run along.
    Seated,
    /// The outline drawn past the body, round the material the cut leaves.
    Widened,
}

/// Whether the profile `found` of a cut takes nothing from the body before it: the bodies
/// agree over every region of it.
fn removes_nothing(given: &Given<'_, '_>, found: &(Vec<Edge>, V3, V3, V3)) -> bool {
    let Given {
        op,
        span,
        tables,
        faces,
        before,
        before_faces,
        ..
    } = *given;
    let (rim, origin, travel, shift) = found;
    if op != "cut" {
        return false;
    }
    let boundaries = |tables: &Tables, faces: &[Face]| -> Result<Vec<Vec<Edge>>, String> {
        faces.iter().map(|face| tables.boundary(face.row)).collect()
    };
    let (Ok(then_edges), Ok(now_edges)) =
        (boundaries(before, before_faces), boundaries(tables, faces))
    else {
        return false;
    };
    let start = dot(*origin, *travel) - span.before;
    let end = start + span.total;
    // Each loop by itself: between two of them lies material the reading does not name.
    let rim: Vec<Edge> = rim
        .iter()
        .map(|edge| {
            let edge = edge.clone().moved(*shift);
            let height = dot(edge.ends().0, *travel);
            edge.moved(scale(*travel, end - height))
        })
        .collect();
    let then = classify::Solid {
        faces: before_faces,
        edges: &then_edges,
    };
    let now = classify::Solid {
        faces,
        edges: &now_edges,
    };
    connected(rim).into_iter().all(|one| {
        // The regions are read from pieces with two ends, so a whole circle is given as halves.
        let one: Vec<Edge> = one.into_iter().flat_map(halves).collect();
        matches!(
            classify::profile(&one, *travel, (start, end), op, then, now),
            classify::Outcome::Refused(why) if why == classify::NOTHING_DIFFERS
        )
    })
}

/// The edges grouped into the loops and chains they form, end to end.
fn connected(edges: Vec<Edge>) -> Vec<Vec<Edge>> {
    let touch = |a: &Edge, b: &Edge| {
        let (p, q) = a.ends();
        let (r, t) = b.ends();
        [(p, r), (p, t), (q, r), (q, t)]
            .into_iter()
            .any(|(x, y)| norm(sub(x, y)) <= NEAR)
    };
    let mut groups: Vec<Vec<Edge>> = Vec::new();
    for edge in edges {
        let (joined, mut apart): (Vec<_>, Vec<_>) = groups
            .into_iter()
            .partition(|group| group.iter().any(|other| touch(other, &edge)));
        let mut group: Vec<Edge> = joined.into_iter().flatten().collect();
        group.push(edge);
        apart.push(group);
        groups = apart;
    }
    groups
}

fn halves(edge: Edge) -> Vec<Edge> {
    let Edge::Circle {
        center,
        radius,
        start,
        axis,
    } = edge
    else {
        return vec![edge];
    };
    let across = sub(scale(center, 2.0), start);
    let arc = |from, to| Edge::Arc {
        center,
        radius,
        axis,
        from,
        to,
        sweep: std::f64::consts::PI,
    };
    vec![arc(start, across), arc(across, start)]
}

/// A candidate as the extrude it is: the profile, its plane's origin, the way it travels.
fn place(given: &Given<'_, '_>, candidate: &Candidate) -> Result<(Vec<Edge>, V3, V3, V3), String> {
    let Given {
        span,
        before_faces,
        assumed,
        ..
    } = *given;
    let (axis, start, end, rim) = candidate;
    let (first, last) = orient(span, before_faces, *axis, *start, *end, assumed);
    let sign = if last > first { 1.0 } else { -1.0 };
    let corner = rim
        .first()
        .map(|edge| edge.ends().0)
        .ok_or("it has no profile edge")?;
    let plane = first + sign * span.before;
    Ok((
        rim.clone(),
        add(corner, scale(*axis, plane - end)),
        scale(*axis, sign),
        [0.0; 3],
    ))
}

/// The straight edges that close a profile along the flat `sides` of the body it runs out of.
/// Along one side material and cut alternate, so its open ends belong together two by two.
/// `None` when an open end lies on no side, or on more than one.
fn closing(edges: &[Edge], sides: &[(V3, V3)], axis: V3) -> Option<Vec<Edge>> {
    let near = |p: V3, q: V3| norm(sub(p, q)) <= NEAR;
    let ends: Vec<V3> = edges
        .iter()
        .filter(|edge| !matches!(edge, Edge::Circle { .. }))
        .flat_map(|edge| [edge.ends().0, edge.ends().1])
        .collect();
    let open: Vec<V3> = ends
        .iter()
        .filter(|p| ends.iter().filter(|q| near(**p, **q)).count() == 1)
        .copied()
        .collect();
    let mut planes: Vec<(V3, V3)> = Vec::new();
    for (normal, origin) in sides {
        let known = planes.iter().any(|(n, o)| {
            norm(cross(*n, *normal)) <= ANGLE && dot(sub(*o, *origin), *normal).abs() <= NEAR
        });
        if !known {
            planes.push((*normal, *origin));
        }
    }
    let mut used = 0usize;
    let mut out = Vec::new();
    for (normal, origin) in planes {
        let along = unit(cross(normal, axis))?;
        let mut on: Vec<V3> = open
            .iter()
            .filter(|p| dot(sub(**p, origin), normal).abs() <= NEAR)
            .copied()
            .collect();
        on.sort_by(|p, q| dot(*p, along).total_cmp(&dot(*q, along)));
        let (pairs, rest) = on.as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        for [start, end] in pairs {
            out.push(Edge::Line {
                start: *start,
                end: *end,
            });
        }
        used = used.checked_add(on.len())?;
    }
    let mut all = edges.to_vec();
    all.extend(out.iter().cloned());
    (used == open.len() && closed(&all)).then_some(out)
}

/// Whether the edges chain into closed loops: every end meets exactly one other end.
fn closed(edges: &[Edge]) -> bool {
    let mut ends: Vec<V3> = Vec::new();
    for edge in edges {
        if !matches!(edge, Edge::Circle { .. }) {
            let (a, b) = edge.ends();
            ends.push(a);
            ends.push(b);
        }
    }
    ends.iter()
        .all(|p| ends.iter().filter(|q| norm(sub(*p, **q)) <= NEAR).count() == 2)
}

/// Whether an even number of the lines and arcs of `edges` end at every point they end at.
fn even_ends(edges: &[Edge]) -> bool {
    let ends: Vec<V3> = edges
        .iter()
        .filter(|edge| !matches!(edge, Edge::Circle { .. }))
        .flat_map(|edge| {
            let (a, b) = edge.ends();
            [a, b]
        })
        .collect();
    ends.iter()
        .all(|p| ends.iter().filter(|q| norm(sub(*p, **q)) <= NEAR).count() % 2 == 0)
}

/// A piece of the arrangement: a line, or an arc counter-clockwise about the extrude axis from
/// its first vertex to its second.
#[derive(Clone, Copy)]
enum Piece {
    Line,
    Arc { center: V3, radius: f64, sweep: f64 },
}

/// The simple loops that the rims make once they are split at each other's ends where they
/// overlap, touch or cross, each with the pieces no loop uses left out, the one that sweeps the
/// least first, and then all the loops together. A loop is kept only if the prism it sweeps over
/// `length` holds at least the `change` in volume the recorded bodies differ by (it may hold
/// more where the profile reaches out of the material, never less). Lines, arcs and circles
/// about the axis are split; any other rim, or a search past its step budget, gives none.
fn loops(edges: &[Edge], axis: V3, length: f64, change: Option<f64>) -> Vec<Vec<Edge>> {
    arranged(edges, axis, length, change).unwrap_or_default()
}

/// The straight and round rims of a profile, cut at each other's ends and crossings.
struct Arrangement {
    vertices: Vec<V3>,
    pieces: Vec<(usize, usize, Piece)>,
    /// Whole circles with fewer than two vertices on them.
    free_rings: Vec<(V3, f64, V3, V3)>,
    /// Every whole circle among the rims, with vertices on it or not.
    rings: Vec<(V3, f64, V3, V3)>,
    u: V3,
    v: V3,
}

/// The arrangement of `edges` about `axis`; with `extremes` the arcs are also cut where they
/// turn round in the direction `u`, so that each piece is the graph of a function of it.
fn arrangement(edges: &[Edge], axis: V3, extremes: bool) -> Option<Arrangement> {
    let helper = if axis[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = unit(cross(axis, helper))?;
    let v = cross(axis, u);
    let angle = |center: V3, p: V3| {
        let d = sub(p, center);
        dot(d, v).atan2(dot(d, u))
    };
    // What the rims are: lines, arcs counter-clockwise about the axis, and whole circles.
    let mut lines: Vec<(V3, V3)> = Vec::new();
    let mut arcs: Vec<(V3, f64, f64, f64)> = Vec::new();
    let mut rings: Vec<(V3, f64, V3, V3)> = Vec::new();
    // The recorded ends of each arc.
    let mut arc_ends: Vec<(V3, V3)> = Vec::new();
    for edge in edges {
        match edge {
            Edge::Line { start, end } => lines.push((*start, *end)),
            Edge::Arc {
                center,
                radius,
                axis: a,
                from,
                to,
                sweep,
            } => {
                if norm(cross(*a, axis)) > ANGLE {
                    return None;
                }
                let (first, last) = if dot(*a, axis) > 0.0 {
                    (*from, *to)
                } else {
                    (*to, *from)
                };
                arcs.push((*center, *radius, angle(*center, first), *sweep));
                arc_ends.push((first, last));
            }
            Edge::Circle {
                center,
                radius,
                start,
                axis: a,
            } => {
                if norm(cross(*a, axis)) > ANGLE {
                    return None;
                }
                rings.push((*center, *radius, *start, *a));
            }
            // Not split here: a rim with one is read as it closes, or not at all.
            Edge::Ellipse { .. } | Edge::Free(_) => return None,
        }
    }
    // How far the recorded ends of an arc lie from its circle: recorded vertices and recorded
    // curves of one body agree only to this, and it is read from the body itself. A gap beyond
    // `MOST_GAP` is no rounding of the recording.
    const MOST_GAP: f64 = 5e-3;
    let gap = arcs
        .iter()
        .zip(&arc_ends)
        .flat_map(|((center, radius, ..), (a, b))| {
            [a, b].map(|p| (norm(sub(*p, *center)) - radius).abs())
        })
        .chain(
            rings
                .iter()
                .map(|(center, radius, start, _)| (norm(sub(*start, *center)) - radius).abs()),
        )
        .fold(0.0, f64::max);
    if gap > MOST_GAP {
        return None;
    }
    let round = NEAR.max(gap);
    let tau = std::f64::consts::TAU;
    let ahead = |from: f64, to: f64| {
        let d = (to - from).rem_euclid(tau);
        // Just short of a whole turn is no turn at all.
        if d >= tau - ANGLE {
            0.0
        } else {
            d
        }
    };
    // The circles the rims lie on, each once.
    let mut circles: Vec<(V3, f64)> = Vec::new();
    for (center, radius, ..) in arcs
        .iter()
        .map(|(c, r, a, s)| (c, r, a, s))
        .chain(rings.iter().map(|(c, r, ..)| (c, r, &0.0, &0.0)))
    {
        if !circles
            .iter()
            .any(|(c, r)| norm(sub(*c, *center)) <= NEAR && (r - radius).abs() <= NEAR)
        {
            circles.push((*center, *radius));
        }
    }
    let on_arc = |at: V3, center: V3, radius: f64, first: f64, sweep: f64| {
        (norm(sub(at, center)) - radius).abs() <= round
            && dot(sub(at, center), axis).abs() <= NEAR
            && ahead(first, angle(center, at)) <= sweep + round / radius
    };
    let mut vertices: Vec<V3> = Vec::new();
    let vertex = |at: V3, vertices: &mut Vec<V3>| -> usize {
        match vertices
            .iter()
            .position(|known| norm(sub(*known, at)) <= round)
        {
            Some(i) => i,
            None => {
                vertices.push(at);
                vertices.len().saturating_sub(1)
            }
        }
    };
    for (a, b) in &lines {
        vertex(*a, &mut vertices);
        vertex(*b, &mut vertices);
    }
    for (_, (start, end)) in arcs.iter().zip(&arc_ends) {
        vertex(*start, &mut vertices);
        vertex(*end, &mut vertices);
    }
    for (center, radius, start, _) in &rings {
        let _ = (center, radius);
        vertex(*start, &mut vertices);
    }
    // Where a line crosses another line or a circle, and where two circles cross.
    for (i, (a, b)) in lines.iter().enumerate() {
        for (c, d) in lines.iter().skip(i.saturating_add(1)) {
            let (r, t) = (sub(*b, *a), sub(*d, *c));
            let area = dot(cross(r, t), axis);
            if area.abs() <= ANGLE * norm(r) * norm(t) {
                continue;
            }
            let s_ = dot(cross(sub(*c, *a), t), axis) / area;
            let u_ = dot(cross(sub(*c, *a), r), axis) / area;
            if s_ > 0.0 && s_ < 1.0 && u_ > 0.0 && u_ < 1.0 {
                vertex(add(*a, scale(r, s_)), &mut vertices);
            }
        }
        for (center, radius) in &circles {
            let r = sub(*b, *a);
            let (p, q) = (dot(r, r), dot(sub(*a, *center), r));
            let k = dot(sub(*a, *center), sub(*a, *center)) - radius * radius;
            let disc = q * q - p * k;
            if p <= 0.0 || disc < 0.0 {
                continue;
            }
            // A line that touches the circle within the tolerance meets it at one point, the
            // foot of the centre on the line; the square root of a rounding-sized
            // discriminant would split that one point into two a visible distance apart.
            let foot = -q / p;
            let touches = (norm(sub(add(*a, scale(r, foot)), *center)) - radius).abs() <= NEAR;
            let roots: Vec<f64> = if touches {
                vec![foot]
            } else {
                vec![(-q - disc.sqrt()) / p, (-q + disc.sqrt()) / p]
            };
            for t in roots {
                if t > 0.0 && t < 1.0 {
                    let at = add(*a, scale(r, t));
                    let covered = arcs.iter().any(|(c, rr, f, sw)| {
                        norm(sub(*c, *center)) <= NEAR
                            && (rr - radius).abs() <= NEAR
                            && on_arc(at, *c, *rr, *f, *sw)
                    }) || rings.iter().any(|(c, rr, ..)| {
                        norm(sub(*c, *center)) <= NEAR && (rr - radius).abs() <= NEAR
                    });
                    if covered {
                        vertex(at, &mut vertices);
                    }
                }
            }
        }
    }
    for (i, (c1, r1)) in circles.iter().enumerate() {
        for (c2, r2) in circles.iter().skip(i.saturating_add(1)) {
            let d = sub(*c2, *c1);
            let dist = norm(d);
            if dist <= NEAR || dist > r1 + r2 || dist < (r1 - r2).abs() {
                continue;
            }
            let along = (dist * dist + r1 * r1 - r2 * r2) / (2.0 * dist);
            let height = (r1 * r1 - along * along).max(0.0).sqrt();
            let (e, side) = (scale(d, 1.0 / dist), cross(axis, scale(d, 1.0 / dist)));
            for sign in [1.0, -1.0] {
                let at = add(add(*c1, scale(e, along)), scale(side, sign * height));
                let on = |center: V3, radius: f64| {
                    arcs.iter().any(|(c, r, f, s)| {
                        norm(sub(*c, center)) <= NEAR
                            && (r - radius).abs() <= NEAR
                            && on_arc(at, *c, *r, *f, *s)
                    }) || rings.iter().any(|(c, r, ..)| {
                        norm(sub(*c, center)) <= NEAR && (r - radius).abs() <= NEAR
                    })
                };
                if on(*c1, *r1) && on(*c2, *r2) {
                    vertex(at, &mut vertices);
                }
            }
        }
    }
    // Where an arc turns round in the direction `u`, so that every piece is a function of it.
    if extremes {
        for (center, radius) in &circles {
            for sign in [1.0, -1.0] {
                let at = add(*center, scale(u, sign * radius));
                let covered = rings
                    .iter()
                    .any(|(c, r, ..)| norm(sub(*c, *center)) <= NEAR && (r - radius).abs() <= NEAR)
                    || arcs.iter().any(|(c, r, f, s)| {
                        norm(sub(*c, *center)) <= NEAR
                            && (r - radius).abs() <= NEAR
                            && on_arc(at, *c, *r, *f, *s)
                    });
                if covered {
                    vertex(at, &mut vertices);
                }
            }
        }
    }
    // The pieces: every line cut at the vertices on it, every arc and circle at those on it.
    let mut pieces: Vec<(usize, usize, Piece)> = Vec::new();
    let push = |p: usize, q: usize, piece: Piece, pieces: &mut Vec<(usize, usize, Piece)>| {
        let same = |known: &(usize, usize, Piece)| match (known.2, piece) {
            (Piece::Line, Piece::Line) => {
                (known.0, known.1) == (p, q) || (known.0, known.1) == (q, p)
            }
            (
                Piece::Arc {
                    center: c,
                    radius: r,
                    sweep: s,
                },
                Piece::Arc {
                    center: d,
                    radius: t,
                    sweep: w,
                },
            ) => {
                (known.0, known.1) == (p, q)
                    && norm(sub(c, d)) <= NEAR
                    && (r - t).abs() <= NEAR
                    && (s - w).abs() <= NEAR / r.max(NEAR)
            }
            _ => false,
        };
        if p != q && !pieces.iter().any(same) {
            pieces.push((p, q, piece));
        }
    };
    for (a, b) in &lines {
        let r = sub(*b, *a);
        let length2 = dot(r, r);
        if length2 <= 0.0 {
            return None;
        }
        let mut on: Vec<(f64, usize)> = Vec::new();
        for (i, p) in vertices.iter().enumerate() {
            let t = dot(sub(*p, *a), r) / length2;
            if (-NEAR..=1.0 + NEAR).contains(&t) && norm(sub(add(*a, scale(r, t)), *p)) <= NEAR {
                on.push((t, i));
            }
        }
        on.sort_by(|x, y| x.0.total_cmp(&y.0));
        for pair in on.windows(2) {
            let ((_, p), (_, q)) = (pair.first()?, pair.get(1)?);
            push(*p.min(q), *p.max(q), Piece::Line, &mut pieces);
        }
    }
    let mut free_rings: Vec<(V3, f64, V3, V3)> = Vec::new();
    for (center, radius) in &circles {
        let mut on: Vec<(f64, usize)> = vertices
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                (norm(sub(**p, *center)) - radius).abs() <= round
                    && dot(sub(**p, *center), axis).abs() <= NEAR
            })
            .map(|(i, p)| (angle(*center, *p), i))
            .collect();
        on.sort_by(|x, y| x.0.total_cmp(&y.0));
        let ring = rings
            .iter()
            .find(|(c, r, ..)| norm(sub(*c, *center)) <= NEAR && (r - radius).abs() <= NEAR);
        // A whole circle with fewer than two vertices on it is a loop of its own.
        if on.len() < 2 {
            if let Some(ring) = ring {
                free_rings.push(*ring);
            }
            continue;
        }
        let whole = ring.is_some();
        for k in 0..on.len() {
            let (angle_p, p) = *on.get(k)?;
            let last = k.saturating_add(1) == on.len();
            let (angle_q, q) = *on.get(if last { 0 } else { k.saturating_add(1) })?;
            let sweep = ahead(angle_p, angle_q);
            let sweep = if sweep <= 0.0 { tau } else { sweep };
            // On a bare arc the way round past its end is no piece of it.
            let inside = whole
                || arcs.iter().any(|(c, r, f, s)| {
                    norm(sub(*c, *center)) <= NEAR
                        && (r - radius).abs() <= NEAR
                        && ahead(*f, angle_p) <= *s + round / radius
                        && ahead(*f, angle_p) + sweep <= *s + round / radius
                });
            if inside {
                push(
                    p,
                    q,
                    Piece::Arc {
                        center: *center,
                        radius: *radius,
                        sweep,
                    },
                    &mut pieces,
                );
            }
        }
    }
    Some(Arrangement {
        vertices,
        pieces,
        free_rings,
        rings,
        u,
        v,
    })
}

fn arranged(edges: &[Edge], axis: V3, length: f64, change: Option<f64>) -> Option<Vec<Vec<Edge>>> {
    /// Most steps the search for loops takes before it gives up.
    const STEPS: usize = 200_000;
    let change = change.filter(|change| change.is_finite())?;
    let Arrangement {
        vertices,
        pieces,
        free_rings,
        rings,
        ..
    } = arrangement(edges, axis, false)?;
    // Every simple loop, found from its lowest vertex.
    let mut next: Vec<Vec<(usize, usize)>> = vec![Vec::new(); vertices.len()];
    for (k, (p, q, _)) in pieces.iter().enumerate() {
        next.get_mut(*p)?.push((k, *q));
        next.get_mut(*q)?.push((k, *p));
    }
    let mut found: Vec<(Vec<usize>, Vec<usize>, Vec<usize>)> = Vec::new();
    let mut steps = 0usize;
    for first in 0..vertices.len() {
        let mut stack: Vec<(usize, usize, Vec<usize>, Vec<usize>)> =
            vec![(first, usize::MAX, vec![first], Vec::new())];
        while let Some((at, via, path, used)) = stack.pop() {
            for (piece, to) in next.get(at)? {
                steps = steps.saturating_add(1);
                if steps > STEPS {
                    return None;
                }
                if *piece == via {
                    continue;
                }
                if *to == first && !used.is_empty() {
                    let mut key = used.clone();
                    key.push(*piece);
                    key.sort_unstable();
                    if !found.iter().any(|(known, ..)| *known == key) {
                        let mut order = used.clone();
                        order.push(*piece);
                        found.push((key, path.clone(), order));
                    }
                } else if *to > first && !path.contains(to) {
                    let (mut path, mut used) = (path.clone(), used.clone());
                    path.push(*to);
                    used.push(*piece);
                    stack.push((*to, *piece, path, used));
                }
            }
        }
    }
    // Each loop as edges walked round it, and how much it encloses.
    let build = |path: &[usize], order: &[usize]| -> Option<(Vec<Edge>, f64)> {
        let mut out = Vec::new();
        let mut twice = 0.0;
        for (i, p) in path.iter().enumerate() {
            let q = path.get(i.saturating_add(1)).or(path.first())?;
            let piece = *order.get(i)?;
            let (start, end) = (*vertices.get(*p)?, *vertices.get(*q)?);
            match pieces.get(piece)?.2 {
                Piece::Line => {
                    twice += dot(cross(start, end), axis);
                    out.push(Edge::Line { start, end });
                }
                Piece::Arc {
                    center,
                    radius,
                    sweep,
                } => {
                    let forward = pieces.get(piece)?.0 == *p;
                    let chord = dot(cross(center, sub(end, start)), axis);
                    let turn = radius * radius * sweep;
                    twice += chord + if forward { turn } else { -turn };
                    out.push(Edge::Arc {
                        center,
                        radius,
                        axis: if forward { axis } else { scale(axis, -1.0) },
                        from: start,
                        to: end,
                        sweep,
                    });
                }
            }
        }
        Some((out, twice.abs() / 2.0))
    };
    let holds = |area: f64| area * length >= change * (1.0 - 1e-9);
    let mut candidates: Vec<(f64, Vec<Edge>)> = Vec::new();
    for (_, path, order) in &found {
        if let Some((mut loop_, mut area)) = build(path, order) {
            // A whole circle inside the loop is a wall of the feature too: a hole of the
            // region the loop bounds, which without it would leave that wall unused.
            for (center, radius, start, a) in &rings {
                if holds_ring(&loop_, axis, *center, *radius) {
                    area -= std::f64::consts::PI * radius * radius;
                    loop_.push(Edge::Circle {
                        center: *center,
                        radius: *radius,
                        start: *start,
                        axis: *a,
                    });
                }
            }
            if holds(area) {
                candidates.push((area, loop_));
            }
        }
    }
    for (center, radius, start, a) in &free_rings {
        let area = std::f64::consts::PI * radius * radius;
        if holds(area) {
            candidates.push((
                area,
                vec![Edge::Circle {
                    center: *center,
                    radius: *radius,
                    start: *start,
                    axis: *a,
                }],
            ));
        }
    }
    candidates.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut out: Vec<Vec<Edge>> = candidates.into_iter().map(|(_, loop_)| loop_).collect();
    // All the loops together, for a profile of several regions.
    if out.len() > 1 {
        let mut all: Vec<Edge> = Vec::new();
        for (_, path, order) in &found {
            if let Some((loop_, _)) = build(path, order) {
                for edge in loop_ {
                    // The rings are added below, once each.
                    if !matches!(edge, Edge::Circle { .. })
                        && !all.iter().any(|known| same_edge(known, &edge))
                    {
                        all.push(edge);
                    }
                }
            }
        }
        for (center, radius, start, a) in &free_rings {
            all.push(Edge::Circle {
                center: *center,
                radius: *radius,
                start: *start,
                axis: *a,
            });
        }
        if closed(&all) {
            out.push(all);
        }
    }
    Some(out)
}

/// Whether the circle about `axis` lies inside the loop of lines and arcs and is no part of
/// it: its centre does, and no edge of the loop runs into it. It may touch the loop, as a
/// hole drilled up to a side does.
fn holds_ring(loop_: &[Edge], axis: V3, center: V3, radius: f64) -> bool {
    let flat = |p: V3| {
        let way = sub(p, center);
        sub(way, scale(axis, dot(way, axis)))
    };
    classify::in_plane_face(center, axis, loop_) == Some(true)
        && loop_.iter().all(|edge| {
            let (a, b) = edge.ends();
            let (a, b) = (flat(a), flat(b));
            match edge {
                Edge::Line { .. } => {
                    let along = sub(b, a);
                    let at = (-dot(a, along) / dot(along, along)).clamp(0.0, 1.0);
                    norm(add(a, scale(along, at))) >= radius - NEAR
                }
                Edge::Arc {
                    center: other,
                    radius: own,
                    ..
                } => {
                    // Not an arc of the ring itself, and no corner of it inside.
                    !(norm(flat(*other)) <= NEAR && (own - radius).abs() <= NEAR)
                        && norm(a) >= radius - NEAR
                        && norm(b) >= radius - NEAR
                }
                // A hole found before: the two do not overlap.
                Edge::Circle {
                    center: other,
                    radius: own,
                    ..
                } => norm(flat(*other)) >= radius + own - NEAR,
                Edge::Ellipse { .. } | Edge::Free(_) => false,
            }
        })
}

/// Whether two edges are one: the same kind of curve between the same ends, and for arcs
/// through the same points between them.
fn same_edge(a: &Edge, b: &Edge) -> bool {
    let near = |p: V3, q: V3| norm(sub(p, q)) <= NEAR;
    let (pa, pb) = (a.ends(), b.ends());
    let ends = (near(pa.0, pb.0) && near(pa.1, pb.1)) || (near(pa.0, pb.1) && near(pa.1, pb.0));
    match (a, b) {
        (Edge::Line { .. }, Edge::Line { .. }) => ends,
        (
            Edge::Circle {
                center: c,
                radius: r,
                ..
            },
            Edge::Circle {
                center: d,
                radius: s,
                ..
            },
        ) => near(*c, *d) && (r - s).abs() <= NEAR,
        (
            Edge::Arc {
                center: c,
                radius: r,
                ..
            },
            Edge::Arc {
                center: d,
                radius: s,
                ..
            },
        ) => {
            // Both halves of a circle run between the same two points about one centre.
            ends && near(*c, *d)
                && (r - s).abs() <= NEAR
                && matches!((arc_middle(a), arc_middle(b)), (Some(m), Some(n)) if near(m, n))
        }
        (
            Edge::Ellipse {
                center: c,
                sweep: s,
                ..
            },
            Edge::Ellipse {
                center: d,
                sweep: t,
                ..
            },
        ) => {
            // The box around the whole ellipse tells its half axes, whichever way they are
            // named; the middle tells the two arcs between one pair of ends apart.
            let same_curve = a
                .extremes()
                .into_iter()
                .zip(b.extremes())
                .all(|(p, q)| near(p, q));
            let whole = (s - TAU).abs() <= 1e-9 && (t - TAU).abs() <= 1e-9;
            near(*c, *d)
                && same_curve
                && (whole
                    || ends
                        && matches!((arc_middle(a), arc_middle(b)), (Some(m), Some(n)) if near(m, n)))
        }
        (Edge::Free(a), Edge::Free(b)) => a.same(b),
        _ => false,
    }
}

/// The point halfway along an arc.
fn arc_middle(edge: &Edge) -> Option<V3> {
    if let Edge::Free(curve) = edge {
        return curve.middle();
    }
    if let Edge::Ellipse {
        center,
        major,
        minor,
        start,
        sweep,
        ..
    } = edge
    {
        let middle = start + sweep / 2.0;
        return Some(on_ellipse(*center, *major, *minor, middle));
    }
    let Edge::Arc {
        center,
        axis,
        from,
        sweep,
        ..
    } = edge
    else {
        return None;
    };
    let (axis, spoke) = (unit(*axis)?, sub(*from, *center));
    let (sin, cos) = (sweep / 2.0).sin_cos();
    let turned = add(scale(spoke, cos), scale(cross(axis, spoke), sin));
    Some(add(
        *center,
        add(turned, scale(axis, dot(axis, spoke) * (1.0 - cos))),
    ))
}

/// The ASM slot of a face, the number after the last `-` of its identity.
fn slot(row: &Value) -> Option<u64> {
    super::recorded::slot(row.get("id")?.as_str()?)
}

/// The rows of one recorded body.
struct Tables<'a> {
    topology: &'a Value,
    surfaces: Rows<'a>,
    loops: Rows<'a>,
    coedges: Rows<'a>,
    edges: Rows<'a>,
    curves: Rows<'a>,
    vertices: Rows<'a>,
    points: Rows<'a>,
}

/// Whether a body with this transform lies where the model does: it has none, or the identity.
pub(super) fn unmoved(transform: Option<&Value>) -> bool {
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    match transform {
        None | Some(Value::Null) => true,
        Some(transform) => transform.as_array().is_some_and(|rows| {
            rows.iter().enumerate().all(|(i, row)| {
                row.as_array().is_some_and(|row| {
                    row.iter().enumerate().all(|(j, v)| {
                        v.as_f64().is_some_and(|v| {
                            identity
                                .get(i)
                                .and_then(|r| r.get(j))
                                .is_some_and(|w| (v - w).abs() <= NEAR)
                        })
                    })
                })
            })
        }),
    }
}

impl<'a> Tables<'a> {
    fn new(body: &'a Value, why: &str) -> Result<Self, String> {
        let topology = body.get("topology").ok_or(why.to_owned())?;
        // A body with no transform lies where the model does; one with a transform has to
        // be the identity.
        let placed = unmoved(topology.pointer("/body/transform"));
        if !placed {
            return Err(format!("{why}: a recorded body is placed by a transform"));
        }
        Ok(Self {
            topology,
            surfaces: rows(topology, "surfaces")?,
            loops: rows(topology, "loops")?,
            coedges: rows(topology, "coedges")?,
            edges: rows(topology, "edges")?,
            curves: rows(topology, "curves")?,
            vertices: rows(topology, "vertices")?,
            points: rows(topology, "points")?,
        })
    }

    fn faces(&self, why: &str) -> Result<Vec<Face<'a>>, String> {
        self.topology
            .get("faces")
            .and_then(Value::as_array)
            .ok_or(why.to_owned())?
            .iter()
            .map(|row| {
                let surface = row
                    .get("surface")
                    .and_then(Value::as_str)
                    .and_then(|id| self.surfaces.get(id))
                    .and_then(|surface| surface.pointer("/geometry/value"))
                    .ok_or(why.to_owned())?;
                let sign = if row.get("sense").and_then(Value::as_str) == Some("reversed") {
                    -1.0
                } else {
                    1.0
                };
                match surface.get("kind").and_then(Value::as_str) {
                    Some("plane") => {
                        let normal = v3(surface.get("normal"))
                            .and_then(unit)
                            .ok_or(why.to_owned())?;
                        let origin = v3(surface.get("origin")).ok_or(why.to_owned())?;
                        Ok(Face {
                            row,
                            recorded: surface,
                            plane: Some((scale(normal, sign), origin)),
                            cylinder: None,
                            round: None,
                            conical: false,
                            swept: None,
                        })
                    }
                    Some("cylinder") => Ok(Face {
                        row,
                        recorded: surface,
                        plane: None,
                        cylinder: Some(
                            v3(surface.get("axis"))
                                .and_then(unit)
                                .ok_or(why.to_owned())?,
                        ),
                        round: v3(surface.get("origin"))
                            .zip(surface.get("radius").and_then(Value::as_f64)),
                        conical: false,
                        swept: None,
                    }),
                    kind => Ok(Face {
                        row,
                        recorded: surface,
                        plane: None,
                        cylinder: None,
                        round: ball(surface),
                        conical: kind == Some("cone"),
                        swept: free::swept(surface),
                    }),
                }
            })
            .collect()
    }

    fn face_slots(&self) -> std::collections::HashSet<u64> {
        self.topology
            .get("faces")
            .and_then(Value::as_array)
            .map(|faces| faces.iter().filter_map(slot).collect())
            .unwrap_or_default()
    }

    fn boundary(&self, face: &Value) -> Result<Vec<Edge>, String> {
        let edges = self.oriented(face)?;
        Ok(edges.into_iter().map(|(edge, _)| edge).collect())
    }

    /// Whether a face of the body lies in the box around `profile` swept along `axis` between
    /// the heights `from` and `to`. A box can only report too much, never too little.
    fn reaches(&self, faces: &[Face], profile: &[V3], axis: V3, from: f64, to: f64) -> bool {
        if to - from <= NEAR {
            return false;
        }
        let Some(u) = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            .into_iter()
            .find_map(|side| unit(cross(side, axis)).filter(|_| dot(side, axis).abs() < 0.9))
        else {
            return true;
        };
        let v = cross(axis, u);
        let range = |points: &[V3], way: V3| {
            points
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), p| {
                    (low.min(dot(*p, way)), high.max(dot(*p, way)))
                })
        };
        let meet = |a: (f64, f64), b: (f64, f64)| a.0 < b.1 - NEAR && b.0 < a.1 - NEAR;
        faces.iter().any(|face| {
            let Ok(edges) = self.boundary(face.row) else {
                return true;
            };
            let points: Vec<V3> = edges.iter().flat_map(Edge::extremes).collect();
            let (low, high) = range(&points, axis);
            // A face square to the axis has no height of its own: it counts when inside.
            low < to - NEAR
                && from < high - NEAR
                && [u, v].into_iter().all(|way| {
                    let (a, b) = (range(profile, way), range(&points, way));
                    // A face along the profile's side has no width of its own either.
                    meet(a, b) || (b.1 - b.0 <= NEAR && a.0 < b.0 - NEAR && b.0 < a.1 - NEAR)
                })
        })
    }

    fn oriented(&self, face: &Value) -> Result<Vec<(Edge, bool)>, String> {
        boundary(
            face,
            (
                &self.loops,
                &self.coedges,
                &self.edges,
                &self.curves,
                &self.vertices,
                &self.points,
            ),
        )
    }
}

/// The faces of the recorded `body` when those that share an edge and lie on one plane or
/// cylinder with their material on one side count as one; `None` when none do. The rule is
/// [`crate::verify::joined::joined`], which the replayed bodies are counted by too, with the
/// coordinate tolerance of the face proof. SolidCraft 0.69.1 shows walls of one outline as one
/// face up to a looser limit (extrudes of an outline with one side drawn as two lines at a
/// growing angle: joined at 6e-5 rad, apart from 2e-4 rad).
pub(super) fn merged_faces(body: &Value) -> Option<u64> {
    let tables = Tables::new(body, WHY).ok()?;
    let faces = tables.faces(WHY).ok()?;
    let boundaries: Vec<Option<Vec<Edge>>> = faces
        .iter()
        .map(|face| tables.boundary(face.row).ok())
        .collect();
    let mut users: std::collections::HashMap<&str, Used> = Default::default();
    for (at, (face, boundary)) in faces.iter().zip(&boundaries).enumerate() {
        // The boundary lists the edges in the order of the loops.
        let mut lines = boundary.iter().flatten().map(line);
        let loops = face.row.pointer("/loops/loops").and_then(Value::as_array)?;
        for id in loops.iter().filter_map(Value::as_str) {
            let coedges = tables
                .loops
                .get(id)
                .and_then(|row| row.pointer("/boundary/coedges"))
                .and_then(Value::as_array)?;
            for coedge in coedges.iter().filter_map(Value::as_str) {
                let edge = tables.coedges.get(coedge)?.get("edge")?.as_str()?;
                let (known, used) = users.entry(edge).or_default();
                *known = lines.next().or(*known);
                used.push(at);
            }
        }
    }
    let shared = crate::verify::joined::meeting(users.into_values().collect());
    let surfaces: Vec<Option<Surface>> = faces.iter().map(Face::surface).collect();
    let joined = crate::verify::joined::joined(&surfaces, &shared, |surface, at| {
        let edges = boundaries.get(at).and_then(Option::as_ref);
        edges.is_some_and(|edges| edges.iter().all(|edge| reach(edge, surface) <= NEAR))
    });
    let count = u64::try_from(faces.len().checked_sub(joined)?).ok()?;
    (joined > 0).then_some(count)
}

/// The ends of `edge` and its middle.
fn line(edge: &Edge) -> [V3; 3] {
    let (from, to) = edge.ends();
    let middle = match edge {
        Edge::Circle { center, start, .. } => sub(scale(*center, 2.0), *start),
        _ => arc_middle(edge).unwrap_or_else(|| scale(add(from, to), 0.5)),
    };
    [from, middle, to]
}

/// How far `edge` gets from `surface`: anywhere from a plane, at its ends and halfway from a
/// cylinder.
fn reach(edge: &Edge, surface: &Surface) -> f64 {
    if let Surface::Plane { normal, point } = surface {
        return off_plane(edge, *normal, *point);
    }
    let off = |edge: &Edge| {
        line(edge)
            .into_iter()
            .map(|p| surface.off(p))
            .fold(0.0, f64::max)
    };
    halves(edge.clone()).iter().map(off).fold(0.0, f64::max)
}

/// The farthest `edge` gets from the plane through `origin` square to `normal`.
fn off_plane(edge: &Edge, normal: V3, origin: V3) -> f64 {
    let from = |p: V3| dot(sub(p, origin), normal).abs();
    match edge {
        Edge::Line { start, end } => from(*start).max(from(*end)),
        // The whole circle of an arc, which holds the arc.
        Edge::Circle {
            center,
            radius,
            axis,
            ..
        }
        | Edge::Arc {
            center,
            radius,
            axis,
            ..
        } => from(*center) + radius * norm(cross(normal, *axis)),
        Edge::Ellipse {
            center,
            major,
            minor,
            ..
        } => from(*center) + ellipse_reach(*major, *minor, normal),
        Edge::Free(curve) => curve.poles.iter().map(|p| from(*p)).fold(0.0, f64::max),
    }
}

/// Whether the recorded `body` lies wholly on one side of the plane through `origin` square to
/// the unit `normal`, or touches it: such a plane cuts nothing off it. Flat, cylindrical and
/// conical faces reach no farther than their edges, a sphere or torus no farther than the ball
/// around it; a body with any other face is not decided.
pub(super) fn beside(body: &Value, origin: V3, normal: V3) -> bool {
    let reach = || -> Option<(f64, f64)> {
        let tables = Tables::new(body, WHY).ok()?;
        let height = |p: V3| dot(sub(p, origin), normal);
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut take = |(from, to): (f64, f64)| {
            low = low.min(from);
            high = high.max(to);
        };
        for face in tables.faces(WHY).ok()? {
            let ruled = face.ruled();
            if !ruled {
                let (center, radius) = face.round?;
                take((height(center) - radius, height(center) + radius));
                continue;
            }
            for edge in tables.boundary(face.row).ok()? {
                take(edge.span(origin, normal));
            }
        }
        low.is_finite().then_some((low, high))
    };
    reach().is_some_and(|(low, high)| low >= -NEAR || high <= NEAR)
}

/// A point of the recorded `body` inside one of its flat faces square to `axis`.
pub(super) fn point_square_to(body: &Value, axis: V3) -> Option<V3> {
    use super::face_profile::{point_within, Edge as Side};
    let tables = Tables::new(body, WHY).ok()?;
    let faces = tables.faces(WHY).ok()?;
    faces.iter().find_map(|face| {
        let (normal, origin) = face.plane?;
        if norm(cross(normal, axis)) > ANGLE {
            return None;
        }
        let edges = tables.boundary(face.row).ok()?;
        let sides = edges
            .iter()
            .map(|edge| {
                let [start, mid, end] = line(edge);
                Some(match *edge {
                    Edge::Line { start, end } => Side::Line { start, end },
                    Edge::Circle {
                        center,
                        radius,
                        axis,
                        ..
                    } => Side::Circle {
                        start,
                        mid,
                        center,
                        radius,
                        axis,
                    },
                    Edge::Arc {
                        center,
                        radius,
                        axis,
                        ..
                    } => Side::Arc {
                        start,
                        mid,
                        end,
                        center,
                        radius,
                        axis,
                    },
                    Edge::Ellipse { .. } | Edge::Free(_) => return None,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        point_within(sides, origin, normal)
    })
}

/// One boundary edge of a cap, with its ends in space.
#[derive(Clone, Debug)]
enum Edge {
    Line {
        start: V3,
        end: V3,
    },
    Circle {
        center: V3,
        radius: f64,
        /// Where the circle closes.
        start: V3,
        axis: V3,
    },
    Arc {
        center: V3,
        radius: f64,
        axis: V3,
        from: V3,
        to: V3,
        sweep: f64,
    },
    /// The points `center + major cos t + minor sin t` from the parameter `start` over
    /// `sweep`, counter-clockwise about `axis`; `minor` is as long as the minor radius and
    /// points to `axis x major`. A whole ellipse has one point for both ends.
    Ellipse {
        center: V3,
        major: V3,
        minor: V3,
        axis: V3,
        from: V3,
        to: V3,
        start: f64,
        sweep: f64,
    },
    /// A spline of its own.
    Free(free::Curve),
}

/// The point of an ellipse at the parameter `t`.
fn on_ellipse(center: V3, major: V3, minor: V3, t: f64) -> V3 {
    let (sin, cos) = t.sin_cos();
    add(center, add(scale(major, cos), scale(minor, sin)))
}

/// How far an ellipse with these half axes reaches from its centre along `way`.
fn ellipse_reach(major: V3, minor: V3, way: V3) -> f64 {
    dot(major, way).hypot(dot(minor, way))
}

impl Edge {
    /// The edge moved by `by`.
    fn moved(self, by: V3) -> Self {
        match self {
            Edge::Line { start, end } => Edge::Line {
                start: add(start, by),
                end: add(end, by),
            },
            Edge::Circle {
                center,
                radius,
                start,
                axis,
            } => Edge::Circle {
                center: add(center, by),
                radius,
                start: add(start, by),
                axis,
            },
            Edge::Arc {
                center,
                radius,
                axis,
                from,
                to,
                sweep,
            } => Edge::Arc {
                center: add(center, by),
                radius,
                axis,
                from: add(from, by),
                to: add(to, by),
                sweep,
            },
            Edge::Ellipse {
                center,
                major,
                minor,
                axis,
                from,
                to,
                start,
                sweep,
            } => Edge::Ellipse {
                center: add(center, by),
                major,
                minor,
                axis,
                from: add(from, by),
                to: add(to, by),
                start,
                sweep,
            },
            Edge::Free(curve) => Edge::Free(curve.moved(by)),
        }
    }

    /// The lowest and the highest point of the edge above the plane through `origin` square to
    /// the unit `way`. An arc is taken for the part of its circle or ellipse it runs over: a
    /// shallow one belongs to a circle many times the size of the body.
    fn span(&self, origin: V3, way: V3) -> (f64, f64) {
        let height = |p: V3| dot(sub(p, origin), way);
        let (center, cosine, sine, first, sweep) = match self {
            Edge::Line { start, end } => {
                let (a, b) = (height(*start), height(*end));
                return (a.min(b), a.max(b));
            }
            Edge::Circle {
                center,
                radius,
                axis,
                ..
            } => {
                let (middle, reach) = (height(*center), radius * norm(cross(way, *axis)));
                return (middle - reach, middle + reach);
            }
            Edge::Arc {
                center,
                axis,
                from,
                sweep,
                ..
            } => {
                let arm = sub(*from, *center);
                (
                    center,
                    dot(arm, way),
                    dot(cross(*axis, arm), way),
                    0.0,
                    *sweep,
                )
            }
            Edge::Ellipse {
                center,
                major,
                minor,
                start,
                sweep,
                ..
            } => (center, dot(*major, way), dot(*minor, way), *start, *sweep),
            Edge::Free(curve) => {
                return curve
                    .along
                    .iter()
                    .map(|p| height(*p))
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), h| {
                        (low.min(h), high.max(h))
                    });
            }
        };
        // The height is `middle + reach cos(t - top)`: highest at `top`, lowest half a turn on.
        let (middle, reach, top) = (height(*center), cosine.hypot(sine), sine.atan2(cosine));
        let at = |t: f64| middle + reach * (t - top).cos();
        let (a, b) = (at(first), at(first + sweep));
        let (from, over) = (first.min(first + sweep), sweep.abs());
        let passes = |t: f64| (t - from).rem_euclid(TAU) <= over;
        (
            if passes(top + std::f64::consts::PI) {
                middle - reach
            } else {
                a.min(b)
            },
            if passes(top) {
                middle + reach
            } else {
                a.max(b)
            },
        )
    }

    /// Points whose box holds the edge: its ends, and for a round one a box around its circle.
    fn extremes(&self) -> Vec<V3> {
        match self {
            Edge::Line { start, end } => vec![*start, *end],
            Edge::Circle {
                center,
                radius,
                axis,
                ..
            }
            | Edge::Arc {
                center,
                radius,
                axis,
                ..
            } => {
                // How far the circle goes along each world axis.
                let reach = axis.map(|a| radius * (1.0 - a * a).max(0.0).sqrt());
                (0..8)
                    .map(|corner| {
                        let side = |bit: usize, r: f64| if corner >> bit & 1 == 0 { -r } else { r };
                        let [x, y, z] = reach;
                        add(*center, [side(0, x), side(1, y), side(2, z)])
                    })
                    .collect()
            }
            Edge::Ellipse {
                center,
                major,
                minor,
                ..
            } => {
                let [x, y, z] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
                    .map(|way| ellipse_reach(*major, *minor, way));
                (0..8)
                    .map(|corner| {
                        let side = |bit: usize, r: f64| if corner >> bit & 1 == 0 { -r } else { r };
                        add(*center, [side(0, x), side(1, y), side(2, z)])
                    })
                    .collect()
            }
            // A spline lies within the hull of its poles.
            Edge::Free(curve) => curve.poles.clone(),
        }
    }

    /// The edge's two ends; a circle has the point where it closes for both.
    fn ends(&self) -> (V3, V3) {
        match self {
            Edge::Line { start, end } => (*start, *end),
            Edge::Circle { start, .. } => (*start, *start),
            Edge::Arc { from, to, .. } | Edge::Ellipse { from, to, .. } => (*from, *to),
            Edge::Free(curve) => curve.ends(),
        }
    }
}

type Rows<'a> = std::collections::HashMap<&'a str, &'a Value>;

/// The edges of every loop of `face`, each with whether the loop runs against it.
fn boundary(
    face: &Value,
    (loops, coedges, edges, curves, vertices, points): (&Rows, &Rows, &Rows, &Rows, &Rows, &Rows),
) -> Result<Vec<(Edge, bool)>, String> {
    const BAD: &str = "its recorded result body has a cap boundary cadmpeg cannot read as lines, circular arcs, elliptical arcs and splines";
    let mut out = Vec::new();
    let ids = face
        .pointer("/loops/loops")
        .and_then(Value::as_array)
        .filter(|ids| !ids.is_empty())
        .ok_or(BAD)?;
    for loop_id in ids {
        let row = loops.get(loop_id.as_str().ok_or(BAD)?).ok_or(BAD)?;
        for coedge in row
            .pointer("/boundary/coedges")
            .and_then(Value::as_array)
            .ok_or(BAD)?
        {
            let coedge = coedges.get(coedge.as_str().ok_or(BAD)?).ok_or(BAD)?;
            let reversed = match coedge.get("sense").and_then(Value::as_str) {
                None | Some("forward") => false,
                Some("reversed") => true,
                Some(_) => return Err(BAD.to_owned()),
            };
            let edge_id = coedge.get("edge").and_then(Value::as_str).ok_or(BAD)?;
            let edge = edges.get(edge_id).ok_or(BAD)?;
            let curve = curves
                .get(
                    edge.pointer("/carrier/curve")
                        .and_then(Value::as_str)
                        .ok_or(BAD)?,
                )
                .and_then(|curve| curve.pointer("/geometry/value"))
                .ok_or(BAD)?;
            let end_point = |end: &str| -> Result<V3, String> {
                let vertex = vertices
                    .get(
                        edge.pointer(&format!("/ends/{end}"))
                            .and_then(Value::as_str)
                            .ok_or(BAD)?,
                    )
                    .ok_or(BAD)?;
                let point = points
                    .get(vertex.get("point").and_then(Value::as_str).ok_or(BAD)?)
                    .ok_or(BAD)?;
                v3(point.get("position")).ok_or_else(|| BAD.to_owned())
            };
            let (start, end) = (end_point("start")?, end_point("end")?);
            let range = edge
                .pointer("/carrier/param_range")
                .and_then(Value::as_array)
                .and_then(|range| Some((range.first()?.as_f64()?, range.get(1)?.as_f64()?)))
                .ok_or(BAD)?;
            let edge = match curve.get("kind").and_then(Value::as_str) {
                Some("line") => Edge::Line { start, end },
                Some("circle") => {
                    let center = v3(curve.get("center")).ok_or(BAD)?;
                    let axis = v3(curve.get("axis")).and_then(unit).ok_or(BAD)?;
                    let radius = curve.get("radius").and_then(Value::as_f64).ok_or(BAD)?;
                    let sweep = range.1 - range.0;
                    if (sweep.abs() - TAU).abs() <= 1e-9 {
                        let axis = scale(axis, sweep.signum());
                        Edge::Circle {
                            center,
                            radius,
                            start,
                            axis,
                        }
                    } else if sweep > 0.0 && sweep < TAU {
                        Edge::Arc {
                            center,
                            radius,
                            axis,
                            from: start,
                            to: end,
                            sweep,
                        }
                    } else {
                        return Err(BAD.to_owned());
                    }
                }
                // From the major direction towards `axis x major`, the parameter running
                // from the start vertex to the end vertex.
                Some("ellipse") => {
                    let center = v3(curve.get("center")).ok_or(BAD)?;
                    let axis = v3(curve.get("axis")).and_then(unit).ok_or(BAD)?;
                    let u = v3(curve.get("major_direction")).and_then(unit).ok_or(BAD)?;
                    let radius =
                        |key: &str| curve.get(key).and_then(Value::as_f64).filter(|r| *r > 0.0);
                    let (a, b) = (
                        radius("major_radius").ok_or(BAD)?,
                        radius("minor_radius").ok_or(BAD)?,
                    );
                    let sweep = range.1 - range.0;
                    let major = scale(u, a);
                    let minor = scale(cross(axis, u), b);
                    let meets =
                        |t: f64, p: V3| norm(sub(on_ellipse(center, major, minor, t), p)) <= NEAR;
                    if dot(u, axis).abs() > ANGLE
                        || !(sweep > 0.0 && sweep <= TAU + 1e-9)
                        || !meets(range.0, start)
                        || !meets(range.1, end)
                    {
                        return Err(BAD.to_owned());
                    }
                    Edge::Ellipse {
                        center,
                        major,
                        minor,
                        axis,
                        from: start,
                        to: end,
                        start: range.0,
                        sweep,
                    }
                }
                Some("nurbs") => {
                    let read = free::Curve::read(curve, [range.0, range.1]).ok_or(BAD)?;
                    let (first, last) = read.ends();
                    if norm(sub(first, start)) > NEAR || norm(sub(last, end)) > NEAR {
                        return Err(BAD.to_owned());
                    }
                    Edge::Free(read)
                }
                _ => return Err(BAD.to_owned()),
            };
            out.push((edge, reversed));
        }
    }
    if out.len() > 4096 {
        return Err(BAD.to_owned());
    }
    Ok(out)
}

/// A recorded body's volume and a bound on its error, both in mm³. The bound is zero unless
/// an edge runs off the cylinder of its face; whoever compares the volume has to count it as
/// part of the difference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Recorded {
    pub volume: f64,
    pub bound: f64,
}

/// The volume of a recorded body, from the boundary of its faces alone; `None` when it has a
/// face other than a plane or a cylinder bounded by lines along its axis and circles around it,
/// or when its faces do not close: the area vectors of a closed body add up to nothing.
pub(super) fn volume(body: &Value) -> Option<Recorded> {
    let tables = Tables::new(body, "").ok()?;
    let (mut flux, mut open, mut area, mut bound) = (0.0, [0.0; 3], 0.0, 0.0);
    // Near the body, so that its distance from the origin costs no precision.
    // Always the same point: another one changes the last digits of the result.
    let (_, base) = tables.points.iter().min_by_key(|(id, _)| **id)?;
    let base = v3(base.get("position"))?;
    for face in body.pointer("/topology/faces")?.as_array()? {
        let surface = tables
            .surfaces
            .get(face.get("surface")?.as_str()?)?
            .pointer("/geometry/value")?;
        let cylinder = match surface.get("kind")?.as_str()? {
            "plane" => None,
            "nurbs" => {
                let term = volume::nurbs_face(body, face, base)?;
                flux += term.flux;
                open = add(open, term.vector);
                area += norm(term.vector);
                continue;
            }
            "sphere" | "torus" => {
                let term = if surface.get("kind")?.as_str()? == "sphere" {
                    volume::sphere_face(body, face, surface, base)?
                } else {
                    volume::torus_face(body, face, surface, base)?
                };
                flux += term.flux;
                open = add(open, term.vector);
                area += norm(term.vector);
                continue;
            }
            "cylinder" => Some((
                sub(v3(surface.get("origin"))?, base),
                v3(surface.get("axis")).and_then(unit)?,
                surface.get("radius")?.as_f64()?,
            )),
            _ => return None,
        };
        let mut vector = [0.0; 3];
        let mut part = 0.0;
        // Elliptical and free edges are left to the integrators below, as curves not read here.
        let read = tables.oriented(face).and_then(|edges| {
            let integrated =
                |(edge, _): &(Edge, bool)| matches!(edge, Edge::Ellipse { .. } | Edge::Free(_));
            if edges.iter().any(integrated) {
                Err(String::new())
            } else {
                Ok(edges)
            }
        });
        let boundary = match read {
            Ok(boundary) => boundary,
            // A planar face along NURBS curves: its area vector is integrated numerically.
            Err(_) if cylinder.is_none() => {
                let vector = volume::boundary_vector(body, face, base)?;
                let origin = sub(v3(surface.get("origin"))?, base);
                flux += dot(origin, vector);
                open = add(open, vector);
                area += norm(vector);
                continue;
            }
            // A cylinder face along ellipses: integrated over its angle and height.
            Err(_) => {
                let (term, off) = volume::cylinder_face(body, face, surface, base)?;
                bound += off;
                flux += term.flux;
                open = add(open, term.vector);
                area += norm(term.vector);
                continue;
            }
        };
        for (edge, reversed) in boundary {
            let way = if reversed { -1.0 } else { 1.0 };
            match (cylinder, edge) {
                (None, Edge::Line { start, end }) => {
                    let moment = cross(sub(start, base), sub(end, base));
                    vector = add(vector, scale(moment, 0.5 * way));
                }
                (
                    None,
                    Edge::Arc {
                        center,
                        radius,
                        axis,
                        from,
                        to,
                        sweep,
                    },
                ) => {
                    let moment = cross(sub(center, base), sub(to, from));
                    let turn = scale(axis, radius * radius * sweep);
                    vector = add(vector, scale(add(moment, turn), 0.5 * way));
                }
                (None, Edge::Circle { radius, axis, .. }) => {
                    vector = add(
                        vector,
                        scale(axis, std::f64::consts::PI * radius * radius * way),
                    );
                }
                (_, Edge::Ellipse { .. } | Edge::Free(_)) => return None,
                (Some((_, axis, _)), Edge::Line { start, end }) => {
                    let along = sub(end, start);
                    if norm(cross(along, axis)) > ANGLE * norm(along) {
                        return None;
                    }
                }
                (Some((origin, axis, radius)), round) => {
                    // Stokes over angle and height: the patch is minus the sum, over its
                    // circles, of the height times the integral over the angle.
                    let (center, about, r, turn) = match round {
                        Edge::Arc {
                            center,
                            radius,
                            axis,
                            from,
                            to,
                            sweep,
                        } => (center, axis, radius, Some((from, to, sweep))),
                        Edge::Circle {
                            center,
                            radius,
                            axis,
                            ..
                        } => (center, axis, radius, None),
                        Edge::Line { .. } | Edge::Ellipse { .. } | Edge::Free(_) => return None,
                    };
                    let center = sub(center, base);
                    let off = sub(center, origin);
                    if norm(cross(about, axis)) > ANGLE
                        || (r - radius).abs() > NEAR
                        || norm(sub(off, scale(axis, dot(off, axis)))) > NEAR
                    {
                        return None;
                    }
                    let same = dot(about, axis).signum();
                    let height = dot(off, axis);
                    // The integral of the outward radial direction over the angle about `axis`.
                    let (angle, radial) = match turn {
                        None => (TAU * same, [0.0; 3]),
                        Some((from, to, sweep)) => (
                            sweep * same,
                            scale(cross(sub(to, from), axis), 1.0 / radius),
                        ),
                    };
                    let foot = sub(origin, scale(axis, dot(origin, axis)));
                    let weight = -height * radius * way;
                    vector = add(vector, scale(radial, weight));
                    part += weight * (dot(foot, radial) + radius * angle);
                }
            }
        }
        if cylinder.is_none() {
            let origin = sub(v3(surface.get("origin"))?, base);
            part = dot(origin, vector);
        }
        flux += part;
        open = add(open, vector);
        area += norm(vector);
    }
    let volume = flux / 3.0;
    // A bound of more than a tenth of what the comparisons allow says too little.
    (volume.is_finite()
        && volume > 0.0
        && norm(open) <= 1e-6 * area
        && bound <= 0.1 * crate::tolerances::VOLUME_RELATIVE * volume)
        .then_some(Recorded { volume, bound })
}

/// Whether every edge of `b` is an edge of `a` moved by `by`, and the counts agree.
fn congruent(a: &[Edge], b: &[Edge], by: V3) -> bool {
    let same = |p: &Edge, q: &Edge| match (p, q) {
        // Each end face stores its own fit of one curve.
        (Edge::Free(p), Edge::Free(q)) => p.same(q) || p.beside(q),
        _ => same_edge(p, q),
    };
    a.len() == b.len()
        && a.iter().all(|p| {
            let p = p.clone().moved(by);
            b.iter().filter(|q| same(&p, q)).count() == 1
        })
}

mod classify;
pub(in crate::history) mod free;
pub(super) use free::chords;
pub(super) mod volume;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(in crate::history) mod tests {
    /// The volume of a recorded body, without its bound.
    fn read(body: &Value) -> Option<f64> {
        volume(body).map(|found| found.volume)
    }

    use super::*;

    mod pool_tests;

    #[test]
    fn a_round_face_recorded_the_same_twice_stays() {
        fn face<'a>(row: &'a Value, recorded: &'a Value) -> Face<'a> {
            Face {
                row,
                recorded,
                plane: None,
                cylinder: None,
                round: None,
                conical: false,
                swept: None,
            }
        }
        let ring = |radius: f64| json!({"kind": "torus", "minor_radius": radius});
        let (one, two, other) = (ring(1.0), ring(1.0), ring(2.0));
        let (row, turned) = (json!({"sense": "forward"}), json!({"sense": "reversed"}));
        let side = |x: f64| {
            vec![Edge::Line {
                start: [0.0; 3],
                end: [x, 0.0, 0.0],
            }]
        };
        let (was, along) = ([face(&row, &one)], [side(1.0)]);
        let held = |now: Face, edges: &[Edge]| stays(&now, edges, &was, &along);
        assert!(held(face(&row, &two), &side(1.0)));
        assert!(!held(face(&row, &other), &side(1.0)));
        assert!(!held(face(&turned, &two), &side(1.0)));
        assert!(!held(face(&row, &two), &side(2.0)));
    }

    /// The straight edges round the corners given in the plane z = 0.
    fn outline(corners: &[[f64; 2]]) -> Vec<Edge> {
        let at = |k: usize| {
            let [x, y] = corners[k % corners.len()];
            [x, y, 0.0]
        };
        (0..corners.len())
            .map(|k| Edge::Line {
                start: at(k),
                end: at(k + 1),
            })
            .collect()
    }

    #[test]
    fn a_ring_too_small_to_be_the_profile_is_a_hole_of_the_loop_around_it() {
        let z = [0.0, 0.0, 1.0];
        let ring = |x: f64| Edge::Circle {
            center: [x, 5.0, 0.0],
            radius: 1.0,
            start: [x + 1.0, 5.0, 0.0],
            axis: z,
        };
        // A square with two rings inside and one beside it. The loops need no splitting, but
        // an edge running on past a corner keeps the rims from closing as they stand.
        let mut rims = outline(&[[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]]);
        rims.push(Edge::Line {
            start: [20.0, 0.0, 0.0],
            end: [25.0, 0.0, 0.0],
        });
        rims.extend([ring(5.0), ring(15.0), ring(30.0)]);
        let change = 200.0 - 2.0 * std::f64::consts::PI;
        let found = loops(&rims, z, 1.0, Some(change));
        let rings = |edges: &Vec<Edge>| {
            edges
                .iter()
                .filter(|e| matches!(e, Edge::Circle { .. }))
                .count()
        };
        assert_eq!(found.first().map(&rings), Some(2), "{found:?}");
        assert_eq!(found.first().map(Vec::len), Some(6));
        // A ring that touches a side from inside is a hole too.
        let mut rims = outline(&[[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]]);
        rims.push(Edge::Line {
            start: [20.0, 0.0, 0.0],
            end: [25.0, 0.0, 0.0],
        });
        rims.push(Edge::Line {
            start: [5.0, -2.0, 0.0],
            end: [5.0, 0.0, 0.0],
        });
        rims.push(Edge::Circle {
            center: [5.0, 1.0, 0.0],
            radius: 1.0,
            start: [6.0, 1.0, 0.0],
            axis: z,
        });
        let found = loops(&rims, z, 1.0, Some(200.0 - std::f64::consts::PI));
        assert_eq!(found.first().map(&rings), Some(1), "{found:?}");
    }

    /// A body with one face whose only edge is the elliptical arc from `from` to `to` in the
    /// plane square to `axis`, its major half axis of length 5 along `u`, its minor one of 2.
    fn elliptical(axis: V3, u: V3, from: f64, to: f64, ends: (V3, V3)) -> Value {
        let at = |p: V3| json!({"x": p[0], "y": p[1], "z": p[2]});
        json!({"topology": {
            "faces": [{"id": "f", "loops": {"loops": ["l"]}}],
            "surfaces": [],
            "loops": [{"id": "l", "boundary": {"coedges": ["c"]}}],
            "coedges": [{"id": "c", "edge": "e"}],
            "edges": [{"id": "e", "ends": {"start": "a", "end": "b"},
                "carrier": {"curve": "k", "param_range": [from, to]}}],
            "curves": [{"id": "k", "geometry": {"value": {"kind": "ellipse",
                "center": at([7.0, -3.0, 4.0]), "axis": at(axis), "major_direction": at(u),
                "major_radius": 5.0, "minor_radius": 2.0}}}],
            "vertices": [{"id": "a", "point": "p"}, {"id": "b", "point": "q"}],
            "points": [{"id": "p", "position": at(ends.0)}, {"id": "q", "position": at(ends.1)}],
        }})
    }

    /// The point at the parameter `t` of the ellipse of `elliptical`.
    fn ellipse_point(axis: V3, u: V3, t: f64) -> V3 {
        on_ellipse(
            [7.0, -3.0, 4.0],
            scale(u, 5.0),
            scale(cross(axis, u), 2.0),
            t,
        )
    }

    fn only_edge(body: &Value) -> Result<Edge, String> {
        let tables = Tables::new(body, WHY)?;
        let face = body.pointer("/topology/faces/0").ok_or(WHY)?;
        Ok(tables.boundary(face)?.remove(0))
    }

    #[test]
    fn an_elliptical_arc_is_drawn_through_its_ends_and_middle() {
        let (t0, t1) = (0.4, 1.9);
        // The sketch plane is square to z; the major axis is turned in it.
        let u = [30f64.to_radians().cos(), 30f64.to_radians().sin(), 0.0];
        for side in [1.0, -1.0] {
            let axis = [0.0, 0.0, side];
            let ends = (ellipse_point(axis, u, t0), ellipse_point(axis, u, t1));
            let edge = only_edge(&elliptical(axis, u, t0, t1, ends)).unwrap();
            let middle = ellipse_point(axis, u, (t0 + t1) / 2.0);
            assert!(norm(sub(arc_middle(&edge).unwrap(), middle)) < 1e-9);
            let Edge::Ellipse {
                center,
                major,
                minor,
                start,
                sweep,
                ..
            } = edge
            else {
                panic!("not an ellipse");
            };
            let drawn = elliptical_entity(
                json!({}),
                [major[0], major[1]],
                norm(minor),
                (start, sweep),
                side > 0.0,
            );
            let number = |key: &str| drawn[key].as_f64().unwrap();
            let (angle, a, b) = (
                number("major_angle"),
                number("major_radius"),
                number("minor_radius"),
            );
            // In the sketch the arc runs counter-clockwise from its first bound.
            let point = |t: f64| {
                let (x, y) = (a * t.cos(), b * t.sin());
                [
                    center[0] + x * angle.cos() - y * angle.sin(),
                    center[1] + x * angle.sin() + y * angle.cos(),
                    center[2],
                ]
            };
            let first = drawn["bounds"][0].as_f64().unwrap();
            let last = drawn["bounds"][1].as_f64().unwrap();
            assert!((last - first - (t1 - t0)).abs() < 1e-12);
            let (from, to) = if side > 0.0 { ends } else { (ends.1, ends.0) };
            assert!(norm(sub(point(first), from)) < 1e-9);
            assert!(norm(sub(point(last), to)) < 1e-9);
            assert!(norm(sub(point((first + last) / 2.0), middle)) < 1e-9);
        }
    }

    #[test]
    fn an_elliptical_edge_in_a_tilted_plane_is_read_and_is_a_rim_of_no_other_axis() {
        let half = std::f64::consts::FRAC_1_SQRT_2;
        let (axis, u) = ([half, 0.0, half], [half, 0.0, -half]);
        let (t0, t1) = (std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
        let ends = (ellipse_point(axis, u, t0), ellipse_point(axis, u, t1));
        let edge = only_edge(&elliptical(axis, u, t0, t1, ends)).unwrap();
        // The box around the whole ellipse holds the arc.
        for k in 0..=8 {
            let p = ellipse_point(axis, u, t0 + (t1 - t0) * f64::from(k) / 8.0);
            for way in 0..3 {
                let range: Vec<f64> = edge.extremes().iter().map(|q| q[way]).collect();
                assert!(range.iter().any(|q| *q <= p[way] + 1e-9));
                assert!(range.iter().any(|q| *q >= p[way] - 1e-9));
            }
        }
        assert_eq!(
            rim_height(&edge, axis),
            Ok(Some(dot([7.0, -3.0, 4.0], axis)))
        );
        // The plane holds the y axis: along it the edge is no rim.
        assert_eq!(rim_height(&edge, [0.0, 1.0, 0.0]), Ok(None));
        assert!(rim_height(&edge, [0.0, 0.0, 1.0]).is_err());
    }

    #[test]
    fn an_elliptical_edge_is_refused_unless_its_range_runs_between_its_ends() {
        let (axis, u) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let ends = (ellipse_point(axis, u, 0.0), ellipse_point(axis, u, 1.0));
        assert!(only_edge(&elliptical(axis, u, 0.0, 1.0, ends)).is_ok());
        for (from, to) in [(0.0, 1.2), (1.0, 0.0)] {
            assert!(only_edge(&elliptical(axis, u, from, to, ends)).is_err());
        }
    }

    #[test]
    fn one_elliptical_arc_is_the_same_however_its_axes_are_named() {
        let (axis, u) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let ends = (ellipse_point(axis, u, 0.3), ellipse_point(axis, u, 1.4));
        let edge = only_edge(&elliptical(axis, u, 0.3, 1.4, ends)).unwrap();
        // The major axis named the other way round: half a turn later in the parameter.
        let pi = std::f64::consts::PI;
        let turned = elliptical(axis, scale(u, -1.0), 0.3 + pi, 1.4 + pi, ends);
        assert!(same_edge(&edge, &only_edge(&turned).unwrap()));
        // The rest of the ellipse between the same ends is another edge.
        let rest = elliptical(axis, u, 1.4, 0.3 + TAU, (ends.1, ends.0));
        assert!(!same_edge(&edge, &only_edge(&rest).unwrap()));
    }

    #[test]
    fn end_faces_are_compared_along_ellipses_and_free_curves() {
        let (axis, u, by) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 0.0, 4.0]);
        let ends = (ellipse_point(axis, u, 0.3), ellipse_point(axis, u, 1.4));
        let arc = only_edge(&elliptical(axis, u, 0.3, 1.4, ends)).unwrap();
        let free = |poles: &[V3], knots: Value, range: [f64; 2]| {
            let point = |[x, y, z]: &V3| json!({"x": x, "y": y, "z": z});
            let points: Vec<Value> = poles.iter().map(point).collect();
            let curve = json!({"degree": 2, "knots": knots, "poles": {"points": points}});
            Edge::Free(free::Curve::read(&curve, range).unwrap())
        };
        let (a, b, c) = ([0.0, 0.0, 0.0], [5.0, 8.0, 0.0], [10.0, 0.0, 0.0]);
        let whole = free(&[a, b, c], json!([0, 0, 0, 1, 1, 1]), [0.0, 1.0]);
        // The same arch with a knot in its middle, run from the other end.
        let split = [c, [7.5, 4.0, 0.0], [2.5, 4.0, 0.0], a];
        let split = free(&split, json!([0, 0, 0, 1, 2, 2, 2]), [0.0, 2.0]);
        let lower = free(
            &[a, [5.0, 7.9, 0.0], c],
            json!([0, 0, 0, 1, 1, 1]),
            [0.0, 1.0],
        );
        let up = |edge: &Edge| edge.clone().moved(by);
        assert!(congruent(
            &[arc.clone(), whole.clone()],
            &[up(&split), up(&arc)],
            by
        ));
        assert!(!congruent(
            &[arc.clone(), whole],
            &[up(&lower), up(&arc)],
            by
        ));
    }

    #[test]
    fn an_arc_reaches_as_far_as_the_part_of_its_circle_it_runs_over() {
        let (axis, x, y) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let at = |t: f64| [100.0 * t.cos(), 100.0 * t.sin(), 0.0];
        let arc = |from: f64, sweep: f64| Edge::Arc {
            center: [0.0; 3],
            radius: 100.0,
            axis,
            from: at(from),
            to: at(from + sweep),
            sweep,
        };
        let near = |found: (f64, f64), low: f64, high: f64| {
            assert!(
                (found.0 - low).abs() < 1e-9 && (found.1 - high).abs() < 1e-9,
                "{found:?} is not {low} to {high}"
            );
        };
        // A shallow arc across the x axis: its highest point is between its ends.
        near(
            arc(-0.1, 0.3).span([0.0; 3], x),
            100.0 * 0.2_f64.cos(),
            100.0,
        );
        near(
            arc(-0.1, 0.3).span([0.0; 3], y),
            -100.0 * 0.1_f64.sin(),
            100.0 * 0.2_f64.sin(),
        );
        near(
            arc(3.0, 0.3).span([10.0, 0.0, 0.0], x),
            -110.0,
            100.0 * 3.3_f64.cos() - 10.0,
        );
        let ellipse = Edge::Ellipse {
            center: [0.0; 3],
            major: scale(x, 100.0),
            minor: scale(y, 50.0),
            axis,
            from: [0.0, 50.0, 0.0],
            to: [-100.0, 0.0, 0.0],
            start: std::f64::consts::FRAC_PI_2,
            sweep: std::f64::consts::FRAC_PI_2,
        };
        near(ellipse.span([0.0; 3], x), -100.0, 0.0);
        near(ellipse.span([0.0; 3], y), 0.0, 50.0);
    }

    #[test]
    fn a_plane_past_a_body_or_along_its_side_leaves_it_whole() {
        let body = block("test:feature#1", 10.0, 6.0, 4.0);
        let x = [1.0, 0.0, 0.0];
        for (at, clear) in [(-3.0, true), (0.0, true), (5.0, false), (10.0, true)] {
            assert_eq!(beside(&body, [at, 0.0, 0.0], x), clear, "{at}");
        }
        // What cannot be read is not said to stay whole.
        assert!(!beside(&json!({}), [-3.0, 0.0, 0.0], x));
        let z = [0.0, 0.0, 1.0];
        let point = point_square_to(&body, z).unwrap();
        assert!((0.1..9.9).contains(&point[0]) && (0.1..5.9).contains(&point[1]));
        let slant = unit([1.0, 1.0, 0.0]).unwrap();
        assert!(point_square_to(&body, slant).is_none());
    }

    /// The recorded body of a box `x` by `y` by `z` from the origin.
    pub(in crate::history) fn block(feature: &str, x: f64, y: f64, z: f64) -> Value {
        let corner = |i: usize| {
            [
                if i & 1 == 0 { 0.0 } else { x },
                if i & 2 == 0 { 0.0 } else { y },
                if i & 4 == 0 { 0.0 } else { z },
            ]
        };
        let points: Vec<Value> = (0..8)
            .map(|i| {
                let p = corner(i);
                json!({"id": format!("p-{i}"), "position": {"x": p[0], "y": p[1], "z": p[2]}})
            })
            .collect();
        let vertices: Vec<Value> = (0..8)
            .map(|i| json!({"id": format!("v-{i}"), "point": format!("p-{i}")}))
            .collect();
        let pairs = [
            (0, 1),
            (2, 3),
            (4, 5),
            (6, 7),
            (0, 2),
            (1, 3),
            (4, 6),
            (5, 7),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];
        let mut curves = Vec::new();
        let mut edges = Vec::new();
        for (k, (a, b)) in pairs.iter().enumerate() {
            let (p, q) = (corner(*a), corner(*b));
            let d = unit(sub(q, p)).unwrap();
            curves.push(
                json!({"id": format!("c-{k}"), "geometry": {"kind": "solved", "value": {
                "kind": "line", "origin": {"x": p[0], "y": p[1], "z": p[2]},
                "direction": {"x": d[0], "y": d[1], "z": d[2]}}}}),
            );
            edges.push(json!({"id": format!("e-{k}"),
                "carrier": {"curve": format!("c-{k}"), "param_range": [0.0, norm(sub(q, p))]},
                "ends": {"start": format!("v-{a}"), "end": format!("v-{b}")}}));
        }
        // Faces: -z, +z, -y, +y, -x, +x with the edges that bound them.
        let faces = [
            ([0.0, 0.0, -1.0], [0.0, 0.0, 0.0], [0, 1, 4, 5]),
            ([0.0, 0.0, 1.0], [0.0, 0.0, z], [2, 3, 6, 7]),
            ([0.0, -1.0, 0.0], [0.0, 0.0, 0.0], [0, 2, 8, 9]),
            ([0.0, 1.0, 0.0], [0.0, y, 0.0], [1, 3, 10, 11]),
            ([-1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [4, 6, 8, 10]),
            ([1.0, 0.0, 0.0], [x, 0.0, 0.0], [5, 7, 9, 11]),
        ];
        let (mut surfaces, mut rows, mut loops, mut coedges) = (vec![], vec![], vec![], vec![]);
        for (k, (n, o, bounds)) in faces.iter().enumerate() {
            surfaces.push(
                json!({"id": format!("s-{k}"), "geometry": {"kind": "solved", "value": {
                "kind": "plane", "normal": {"x": n[0], "y": n[1], "z": n[2]},
                "origin": {"x": o[0], "y": o[1], "z": o[2]}}}}),
            );
            rows.push(json!({"id": format!("f-{}", k + 1), "sense": "forward",
                "surface": format!("s-{k}"), "loops": {"kind": "unspecified", "loops": [format!("l-{k}")]}}));
            let ids: Vec<String> = bounds.iter().map(|e| format!("ce-{k}-{e}")).collect();
            // The loop runs counter-clockwise about the face's outward normal.
            let middle = scale(
                bounds.iter().fold([0.0; 3], |sum, e| {
                    add(sum, add(corner(pairs[*e].0), corner(pairs[*e].1)))
                }),
                0.125,
            );
            for e in bounds {
                let (p, q) = (corner(pairs[*e].0), corner(pairs[*e].1));
                let with = dot(cross(sub(p, middle), sub(q, middle)), *n) > 0.0;
                coedges.push(
                    json!({"id": format!("ce-{k}-{e}"), "edge": format!("e-{e}"),
                    "sense": if with { "forward" } else { "reversed" }}),
                );
            }
            loops.push(json!({"id": format!("l-{k}"), "boundary": {"coedges": ids}}));
        }
        json!({"id": format!("body-{feature}"), "produced_by": feature, "topology": {
            "body": {"transform": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]},
            "surfaces": surfaces, "faces": rows, "loops": loops, "coedges": coedges,
            "edges": edges, "curves": curves, "vertices": vertices, "points": points}})
    }

    fn blind(length: f64, op: &str) -> Value {
        json!({"op": op, "extent": {"kind": "one_sided", "side": {"termination":
            {"kind": "blind", "length": length}}}, "start": {"kind": "profile_plane"},
            "direction": {"kind": "profile_normal"}})
    }

    #[test]
    fn a_hole_touching_a_side_of_its_region_shares_its_loop() {
        let line = |k: u32, a: [f64; 2], b: [f64; 2]| {
            json!({"id": format!("e{k}"), "construction": false, "geometry": {"kind": "line",
                "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}})
        };
        // A square whose left side is split where the circle touches it.
        let mut entities = vec![
            line(0, [0.0, 0.0], [10.0, 0.0]),
            line(1, [10.0, 0.0], [10.0, 8.0]),
            line(2, [10.0, 8.0], [0.0, 8.0]),
            line(3, [0.0, 8.0], [0.0, 4.0]),
            line(4, [0.0, 4.0], [0.0, 0.0]),
            json!({"id": "e5", "construction": false, "geometry": {"kind": "circle",
                "center": {"u": 2.0, "v": 4.0}, "radius": 2.0}}),
        ];
        let pick = |entities: &[Value]| {
            let (_, mapped) = synthesized(
                1,
                "Sketch",
                ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
                entities,
            )
            .unwrap();
            super::nested_selection(entities, &mapped).unwrap()
        };
        let selection = pick(&entities);
        assert_eq!(selection["type"], "curves");
        assert_eq!(selection["loops"].as_array().unwrap().len(), 1);
        assert_eq!(selection["loops"][0].as_array().unwrap().len(), 6);
        // A circle beside the square is a region of its own.
        entities[5]["geometry"]["center"]["u"] = json!(-2.0);
        assert_eq!(pick(&entities), json!({"type": "all"}));
    }

    #[test]
    fn a_loop_inside_another_is_taken_as_its_hole() {
        let line = |k: u32, a: [f64; 2], b: [f64; 2]| {
            json!({"id": format!("e{k}"), "construction": false, "geometry": {"kind": "line",
                "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}})
        };
        let entities = vec![
            line(0, [0.0, 0.0], [10.0, 0.0]),
            line(1, [10.0, 8.0], [10.0, 0.0]),
            line(2, [10.0, 8.0], [0.0, 8.0]),
            line(3, [0.0, 8.0], [0.0, 0.0]),
            json!({"id": "e4", "construction": false, "geometry": {"kind": "circle",
                "center": {"u": 4.0, "v": 3.0}, "radius": 1.0}}),
        ];
        let (_, mapped) = synthesized(
            1,
            "Sketch",
            ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            &entities,
        )
        .unwrap();
        let selection = super::nested_selection(&entities, &mapped).unwrap();
        assert_eq!(selection["type"], "whole_boundaries");
        assert_eq!(selection["profiles"].as_array().unwrap().len(), 1);
        assert_eq!(
            selection["profiles"][0]["outer"].as_array().unwrap().len(),
            4
        );
        assert_eq!(
            selection["profiles"][0]["holes"].as_array().unwrap().len(),
            1
        );
    }

    #[test]
    fn a_new_body_prism_gives_its_end_face_as_the_profile() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&model);
        let feature = json!({"id": "extrude"});
        let (key, selection) = map(&feature, &blind(4.0, "new_body"), &mut ctx).unwrap();
        assert_eq!(selection, json!({"type": "all"}));
        let sketch = ctx.sketches.get(&key).unwrap();
        assert!((sketch.normal[2].abs() - 1.0).abs() < 1e-9);
        assert_eq!(ctx.extra.len(), 1);
        assert_eq!(
            ctx.extra[0]["sketch"]["curves"].as_array().unwrap().len(),
            4
        );
        assert_eq!(ctx.measured, Some(KIND));
    }

    #[test]
    fn the_volume_of_a_recorded_body_is_read_from_its_faces() {
        let body = block("extrude", 10.0, 6.0, 4.0);
        assert!((read(&body).unwrap() - 240.0).abs() < 1e-9);
        // A face that is missing leaves the body open.
        let mut open = body.clone();
        open["topology"]["faces"].as_array_mut().unwrap().pop();
        assert_eq!(read(&open), None);
        // So does a loop that runs the wrong way around.
        let mut turned = body;
        turned["topology"]["coedges"][0]["sense"] = json!("unknown");
        assert_eq!(read(&turned), None);
    }

    /// A quarter, a half or a full cylinder of radius 2 and height 5 away from the origin,
    /// closed by flat faces, standing on a circle about `up`.
    fn round(turn: f64, up: f64) -> Value {
        let (r, h, c) = (2.0, 5.0, [7.0, -3.0, 1.0]);
        let whole = (turn - TAU).abs() < 1e-12;
        let rim = |angle: f64, z: f64| add(c, [r * angle.cos(), r * angle.sin(), z]);
        // A circle about -z runs the other way: its arc starts where the other one ends.
        let (first, last) = if up > 0.0 { (0.0, turn) } else { (turn, 0.0) };
        let vertices = [
            rim(first, 0.0),
            rim(last, 0.0),
            rim(first, h),
            rim(last, h),
            c,
            add(c, [0.0, 0.0, h]),
        ];
        let line = |a: usize, b: usize| (json!({"kind": "line"}), a, b, 1.0);
        let circle = |z: f64, a: usize, b: usize| {
            (
                json!({"kind": "circle", "radius": r,
                    "center": {"x": c[0], "y": c[1], "z": c[2] + z},
                    "axis": {"x": 0.0, "y": 0.0, "z": up}}),
                a,
                b,
                turn,
            )
        };
        let edges = [
            circle(0.0, 0, if whole { 0 } else { 1 }),
            circle(h, 2, if whole { 2 } else { 3 }),
            line(0, 2),
            line(1, 3),
            line(4, 5),
            line(4, 0),
            line(4, 1),
            line(5, 2),
            line(5, 3),
        ];
        let plane = |at: usize| {
            let p = vertices[at];
            json!({"kind": "plane", "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
                "origin": {"x": p[0], "y": p[1], "z": p[2]}})
        };
        let side = json!({"kind": "cylinder", "radius": r, "axis": {"x": 0.0, "y": 0.0, "z": 1.0},
            "origin": {"x": c[0], "y": c[1], "z": c[2] - 11.0}});
        // Each face: its surface and its loops, an edge with whether the loop runs along it
        // for a circle about +z.
        let faces: Vec<(Value, Loops)> = if whole {
            vec![
                (plane(4), vec![vec![(0, false)]]),
                (plane(5), vec![vec![(1, true)]]),
                (side, vec![vec![(0, true)], vec![(1, false)]]),
            ]
        } else {
            vec![
                (plane(4), vec![vec![(0, false), (5, false), (6, true)]]),
                (plane(5), vec![vec![(1, true), (7, true), (8, false)]]),
                (
                    side,
                    vec![vec![(0, true), (3, true), (1, false), (2, false)]],
                ),
                (
                    plane(4),
                    vec![vec![(5, true), (2, true), (7, false), (4, false)]],
                ),
                (
                    plane(4),
                    vec![vec![(6, false), (4, true), (8, true), (3, false)]],
                ),
            ]
        };
        let (mut surfaces, mut rows, mut loops, mut coedges) = (vec![], vec![], vec![], vec![]);
        for (k, (surface, rings)) in faces.iter().enumerate() {
            surfaces.push(json!({"id": format!("s-{k}"), "geometry": {"value": surface}}));
            let mut ids = Vec::new();
            for (j, ring) in rings.iter().enumerate() {
                let mut uses = Vec::new();
                for (e, along) in ring {
                    // Turning the axis over swaps the two ends of every arc, so the vertical
                    // and radial edges at them swap their places in the loops too.
                    let (e, along) = if up > 0.0 {
                        (*e, *along)
                    } else {
                        match e {
                            0 | 1 => (*e, !along),
                            2 => (3, *along),
                            3 => (2, *along),
                            5 => (6, *along),
                            6 => (5, *along),
                            7 => (8, *along),
                            8 => (7, *along),
                            _ => (*e, *along),
                        }
                    };
                    let id = format!("ce-{k}-{j}-{e}");
                    coedges.push(json!({"id": id, "edge": format!("e-{e}"),
                        "sense": if along { "forward" } else { "reversed" }}));
                    uses.push(id);
                }
                loops.push(json!({"id": format!("l-{k}-{j}"), "boundary": {"coedges": uses}}));
                ids.push(format!("l-{k}-{j}"));
            }
            rows.push(json!({"id": format!("f-{k}"), "surface": format!("s-{k}"),
                "loops": {"loops": ids}}));
        }
        let table =
            |row: &dyn Fn(usize) -> Value, count: usize| (0..count).map(row).collect::<Vec<_>>();
        json!({"topology": {
            "body": {"transform": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]},
            "surfaces": surfaces, "faces": rows, "loops": loops, "coedges": coedges,
            "edges": table(&|e| json!({"id": format!("e-{e}"),
                "carrier": {"curve": format!("c-{e}"), "param_range": [0.0, edges[e].3]},
                "ends": {"start": format!("v-{}", edges[e].1), "end": format!("v-{}", edges[e].2)}}), 9),
            "curves": table(&|e| json!({"id": format!("c-{e}"), "geometry": {"value": edges[e].0}}), 9),
            "vertices": table(&|v| json!({"id": format!("v-{v}"), "point": format!("p-{v}")}), 6),
            "points": table(&|v| json!({"id": format!("p-{v}"), "position":
                {"x": vertices[v][0], "y": vertices[v][1], "z": vertices[v][2]}}), 6)}})
    }

    #[test]
    fn the_volume_of_round_bodies_is_exact() {
        for up in [1.0, -1.0] {
            for turn in [TAU / 4.0, TAU / 2.0, 2.5, TAU] {
                let found = read(&round(turn, up));
                // Half the angle times the squared radius times the height.
                let want = turn / 2.0 * 4.0 * 5.0;
                assert!(
                    found.is_some_and(|v| (v - want).abs() < 1e-9 * want),
                    "{turn} about {up}: {found:?}, not {want}"
                );
            }
        }
        // A face of another kind is not measured.
        let mut cone = round(TAU, 1.0);
        cone["topology"]["surfaces"][2]["geometry"]["value"]["kind"] = json!("cone");
        assert_eq!(read(&cone), None);
    }

    /// The full cylinder of `round`, cut at the top by a plane that is tilted by `tilt` about
    /// the y axis through the middle of the top circle, so that the rim is an ellipse.
    fn oblique(tilt: f64) -> Value {
        let mut body = round(TAU, 1.0);
        let (r, h, c) = (2.0, 5.0, [7.0, -3.0, 1.0]);
        let k = tilt.tan();
        let long = (1.0 + k * k).sqrt();
        body["topology"]["curves"][1]["geometry"]["value"] = json!({"kind": "ellipse",
            "center": {"x": c[0], "y": c[1], "z": c[2] + h},
            "axis": {"x": -k / long, "y": 0.0, "z": 1.0 / long},
            "major_direction": {"x": 1.0 / long, "y": 0.0, "z": k / long},
            "major_radius": r * long, "minor_radius": r});
        body["topology"]["points"][2]["position"]["z"] = json!(c[2] + h + k * r);
        body["topology"]["surfaces"][1]["geometry"]["value"]["normal"] =
            json!({"x": -k / long, "y": 0.0, "z": 1.0 / long});
        body
    }

    /// The loops of a face, as `(edge, along)`.
    type Loops = Vec<Vec<(usize, bool)>>;

    /// A closed body from its faces (a surface and its loops of `(edge, along)`), its edges
    /// (curve, parameter end, start vertex, end vertex) and its vertices.
    fn assemble(
        faces: Vec<(Value, Loops)>,
        edges: Vec<(Value, f64, usize, usize)>,
        vertices: Vec<V3>,
    ) -> Value {
        let (mut surfaces, mut rows, mut loops, mut coedges) = (vec![], vec![], vec![], vec![]);
        for (k, (surface, rings)) in faces.iter().enumerate() {
            surfaces.push(json!({"id": format!("s-{k}"), "geometry": {"value": surface}}));
            let mut ids = Vec::new();
            for (j, ring) in rings.iter().enumerate() {
                let mut uses = Vec::new();
                for (e, along) in ring {
                    let id = format!("ce-{k}-{j}-{e}");
                    coedges.push(json!({"id": id, "edge": format!("e-{e}"),
                        "sense": if *along { "forward" } else { "reversed" }}));
                    uses.push(id);
                }
                loops.push(json!({"id": format!("l-{k}-{j}"), "boundary": {"coedges": uses}}));
                ids.push(format!("l-{k}-{j}"));
            }
            rows.push(json!({"id": format!("f-{k}"), "surface": format!("s-{k}"),
                "loops": {"loops": ids}}));
        }
        let table =
            |row: &dyn Fn(usize) -> Value, count: usize| (0..count).map(row).collect::<Vec<_>>();
        json!({"topology": {
            "body": {"transform": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]},
            "surfaces": surfaces, "faces": rows, "loops": loops, "coedges": coedges,
            "edges": table(&|e| json!({"id": format!("e-{e}"),
                "carrier": {"curve": format!("c-{e}"), "param_range": [0.0, edges[e].1]},
                "ends": {"start": format!("v-{}", edges[e].2), "end": format!("v-{}", edges[e].3)}}), edges.len()),
            "curves": table(&|e| json!({"id": format!("c-{e}"), "geometry": {"value": edges[e].0}}), edges.len()),
            "vertices": table(&|v| json!({"id": format!("v-{v}"), "point": format!("p-{v}")}), vertices.len()),
            "points": table(&|v| json!({"id": format!("p-{v}"), "position":
                {"x": vertices[v][0], "y": vertices[v][1], "z": vertices[v][2]}}), vertices.len())}})
    }

    fn xyz(p: V3) -> Value {
        json!({"x": p[0], "y": p[1], "z": p[2]})
    }

    /// The cap of a sphere of radius 5 above a plane 3 over its centre, closed by a disc.
    fn cap(axis: V3) -> Value {
        let (c, r, d) = ([3.0, -2.0, 1.0], 5.0_f64, 3.0);
        let rim = (r * r - d * d).sqrt();
        let on = add(c, [0.0, 0.0, d]);
        let circle = json!({"kind": "circle", "radius": rim, "center": xyz(on),
            "axis": {"x": 0.0, "y": 0.0, "z": 1.0}});
        let sphere = json!({"kind": "sphere", "radius": r, "center": xyz(c), "axis": xyz(axis),
            "ref_direction": {"x": 1.0, "y": 0.0, "z": 0.0}});
        let disc =
            json!({"kind": "plane", "normal": {"x": 0.0, "y": 0.0, "z": -1.0}, "origin": xyz(on)});
        assemble(
            vec![
                (sphere, vec![vec![(0, true)]]),
                (disc, vec![vec![(0, false)]]),
            ],
            vec![(circle, TAU, 0, 0)],
            vec![add(on, [rim, 0.0, 0.0])],
        )
    }

    #[test]
    fn the_volume_of_a_spherical_cap_is_integrated() {
        let (r, h) = (5.0, 2.0);
        let want = std::f64::consts::PI * h * h * (3.0 * r - h) / 3.0;
        // The axis along the cut needs another frame, one across it can be used as it is.
        for axis in [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 0.6, 0.8]] {
            let found = read(&cap(axis));
            assert!(
                found.is_some_and(|v| (v - want).abs() < 1e-9 * want),
                "{axis:?}: {found:?}"
            );
        }
        // Without its disc the cap is open.
        let mut open = cap([0.0, 0.0, 1.0]);
        open["topology"]["faces"].as_array_mut().unwrap().pop();
        assert_eq!(read(&open), None);
        // A rim that is not on the sphere is refused.
        let mut loose = cap([0.0, 0.0, 1.0]);
        loose["topology"]["surfaces"][0]["geometry"]["value"]["radius"] = json!(5.1);
        assert_eq!(read(&loose), None);
    }

    /// The top of a ring of tube radius 2 about a circle of radius 6, cut by a plane through
    /// the tube 0.4 radians above its middle, closed by a flat annulus.
    fn ring_top() -> Value {
        let (c, big, small, p) = ([1.0, 2.0, -1.0], 6.0, 2.0, 0.4_f64);
        let (outer, inner) = (big + small * p.cos(), big - small * p.cos());
        let on = add(c, [0.0, 0.0, small * p.sin()]);
        let circle = |radius: f64| {
            json!({"kind": "circle", "radius": radius, "center": xyz(on),
            "axis": {"x": 0.0, "y": 0.0, "z": 1.0}})
        };
        let torus = json!({"kind": "torus", "center": xyz(c), "axis": {"x": 0.0, "y": 0.0, "z": 1.0},
            "major_radius": big, "minor_radius": small,
            "ref_direction": {"x": 1.0, "y": 0.0, "z": 0.0}});
        let plane =
            json!({"kind": "plane", "normal": {"x": 0.0, "y": 0.0, "z": -1.0}, "origin": xyz(on)});
        assemble(
            vec![
                (torus, vec![vec![(0, true)], vec![(1, false)]]),
                (plane, vec![vec![(0, false)], vec![(1, true)]]),
            ],
            vec![(circle(outer), TAU, 0, 0), (circle(inner), TAU, 1, 1)],
            vec![add(on, [outer, 0.0, 0.0]), add(on, [inner, 0.0, 0.0])],
        )
    }

    #[test]
    fn the_volume_of_a_torus_segment_is_integrated() {
        // Pappus: the segment of the tube's disc turns about the axis at its own centre line.
        let alpha = std::f64::consts::PI - 0.8;
        let want = TAU * 6.0 * 4.0 * (alpha - alpha.sin()) / 2.0;
        let found = read(&ring_top());
        assert!(
            found.is_some_and(|v| (v - want).abs() < 1e-9 * want),
            "{found:?}, not {want}"
        );
        // A tube that would cross itself is not measured.
        let mut spindle = ring_top();
        spindle["topology"]["surfaces"][0]["geometry"]["value"]["major_radius"] = json!(1.5);
        assert_eq!(read(&spindle), None);
    }

    /// The ellipse of `oblique` as a rational NURBS curve of four quadratic arcs.
    fn nurbs_ellipse(curve: &Value) -> Value {
        let at = |key: &str| v3(curve.get(key)).unwrap();
        let (center, axis, u) = (at("center"), at("axis"), at("major_direction"));
        let a = scale(u, curve["major_radius"].as_f64().unwrap());
        let b = scale(cross(axis, u), curve["minor_radius"].as_f64().unwrap());
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let (p, m) = (|k: f64| k, |k: f64| -k);
        let corners = [
            (p(1.0), p(0.0), 1.0),
            (p(1.0), p(1.0), w),
            (p(0.0), p(1.0), 1.0),
            (m(1.0), p(1.0), w),
            (m(1.0), p(0.0), 1.0),
            (m(1.0), m(1.0), w),
            (p(0.0), m(1.0), 1.0),
            (p(1.0), m(1.0), w),
            (p(1.0), p(0.0), 1.0),
        ];
        let points: Vec<Value> = corners
            .iter()
            .map(|(x, y, weight)| {
                let point = add(center, add(scale(a, *x), scale(b, *y)));
                json!({"point": xyz(point), "weight": weight})
            })
            .collect();
        json!({"kind": "nurbs", "degree": 2, "periodic": false,
            "knots": [0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0, 4.0, 4.0, 4.0],
            "poles": {"kind": "rational", "points": points}})
    }

    #[test]
    fn a_cylinder_cut_along_a_nurbs_curve_is_integrated_and_checked() {
        let want = std::f64::consts::PI * 4.0 * 5.0;
        let mut body = oblique(0.3);
        let curve = nurbs_ellipse(&body["topology"]["curves"][1]["geometry"]["value"]);
        body["topology"]["curves"][1]["geometry"]["value"] = curve;
        body["topology"]["edges"][1]["carrier"]["param_range"] = json!([0.0, 4.0]);
        let found = read(&body);
        assert!(
            found.is_some_and(|v| (v - want).abs() < 1e-8 * want),
            "{found:?}"
        );
        // A curve that does not run from its vertex to itself is refused.
        let mut off = body.clone();
        off["topology"]["points"][2]["position"]["z"] = json!(7.0);
        assert_eq!(read(&off), None);
        // So is one that stays on the cylinder and leaves the plane it cuts.
        let mut bent = body.clone();
        bent["topology"]["curves"][1]["geometry"]["value"]["poles"]["points"][2]["point"]["z"] =
            json!(9.0);
        assert_eq!(read(&bent), None);
        // So is one that leaves the cylinder.
        let mut loose = body;
        loose["topology"]["curves"][1]["geometry"]["value"]["poles"]["points"][2]["point"]["y"] =
            json!(5.0);
        assert_eq!(read(&loose), None);
    }

    /// Every length of a body times `s`.
    fn grown(value: &mut Value, s: f64) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(|item| grown(item, s)),
            Value::Object(map) => {
                for (key, item) in map.iter_mut() {
                    if ["position", "origin", "center", "point"].contains(&key.as_str())
                        && item.get("x").is_some()
                    {
                        for axis in ["x", "y", "z"] {
                            item[axis] = json!(item[axis].as_f64().unwrap() * s);
                        }
                    } else if let Some(length) = item.as_f64().filter(|_| key.ends_with("radius")) {
                        *item = json!(length * s);
                    } else {
                        grown(item, s);
                    }
                }
            }
            _ => {}
        }
    }

    /// A cylinder of radius 20 cut obliquely along a NURBS curve, with one quarter of the
    /// curve bowed off the cylinder within the cutting plane, by about `11.7 * out` mm.
    fn bowed(out: f64) -> Value {
        let mut body = oblique(0.3);
        let mut curve = nurbs_ellipse(&body["topology"]["curves"][1]["geometry"]["value"]);
        let center = v3(body["topology"]["curves"][1]["geometry"]["value"].get("center")).unwrap();
        let pole = &mut curve["poles"]["points"][1]["point"];
        let moved = add(
            center,
            scale(sub(v3(Some(pole)).unwrap(), center), 1.0 + out),
        );
        *pole = xyz(moved);
        body["topology"]["curves"][1]["geometry"]["value"] = curve;
        body["topology"]["edges"][1]["carrier"]["param_range"] = json!([0.0, 4.0]);
        grown(&mut body, 10.0);
        body
    }

    #[test]
    fn an_edge_slightly_off_its_cylinder_is_read_with_a_bound() {
        let want = std::f64::consts::PI * 400.0 * 50.0;
        let exact = volume(&bowed(0.0)).unwrap();
        assert_eq!(exact.bound, 0.0);
        assert!((exact.volume - want).abs() < 1e-9 * want, "{exact:?}");
        let off = bowed(1e-5);
        let found = volume(&off).unwrap();
        assert!(found.bound > 0.0, "{found:?}");
        assert!(
            (found.volume - want).abs() <= found.bound,
            "{found:?}, not {want}"
        );
        // The strips close the surface: the area vectors of the faces add up to nothing.
        let base = v3(off["topology"]["points"][0].get("position")).unwrap();
        let mut open = [0.0; 3];
        for (k, face) in off["topology"]["faces"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let surface = &off["topology"]["surfaces"][k]["geometry"]["value"];
            let vector = if surface["kind"] == "cylinder" {
                volume::cylinder_face(&off, face, surface, base)
                    .unwrap()
                    .0
                    .vector
            } else {
                volume::boundary_vector(&off, face, base).unwrap()
            };
            open = add(open, vector);
        }
        assert!(norm(open) < 1e-6, "{open:?}");
    }

    #[test]
    fn an_edge_far_off_its_cylinder_is_not_measured() {
        // Within the cap on the distance, but the bound says too little; then beyond the cap.
        assert_eq!(volume(&bowed(6e-5)), None);
        assert_eq!(volume(&bowed(2e-4)), None);
    }

    #[test]
    fn a_nurbs_wall_takes_the_stretch_of_its_parameter_edges_that_the_face_uses() {
        let want = TAU / 8.0 * 4.0 * 5.0;
        let mut body = nurbs_quarter(false);
        // The first parameter edge of the wall drawn twice as long, with the use keeping the
        // half that the face has.
        let points = &mut body["topology"]["pcurves"][0]["geometry"]["poles"]["points"];
        let at = |p: &Value| (p["u"].as_f64().unwrap(), p["v"].as_f64().unwrap());
        let (from, to) = (at(&points[0]), at(&points[1]));
        points[1] = json!({"u": 2.0 * to.0 - from.0, "v": 2.0 * to.1 - from.1});
        body["topology"]["pcurves"][0]["geometry"]["knots"] = json!([0.0, 0.0, 2.0, 2.0]);
        let id = body["topology"]["pcurves"][0]["id"].clone();
        for coedge in body["topology"]["coedges"].as_array_mut().unwrap() {
            if coedge["pcurves"][0]["pcurve"] == id {
                coedge["pcurves"][0]["parameter_range"] = json!([0.0, 1.0]);
            }
        }
        let found = read(&body);
        assert!(
            found.is_some_and(|v| (v - want).abs() < 1e-8 * want),
            "{found:?}"
        );
    }

    #[test]
    fn a_negative_radius_of_a_sphere_or_a_tube_is_the_same_surface() {
        let mut body = cap([1.0, 0.0, 0.0]);
        body["topology"]["surfaces"][0]["geometry"]["value"]["radius"] = json!(-5.0);
        assert_eq!(read(&body), read(&cap([1.0, 0.0, 0.0])));
        let mut body = ring_top();
        body["topology"]["surfaces"][0]["geometry"]["value"]["minor_radius"] = json!(-2.0);
        assert_eq!(read(&body), read(&ring_top()));
    }

    #[test]
    fn a_nurbs_wall_without_parameter_edges_is_found_by_its_boundary() {
        let want = TAU / 8.0 * 4.0 * 5.0;
        let mut body = nurbs_quarter(false);
        for coedge in body["topology"]["coedges"].as_array_mut().unwrap() {
            coedge.as_object_mut().unwrap().remove("pcurves");
        }
        let found = read(&body);
        assert!(
            found.is_some_and(|v| (v - want).abs() < 1e-8 * want),
            "{found:?}"
        );
        // A boundary that is not four sides of a rectangle of parameters is refused: the
        // wall's top arc replaced by one that does not stay on a line of constant `v`.
        let mut bent = body;
        bent["topology"]["curves"][1]["geometry"]["value"]["poles"]["points"][1]["point"]["z"] =
            json!(3.0);
        assert_eq!(read(&bent), None);
    }

    #[test]
    fn the_volume_of_a_cylinder_cut_by_an_oblique_plane_is_integrated() {
        // The mean height is the height at the middle of the cut.
        let want = std::f64::consts::PI * 4.0 * 5.0;
        for tilt in [0.0_f64, 0.3, -0.6, 1.0] {
            let found = read(&oblique(tilt));
            assert!(
                found.is_some_and(|v| (v - want).abs() < 1e-9 * want),
                "{tilt}: {found:?}"
            );
        }
        // An ellipse that is not the cut of the plane leaves the body open.
        let mut wrong = oblique(0.3);
        wrong["topology"]["curves"][1]["geometry"]["value"]["major_radius"] = json!(2.3);
        assert_eq!(read(&wrong), None);
        // So does a cut that does not touch the vertex it is said to run between.
        let mut off = oblique(0.3);
        off["topology"]["points"][2]["position"]["z"] = json!(7.0);
        assert_eq!(read(&off), None);
        // Nor is a rim that is not on the cylinder measured.
        let mut loose = oblique(0.3);
        loose["topology"]["curves"][1]["geometry"]["value"]["minor_radius"] = json!(2.2);
        assert_eq!(read(&loose), None);
    }

    /// The quarter cylinder of `round`, with its side a rational NURBS patch and its two arcs
    /// NURBS curves, so that the planar ends have to be integrated.
    fn nurbs_quarter(reversed_surface: bool) -> Value {
        let mut body = round(TAU / 4.0, 1.0);
        let (r, h, c) = (2.0, 5.0, [7.0, -3.0, 1.0]);
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let at = |x: f64, y: f64, z: f64| json!({"x": c[0] + x, "y": c[1] + y, "z": c[2] + z});
        let arc = |z: f64| {
            json!({"kind": "nurbs", "degree": 2, "periodic": false,
                "knots": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                "poles": {"kind": "rational", "points": [
                    {"point": at(r, 0.0, z), "weight": 1.0},
                    {"point": at(r, r, z), "weight": w},
                    {"point": at(0.0, r, z), "weight": 1.0}]}})
        };
        let curves = body["topology"]["curves"].as_array_mut().unwrap();
        curves[0]["geometry"]["value"] = arc(0.0);
        curves[1]["geometry"]["value"] = arc(h);
        let edges = body["topology"]["edges"].as_array_mut().unwrap();
        for e in [0, 1] {
            edges[e]["carrier"]["param_range"] = json!([0.0, 1.0]);
        }
        let column = |x: f64, y: f64, weight: f64| {
            vec![
                json!({"point": at(x, y, 0.0), "weight": weight}),
                json!({"point": at(x, y, h), "weight": weight}),
            ]
        };
        body["topology"]["surfaces"][2]["geometry"]["value"] = json!({
            "kind": "nurbs", "normal_reversed": reversed_surface,
            "u_degree": 2, "v_degree": 1, "u_periodic": false, "v_periodic": false,
            "u_knots": [0.0, 0.0, 0.0, 1.0, 1.0, 1.0], "v_knots": [0.0, 0.0, 1.0, 1.0],
            "poles": {"kind": "rational", "rows": [
                column(r, 0.0, 1.0), column(r, r, w), column(0.0, r, 1.0)]}});
        if reversed_surface {
            body["topology"]["faces"][2]["sense"] = json!("reversed");
        }
        // The four parameter-space sides of the wall, in the order of its loop.
        let sides = [
            ("ce-2-0-0", [(0.0, 0.0), (1.0, 0.0)]),
            ("ce-2-0-3", [(1.0, 0.0), (1.0, 1.0)]),
            ("ce-2-0-1", [(0.0, 1.0), (1.0, 1.0)]),
            ("ce-2-0-2", [(0.0, 0.0), (0.0, 1.0)]),
        ];
        let mut pcurves = Vec::new();
        for (coedge, [from, to]) in sides {
            let id = format!("pc-{coedge}");
            let uv = |(u, v): (f64, f64)| json!({"u": u, "v": v});
            pcurves.push(json!({"id": id, "geometry": {"degree": 1,
                "poles": {"points": [uv(from), uv(to)]}}}));
            let row = body["topology"]["coedges"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|row| row["id"] == coedge)
                .unwrap();
            row["pcurves"] = json!([{"pcurve": id}]);
        }
        body["topology"]["pcurves"] = json!(pcurves);
        body
    }

    #[test]
    fn the_volume_of_a_body_with_nurbs_faces_is_integrated_and_checked() {
        let want = TAU / 8.0 * 4.0 * 5.0;
        let found = read(&nurbs_quarter(false));
        assert!(
            found.is_some_and(|v| (v - want).abs() < 1e-8 * want),
            "{found:?}, not {want}"
        );
        // A surface turned inside out, with a face that turns it back, is the same body.
        let found = read(&nurbs_quarter(true));
        assert!(
            found.is_some_and(|v| (v - want).abs() < 1e-8 * want),
            "{found:?}, not {want}"
        );
        // A face turned inside out alone leaves the faces open: refused.
        let mut wrong = nurbs_quarter(false);
        wrong["topology"]["faces"][2]["sense"] = json!("reversed");
        assert_eq!(read(&wrong), None);
        // A wall trimmed other than to a rectangle of its parameters is not measured.
        let mut trimmed = nurbs_quarter(false);
        trimmed["topology"]["pcurves"][0]["geometry"]["poles"]["points"][1] =
            json!({"u": 0.5, "v": 0.2});
        assert_eq!(read(&trimmed), None);
    }

    #[test]
    fn a_length_the_body_does_not_have_is_refused() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&model);
        let feature = json!({"id": "extrude"});
        let reason = map(&feature, &blind(5.0, "new_body"), &mut ctx).unwrap_err();
        assert!(reason.contains("not one"), "{reason}");
        assert!(ctx.extra.is_empty());
    }

    #[test]
    fn an_extrude_the_result_cannot_describe_is_refused() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&model);
        let feature = json!({"id": "extrude"});
        let mut sheet = blind(4.0, "new_body");
        sheet["solid"] = json!(false);
        assert!(map(&feature, &sheet, &mut ctx).is_err());
        assert!(map(&feature, &blind(4.0, "intersect"), &mut ctx).is_err());
        // Without the body before it a join has nothing to compare with.
        assert!(map(&feature, &blind(4.0, "join"), &mut ctx).is_err());
        let two = json!({"history_bodies": [
            block("extrude", 10.0, 6.0, 4.0), block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&two);
        assert!(map(&feature, &blind(4.0, "new_body"), &mut ctx).is_err());
    }

    /// The recorded body of an upright prism 4 high over `outline`, counter-clockwise, each
    /// side with the identity of its face.
    fn prism(outline: &[([f64; 2], usize)]) -> Value {
        let n = outline.len();
        let at = |i: usize, top: bool| {
            let [x, y] = outline[i % n].0;
            [x, y, if top { 4.0 } else { 0.0 }]
        };
        let xyz = |p: V3| json!({"x": p[0], "y": p[1], "z": p[2]});
        let name = |i: usize, top: bool| format!("{}-{}", if top { "t" } else { "b" }, i % n);
        let (mut points, mut vertices, mut edges, mut curves) = (vec![], vec![], vec![], vec![]);
        let (mut surfaces, mut faces, mut loops, mut coedges) = (vec![], vec![], vec![], vec![]);
        let mut face = |id: usize, normal: V3, origin: V3, uses: Vec<(String, bool)>| {
            let ids: Vec<String> = uses.iter().map(|(e, _)| format!("ce-{id}-{e}")).collect();
            for ((edge, along), use_id) in uses.iter().zip(&ids) {
                coedges.push(json!({"id": use_id, "edge": edge,
                    "sense": if *along { "forward" } else { "reversed" }}));
            }
            surfaces.push(json!({"id": format!("s-{id}"), "geometry": {"value":
                {"kind": "plane", "normal": xyz(normal), "origin": xyz(origin)}}}));
            loops.push(json!({"id": format!("l-{id}"), "boundary": {"coedges": ids}}));
            faces.push(
                json!({"id": format!("f-{id}"), "surface": format!("s-{id}"),
                "loops": {"loops": [format!("l-{id}")]}}),
            );
        };
        for (i, (_, id)) in outline.iter().enumerate() {
            for top in [false, true] {
                points
                    .push(json!({"id": format!("p{}", name(i, top)), "position": xyz(at(i, top))}));
                vertices.push(json!({"id": format!("v{}", name(i, top)),
                    "point": format!("p{}", name(i, top))}));
            }
            for (edge, a, b) in [
                (
                    format!("e{}", name(i, false)),
                    name(i, false),
                    name(i + 1, false),
                ),
                (
                    format!("e{}", name(i, true)),
                    name(i, true),
                    name(i + 1, true),
                ),
                (format!("up-{i}"), name(i, false), name(i, true)),
            ] {
                curves.push(
                    json!({"id": format!("c{edge}"), "geometry": {"value": {"kind": "line"}}}),
                );
                edges.push(json!({"id": edge, "carrier": {"curve": format!("c{edge}"),
                    "param_range": [0.0, 1.0]}, "ends": {"start": format!("v{a}"), "end": format!("v{b}")}}));
            }
            let along = sub(at(i + 1, false), at(i, false));
            face(
                *id,
                unit(cross(along, [0.0, 0.0, 1.0])).unwrap(),
                at(i, false),
                vec![
                    (format!("e{}", name(i, false)), true),
                    (format!("up-{}", (i + 1) % n), true),
                    (format!("e{}", name(i, true)), false),
                    (format!("up-{i}"), false),
                ],
            );
        }
        let cap = |top: bool| {
            (0..n)
                .map(|i| (format!("e{}", name(i, top)), top))
                .collect()
        };
        face(1, [0.0, 0.0, -1.0], at(0, false), cap(false));
        face(2, [0.0, 0.0, 1.0], at(0, true), cap(true));
        json!({"topology": {
            "body": {"transform": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]},
            "surfaces": surfaces, "faces": faces, "loops": loops, "coedges": coedges,
            "edges": edges, "curves": curves, "vertices": vertices, "points": points}})
    }

    /// Maps a cut of `length` that turns a 10 by 6 block into `after`.
    fn cut(after: &[([f64; 2], usize)], length: f64) -> Result<Value, String> {
        cut_by(after, &blind(length, "cut"))
    }

    /// Maps the cut `definition` that turns a 10 by 6 block into `after`.
    fn cut_by(after: &[([f64; 2], usize)], definition: &Value) -> Result<Value, String> {
        let mut before = prism(&[
            ([0.0, 0.0], 11),
            ([10.0, 0.0], 12),
            ([10.0, 6.0], 13),
            ([0.0, 6.0], 14),
        ]);
        before["consumed_by"] = json!("cut");
        let mut after = prism(after);
        after["produced_by"] = json!("cut");
        assert!(read(&before).is_some_and(|v| (v - 240.0).abs() < 1e-9));
        let model = json!({"history_bodies": [before, after]});
        let mut ctx = Context::testing(&model);
        map(&json!({"id": "cut"}), definition, &mut ctx)?;
        Ok(ctx.extra.remove(0))
    }

    #[test]
    fn a_cut_through_the_body_and_out_of_its_side_is_closed_along_that_side() {
        // A slot 2 wide and 2 deep in the side y = 6, which it leaves in two parts.
        let slot = [
            ([0.0, 0.0], 11),
            ([10.0, 0.0], 12),
            ([10.0, 6.0], 21),
            ([5.0, 6.0], 22),
            ([5.0, 4.0], 23),
            ([3.0, 4.0], 24),
            ([3.0, 6.0], 25),
            ([0.0, 6.0], 14),
        ];
        // Longer than the block is thick, and just as long.
        for length in [20.0, 4.0] {
            let sketch = cut(&slot, length).unwrap();
            assert_eq!(sketch["sketch"]["curves"].as_array().unwrap().len(), 4);
            let points: Vec<(f64, f64)> = sketch["sketch"]["points"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|point| point["id"] != "origin")
                .map(|point| {
                    (
                        point["pos"][0].as_f64().unwrap(),
                        point["pos"][1].as_f64().unwrap(),
                    )
                })
                .collect();
            let span = |pick: fn(&(f64, f64)) -> f64| {
                let values = points.iter().map(pick);
                values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
            };
            assert_eq!(points.len(), 4);
            assert!((span(|p| p.0) - 2.0).abs() < 1e-9 && (span(|p| p.1) - 2.0).abs() < 1e-9);
            // It starts on a face of the block, not somewhere in the air.
            let height = sketch["plane"]["plane"]["origin"][2].as_f64().unwrap();
            assert!(height == 0.0 || height == 4.0, "{height}");
        }
    }

    #[test]
    fn a_cut_around_what_it_left_standing_surrounds_it() {
        // Only a block 4 by 3 is left of the middle: its walls are all the cut added, and the
        // profile runs around them and around the outline of the block before.
        let left = [
            ([3.0, 2.0], 21),
            ([7.0, 2.0], 22),
            ([7.0, 5.0], 23),
            ([3.0, 5.0], 24),
        ];
        let sketch = cut(&left, 4.0).unwrap();
        assert_eq!(sketch["sketch"]["curves"].as_array().unwrap().len(), 8);
    }

    #[test]
    fn edges_are_grouped_by_the_ends_they_share() {
        let groups = connected(vec![
            line((0.0, 0.0), (1.0, 0.0)),
            line((5.0, 0.0), (6.0, 0.0)),
            line((2.0, 0.0), (2.0, 1.0)),
            line((1.0, 0.0), (2.0, 0.0)),
        ]);
        let mut sizes: Vec<usize> = groups.iter().map(Vec::len).collect();
        sizes.sort_unstable();
        assert_eq!(sizes, [1, 3]);
    }

    #[test]
    fn a_whole_circle_is_read_as_two_halves() {
        let circle = Edge::Circle {
            center: [1.0, 2.0, 0.0],
            radius: 3.0,
            start: [4.0, 2.0, 0.0],
            axis: [0.0, 0.0, 1.0],
        };
        let parts = halves(circle);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].ends(), ([4.0, 2.0, 0.0], [-2.0, 2.0, 0.0]));
        assert_eq!(parts[1].ends(), ([-2.0, 2.0, 0.0], [4.0, 2.0, 0.0]));
    }

    /// A block 10 by 6 by 4 whose side along y = 0 is drawn as two walls meeting at
    /// `middle`.
    fn split_side(middle: f64) -> Value {
        prism(&[
            ([0.0, 0.0], 11),
            ([5.0, middle], 12),
            ([10.0, 0.0], 13),
            ([10.0, 6.0], 14),
            ([0.0, 6.0], 15),
        ])
    }

    #[test]
    fn walls_in_one_plane_that_share_an_edge_count_as_one_face() {
        // Seven faces are recorded; the two walls of the side lie in one plane.
        assert_eq!(merged_faces(&split_side(0.0)), Some(6));
        assert_eq!(merged_faces(&split_side(4e-6)), Some(6));
        // Two walls just past the limit keep apart.
        assert_eq!(merged_faces(&split_side(1e-5)), None);
        // A block whose side a notch splits: its parts share no edge.
        let notched = prism(&[
            ([0.0, 0.0], 11),
            ([3.0, 0.0], 12),
            ([3.0, 1.0], 13),
            ([6.0, 1.0], 14),
            ([6.0, 0.0], 15),
            ([10.0, 0.0], 16),
            ([10.0, 6.0], 17),
            ([0.0, 6.0], 18),
        ]);
        assert_eq!(merged_faces(&notched), None);
    }

    #[test]
    fn a_wall_touching_the_edge_between_two_does_not_part_them() {
        // The opposite wall uses the edge the two share as well, there and back.
        let mut touched = split_side(0.0);
        let topology = &mut touched["topology"];
        for sense in ["forward", "reversed"] {
            let seam = json!({"id": sense, "edge": "up-1", "sense": sense});
            topology["coedges"].as_array_mut().unwrap().push(seam);
            let mut loops = topology["loops"].as_array_mut().unwrap().iter_mut();
            let wall = loops.find(|row| row["id"] == "l-14").unwrap();
            let uses = wall["boundary"]["coedges"].as_array_mut().unwrap();
            uses.push(json!(sense));
        }
        assert_eq!(merged_faces(&touched), Some(6));
    }

    #[test]
    fn the_halves_of_a_round_wall_count_as_one_face() {
        let halves = |second: f64| {
            let mut pin = prism(&[([-2.0, 0.0], 11), ([2.0, 0.0], 12)]);
            for (row, radius) in [(0, 2.0), (1, second)] {
                pin["topology"]["surfaces"][row]["geometry"]["value"] = json!({
                    "kind": "cylinder", "radius": radius,
                    "axis": {"x": 0.0, "y": 0.0, "z": 1.0},
                    "origin": {"x": 0.0, "y": 0.0, "z": -1.0}});
            }
            for (edge, z) in [("b-0", 0.0), ("b-1", 0.0), ("t-0", 4.0), ("t-1", 4.0)] {
                let row = |rows: &mut Value, id: String, to: &dyn Fn(&mut Value)| {
                    let mut rows = rows.as_array_mut().unwrap().iter_mut();
                    to(rows.find(|row| row["id"] == json!(id)).unwrap());
                };
                row(
                    &mut pin["topology"]["curves"],
                    format!("ce{edge}"),
                    &|row| {
                        row["geometry"]["value"] = json!({"kind": "circle", "radius": 2.0,
                        "center": {"x": 0.0, "y": 0.0, "z": z},
                        "axis": {"x": 0.0, "y": 0.0, "z": 1.0}});
                    },
                );
                row(&mut pin["topology"]["edges"], format!("e{edge}"), &|row| {
                    row["carrier"]["param_range"] = json!([0.0, std::f64::consts::PI]);
                });
            }
            pin
        };
        assert_eq!(merged_faces(&halves(2.0)), Some(3));
        assert_eq!(merged_faces(&halves(2.1)), None, "another radius");
        // One full round wall is one face already.
        assert_eq!(merged_faces(&round(TAU, 1.0)), None);
    }

    #[test]
    fn a_run_of_walls_is_joined_only_while_one_plane_holds_them_all() {
        // Each wall is close enough to its neighbor, the ends of the run are not.
        let bowed = prism(&[
            ([0.0, 0.0], 11),
            ([3.0, 0.0], 12),
            ([6.0, 4e-6], 13),
            ([9.0, 6e-5], 14),
            ([10.0, 6.0], 15),
            ([0.0, 6.0], 16),
        ]);
        assert_eq!(merged_faces(&bowed), Some(7));
    }

    #[test]
    fn a_cut_out_of_two_sides_is_refused() {
        // The corner at 10, 6 is gone: a straight edge between the open ends would keep half.
        let corner = [
            ([0.0, 0.0], 11),
            ([10.0, 0.0], 12),
            ([10.0, 4.0], 21),
            ([7.0, 4.0], 22),
            ([7.0, 6.0], 13),
            ([0.0, 6.0], 14),
        ];
        let why = cut(&corner, 20.0).unwrap_err();
        assert!(why.contains("along one flat side"), "{why}");
    }

    /// A definition with `extent` and a straight, plain start.
    fn extent(extent: Value, op: &str) -> Value {
        json!({"op": op, "extent": extent, "start": {"kind": "profile_plane"},
            "direction": {"kind": "profile_normal"}})
    }

    fn side(length: f64) -> Value {
        json!({"termination": {"kind": "blind", "length": length}})
    }

    /// The height of the sketch plane and the way its normal points.
    fn plane_of(sketch: &Value) -> (f64, f64) {
        let plane = &sketch["plane"]["plane"];
        let at = |key: &str, i: usize| plane[key][i].as_f64().unwrap();
        let normal_z = at("x_dir", 0) * at("y_dir", 1) - at("x_dir", 1) * at("y_dir", 0);
        (at("origin", 2), normal_z)
    }

    /// `block` moved by `by`, its rows under names of their own.
    fn apart(block: &Value, by: V3) -> Value {
        fn shift(value: &mut Value, by: V3) {
            match value {
                Value::Array(items) => items.iter_mut().for_each(|item| shift(item, by)),
                Value::Object(fields) => {
                    for (key, item) in fields {
                        if key == "position" || key == "origin" {
                            for (axis, by) in ["x", "y", "z"].into_iter().zip(by) {
                                item[axis] = json!(item[axis].as_f64().unwrap() + by);
                            }
                        } else {
                            shift(item, by);
                        }
                    }
                }
                Value::String(id) if id.contains('-') => id.insert_str(0, "other "),
                _ => {}
            }
        }
        let mut moved = block.clone();
        shift(&mut moved, by);
        moved
    }

    #[test]
    fn a_new_body_of_separate_prisms_gives_the_outline_of_each() {
        let one = block("extrude", 10.0, 6.0, 4.0);
        let feature = json!({"id": "extrude"});
        let two = |by| json!({"history_bodies": [one.clone(), apart(&one, by)]});
        let model = two([20.0, 0.0, 0.0]);
        let mut ctx = Context::testing(&model);
        map(&feature, &blind(4.0, "new_body"), &mut ctx).unwrap();
        let edges = ctx.extra[0].to_string().matches("recovered-edge-").count();
        assert_eq!(ctx.extra.len(), 1);
        assert!(edges == 0 || edges >= 8, "{edges}");
        assert_eq!(ctx.sketches.len(), 1);
        // One extrude starts from one plane.
        let model = two([20.0, 0.0, 1.0]);
        let mut ctx = Context::testing(&model);
        assert!(map(&feature, &blind(4.0, "new_body"), &mut ctx).is_err());
    }

    #[test]
    fn a_new_body_starts_at_the_plane_its_profile_was_drawn_in() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let feature = json!({"id": "extrude"});
        let start = |height: f64, tilt: V3, within: bool| {
            let mut sketch = super::super::sketch::synthesized(
                1,
                "S",
                ([0.0, 0.0, height], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
                &[],
            )
            .unwrap()
            .1;
            sketch.normal = tilt;
            let value = if within {
                json!({"within": {"kind": "sketch", "value": "s"}})
            } else {
                json!({"sketch": "s"})
            };
            let design = json!({"features": [{"id": "extrude", "definition": {"operation":
                {"value": {"profile": {"picks": {"value": [{"target": {"value": value}}]}}}}}}]});
            let mut ctx = Context::testing(&model);
            ctx.design = &design;
            ctx.sketches.insert("s".to_owned(), sketch);
            map(&feature, &blind(4.0, "new_body"), &mut ctx).unwrap();
            plane_of(&ctx.extra[0])
        };
        for within in [true, false] {
            let (height, normal) = start(0.0, [0.0, 0.0, 1.0], within);
            assert!(height.abs() < 1e-9 && normal > 0.0, "{height} {normal}");
            let (height, normal) = start(4.0, [0.0, 0.0, 1.0], within);
            assert!(
                (height - 4.0).abs() < 1e-9 && normal < 0.0,
                "{height} {normal}"
            );
        }
        // A plane that is neither end says nothing.
        let free = start(1.0, [0.0, 0.0, 1.0], true);
        assert_eq!(free, start(0.0, [1.0, 0.0, 0.0], true));
    }

    #[test]
    fn an_extrude_up_to_a_plane_reaches_from_its_sketch_to_that_plane() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let feature = json!({"id": "extrude"});
        let sketch = super::super::sketch::synthesized(
            1,
            "S",
            ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            &[],
        )
        .unwrap()
        .1;
        let design = json!({"features": [{"id": "extrude", "definition": {"operation":
            {"value": {"profile": {"picks": {"value": [{"target": {"value": {"sketch": "s"}}}]}}}}}}]});
        let to = |height: f64, normal: V3| {
            let mut ctx = Context::testing(&model);
            ctx.design = &design;
            ctx.sketches.insert("s".to_owned(), sketch.clone());
            let end = json!({"kind": "one_sided", "side": {"termination": {"kind": "to_plane",
                "plane": {"origin": xyz([0.0, 0.0, height]), "normal": xyz(normal)}}}});
            map(&feature, &extent(end, "new_body"), &mut ctx).map(|_| plane_of(&ctx.extra[0]))
        };
        let (height, normal) = to(4.0, [0.0, 0.0, -1.0]).unwrap();
        assert!(height.abs() < 1e-9 && normal > 0.0, "{height} {normal}");
        // The body does not reach another plane, and one at a slant gives no length.
        assert!(to(5.0, [0.0, 0.0, 1.0]).is_err());
        assert!(to(-4.0, [0.0, 0.0, 1.0]).is_err());
        assert!(to(4.0, [0.0, 0.6, 0.8]).is_err());
    }

    #[test]
    fn an_extrude_that_starts_off_its_sketch_leaves_the_sketch_where_it_is() {
        // The body stands on z = 0, and its sketch lies 3 below.
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let feature = json!({"id": "extrude"});
        let sketch = super::super::sketch::synthesized(
            1,
            "S",
            ([0.0, 0.0, -3.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            &[],
        )
        .unwrap()
        .1;
        let design = json!({"features": [{"id": "extrude", "definition": {"operation":
            {"value": {"profile": {"picks": {"value": [{"target": {"value": {"sketch": "s"}}}]}}}}}}]});
        let from = |start: Value, termination: Value| {
            let mut ctx = Context::testing(&model);
            ctx.design = &design;
            ctx.sketches.insert("s".to_owned(), sketch.clone());
            let mut extrude = extent(
                json!({"kind": "one_sided", "side": {"termination": termination}}),
                "new_body",
            );
            extrude["start"] = start;
            map(&feature, &extrude, &mut ctx).map(|_| plane_of(&ctx.extra[0]))
        };
        let plane = |height: f64| json!({"origin": xyz([0.0, 0.0, height]), "normal": xyz([0.0, 0.0, 1.0])});
        let blind = json!({"kind": "blind", "length": 4.0});
        for start in [
            json!({"kind": "offset_profile_plane", "offset": 3.0}),
            json!({"kind": "from_plane", "plane": plane(0.0)}),
        ] {
            for end in [
                blind.clone(),
                json!({"kind": "to_plane", "plane": plane(4.0)}),
            ] {
                let (height, normal) = from(start.clone(), end).unwrap();
                assert!(
                    (height + 3.0).abs() < 1e-9 && normal > 0.0,
                    "{height} {normal}"
                );
            }
        }
        assert!(from(json!({"kind": "native"}), blind).is_err());
    }

    #[test]
    fn a_symmetric_new_body_starts_in_its_middle() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let mut ctx = Context::testing(&model);
        let feature = json!({"id": "extrude"});
        let symmetric = extent(json!({"kind": "symmetric", "side": side(4.0)}), "new_body");
        map(&feature, &symmetric, &mut ctx).unwrap();
        assert!(!ctx.assumed, "a centered extrude's plane is proven");
        let (height, _) = plane_of(&ctx.extra[0]);
        assert!((height - 2.0).abs() < 1e-9, "{height}");
        // The total distance is the length: half of it each way.
        let mut ctx = Context::testing(&model);
        let long = extent(json!({"kind": "symmetric", "side": side(8.0)}), "new_body");
        assert!(map(&feature, &long, &mut ctx).is_err());
    }

    #[test]
    fn a_two_sided_new_body_starts_where_its_second_side_ends() {
        let model = json!({"history_bodies": [block("extrude", 10.0, 6.0, 4.0)]});
        let feature = json!({"id": "extrude"});
        let sides = |first: f64, second: f64| {
            extent(
                json!({"kind": "two_sided", "first": side(first), "second": side(second)}),
                "new_body",
            )
        };
        // 3 up and 1 down from the plane: the plane is 1 above the bottom, normal up.
        let mut ctx = Context::testing(&model);
        map(&feature, &sides(3.0, 1.0), &mut ctx).unwrap();
        assert!(
            ctx.assumed,
            "one of two planes was chosen and the report has to say so"
        );
        let (height, normal) = plane_of(&ctx.extra[0]);
        assert!(
            (height - 1.0).abs() < 1e-9 && normal > 0.0,
            "{height} {normal}"
        );
        // The second side may also run on the first side of the plane: 1 to 5 above it.
        let mut ctx = Context::testing(&model);
        let behind = extent(
            json!({"kind": "two_sided", "first": side(1.0), "second": side(-5.0)}),
            "new_body",
        );
        map(&feature, &behind, &mut ctx).unwrap();
        let (height, _) = plane_of(&ctx.extra[0]);
        assert!((height + 1.0).abs() < 1e-9, "{height}");
        // A draft on a side is no prism.
        let mut drafted = sides(3.0, 1.0);
        drafted["extent"]["second"]["draft"] = json!(0.1);
        let mut ctx = Context::testing(&model);
        assert!(map(&feature, &drafted, &mut ctx).is_err());
        // Neither is a side that does not end after a length.
        let mut open = sides(3.0, 1.0);
        open["extent"]["first"]["termination"] = json!({"kind": "through_all"});
        let mut ctx = Context::testing(&model);
        assert!(map(&feature, &open, &mut ctx).is_err());
    }

    #[test]
    fn a_symmetric_cut_is_centered_on_its_profile_plane() {
        let slot = [
            ([0.0, 0.0], 11),
            ([10.0, 0.0], 12),
            ([10.0, 6.0], 21),
            ([5.0, 6.0], 22),
            ([5.0, 4.0], 23),
            ([3.0, 4.0], 24),
            ([3.0, 6.0], 25),
            ([0.0, 6.0], 14),
        ];
        let symmetric = extent(json!({"kind": "symmetric", "side": side(4.0)}), "cut");
        let sketch = cut_by(&slot, &symmetric).unwrap();
        let (height, _) = plane_of(&sketch);
        assert!((height - 2.0).abs() < 1e-9, "{height}");
        // A two-sided cut of the same thickness starts 1 above the bottom.
        let two = extent(
            json!({"kind": "two_sided", "first": side(3.0), "second": side(1.0)}),
            "cut",
        );
        let sketch = cut_by(&slot, &two).unwrap();
        let (height, normal) = plane_of(&sketch);
        assert!(
            (height - 1.0).abs() < 1e-9 && normal > 0.0,
            "{height} {normal}"
        );
    }

    #[test]
    fn a_body_without_a_transform_lies_where_the_model_does() {
        let mut body = block("extrude", 10.0, 6.0, 4.0);
        body["topology"]["body"] = json!({});
        let model = json!({"history_bodies": [body.clone()]});
        let mut ctx = Context::testing(&model);
        map(&json!({"id": "extrude"}), &blind(4.0, "new_body"), &mut ctx).unwrap();
        // One placed elsewhere does not.
        body["topology"]["body"]["transform"] = json!([
            [1.0, 0.0, 0.0, 5.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0]
        ]);
        let model = json!({"history_bodies": [body]});
        let mut ctx = Context::testing(&model);
        let why = map(&json!({"id": "extrude"}), &blind(4.0, "new_body"), &mut ctx).unwrap_err();
        assert!(why.contains("transform"), "{why}");
    }

    /// The area vector of a ring of points: its normal, as long as twice its area.
    fn ring_area(ring: &[V3]) -> V3 {
        let mut n = [0.0; 3];
        for (i, p) in ring.iter().enumerate() {
            let q = ring[(i + 1) % ring.len()];
            n[0] += (p[1] - q[1]) * (p[2] + q[2]);
            n[1] += (p[2] - q[2]) * (p[0] + q[0]);
            n[2] += (p[0] - q[0]) * (p[1] + q[1]);
        }
        n
    }

    /// The recorded body of a solid with flat faces. Each face has its slot and its rings of
    /// points, the first the outer boundary and the rest holes, in any winding.
    fn polyhedron(faces: &[(usize, Vec<Vec<V3>>)]) -> Value {
        let all: Vec<V3> = faces
            .iter()
            .flat_map(|(_, rings)| rings.iter().flatten().copied())
            .collect();
        let middle = scale(
            all.iter().fold([0.0; 3], |sum, p| add(sum, *p)),
            1.0 / all.len() as f64,
        );
        let xyz = |p: V3| json!({"x": p[0], "y": p[1], "z": p[2]});
        let mut points: Vec<V3> = Vec::new();
        let mut edges: Vec<(usize, usize)> = Vec::new();
        let (mut surfaces, mut rows, mut loops, mut coedges) = (vec![], vec![], vec![], vec![]);
        for (id, rings) in faces {
            let outer = &rings[0];
            let centre = scale(
                outer.iter().fold([0.0; 3], |sum, p| add(sum, *p)),
                1.0 / outer.len() as f64,
            );
            let mut normal = unit(ring_area(outer)).unwrap();
            if dot(normal, sub(centre, middle)) < 0.0 {
                normal = scale(normal, -1.0);
            }
            surfaces.push(json!({"id": format!("s-{id}"), "geometry": {"value":
                {"kind": "plane", "normal": xyz(normal), "origin": xyz(outer[0])}}}));
            let mut ring_ids = Vec::new();
            for (r, ring) in rings.iter().enumerate() {
                // The outer ring runs counter-clockwise about the normal, the holes against it.
                let with = dot(ring_area(ring), normal) > 0.0;
                let ring: Vec<V3> = if with == (r == 0) {
                    ring.clone()
                } else {
                    ring.iter().rev().copied().collect()
                };
                let mut ids = Vec::new();
                for (i, p) in ring.iter().enumerate() {
                    let q = ring[(i + 1) % ring.len()];
                    let mut index = |at: V3| {
                        points
                            .iter()
                            .position(|known| norm(sub(*known, at)) < 1e-9)
                            .unwrap_or_else(|| {
                                points.push(at);
                                points.len() - 1
                            })
                    };
                    let (a, b) = (index(*p), index(q));
                    let (edge, forward) = if let Some(k) = edges.iter().position(|e| *e == (a, b)) {
                        (k, true)
                    } else if let Some(k) = edges.iter().position(|e| *e == (b, a)) {
                        (k, false)
                    } else {
                        edges.push((a, b));
                        (edges.len() - 1, true)
                    };
                    let name = format!("ce-{id}-{r}-{i}");
                    coedges.push(json!({"id": name, "edge": format!("e-{edge}"),
                        "sense": if forward { "forward" } else { "reversed" }}));
                    ids.push(name);
                }
                loops.push(json!({"id": format!("l-{id}-{r}"), "boundary": {"coedges": ids}}));
                ring_ids.push(format!("l-{id}-{r}"));
            }
            rows.push(
                json!({"id": format!("f-{id}"), "sense": "forward", "surface": format!("s-{id}"),
                "loops": {"loops": ring_ids}}),
            );
        }
        let mut curves = Vec::new();
        let mut edge_rows = Vec::new();
        for (k, (a, b)) in edges.iter().enumerate() {
            let (p, q) = (points[*a], points[*b]);
            let d = unit(sub(q, p)).unwrap();
            curves.push(json!({"id": format!("c-{k}"), "geometry": {"value": {
                "kind": "line", "origin": xyz(p), "direction": xyz(d)}}}));
            edge_rows.push(json!({"id": format!("e-{k}"),
                "carrier": {"curve": format!("c-{k}"), "param_range": [0.0, norm(sub(q, p))]},
                "ends": {"start": format!("v-{a}"), "end": format!("v-{b}")}}));
        }
        let vertices: Vec<Value> = (0..points.len())
            .map(|i| json!({"id": format!("v-{i}"), "point": format!("p-{i}")}))
            .collect();
        let point_rows: Vec<Value> = points
            .iter()
            .enumerate()
            .map(|(i, p)| json!({"id": format!("p-{i}"), "position": xyz(*p)}))
            .collect();
        json!({"topology": {
            "body": {"transform": [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]},
            "surfaces": surfaces, "faces": rows, "loops": loops, "coedges": coedges,
            "edges": edge_rows, "curves": curves, "vertices": vertices, "points": point_rows}})
    }

    /// A 10 by 6 plate 2 thick, with a boss 4 by 2 and as high as the plate is thick on top when
    /// `boss`, the faces of the plate keeping their slots.
    fn plate(boss: bool) -> Value {
        let at = |x: f64, y: f64, z: f64| [x, y, z];
        let ring = |z: f64, pts: [(f64, f64); 4]| -> Vec<V3> {
            pts.iter().map(|(x, y)| at(*x, *y, z)).collect()
        };
        let outline = [(0.0, 0.0), (10.0, 0.0), (10.0, 6.0), (0.0, 6.0)];
        let foot = [(3.0, 2.0), (7.0, 2.0), (7.0, 5.0), (3.0, 5.0)];
        let mut top = vec![ring(2.0, outline)];
        if boss {
            top.push(ring(2.0, foot));
        }
        let wall =
            |a: V3, b: V3, height: f64| vec![a, b, [b[0], b[1], height], [a[0], a[1], height]];
        let mut faces = vec![(1, vec![ring(0.0, outline)]), (2, top)];
        for i in 0..4 {
            let (p, q) = (outline[i], outline[(i + 1) % 4]);
            faces.push((3 + i, vec![wall(at(p.0, p.1, 0.0), at(q.0, q.1, 0.0), 2.0)]));
        }
        if boss {
            faces.push((7, vec![ring(4.0, foot)]));
            for i in 0..4 {
                let (p, q) = (foot[i], foot[(i + 1) % 4]);
                faces.push((8 + i, vec![wall(at(p.0, p.1, 2.0), at(q.0, q.1, 2.0), 4.0)]));
            }
        }
        polyhedron(&faces)
    }

    #[test]
    fn a_cut_that_removes_a_boss_gives_the_boss_as_its_profile() {
        let mut before = plate(true);
        before["consumed_by"] = json!("cut");
        let mut after = plate(false);
        after["produced_by"] = json!("cut");
        assert!(read(&before).is_some_and(|v| (v - 144.0).abs() < 1e-9));
        assert!(read(&after).is_some_and(|v| (v - 120.0).abs() < 1e-9));
        let model = json!({"history_bodies": [before, after]});
        let mut ctx = Context::testing(&model);
        // The cut adds no face: the plate's own face is left whole where the boss stood.
        map(&json!({"id": "cut"}), &blind(2.0, "cut"), &mut ctx).unwrap();
        let sketch = ctx.extra.remove(0);
        assert_eq!(sketch["sketch"]["curves"].as_array().unwrap().len(), 4);
        // It starts on the top of the boss and digs down by its height.
        let (height, normal) = plane_of(&sketch);
        assert!(
            (height - 4.0).abs() < 1e-9 && normal < 0.0,
            "{height} {normal}"
        );
        let points: Vec<(f64, f64)> = sketch["sketch"]["points"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|point| point["id"] != "origin")
            .map(|point| {
                (
                    point["pos"][0].as_f64().unwrap(),
                    point["pos"][1].as_f64().unwrap(),
                )
            })
            .collect();
        let span = |pick: fn(&(f64, f64)) -> f64| {
            let values = points.iter().map(pick);
            values.clone().fold(f64::MIN, f64::max) - values.fold(f64::MAX, f64::min)
        };
        let mut sides = [span(|p| p.0), span(|p| p.1)];
        sides.sort_by(f64::total_cmp);
        assert!(
            (sides[0] - 3.0).abs() < 1e-9 && (sides[1] - 4.0).abs() < 1e-9,
            "{sides:?}"
        );
    }

    /// A 10 by 6 plate 2 thick whose end x = 10 is chamfered back to x = 8 at the top, the side
    /// y = 0 in slot `side`. A boss 4 by 3 stands flush with the top of the chamfer when its
    /// heights at x = 4 and x = 8 are given.
    pub(in crate::history) fn chamfered(boss: Option<[f64; 2]>, side: usize) -> Value {
        let mut top = vec![[0.0, 0.0, 2.0], [8.0, 0.0, 2.0]];
        let mut slope = vec![[8.0, 0.0, 2.0]];
        if boss.is_some() {
            top.extend([
                [8.0, 2.0, 2.0],
                [4.0, 2.0, 2.0],
                [4.0, 5.0, 2.0],
                [8.0, 5.0, 2.0],
            ]);
            slope.extend([[8.0, 2.0, 2.0], [8.0, 5.0, 2.0]]);
        }
        top.extend([[8.0, 6.0, 2.0], [0.0, 6.0, 2.0]]);
        slope.extend([[8.0, 6.0, 2.0], [10.0, 6.0, 0.0], [10.0, 0.0, 0.0]]);
        let mut faces = vec![
            (
                1,
                vec![vec![
                    [0.0, 0.0, 0.0],
                    [10.0, 0.0, 0.0],
                    [10.0, 6.0, 0.0],
                    [0.0, 6.0, 0.0],
                ]],
            ),
            (2, vec![top]),
            (
                side,
                vec![vec![
                    [0.0, 0.0, 0.0],
                    [10.0, 0.0, 0.0],
                    [8.0, 0.0, 2.0],
                    [0.0, 0.0, 2.0],
                ]],
            ),
            (4, vec![slope]),
            (
                5,
                vec![vec![
                    [10.0, 6.0, 0.0],
                    [0.0, 6.0, 0.0],
                    [0.0, 6.0, 2.0],
                    [8.0, 6.0, 2.0],
                ]],
            ),
            (
                6,
                vec![vec![
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 2.0],
                    [0.0, 6.0, 2.0],
                    [0.0, 6.0, 0.0],
                ]],
            ),
        ];
        if let Some([low, high]) = boss {
            let (a, b) = (2.0 + low, 2.0 + high);
            faces.push((
                7,
                vec![vec![
                    [4.0, 2.0, a],
                    [8.0, 2.0, b],
                    [8.0, 5.0, b],
                    [4.0, 5.0, a],
                ]],
            ));
            faces.push((
                8,
                vec![vec![
                    [4.0, 2.0, 2.0],
                    [8.0, 2.0, 2.0],
                    [8.0, 2.0, b],
                    [4.0, 2.0, a],
                ]],
            ));
            faces.push((
                9,
                vec![vec![
                    [8.0, 2.0, 2.0],
                    [8.0, 5.0, 2.0],
                    [8.0, 5.0, b],
                    [8.0, 2.0, b],
                ]],
            ));
            faces.push((
                10,
                vec![vec![
                    [8.0, 5.0, 2.0],
                    [4.0, 5.0, 2.0],
                    [4.0, 5.0, a],
                    [8.0, 5.0, b],
                ]],
            ));
            faces.push((
                11,
                vec![vec![
                    [4.0, 5.0, 2.0],
                    [4.0, 2.0, 2.0],
                    [4.0, 2.0, a],
                    [4.0, 5.0, a],
                ]],
            ));
        }
        polyhedron(&faces)
    }

    /// Maps the cut `depth` deep that turns `before` into `after`.
    fn cut_between(before: Value, after: Value, depth: f64) -> Result<Value, String> {
        chosen_cut_between(None, before, after, depth)
    }

    fn chosen_cut_between(
        choice: Option<u64>,
        mut before: Value,
        mut after: Value,
        depth: f64,
    ) -> Result<Value, String> {
        before["consumed_by"] = json!("cut");
        after["produced_by"] = json!("cut");
        let model = json!({"history_bodies": [before, after]});
        let mut ctx = Context::testing(&model);
        let mut feature = json!({"id": "cut"});
        if let Some(choice) = choice {
            feature["recovered_choice"] = json!(choice);
        }
        map(&feature, &blind(depth, "cut"), &mut ctx)?;
        Ok(ctx.extra.remove(0))
    }

    #[test]
    fn both_arcs_of_a_circle_between_the_same_ends_are_traced() {
        let arc = |sweep: f64, from: V3, to: V3| Edge::Arc {
            center: [0.0; 3],
            radius: 1.0,
            axis: [0.0, 0.0, 1.0],
            from,
            to,
            sweep,
        };
        let (east, north) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let both = [
            arc(TAU / 4.0, east, north),
            arc(0.75 * TAU, north, east),
            arc(TAU / 4.0, east, north),
        ];
        let traced = classify::traces(both.iter(), [0.0, 0.0, 1.0], 0.0).unwrap();
        assert_eq!(traced.len(), 2);
    }

    #[test]
    fn a_side_drawn_slightly_off_a_face_is_set_in_its_plane() {
        let row = json!(null);
        let wall = Face {
            row: &row,
            recorded: &row,
            plane: Some(([0.0, -1.0, 0.0], [0.0; 3])),
            cylinder: None,
            round: None,
            conical: false,
            swept: None,
        };
        let rectangle = |low: (f64, f64)| {
            vec![
                line((0.0, low.0), (4.0, low.1)),
                line((4.0, low.1), (4.0, 2.0)),
                line((4.0, 2.0), (0.0, 2.0)),
                line((0.0, 2.0), (0.0, low.0)),
            ]
        };
        let found = seated(
            &rectangle((0.0, NEAR / 2.0)),
            [0.0, 0.0, 1.0],
            std::slice::from_ref(&wall),
        )
        .unwrap();
        assert!(found.iter().all(|edge| {
            let (a, b) = edge.ends();
            [a, b]
                .iter()
                .all(|p| p[1].abs() < NEAR / 100.0 || (p[1] - 2.0).abs() < 1e-12)
        }));
        // Already in the plane, or too far from it: nothing to set.
        for low in [(0.0, 0.0), (0.5, 0.5)] {
            assert!(seated(
                &rectangle(low),
                [0.0, 0.0, 1.0],
                std::slice::from_ref(&wall)
            )
            .is_none());
        }
    }

    #[test]
    fn a_cut_is_also_offered_with_its_profile_drawn_out_into_the_air() {
        let mut before = chamfered(Some([2.0, 2.0]), 3);
        let mut after = chamfered(None, 3);
        before["consumed_by"] = json!("cut");
        after["produced_by"] = json!("cut");
        let model = json!({"history_bodies": [before, after]});
        let mut ctx = Context::testing(&model);
        let mut feature = json!({"id": "cut", "recovered_choice": 1});
        map(&feature, &blind(2.0, "cut"), &mut ctx).unwrap();
        assert!(ctx.recovered_among > 1);
        assert_eq!(ctx.redrawn, Some(Redrawn::Widened));
        // It reaches 1 past both bodies, whose widths are 10 and 6.
        let points = ctx.extra.remove(0)["sketch"]["points"].clone();
        let spans: Vec<f64> = (0..2)
            .map(|k| {
                let at: Vec<f64> = points
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|p| p["id"] != "origin")
                    .map(|p| p["pos"][k].as_f64().unwrap())
                    .collect();
                at.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                    - at.iter().copied().fold(f64::INFINITY, f64::min)
            })
            .collect();
        let mut spans = spans;
        spans.sort_by(f64::total_cmp);
        assert!(
            (spans[0] - 8.0).abs() < 1e-9 && (spans[1] - 12.0).abs() < 1e-9,
            "{spans:?}"
        );
        // Without a choice the profile as read is the one taken.
        feature = json!({"id": "cut"});
        map(&feature, &blind(2.0, "cut"), &mut ctx).unwrap();
        assert_eq!(ctx.redrawn, None);
        assert_eq!(
            ctx.extra.remove(0)["sketch"]["curves"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn a_slanted_face_or_edge_the_cut_did_not_make_does_not_hide_its_profile() {
        let before = chamfered(Some([2.0, 2.0]), 3);
        assert!(volume(&before).is_some_and(|v| (v.volume - 132.0).abs() < 1e-9));
        assert!(volume(&chamfered(None, 3)).is_some_and(|v| (v.volume - 108.0).abs() < 1e-9));
        // The chamfer only loses the vertices the boss put into its top edge, and in the
        // second case the slanted side also comes back as another face.
        for side in [3, 20] {
            let sketch = cut_between(before.clone(), chamfered(None, side), 2.0).unwrap();
            assert_eq!(
                sketch["sketch"]["curves"].as_array().unwrap().len(),
                4,
                "side {side}"
            );
        }
    }

    #[test]
    fn a_round_face_or_unread_edge_beside_a_cut_does_not_hide_its_profile() {
        let bodies = || [chamfered(Some([2.0, 2.0]), 3), chamfered(None, 3)];
        let slanted = |row: &Value| {
            let normal = v3(row.pointer("/geometry/value/normal")).unwrap();
            normal[0].abs() > 0.1 && normal[2].abs() > 0.1
        };
        // The slanted face as a round: both bodies have it, and the cut only passes it.
        let [before, after] = bodies().map(|mut body| {
            let surfaces = body["topology"]["surfaces"].as_array_mut().unwrap();
            let row = surfaces.iter_mut().find(|row| slanted(row)).unwrap();
            row["geometry"]["value"] = json!({"kind": "torus", "center": xyz([9.0, 0.0, 0.0]),
                "axis": xyz([0.0, 1.0, 0.0]), "major_radius": 9.0, "minor_radius": 1.0});
            body
        });
        // The round is no plane that bounds the cut, so two profiles are left to the replay.
        let why = cut_between(before.clone(), after.clone(), 2.0).unwrap_err();
        assert!(why.contains("2 profiles fit them"), "{why}");
        let sketch = chosen_cut_between(Some(0), before, after, 2.0).unwrap();
        assert_eq!(sketch["sketch"]["curves"].as_array().unwrap().len(), 4);
        // An edge of the far end that is not read stops nothing either.
        let unread = |mut body: Value, far: f64| {
            let curves = body["topology"]["curves"].as_array_mut().unwrap();
            let row = curves.iter_mut().find(|row| {
                let line = &row["geometry"]["value"];
                let (at, way) = (
                    v3(line.get("origin")).unwrap(),
                    v3(line.get("direction")).unwrap(),
                );
                at[0] == far && way[0].abs() < 1e-9
            });
            row.unwrap()["geometry"]["value"] = json!({"kind": "unknown"});
            body
        };
        let [before, after] = bodies();
        let sketch = cut_between(unread(before, 0.0), unread(after, 0.0), 2.0).unwrap();
        assert_eq!(sketch["sketch"]["curves"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn a_join_over_a_slanted_face_may_fill_it() {
        // The plate with its end chamfered off is joined up to a box one higher: the slanted
        // face is gone, and no face the join made runs across the axis any other way.
        let mut before = chamfered(None, 3);
        let mut after = polyhedron(&[
            (
                1,
                vec![vec![
                    [0.0, 0.0, 0.0],
                    [10.0, 0.0, 0.0],
                    [10.0, 6.0, 0.0],
                    [0.0, 6.0, 0.0],
                ]],
            ),
            (
                20,
                vec![vec![
                    [0.0, 0.0, 3.0],
                    [10.0, 0.0, 3.0],
                    [10.0, 6.0, 3.0],
                    [0.0, 6.0, 3.0],
                ]],
            ),
            (
                3,
                vec![vec![
                    [0.0, 0.0, 0.0],
                    [10.0, 0.0, 0.0],
                    [10.0, 0.0, 3.0],
                    [0.0, 0.0, 3.0],
                ]],
            ),
            (
                5,
                vec![vec![
                    [10.0, 6.0, 0.0],
                    [0.0, 6.0, 0.0],
                    [0.0, 6.0, 3.0],
                    [10.0, 6.0, 3.0],
                ]],
            ),
            (
                6,
                vec![vec![
                    [0.0, 0.0, 0.0],
                    [0.0, 0.0, 3.0],
                    [0.0, 6.0, 3.0],
                    [0.0, 6.0, 0.0],
                ]],
            ),
            (
                21,
                vec![vec![
                    [10.0, 0.0, 0.0],
                    [10.0, 6.0, 0.0],
                    [10.0, 6.0, 3.0],
                    [10.0, 0.0, 3.0],
                ]],
            ),
        ]);
        before["consumed_by"] = json!("join");
        after["produced_by"] = json!("join");
        let model = json!({"history_bodies": [before, after]});
        let mut ctx = Context::testing(&model);
        map(&json!({"id": "join"}), &blind(3.0, "join"), &mut ctx).unwrap();
        assert_eq!(
            ctx.extra.remove(0)["sketch"]["curves"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
    }

    /// A 10 by 6 plate 3 thick with a half-round trough of radius 1 along its top. With `bar`, a
    /// bar 2 by 4 stands across the trough, 2 higher than the plate, and leaves a piece of the
    /// trough to either side of it.
    fn trough(bar: bool) -> Value {
        let flat = |z: f64, (a, b): (f64, f64), (c, d): (f64, f64)| {
            vec![[a, c, z], [b, c, z], [b, d, z], [a, d, z]]
        };
        let side = |y: f64| vec![[0.0, y, 0.0], [10.0, y, 0.0], [10.0, y, 3.0], [0.0, y, 3.0]];
        let end = |x: f64| {
            vec![
                [x, 0.0, 0.0],
                [x, 6.0, 0.0],
                [x, 6.0, 3.0],
                [x, 4.0, 3.0],
                [x, 2.0, 3.0],
                [x, 0.0, 3.0],
            ]
        };
        let (mut low, mut high) = (
            flat(3.0, (0.0, 10.0), (0.0, 2.0)),
            flat(3.0, (0.0, 10.0), (4.0, 6.0)),
        );
        let mut faces = vec![
            (1, vec![flat(0.0, (0.0, 10.0), (0.0, 6.0))]),
            (4, vec![side(0.0)]),
            (5, vec![side(6.0)]),
            (6, vec![end(0.0)]),
            (7, vec![end(10.0)]),
        ];
        if bar {
            low.splice(
                3..3,
                [
                    [6.0, 2.0, 3.0],
                    [6.0, 1.0, 3.0],
                    [4.0, 1.0, 3.0],
                    [4.0, 2.0, 3.0],
                ],
            );
            high.splice(
                1..1,
                [
                    [4.0, 4.0, 3.0],
                    [4.0, 5.0, 3.0],
                    [6.0, 5.0, 3.0],
                    [6.0, 4.0, 3.0],
                ],
            );
            let across = |x: f64| {
                vec![
                    [x, 1.0, 3.0],
                    [x, 2.0, 3.0],
                    [x, 4.0, 3.0],
                    [x, 5.0, 3.0],
                    [x, 5.0, 5.0],
                    [x, 1.0, 5.0],
                ]
            };
            let along = |y: f64| vec![[4.0, y, 3.0], [6.0, y, 3.0], [6.0, y, 5.0], [4.0, y, 5.0]];
            faces.extend([
                (20, vec![flat(3.0, (0.0, 4.0), (2.0, 4.0))]),
                (21, vec![flat(3.0, (6.0, 10.0), (2.0, 4.0))]),
                (22, vec![across(4.0)]),
                (23, vec![across(6.0)]),
                (24, vec![along(1.0)]),
                (25, vec![along(5.0)]),
                (26, vec![flat(5.0, (4.0, 6.0), (1.0, 5.0))]),
            ]);
        } else {
            faces.push((8, vec![flat(3.0, (0.0, 10.0), (2.0, 4.0))]));
        }
        faces.extend([(2, vec![low]), (3, vec![high])]);
        let mut body = polyhedron(&faces);
        let topology = &mut body["topology"];
        // The faces drawn flat over the trough are its wall, and the lines across it its arcs.
        for id in ["s-8", "s-20", "s-21"] {
            for surface in topology["surfaces"].as_array_mut().unwrap() {
                if surface["id"] == id {
                    surface["geometry"]["value"] = json!({"kind": "cylinder", "radius": 1.0,
                        "axis": {"x": 1.0, "y": 0.0, "z": 0.0}, "origin": {"x": 0.0, "y": 3.0, "z": 3.0}});
                }
            }
            for face in topology["faces"].as_array_mut().unwrap() {
                if face["surface"] == id {
                    face["sense"] = json!("reversed");
                }
            }
        }
        let mut bent = Vec::new();
        for curve in topology["curves"].as_array_mut().unwrap() {
            let line = &curve["geometry"]["value"];
            let (origin, way) = (
                line["origin"].clone(),
                line["direction"]["y"].as_f64().unwrap(),
            );
            let from = origin["y"].as_f64().unwrap();
            if origin["z"] == 3.0 && ((from == 2.0 && way > 0.5) || (from == 4.0 && way < -0.5)) {
                curve["geometry"]["value"] = json!({"kind": "circle", "radius": 1.0,
                    "center": {"x": origin["x"], "y": 3.0, "z": 3.0},
                    "axis": {"x": way, "y": 0.0, "z": 0.0},
                    "ref_direction": {"x": 0.0, "y": -way, "z": 0.0}});
                bent.push(curve["id"].clone());
            }
        }
        for edge in topology["edges"].as_array_mut().unwrap() {
            if bent.contains(&edge["carrier"]["curve"]) {
                edge["carrier"]["param_range"] = json!([0.0, std::f64::consts::PI]);
            }
        }
        body
    }

    #[test]
    fn a_join_may_split_a_round_face_that_runs_across_it() {
        let (mut before, mut after) = (trough(false), trough(true));
        let half = std::f64::consts::PI / 2.0;
        assert!(read(&before).is_some_and(|v| (v - (180.0 - 10.0 * half)).abs() < 1e-9));
        assert!(read(&after).is_some_and(|v| (v - (196.0 - 8.0 * half)).abs() < 1e-9));
        before["consumed_by"] = json!("join");
        after["produced_by"] = json!("join");
        let model = json!({"history_bodies": [before, after]});
        let mut ctx = Context::testing(&model);
        map(&json!({"id": "join"}), &blind(5.0, "join"), &mut ctx).unwrap();
        let sketch = ctx.extra.remove(0);
        // The bar, drawn on the bottom of the plate, up through the trough.
        let (height, normal) = plane_of(&sketch);
        assert!(height.abs() < 1e-9 && normal > 0.0, "{height} {normal}");
        assert_eq!(sketch["sketch"]["curves"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn a_joins_free_end_is_offered_before_the_outlines_of_its_walls() {
        let ring = |(a, b): (f64, f64), (c, d): (f64, f64)| -> Vec<Edge> {
            let at = [[a, c, 2.0], [b, c, 2.0], [b, d, 2.0], [a, d, 2.0]];
            (0..4)
                .map(|k| Edge::Line {
                    start: at[k],
                    end: at[(k + 1) % 4],
                })
                .collect()
        };
        let up = [0.0, 0.0, 1.0];
        let outer = ring((0.0, 10.0), (0.0, 6.0));
        let windowed = [outer.clone(), ring((2.0, 4.0), (2.0, 4.0))].concat();
        let traced = vec![
            (up, 0.0, 2.0, outer.clone()),
            (up, 0.0, 2.0, ring((0.0, 5.0), (0.0, 6.0))),
        ];
        let mut found = traced.clone();
        // The end also gives the outer outline alone, which the walls gave already.
        // An end of a slab no wall gave says nothing.
        let capped = vec![
            (up, 1.0, 2.0, windowed.clone()),
            (up, 0.0, 2.0, windowed),
            (up, 0.0, 2.0, outer),
        ];
        assert_eq!(caps_first(&mut found, capped.clone()), 1);
        let sizes: Vec<usize> = found.iter().map(|(.., edges)| edges.len()).collect();
        assert_eq!(sizes, [8, 4, 4]);
        // Never more than are measured: the walls' own profiles all stay.
        let mut full: Vec<Candidate> = (0..CANDIDATES)
            .map(|k| (up, 0.0, 2.0, ring((0.0, 11.0 + k as f64), (0.0, 1.0))))
            .collect();
        assert_eq!(caps_first(&mut full, capped), 0);
        assert_eq!(full.len(), CANDIDATES);
    }

    /// A box between two corners, its faces in the slots `slots`: -z, +z, -y, +y, -x, +x.
    fn between(low: V3, high: V3, slots: [usize; 6]) -> Value {
        let at = |i: usize| [0, 1, 2].map(|k| if i >> k & 1 == 0 { low[k] } else { high[k] });
        let rings = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let faces: Vec<_> = slots
            .into_iter()
            .zip(rings)
            .map(|(slot, ring)| (slot, vec![ring.map(at).to_vec()]))
            .collect();
        polyhedron(&faces)
    }

    #[test]
    fn a_join_takes_the_outline_of_an_earlier_extrude_with_the_same_curves() {
        // A strip along a plate as high as the strip. The end of the join shows the outline of
        // both together, and that rebuilds the body too. An earlier extrude of the same strip,
        // to another height, says which it is.
        let mut strip = between([0.0, 6.0, 0.0], [10.0, 8.0, 1.0], [31, 32, 33, 34, 35, 36]);
        strip["produced_by"] = json!("first");
        let mut before = between([0.0; 3], [10.0, 6.0, 4.0], [1, 2, 3, 4, 5, 6]);
        before["consumed_by"] = json!("join");
        let mut after = between([0.0; 3], [10.0, 8.0, 4.0], [1, 2, 3, 14, 5, 6]);
        after["produced_by"] = json!("join");
        let model = json!({"history_bodies": [strip, before, after]});
        let record = |id: &str, curves: [u64; 4]| {
            let members = curves
                .map(|c| json!({"curve_primary_id": c, "kind": 3, "incidence_words": [0, 1]}));
            json!({"id": id, "extrude_profile": {"entity_id": "sketch",
                "region_selection": {"regions": [{"members": members}]}}})
        };
        let area = |second: [u64; 4]| {
            let mut ir = cadmpeg_ir::CadIr::empty();
            ir.native = serde_json::from_value(json!({"f3d": {"design_parameter_scopes": [
                record("test:record:first#1", [1, 2, 3, 4]),
                record("test:record:join#1", second)]}}))
            .unwrap();
            let source = dutchman_core::Model {
                ir,
                fidelity: None,
                name: "Synthetic strip".into(),
                source_file: None,
                assembly: None,
                source_step: None,
                merge_bodies: false,
                openscad: None,
                configuration_geometry: Default::default(),
            };
            let mut ctx = Context::testing(&model);
            ctx.source = Some(&source);
            let first = json!({"id": "first", "native_ref": "test:record:first#1"});
            map(&first, &blind(1.0, "new_body"), &mut ctx).unwrap();
            ctx.extra.clear();
            let join = json!({"id": "join", "native_ref": "test:record:join#1",
                "recovered_choice": 0});
            map(&join, &blind(4.0, "join"), &mut ctx).unwrap();
            assert!(ctx.recovered_among > 1);
            let points = &ctx.extra[0]["sketch"]["points"];
            let along = |k: usize| {
                let at = points.as_array().unwrap().iter();
                let at: Vec<f64> = at
                    .filter(|p| p["id"] != "origin")
                    .map(|p| p["pos"][k].as_f64().unwrap())
                    .collect();
                at.iter().copied().fold(f64::MIN, f64::max)
                    - at.iter().copied().fold(f64::MAX, f64::min)
            };
            along(0) * along(1)
        };
        assert!((area([4, 3, 2, 1]) - 20.0).abs() < 1e-9);
        // Other curves say nothing: the outline of the end stays first.
        assert!((area([1, 2, 3, 5]) - 80.0).abs() < 1e-9);
    }

    #[test]
    fn a_profile_left_open_is_offered_once_for_each_reading() {
        let mut before = chamfered(Some([2.0, 2.0]), 3);
        let mut after = chamfered(None, 3);
        before["consumed_by"] = json!("cut");
        after["produced_by"] = json!("cut");
        let model = json!({"history_bodies": [before, after]});
        let ctx = Context::testing(&model);
        let feature = json!({"id": "cut", "definition": {"kind": "operation",
            "value": {"kind": "extrude", "value": blind(2.0, "cut")}}});
        let readings = super::super::infer::readings_of(feature, &ctx);
        let choices: Vec<_> = readings
            .iter()
            .map(|one| one["recovered_choice"].as_u64())
            .collect();
        assert!(choices.len() > 1, "{choices:?}");
        assert!(choices
            .iter()
            .enumerate()
            .all(|(at, choice)| *choice == Some(at as u64)));
    }

    #[test]
    fn a_new_slanted_wall_edge_is_still_refused() {
        // The cut lowers a sloping boss top to another slope: its walls keep their faces and
        // get slanted edges that neither body had before.
        let before = chamfered(Some([2.0, 1.0]), 3);
        assert!(volume(&before).is_some_and(|v| (v.volume - 126.0).abs() < 1e-9));
        let why = cut_between(before, chamfered(Some([1.0, 0.5]), 3), 2.5).unwrap_err();
        assert!(why.contains("slants across the axis"), "{why}");
    }

    #[test]
    fn the_same_plate_before_and_after_is_a_feature_that_changed_nothing() {
        let mut before = plate(true);
        before["consumed_by"] = json!("same");
        let mut after = plate(true);
        after["produced_by"] = json!("same");
        let model = json!({"history_bodies": [before, after]});
        let ctx = Context::testing(&model);
        let native = json!({"profile": {"kind": "planar", "value": {"kind": "native"}}});
        let one = json!({"id": "same", "source_properties": {"affected_bodies": "3"}});
        assert!(leaves_body_unchanged(&one, &native, &ctx));
        // Several affected bodies, of which only one was recorded, or none named: not proven.
        let many = json!({"id": "same", "source_properties": {"affected_bodies": "3,4"}});
        assert!(!leaves_body_unchanged(&many, &native, &ctx));
        assert!(!leaves_body_unchanged(
            &json!({"id": "same"}),
            &native,
            &ctx
        ));
        let mut gone = plate(false);
        gone["produced_by"] = json!("same");
        let mut before = plate(true);
        before["consumed_by"] = json!("same");
        let model = json!({"history_bodies": [before, gone]});
        let ctx = Context::testing(&model);
        assert!(!leaves_body_unchanged(&one, &native, &ctx));
    }

    fn line(a: (f64, f64), b: (f64, f64)) -> Edge {
        Edge::Line {
            start: [a.0, a.1, 0.0],
            end: [b.0, b.1, 0.0],
        }
    }

    #[test]
    fn overlapping_straight_rims_are_split_into_one_loop() {
        // A rectangle 6 by 2 whose bottom side is given as two overlapping lines, with a spur
        // beyond its corner that no loop uses.
        let rims = vec![
            line((0.0, 0.0), (4.0, 0.0)),
            line((2.0, 0.0), (6.0, 0.0)),
            line((6.0, 0.0), (6.0, 2.0)),
            line((6.0, 2.0), (0.0, 2.0)),
            line((0.0, 2.0), (0.0, 0.0)),
            line((6.0, 2.0), (8.0, 2.0)),
        ];
        let axis = [0.0, 0.0, 1.0];
        let found = loops(&rims, axis, 3.0, Some(36.0));
        let [one] = found.as_slice() else {
            panic!("{} loops", found.len())
        };
        assert!(closed(one));
        assert_eq!(
            one.len(),
            6,
            "the bottom side is cut at 2 and 4, and the loop has no spur"
        );
        // The prism holds the change, or it is another feature; more is allowed where the
        // profile reaches out of the material.
        assert_eq!(loops(&rims, axis, 3.0, Some(30.0)).len(), 1);
        assert!(loops(&rims, axis, 3.0, Some(37.0)).is_empty());
        assert!(loops(&rims, axis, 3.0, None).is_empty());
    }

    #[test]
    fn rims_that_give_several_loops_give_every_loop_smallest_first() {
        let axis = [0.0, 0.0, 1.0];
        let square = |x: f64, side: f64| {
            vec![
                line((x, 0.0), (x + side, 0.0)),
                line((x + side, 0.0), (x + side, side)),
                line((x + side, side), (x, side)),
                line((x, side), (x, 0.0)),
            ]
        };
        // Two squares apart: each alone, then both.
        let mut two = square(0.0, 2.0);
        two.extend(square(5.0, 3.0));
        let found = loops(&two, axis, 1.0, Some(0.0));
        assert_eq!(found.len(), 3);
        assert_eq!(found.first().map(Vec::len), Some(4));
        assert_eq!(found.last().map(Vec::len), Some(8));
        // A volume only the larger square holds leaves it alone.
        assert_eq!(loops(&two, axis, 1.0, Some(5.0)).len(), 1);
        // Two squares that overlap cut each other: their outlines, the overlap and the union.
        let mut crossing = square(0.0, 2.0);
        crossing.extend(square(1.0, 2.0));
        assert!(loops(&crossing, axis, 1.0, Some(0.0)).len() >= 3);
        // A rim that is no line, arc or circle about the axis is no arrangement.
        let tilted = Edge::Circle {
            center: [0.0; 3],
            radius: 1.0,
            start: [1.0, 0.0, 0.0],
            axis: [1.0, 0.0, 0.0],
        };
        assert!(loops(&[tilted], axis, 1.0, Some(0.0)).is_empty());
    }

    #[test]
    fn arcs_and_circles_are_split_where_they_cross_lines() {
        let axis = [0.0, 0.0, 1.0];
        let circle = Edge::Circle {
            center: [0.0; 3],
            radius: 1.0,
            start: [1.0, 0.0, 0.0],
            axis,
        };
        // A circle cut by a line through it has three simple loops: each half disc (an arc
        // and the chord) and the whole disc (both arcs). All their edges together are both
        // arcs and the chord, three edges at each end of it, which outlines nothing: the
        // union of the half discs is the whole disc, already there.
        let found = loops(
            &[circle.clone(), line((-2.0, 0.0), (2.0, 0.0))],
            axis,
            1.0,
            Some(0.0),
        );
        assert_eq!(found.len(), 3, "{}", found.len());
        assert!(found.iter().all(|one| closed(one)));
        // The half discs sweep half of the whole one.
        assert_eq!(found.first().map(Vec::len), Some(2));
        let half = loops(&[circle], axis, 1.0, Some(3.0));
        assert_eq!(
            half.len(),
            1,
            "a circle alone is one loop, and it holds 3.14"
        );
        // An arc and the chord under it, the arc given about the opposite axis.
        let arc = Edge::Arc {
            center: [0.0; 3],
            radius: 1.0,
            axis: [0.0, 0.0, -1.0],
            from: [-1.0, 0.0, 0.0],
            to: [1.0, 0.0, 0.0],
            sweep: std::f64::consts::PI,
        };
        let found = loops(&[arc, line((-1.0, 0.0), (1.0, 0.0))], axis, 1.0, Some(1.5));
        let [one] = found.as_slice() else {
            panic!("{} loops", found.len())
        };
        assert_eq!(one.len(), 2);
        assert!(closed(one));
        // The half disc holds 1.57 and no more.
        assert!(loops(&[one.clone()].concat(), axis, 1.0, Some(1.6)).is_empty());
    }

    #[test]
    fn the_two_halves_of_a_circle_between_the_same_points_are_two_edges() {
        let half = |from: V3, to: V3, axis: V3| Edge::Arc {
            center: [0.0; 3],
            radius: 2.0,
            axis,
            from,
            to,
            sweep: std::f64::consts::PI,
        };
        let (east, west, up) = ([2.0, 0.0, 0.0], [-2.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert!(!same_edge(&half(east, west, up), &half(west, east, up)));
        // The same half, run the other way about the reversed axis.
        assert!(same_edge(
            &half(east, west, up),
            &half(west, east, [0.0, 0.0, -1.0])
        ));
    }

    #[test]
    fn caps_that_touch_at_points_are_outlined_alone_and_together() {
        let axis = [0.0, 0.0, 1.0];
        let square = |x: f64, y: f64| {
            vec![
                line((x, y), (x + 1.0, y)),
                line((x + 1.0, y), (x + 1.0, y + 1.0)),
                line((x + 1.0, y + 1.0), (x, y + 1.0)),
                line((x, y + 1.0), (x, y)),
            ]
        };
        // Two faces that share an edge make one group; a third touches it at a corner.
        let (one, two, corner) = (square(0.0, 0.0), square(1.0, 0.0), square(2.0, 1.0));
        let row = json!({});
        let face = Face {
            row: &row,
            recorded: &row,
            plane: Some((axis, [0.0; 3])),
            cylinder: None,
            round: None,
            conical: false,
            swept: None,
        };
        let changed = [
            (&face, one.as_slice(), Change::Added),
            (&face, two.as_slice(), Change::Added),
            (&face, corner.as_slice(), Change::Added),
        ];
        let found = caps_outlines(&changed, &[], "join", axis, (-1.0, 0.0), false);
        assert_eq!(found.iter().map(Vec::len).collect::<Vec<_>>(), [10, 6, 4]);
        assert!(found.iter().all(|outline| even_ends(outline)));
        assert!(!closed(&found[0]) && closed(&found[1]) && closed(&found[2]));
        // Faces on a surface the body already had count only where they are asked for.
        let old = [Face {
            row: &row,
            recorded: &row,
            plane: Some((axis, [0.0; 3])),
            cylinder: None,
            round: None,
            conical: false,
            swept: None,
        }];
        assert!(caps_outlines(&changed, &old, "join", axis, (-1.0, 0.0), false).is_empty());
        assert_eq!(
            caps_outlines(&changed, &old, "join", axis, (-1.0, 0.0), true).len(),
            3
        );
        // Nothing looks out of the other end.
        assert!(caps_outlines(&changed, &[], "join", axis, (1.0, 0.0), false).is_empty());
    }

    #[test]
    fn a_line_an_arc_leaves_a_hair_off_tangent_grazes_it() {
        let arc = |start: f64| {
            json!({"geometry": {"kind": "arc", "center": {"u": 0.0, "v": 0.0}, "radius": 2.0,
                "start_angle": start, "end_angle": start + 1.0}})
        };
        let line = |from: [f64; 2]| {
            json!({"geometry": {"kind": "line", "start": {"u": from[0], "v": from[1]},
                "end": {"u": from[0], "v": from[1] - 5.0}}})
        };
        let at = |angle: f64| [2.0 * angle.cos(), 2.0 * angle.sin()];
        let off = std::f64::consts::PI - 4e-4;
        // The line runs straight down from where the arc starts, a hair before its leftmost point.
        assert!(grazes(&[arc(off), line(at(off))]));
        // Tangent, and a clear corner.
        let tangent = std::f64::consts::PI;
        assert!(!grazes(&[arc(tangent), line(at(tangent))]));
        assert!(!grazes(&[arc(2.0), line(at(2.0))]));
        // A line that ends elsewhere says nothing about the arc.
        assert!(!grazes(&[arc(off), line([5.0, 0.0])]));
    }

    #[test]
    fn the_same_loops_swept_from_either_end_are_one_solid() {
        let axis = [0.0, 0.0, 1.0];
        let edges = vec![line((0.0, 0.0), (1.0, 0.0))];
        let up: Vec<Edge> = edges
            .iter()
            .map(|edge| edge.clone().moved([0.0, 0.0, 2.0]))
            .collect();
        let known = (0.0, 2.0, up);
        assert!(same_sweep(&known, 2.0, 0.0, &edges, axis));
        assert!(!same_sweep(&known, 3.0, 1.0, &edges, axis));
        assert!(!same_sweep(
            &known,
            2.0,
            0.0,
            &[line((0.0, 0.0), (2.0, 0.0))],
            axis
        ));
    }

    #[test]
    fn two_arcs_that_close_a_circle_are_written_as_one_circle() {
        let axis = [0.0, 0.0, 1.0];
        let half = |from: V3, to: V3| Edge::Arc {
            center: [0.0; 3],
            radius: 2.0,
            axis,
            from,
            to,
            sweep: std::f64::consts::PI,
        };
        let joined = classify::merged(vec![
            half([2.0, 0.0, 0.0], [-2.0, 0.0, 0.0]),
            half([-2.0, 0.0, 0.0], [2.0, 0.0, 0.0]),
        ]);
        assert!(
            matches!(joined.as_slice(), [Edge::Circle { radius, .. }] if (*radius - 2.0).abs() < 1e-12),
            "{}",
            joined.len()
        );
        // Arcs that meet a third edge are left apart.
        let kept = classify::merged(vec![
            half([2.0, 0.0, 0.0], [-2.0, 0.0, 0.0]),
            half([-2.0, 0.0, 0.0], [2.0, 0.0, 0.0]),
            line((2.0, 0.0), (5.0, 0.0)),
        ]);
        assert_eq!(kept.len(), 3);
    }

    #[test]
    fn an_arc_whose_ends_lie_off_its_circle_by_the_recorded_gap_still_meets_its_line() {
        let axis = [0.0, 0.0, 1.0];
        // A quarter arc about the origin whose recorded end lies 0.0015 outside its circle,
        // where a line leaves it: the line ends exactly there, so the two share one vertex.
        let arc = Edge::Arc {
            center: [0.0; 3],
            radius: 10.0,
            axis,
            from: [10.0, 0.0, 0.0],
            to: [0.0, 10.0015, 0.0],
            sweep: std::f64::consts::FRAC_PI_2,
        };
        let edges = [
            arc,
            line((0.0, 10.0015), (-5.0, 10.0015)),
            line((-5.0, 10.0015), (-5.0, 0.0)),
            line((-5.0, 0.0), (10.0, 0.0)),
        ];
        let found = arrangement(&edges, axis, true).unwrap();
        // Four corners, and the vertex on the circle is not doubled.
        assert_eq!(found.vertices.len(), 4, "{:?}", found.vertices);
        // A gap beyond the rounding of a recording is refused.
        let far = Edge::Arc {
            center: [0.0; 3],
            radius: 10.0,
            axis,
            from: [10.0, 0.0, 0.0],
            to: [0.0, 10.1, 0.0],
            sweep: std::f64::consts::FRAC_PI_2,
        };
        assert!(arrangement(&[far], axis, true).is_none());
    }

    #[test]
    fn a_line_that_touches_a_circle_meets_it_at_one_point() {
        let axis = [0.0, 0.0, 1.0];
        let circle = Edge::Circle {
            center: [0.0; 3],
            radius: 5.0,
            start: [0.0, -5.0, 0.0],
            axis,
        };
        // The line lies a rounding error inside the circle; solving the quadratic as it stands
        // would give two crossings a few hundredths of a millimetre apart.
        let touching = line((-6.0, 4.9999999996), (6.0, 4.9999999996));
        let found = arrangement(&[circle, touching], axis, true).unwrap();
        for (i, p) in found.vertices.iter().enumerate() {
            for q in found.vertices.iter().skip(i + 1) {
                assert!(
                    norm(sub(*p, *q)) > 0.01,
                    "two vertices {:?} {:?} lie almost together",
                    p,
                    q
                );
            }
        }
    }

    /// A recorded body read into the faces and boundaries `classify` works on.
    fn solid_of(body: &Value) -> (Vec<Face<'_>>, Vec<Vec<Edge>>) {
        let tables = Tables::new(body, "").unwrap();
        let faces = tables.faces("").unwrap();
        let edges = faces
            .iter()
            .map(|face| tables.boundary(face.row).unwrap())
            .collect();
        (faces, edges)
    }

    fn boss_rim(height: f64) -> Vec<Edge> {
        let corner = |x: f64, y: f64| [x, y, height];
        let ring = [(3.0, 2.0), (7.0, 2.0), (7.0, 5.0), (3.0, 5.0)];
        (0..4)
            .map(|i| Edge::Line {
                start: corner(ring[i].0, ring[i].1),
                end: corner(ring[(i + 1) % 4].0, ring[(i + 1) % 4].1),
            })
            .collect()
    }

    #[test]
    fn material_along_the_axis_is_counted_on_the_faces() {
        let body = plate(true);
        let (faces, edges) = solid_of(&body);
        let solid = classify::Solid {
            faces: &faces,
            edges: &edges,
        };
        let axis = [0.0, 0.0, 1.0];
        let at = |x: f64, y: f64, slab: (f64, f64)| {
            classify::material_for_test(solid, [x, y, 0.0], axis, slab).unwrap()
        };
        // Over the boss the material runs to 4, over the plate to 2, off the plate there is none.
        assert_eq!(at(5.0, 3.0, (0.0, 6.0)), vec![(0.0, 4.0)]);
        assert_eq!(at(1.0, 1.0, (0.0, 6.0)), vec![(0.0, 2.0)]);
        assert!(at(-1.0, -1.0, (0.0, 6.0)).is_empty());
        // Within a slab the stretches are cut at it.
        assert_eq!(at(5.0, 3.0, (1.0, 3.0)), vec![(1.0, 3.0)]);
        assert_eq!(at(5.0, 3.0, (3.0, 6.0)), vec![(3.0, 4.0)]);
    }

    #[test]
    fn the_regions_a_cut_took_are_read_from_the_bodies_on_both_sides_of_it() {
        let before = plate(true);
        let after = plate(false);
        let (then_faces, then_edges) = solid_of(&before);
        let (now_faces, now_edges) = solid_of(&after);
        let then = classify::Solid {
            faces: &then_faces,
            edges: &then_edges,
        };
        let now = classify::Solid {
            faces: &now_faces,
            edges: &now_edges,
        };
        let axis = [0.0, 0.0, 1.0];
        // From the top of the boss down to the plate: the boss is the profile.
        match classify::profile(&boss_rim(2.0), axis, (4.0, 2.0), "cut", then, now) {
            classify::Outcome::Profile(edges) => assert_eq!(edges.len(), 4),
            classify::Outcome::Refused(why) => panic!("{why}"),
            classify::Outcome::Unsupported => panic!("unsupported"),
        }
        // A slab that reaches into the plate holds material after the cut over the boss
        // footprint: the extrude would have taken it, so this is not the extrude's slab.
        assert!(matches!(
            classify::profile(&boss_rim(1.0), axis, (4.0, 1.0), "cut", then, now),
            classify::Outcome::Refused(_)
        ));
        // A slab that takes only the top of the boss: the bodies still differ below it, so it
        // is part of the extrude and not all of it.
        assert!(matches!(
            classify::profile(&boss_rim(3.0), axis, (4.0, 3.0), "cut", then, now),
            classify::Outcome::Refused(_)
        ));
        // A slab above everything differs nowhere.
        assert!(matches!(
            classify::profile(&boss_rim(5.0), axis, (6.0, 5.0), "cut", then, now),
            classify::Outcome::Refused(_)
        ));
        // As a join the other way round: the boss is added to the plate.
        match classify::profile(&boss_rim(2.0), axis, (2.0, 4.0), "join", now, then) {
            classify::Outcome::Profile(edges) => assert_eq!(edges.len(), 4),
            classify::Outcome::Refused(why) => panic!("{why}"),
            classify::Outcome::Unsupported => panic!("unsupported"),
        }
    }

    #[test]
    fn open_rims_are_not_a_profile() {
        let line = |a: V3, b: V3| Edge::Line { start: a, end: b };
        let square = vec![
            line([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
            line([1.0, 0.0, 0.0], [1.0, 1.0, 0.0]),
            line([1.0, 1.0, 0.0], [0.0, 1.0, 0.0]),
            line([0.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
        ];
        assert!(closed(&square));
        assert!(!closed(&square[..3]));
    }
}
