//! Revolves, as SolidCraft revolve features.
//!
//! One-sided solid sweeps follow the oriented CADIR axis. SolidCraft instead sweeps toward
//! the sketch normal, so their angle sign is proven from the selected profile placement.
//! Symmetric, equal two-sided, and full turns need no direction proof.

use std::collections::BTreeSet;
use std::f64::consts::TAU;

use serde_json::{json, Value};

use super::extrude::{body_names, operation};
use super::profile::profile;
use super::sketch::{cross, dot, number, p2, unit, v3, Mapped};
use super::{name, Context};

/// Marks a one-sided partial revolve of a face, whose angle was signed for the side its face
/// sketch was assumed to be on: the replay that proves the face's side negates the angle when
/// the sketch has to be mirrored. Removed once the replay has run.
pub(super) const FACE_SIDE: &str = "_face_side";

/// How far from a full turn (radians) a one-sided revolve may be and still be one.
const FULL_TURN: f64 = 1e-9;

/// How far from the sketch plane (mm, and as a cosine for the direction) the axis may lie.
const IN_PLANE: f64 = 1e-6;

/// Maps a revolve feature whose operation is `definition`.
pub(crate) fn map(feature: &Value, definition: &Value, ctx: &mut Context) -> Result<Value, String> {
    let construction = definition.get("construction").unwrap_or(&Value::Null);
    if construction.get("kind").and_then(Value::as_str) != Some("resolved") {
        let missing = construction
            .pointer("/value/kind")
            .and_then(Value::as_str)
            .unwrap_or("construction");
        return Err(format!("its revolve {missing} is not resolved"));
    }
    let construction = construction.get("value").unwrap_or(&Value::Null);
    let surface = construction.get("solid").and_then(Value::as_bool) == Some(false);
    match construction.get("face_maker_class").and_then(Value::as_str) {
        // SolidCraft builds profile regions with nested islands, as the bullseye maker does.
        None | Some("Part::FaceMakerBullseye") => {}
        Some(maker) => {
            return Err(format!(
                "revolves whose faces are built by {maker} are not supported yet \
                 (SolidCraft builds profile regions as Part::FaceMakerBullseye does)"
            ))
        }
    }
    // The fuse order and the single-face policy do not change the result of a revolve that
    // was built: the order only swaps the fuse operands, and the policy only rejects a
    // profile of several faces.
    // A surface turned from open curve chains: SolidCraft takes them as `curves`, not as
    // profiles, which must be closed.
    let open = if surface {
        super::profile::open_chains(construction.get("profile"), ctx)?
    } else {
        None
    };
    let face_profile = construction
        .get("profile")
        .map(super::profile::planar)
        .filter(|reference| {
            reference.get("kind").and_then(Value::as_str) == Some("historical_faces")
        });
    let (sketch_id, profiles) = match (&open, face_profile) {
        (Some((sketch, _)), _) => (sketch.clone(), Value::Null),
        (None, Some(reference)) => {
            if surface {
                return Err(
                    "a surface revolve of a face is not mapped yet (its profile is not a closed sketch region)"
                        .to_owned(),
                );
            }
            if feature
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| ctx.reapplied.contains(id))
            {
                // Its body was imported as the design ends, so the face is not the one the
                // revolve turned.
                return Err(
                    "a revolve of a face, re-applied to a base body stored only as the design \
                     ends, is not mapped yet: the face is known only on the body before it"
                        .to_owned(),
                );
            }
            // The sketch of the face's boundary: its side is assumed and the replay corrects
            // it, negating a one-sided partial angle signed for the assumed side.
            super::face_profile::map(
                feature,
                reference.get("value").unwrap_or(&Value::Null),
                ctx,
                None,
            )?
        }
        (None, None) => profile(construction.get("profile"), ctx)?,
    };
    let sketch = ctx
        .sketches
        .get(&sketch_id)
        .ok_or("its sketch is not an earlier mapped sketch")?;
    let sketch_feature = sketch.feature;
    let placed = axis(construction.get("axis"), sketch.normal, sketch.origin)?;
    let axis = sketch_line(construction.get("axis"), &sketch_id, sketch)?
        .unwrap_or_else(|| placed.clone());
    let extent = construction.get("extent");
    if extent.is_some_and(|extent| {
        ["termination", "first", "second"].iter().any(|key| {
            extent
                .get(key)
                .and_then(|end| number(end.get("angle")))
                .is_some_and(|angle| angle < 0.0)
        })
    }) && !crate::VersionGate::SignedRevolve.supported(ctx.target_version)
    {
        return Err("a negative revolve angle is not supported yet on targets before SolidCraft 0.60.0; kept the final geometry".to_owned());
    }
    let (mut angle, symmetric) = sweep(extent)?;
    let mut bound = None;
    let mut face_side = false;
    if !symmetric && TAU - angle.abs() > FULL_TURN {
        if surface {
            return Err("one-sided partial surface revolves are not mapped yet (their sweep side is not proven)".to_owned());
        }
        angle *= if face_profile.is_some() {
            face_sweep_sign(&placed, sketch, ctx)?
        } else {
            sweep_sign(
                &placed,
                sketch,
                &sketch_id,
                &profiles,
                construction.get("profile"),
                ctx,
            )?
        };
        face_side = face_profile.is_some();
        bound = ctx
            .bound_parameter(feature, angle.abs())
            .or_else(|| ctx.owned_parameter(feature, "AlongAngle", angle.abs()));
    }
    if surface && TAU - angle.abs() <= FULL_TURN {
        return Err(
            "full-turn surface revolves are not supported yet (SolidCraft closes them into a solid)"
                .to_owned(),
        );
    }
    let operation = if surface {
        "new_body"
    } else {
        operation(definition.get("op"))?
    };
    let body_names = body_names(feature, ctx, operation);

    let id = ctx.id();
    ctx.builds = true;
    let mut out = json!({
        "id": id,
        "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("Revolve{id}")),
        "type": if surface { "surface_revolve" } else { "revolve" },
        "suppressed": false,
        "sketch": sketch_feature,
        "profiles": profiles,
        "axis": axis,
        "angle": bound.map_or_else(
            || format!("{} deg", angle.to_degrees()),
            |name| if angle < 0.0 { format!("-({name})") } else { name },
        ),
        "operation": operation,
        "convention": "sketch_normal",
    });
    if let Some(fields) = out.as_object_mut() {
        if surface {
            fields.remove("operation");
            fields.remove("convention");
        }
        if let Some((_, curves)) = open {
            fields.remove("profiles");
            fields.insert("curves".to_owned(), json!(curves));
        }
        if symmetric {
            fields.insert("symmetric".to_owned(), json!(true));
        }
        if face_side {
            fields.insert(FACE_SIDE.to_owned(), json!(true));
        }
        if let Some(names) = body_names {
            fields.insert("body_names".to_owned(), json!(names));
        }
    }
    Ok(out)
}

/// The sweep sign of a face profile on the side its sketch was assumed to be on: the face's
/// boundary must lie on one side of the oriented axis.
fn face_sweep_sign(axis: &Value, sketch: &Mapped, ctx: &Context) -> Result<f64, String> {
    let missing = "its one-sided revolve sweep side is not proven (the face must lie on one side of the oriented axis)";
    let vector = |key| -> Option<[f64; 3]> {
        let values = axis.get(key)?.as_array()?;
        Some([
            number(values.first())?,
            number(values.get(1))?,
            number(values.get(2))?,
        ])
    };
    let origin = vector("origin").ok_or(missing)?;
    let direction = vector("dir").ok_or(missing)?;
    let radial = unit(cross(sketch.normal, direction)).ok_or(missing)?;
    let (low, high) = super::face_profile::bounds_by(ctx, |point| {
        dot(
            radial,
            [
                point[0] - origin[0],
                point[1] - origin[1],
                point[2] - origin[2],
            ],
        )
    })
    .ok_or(missing)?;
    if low >= -IN_PLANE && high > IN_PLANE {
        Ok(1.0)
    } else if high <= IN_PLANE && low < -IN_PLANE {
        Ok(-1.0)
    } else {
        Err(missing.to_owned())
    }
}

/// The angle of a revolve turned the other way, as `map` writes it.
pub(super) fn negated(angle: &str) -> String {
    if let Some(inner) = angle
        .strip_prefix("-(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        inner.to_owned()
    } else if let Some(rest) = angle.strip_prefix('-') {
        rest.to_owned()
    } else if angle.ends_with(" deg") {
        format!("-{angle}")
    } else {
        format!("-({angle})")
    }
}

/// SolidCraft's positive angle turns each profile toward the sketch normal, regardless
/// of axis sign. Bound every selected curve on one side of the oriented source axis;
/// its right-hand rotation then either agrees with that normal or opposes it.
fn sweep_sign(
    axis: &Value,
    sketch: &Mapped,
    sketch_id: &str,
    profiles: &Value,
    reference: Option<&Value>,
    ctx: &Context,
) -> Result<f64, String> {
    let missing = "its one-sided revolve sweep side is not proven (selected profile curves must lie on one side of the oriented axis)";
    let vector = |key| -> Option<[f64; 3]> {
        let values = axis.get(key)?.as_array()?;
        Some([
            number(values.first())?,
            number(values.get(1))?,
            number(values.get(2))?,
        ])
    };
    let origin = vector("origin").ok_or(missing)?;
    let direction = vector("dir").ok_or(missing)?;
    let radial = cross(sketch.normal, direction);
    let at = |point| {
        let world = sketch.world(point);
        dot(
            radial,
            [
                world[0] - origin[0],
                world[1] - origin[1],
                world[2] - origin[2],
            ],
        )
    };
    if profiles.get("type").and_then(Value::as_str) == Some("points") {
        let (low, high) =
            super::profile::trimmed_bounds(reference, ctx, sketch, at).ok_or(missing)?;
        return if low >= -IN_PLANE && high > IN_PLANE {
            Ok(1.0)
        } else if high <= IN_PLANE && low < -IN_PLANE {
            Ok(-1.0)
        } else {
            Err(missing.to_owned())
        };
    }
    let all = profiles.get("type").and_then(Value::as_str) == Some("all");
    let mut selected = BTreeSet::new();
    selected_curves(profiles, &mut selected);
    let mut sign: f64 = 0.0;
    for entity in ctx
        .arena("sketch_entities")
        .iter()
        .filter(|entity| entity.get("sketch").and_then(Value::as_str) == Some(sketch_id))
    {
        let selected = if all {
            entity.get("construction").and_then(Value::as_bool) != Some(true)
        } else {
            entity
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| sketch.curve(id))
                .is_some_and(|curve| selected.contains(curve.id.as_str()))
        };
        if !selected {
            continue;
        }
        let geometry = entity.get("geometry").ok_or(missing)?;
        let (low, high) = match geometry.get("kind").and_then(Value::as_str) {
            Some("point" | "reference_line") => continue,
            Some("line") => {
                let a = at(p2(geometry.get("start")).ok_or(missing)?);
                let b = at(p2(geometry.get("end")).ok_or(missing)?);
                (a.min(b), a.max(b))
            }
            // The arc of a dome or a ball section stays on one side of an axis its circle
            // crosses, so an arc is bounded by what it covers.
            Some("arc") => arc_bounds(geometry, at).ok_or(missing)?,
            // A whole carrier disk is a conservative bound even for a trimmed ellipse.
            Some("circle" | "ellipse") => {
                let center = at(p2(geometry.get("center")).ok_or(missing)?);
                let radius = if geometry.get("kind").and_then(Value::as_str) == Some("ellipse") {
                    number(geometry.get("major_radius"))
                        .zip(number(geometry.get("minor_radius")))
                        .map(|(major, minor)| major.max(minor))
                } else {
                    number(geometry.get("radius"))
                }.filter(|radius| *radius > 0.0).ok_or(missing)?;
                (center - radius, center + radius)
            }
            Some(kind) => return Err(format!(
                "its one-sided revolve sweep side is not proven (bounds for {kind} profile curves are not mapped yet)"
            )),
            None => return Err(missing.to_owned()),
        };
        if !low.is_finite() || !high.is_finite() {
            return Err(missing.to_owned());
        }
        let side = if low >= -IN_PLANE && high > IN_PLANE {
            1.0
        } else if high <= IN_PLANE && low < -IN_PLANE {
            -1.0
        } else if low.abs() <= IN_PLANE && high.abs() <= IN_PLANE {
            continue;
        } else {
            return Err(missing.to_owned());
        };
        if sign != 0.0 && sign != side {
            return Err(missing.to_owned());
        }
        sign = side;
    }
    if sign == 0.0 {
        return Err(missing.to_owned());
    }
    Ok(sign)
}

/// The least and greatest value over an arc of `at`, which is affine in the sketch point.
fn arc_bounds(geometry: &Value, at: impl Fn([f64; 2]) -> f64) -> Option<(f64, f64)> {
    let [u, v] = p2(geometry.get("center"))?;
    let radius = number(geometry.get("radius")).filter(|radius| *radius > 0.0)?;
    let start = number(geometry.get("start_angle"))?;
    let end = number(geometry.get("end_angle"))?;
    // Angles keep their signed sweep: a clockwise arc covers what its reverse covers.
    let (from, sweep) = (start.min(end), (end - start).abs());
    let base = at([u, v]);
    let x = at([u + radius, v]) - base;
    let y = at([u, v + radius]) - base;
    let value = |angle: f64| base + x * angle.cos() + y * angle.sin();
    let steepest = y.atan2(x);
    let (mut low, mut high) = (value(start).min(value(end)), value(start).max(value(end)));
    for angle in [steepest, steepest + std::f64::consts::PI] {
        if (angle - from).rem_euclid(TAU) <= sweep {
            low = low.min(value(angle));
            high = high.max(value(angle));
        }
    }
    Some((low, high))
}

/// Selections produced by `profile` contain curve ids in bounded nested arrays/objects.
fn selected_curves<'a>(selection: &'a Value, ids: &mut BTreeSet<&'a str>) {
    match selection {
        Value::String(value) => {
            ids.insert(value);
        }
        Value::Array(values) => {
            for value in values {
                selected_curves(value, ids);
            }
        }
        Value::Object(fields) => {
            for value in fields.values() {
                selected_curves(value, ids);
            }
        }
        _ => {}
    }
}

/// The axis as a line of the profile's own sketch, when the source chose one.
fn sketch_line(
    axis: Option<&Value>,
    sketch_id: &str,
    sketch: &Mapped,
) -> Result<Option<Value>, String> {
    let Some(reference) = axis.and_then(|axis| axis.get("reference")) else {
        return Ok(None);
    };
    if reference.get("kind").and_then(Value::as_str) != Some("sketch_curves") {
        return Ok(None);
    }
    let Some(value) = reference.get("value") else {
        return Ok(None);
    };
    if value.get("sketch").and_then(Value::as_str) != Some(sketch_id) {
        return Ok(None);
    }
    let [entity] = value
        .get("curves")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    else {
        return Ok(None);
    };
    let Some(entity) = entity.as_str() else {
        return Ok(None);
    };
    // The sketch left a line of zero length out: it cannot be the axis.
    if let Some(why) = sketch.cannot_pick(entity) {
        return Err(format!("its axis picks it: {why}"));
    }
    let Some(curve) = sketch.curve(entity) else {
        return Ok(None);
    };
    Ok((curve.kind == "line").then(|| json!({"type": "sketch_line", "curve": curve.id})))
}

/// The axis as a SolidCraft line in model space, which must lie in the sketch plane.
fn axis(axis: Option<&Value>, normal: [f64; 3], plane_origin: [f64; 3]) -> Result<Value, String> {
    let axis = axis.ok_or("it has no axis")?;
    let origin = v3(axis.get("origin")).ok_or("its axis is malformed")?;
    let direction = v3(axis.get("direction"))
        .and_then(unit)
        .ok_or("its axis is malformed")?;
    let offset = [
        origin[0] - plane_origin[0],
        origin[1] - plane_origin[1],
        origin[2] - plane_origin[2],
    ];
    if dot(direction, normal).abs() > IN_PLANE || dot(offset, normal).abs() > IN_PLANE {
        return Err("its axis is not in the sketch plane".to_owned());
    }
    Ok(json!({"type": "line", "origin": origin, "dir": direction}))
}

/// The total angle (radians) and whether it is split evenly either side of the sketch.
fn sweep(extent: Option<&Value>) -> Result<(f64, bool), String> {
    let extent = extent.ok_or("it has no extent")?;
    let angle = |termination: Option<&Value>| -> Result<f64, String> {
        let termination = termination.unwrap_or(&Value::Null);
        match termination.get("kind").and_then(Value::as_str) {
            Some("angle") => number(termination.get("angle"))
                .filter(|angle| angle.abs() > 0.0 && angle.abs() <= TAU + FULL_TURN)
                .map(|angle| angle.signum() * angle.abs().min(TAU))
                .ok_or_else(|| "its angle is malformed".to_owned()),
            Some("to_face") if number(termination.get("offset")).is_some_and(|v| v != 0.0) => Err(
                "to-face revolves with an offset are not supported yet (SolidCraft has no angular end offset option)"
                    .to_owned(),
            ),
            Some("to_face") => Err(
                "to-face revolves are not supported yet (CADIR does not state which way it turns; \
                 SolidCraft's to option turns on one side only)"
                    .to_owned(),
            ),
            Some("to_vertex") => Err(
                "to-vertex revolves are not supported yet (CADIR does not state which way it turns; \
                 SolidCraft's to option turns on one side only)"
                    .to_owned(),
            ),
            Some("offset_from_face") => Err(
                "offset-from-face revolves are not supported yet (SolidCraft has no angular end offset option)"
                    .to_owned(),
            ),
            Some("to_shape") => Err(
                "to-shape revolves are not supported yet (SolidCraft cannot terminate a revolve at the first face of a target body)"
                    .to_owned(),
            ),
            Some(kind @ ("through_all" | "through_next" | "to_first" | "to_last")) => Err(format!(
                "{kind} revolve ends are not supported yet (SolidCraft has no material-search termination option)"
            )),
            Some("unresolved") => Err("its revolve termination is not resolved".to_owned()),
            Some(other) => Err(format!("{other} revolve ends are not supported yet")),
            None => Err("its extent is malformed".to_owned()),
        }
    };
    match extent.get("kind").and_then(Value::as_str) {
        Some("symmetric") => Ok((angle(extent.get("termination"))?.abs(), true)),
        Some("one_sided") => {
            let turn = angle(extent.get("termination"))?;
            if TAU - turn.abs() <= FULL_TURN {
                Ok((TAU, false))
            } else {
                Ok((turn, false))
            }
        }
        Some("two_sided") => {
            let first = angle(extent.get("first"))?;
            let second = angle(extent.get("second"))?;
            if first < 0.0 || second < 0.0 {
                return Err("signed two-sided revolve ends are not supported yet (their angular start is not proven)".to_owned());
            }
            if first + second > TAU + FULL_TURN {
                return Err(
                    "a two-sided revolve beyond a full turn is not supported yet".to_owned(),
                );
            }
            if first == second {
                Ok(((first + second).min(TAU), true))
            } else if TAU - (first + second) <= FULL_TURN {
                // The angular start is immaterial once the two sides cover a full turn.
                Ok((TAU, false))
            } else {
                Err(
                    "unequal two-sided revolves are not mapped yet (CADIR does not state \
                     which way each side turns)"
                        .to_owned(),
                )
            }
        }
        Some(other) => Err(format!("its extent is {other}")),
        None => Err("its extent is malformed".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::*;

    fn angle(a: f64) -> Value {
        json!({"kind": "angle", "angle": a})
    }

    #[test]
    fn an_axis_the_sketch_left_out_for_its_zero_length_is_refused() {
        let mut shapes = std::collections::BTreeMap::new();
        shapes.insert("flat".to_owned(), super::super::sketch::Shape::Collapsed(1));
        let sketch = Mapped {
            feature: 1,
            normal: [0.0, 0.0, 1.0],
            origin: [0.0; 3],
            x_dir: [1.0, 0.0, 0.0],
            y_dir: [0.0, 1.0, 0.0],
            points: Vec::new(),
            point_displacement: 0.0,
            shapes,
        };
        let axis = json!({"reference": {"kind": "sketch_curves",
            "value": {"sketch": "s", "curves": ["flat"]}}});
        let why = sketch_line(Some(&axis), "s", &sketch).unwrap_err();
        assert!(why.contains("its axis picks it"), "{why}");
        assert!(why.contains("\"flat\""), "{why}");
        // An axis the sketch does not carry at all stays unproven rather than refused.
        let missing = json!({"reference": {"kind": "sketch_curves",
            "value": {"sketch": "s", "curves": ["gone"]}}});
        assert_eq!(sketch_line(Some(&missing), "s", &sketch), Ok(None));
    }

    #[test]
    fn a_negated_angle_turns_the_other_way() {
        assert_eq!(negated("90 deg"), "-90 deg");
        assert_eq!(negated("-90 deg"), "90 deg");
        assert_eq!(negated("AlongAngle"), "-(AlongAngle)");
        assert_eq!(negated("-(AlongAngle)"), "AlongAngle");
    }

    #[test]
    fn symmetric_and_full_turns_map() {
        let symmetric = json!({"kind": "symmetric", "termination": angle(PI / 2.0)});
        assert_eq!(sweep(Some(&symmetric)), Ok((PI / 2.0, true)));
        let full = json!({"kind": "one_sided", "termination": angle(TAU)});
        assert_eq!(sweep(Some(&full)), Ok((TAU, false)));
    }

    #[test]
    fn partial_angles_map_and_unproven_ends_stop_the_history() {
        let partial = json!({"kind": "one_sided", "termination": angle(PI)});
        assert_eq!(sweep(Some(&partial)), Ok((PI, false)));
        let two = json!({"kind": "two_sided", "first": angle(1.0), "second": angle(2.0)});
        assert!(sweep(Some(&two)).is_err());
        let to_face = json!({"kind": "symmetric", "termination": {"kind": "to_face"}});
        assert!(sweep(Some(&to_face))
            .unwrap_err()
            .contains("to-face revolves"));
    }

    #[test]
    fn signed_sweeps_preserve_direction_and_refuse_ambiguous_ends() {
        for turn in [-PI, PI] {
            assert_eq!(
                sweep(Some(
                    &json!({"kind":"one_sided", "termination":angle(turn)})
                )),
                Ok((turn, false))
            );
            assert_eq!(
                sweep(Some(
                    &json!({"kind":"symmetric", "termination":angle(turn)})
                )),
                Ok((PI, true))
            );
        }
        assert_eq!(
            sweep(Some(
                &json!({"kind":"one_sided", "termination":angle(-TAU)})
            )),
            Ok((TAU, false))
        );
        for turn in [0.0, TAU + 0.01, -TAU - 0.01] {
            assert!(sweep(Some(
                &json!({"kind":"one_sided", "termination":angle(turn)})
            ))
            .is_err());
        }
        assert!(sweep(Some(
            &json!({"kind":"two_sided", "first":angle(-1.0), "second":angle(1.0)})
        ))
        .is_err());
    }

    #[test]
    fn the_axis_must_lie_in_the_sketch_plane() {
        let n = [0.0, 0.0, 1.0];
        let o = [0.0, 0.0, 0.0];
        let v = |c: [f64; 3]| json!({"x": c[0], "y": c[1], "z": c[2]});
        let in_plane = json!({"origin": v([5.0, 0.0, 0.0]), "direction": v([0.0, 2.0, 0.0])});
        assert_eq!(
            axis(Some(&in_plane), n, o).unwrap(),
            json!({"type": "line", "origin": [5.0, 0.0, 0.0], "dir": [0.0, 1.0, 0.0]})
        );
        let normal = json!({"origin": v([0.0; 3]), "direction": v([0.0, 0.0, 1.0])});
        assert!(axis(Some(&normal), n, o).is_err());
        let lifted = json!({"origin": v([0.0, 0.0, 3.0]), "direction": v([1.0, 0.0, 0.0])});
        assert!(axis(Some(&lifted), n, o).is_err());
    }
}
