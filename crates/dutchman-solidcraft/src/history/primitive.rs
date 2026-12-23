//! Solid primitives, as SolidCraft primitive features: spheres, tori about the Z axis, coils
//! along any axis, full cylinders and cones placed by their feature frame, and boxes whose
//! frame is aligned with the model axes.
//!
//! cadmpeg places a box by its minimum corner: it spans its frame's positive x, y and z from
//! the frame origin. SolidCraft's box is axis-aligned, placed by its lowest corner, so a box
//! whose frame axes each lie along a model axis (either way) maps to the same solid; any other
//! frame has no SolidCraft box.

use serde_json::{json, Value};

use super::extrude::{body_names, operation};
use super::sketch::{cross, dot, number, unit, v3};
use super::{name, Context};

/// How close to the Z axis (as a cosine) a torus's axis must be.
const ALONG_Z: f64 = 1.0 - 1e-9;

/// Maps a sphere feature whose operation is `definition`.
pub(crate) fn sphere(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Value, String> {
    let center = v3(definition.get("center")).ok_or("its center is malformed")?;
    let radius = length(definition.get("radius"), "radius")?;
    let operation = operation(definition.get("op"))?;
    Ok(primitive(
        feature,
        ctx,
        operation,
        "sphere",
        "Sphere",
        json!({"center": center, "radius": mm(radius)}),
    ))
}

/// Maps a torus feature whose operation is `definition`.
pub(crate) fn torus(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Value, String> {
    let center = v3(definition.get("center")).ok_or("its center is malformed")?;
    let axis = v3(definition.get("axis"))
        .and_then(unit)
        .ok_or("its axis is malformed")?;
    // SolidCraft's torus lies about Z; one about -Z is the same solid.
    if axis[2].abs() < ALONG_Z {
        return Err("a torus about an axis other than Z is not mapped yet".to_owned());
    }
    let major = length(definition.get("major_radius"), "major radius")?;
    let minor = length(definition.get("minor_radius"), "minor radius")?;
    let operation = operation(definition.get("op"))?;
    Ok(primitive(
        feature,
        ctx,
        operation,
        "torus",
        "Torus",
        json!({"center": center, "major": mm(major), "minor": mm(minor)}),
    ))
}

/// Maps a coil feature whose operation is `definition`: a section swept along a helix.
///
/// CADIR says which way a coil turns as seen from its base looking along its axis; SolidCraft
/// as seen looking back down the axis at its base. A coil CADIR calls clockwise is therefore
/// one SolidCraft calls anticlockwise. Negative axial travel reverses the mapped axis and
/// the turning flag together, preserving the source's angular travel about its original axis.
///
/// SolidCraft's round coil is always full, so a hollow one is two features: the outer coil as a
/// new body, then a coil of the inner diameter, along the same center line, cut from it.
pub(crate) fn coil(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Value, String> {
    let construction = definition
        .get("construction")
        .ok_or("its construction is malformed")?;
    let placement = construction
        .get("placement")
        .ok_or("its placement is malformed")?;
    if placement.get("kind").and_then(Value::as_str) != Some("explicit") {
        return Err(
            "a coil whose placement cadmpeg keeps in native form is not mapped yet".to_owned(),
        );
    }
    let base = v3(placement.get("origin")).ok_or("its base is malformed")?;
    let axis = v3(placement.get("axis"))
        .and_then(unit)
        .ok_or("its axis is malformed")?;
    let radial = v3(placement.get("radial"))
        .and_then(unit)
        .ok_or("its start direction is malformed")?;
    if number(construction.get("taper")).ok_or("its taper is malformed")? != 0.0 {
        return Err(
            "a tapered coil is not mapped yet: SolidCraft's coil has no taper option".to_owned(),
        );
    }
    let diameter = length(construction.get("diameter"), "diameter")?;
    let extent = construction
        .get("extent")
        .ok_or("its extent is malformed")?;
    let signed = |key: &str| {
        number(extent.get(key))
            .filter(|value| *value != 0.0)
            .ok_or_else(|| format!("its {key} is malformed"))
    };
    let (turns, pitch, down) = match extent.get("kind").and_then(Value::as_str) {
        Some("revolutions_pitch") => {
            let turns = length(extent.get("revolutions"), "revolutions")?;
            let pitch = signed("pitch")?;
            (number_text(turns), mm(pitch.abs()), pitch < 0.0)
        }
        Some("revolutions_height") => {
            let turns = length(extent.get("revolutions"), "revolutions")?;
            let height = signed("height")?;
            (
                number_text(turns),
                format!("({} mm) / ({turns})", height.abs()),
                height < 0.0,
            )
        }
        Some("height_pitch") => {
            let height = signed("height")?;
            let pitch = signed("pitch")?;
            if height.is_sign_negative() != pitch.is_sign_negative() {
                return Err("its extent is malformed".to_owned());
            }
            (
                format!("({} mm) / ({} mm)", height.abs(), pitch.abs()),
                mm(pitch.abs()),
                pitch < 0.0,
            )
        }
        Some("spiral") => {
            return Err(
                "a flat spiral coil is not mapped yet: SolidCraft's coil has no spiral mode"
                    .to_owned(),
            )
        }
        _ => return Err("its extent is malformed".to_owned()),
    };
    let axis = if down { axis.map(|v| -v) } else { axis };
    let start = coil_start_angle(axis, radial)?;
    let section = construction
        .get("section")
        .ok_or("its section is malformed")?;
    let (shape, size) = match section.get("kind").and_then(Value::as_str) {
        Some("circular") => (
            "circular",
            length(section.get("diameter"), "section diameter")?,
        ),
        Some("square") => ("square", length(section.get("size"), "section size")?),
        Some("external_triangle" | "internal_triangle") => {
            return Err(
                "a coil of triangular section is not mapped yet: SolidCraft's coil only has \
                 circular and square sections"
                    .to_owned(),
            )
        }
        _ => return Err("its section is malformed".to_owned()),
    };
    let inner = section
        .get("inner_diameter")
        .map(|inner| length(Some(inner), "section inner diameter"))
        .transpose()?;
    let position = match construction
        .get("section_placement")
        .and_then(Value::as_str)
    {
        Some("inside") => Some(-1i8),
        Some("center") => None,
        Some("outside") => Some(1),
        _ => return Err("its section placement is malformed".to_owned()),
    };
    let clockwise = construction
        .get("clockwise")
        .and_then(Value::as_bool)
        .ok_or("its turning direction is malformed")?;
    let result = definition.get("result").ok_or("its result is malformed")?;
    let operation = match result.get("kind").and_then(Value::as_str) {
        Some("new_body") => "new_body",
        Some("boolean") => operation(result.get("operation"))?,
        _ => return Err("its result is malformed".to_owned()),
    };
    let mut fields = json!({
        "base": base,
        "axis": axis,
        "diameter": mm(diameter),
        "turns": turns,
        "pitch": pitch,
        "section": shape,
        "section_size": mm(size),
    });
    if let Value::Object(fields) = &mut fields {
        if start.abs() > 1e-9 {
            fields.insert("start_angle".to_owned(), json!(format!("{start} deg")));
        }
        if let Some(position) = position {
            fields.insert("position".to_owned(), json!(position));
        }
        if clockwise == down {
            fields.insert("clockwise".to_owned(), json!(true));
        }
    }
    let Some(inner) = inner else {
        return Ok(primitive(feature, ctx, operation, "coil", "Coil", fields));
    };
    if operation != "new_body" || shape != "circular" || inner >= size {
        return Err("its hollow section is malformed".to_owned());
    }
    if !crate::VersionGate::HollowCoil.supported(ctx.target_version) {
        return Err("a coil of hollow section needs SolidCraft 0.60 or newer; choose a newer target to keep this feature editable".to_owned());
    }
    // The section's center lies on the coil's diameter, or half a section inside or outside
    // it. The inner section is smaller, so its coil needs another diameter for the same center.
    let mut hollow = fields.clone();
    if let Value::Object(hollow) = &mut hollow {
        let across = diameter + f64::from(position.unwrap_or(0)) * (size - inner);
        hollow.insert("diameter".to_owned(), json!(mm(across)));
        hollow.insert("section_size".to_owned(), json!(mm(inner)));
    }
    let earlier_bodies = ctx.builds;
    let mut outer = primitive(feature, ctx, operation, "coil", "Coil", fields);
    // The cut names the outer coil's body, so it leaves every other body alone.
    match outer.get("body_names") {
        Some(names) => {
            if let Value::Object(hollow) = &mut hollow {
                hollow.insert("targets".to_owned(), names.clone());
            }
        }
        None if earlier_bodies => {
            return Err(
                "a coil of hollow section is not mapped yet when the file does not say which \
                 body it makes: cutting its inside could also remove material from other bodies"
                    .to_owned(),
            )
        }
        None => {}
    }
    if let Some(fields) = outer.as_object_mut() {
        let label = name(feature).unwrap_or("Coil");
        fields.insert("name".to_owned(), json!(format!("{label} (outer)")));
    }
    if let Some(id) = feature.get("id").and_then(Value::as_str) {
        ctx.hollow_coils.insert(id.to_owned());
    }
    // The cut comes last and keeps the source name, so later features follow both.
    ctx.extra.push(outer);
    Ok(primitive(feature, ctx, "cut", "coil", "Coil", hollow))
}

/// SolidCraft 0.19 measures start angles from world X projected normal to the axis.
/// Within 1e-6 of either X direction it instead starts at axis × Y (±Z).
/// CLI quarter-turn and short-arc probes confirm both branches and their turning sense.
fn coil_start_angle(axis: [f64; 3], radial: [f64; 3]) -> Result<f64, String> {
    let world_x = [1.0, 0.0, 0.0];
    let perpendicular = cross(axis, world_x);
    let x = if dot(perpendicular, perpendicular).sqrt() > 1e-6 {
        let projection = dot(axis, world_x);
        unit([
            1.0 - axis[0] * projection,
            -axis[1] * projection,
            -axis[2] * projection,
        ])
    } else {
        unit(cross(axis, [0.0, 1.0, 0.0]))
    }
    .ok_or("its axis is malformed")?;
    Ok(dot(radial, cross(axis, x))
        .atan2(dot(radial, x))
        .to_degrees())
}

/// How close (as a cosine) a box frame axis must be to a model axis.
const ALONG_AXIS: f64 = 1.0 - 1e-9;

/// The minimum corner and the extent along the model axes of a box whose operation is
/// `definition`.
pub(crate) fn box_bounds(definition: &Value) -> Result<([f64; 3], [f64; 3]), String> {
    let dimensions = definition
        .get("dimensions")
        .and_then(Value::as_array)
        .filter(|dimensions| dimensions.len() == 3)
        .ok_or("a box without resolved dimensions is not mapped yet")?;
    let mut size = [0.0f64; 3];
    for (cell, value) in size.iter_mut().zip(dimensions) {
        *cell = length(Some(value), "size")?;
    }
    let frame = frame(definition, "box")?;
    let origin = [frame[0][3], frame[1][3], frame[2][3]];
    // The box in model space: each frame axis runs along one model axis, so the box spans
    // that axis from the origin by its dimension, forwards or backwards.
    let mut low = origin;
    let mut extent = [0.0f64; 3];
    let mut used = [false; 3];
    let [r0, r1, r2] = frame;
    let columns = [
        [r0[0], r1[0], r2[0]],
        [r0[1], r1[1], r2[1]],
        [r0[2], r1[2], r2[2]],
    ];
    for (column, dimension) in columns.into_iter().zip(size.iter()) {
        let direction = unit(column).ok_or("its placement is malformed")?;
        let along = direction
            .iter()
            .position(|c| c.abs() >= ALONG_AXIS)
            .filter(|axis| !used.get(*axis).copied().unwrap_or(true))
            .ok_or(
                "a box turned off the model axes is not mapped yet: SolidCraft's box is \
                 axis-aligned",
            )?;
        if let (Some(flag), Some(span), Some(start), Some(sign)) = (
            used.get_mut(along),
            extent.get_mut(along),
            low.get_mut(along),
            direction.get(along),
        ) {
            *flag = true;
            *span = *dimension;
            if *sign < 0.0 {
                *start -= dimension;
            }
        }
    }
    Ok((low, extent))
}

/// Maps a box (a block) whose operation is `definition`: dimensions along its frame's x, y
/// and z, from the frame origin, which is the box's minimum corner.
pub(crate) fn block(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Value, String> {
    let (low, extent) = box_bounds(definition)?;
    let operation = operation(definition.get("op"))?;
    let [length_x, width_y, height_z] = extent;
    Ok(primitive(
        feature,
        ctx,
        operation,
        "box",
        "Box",
        json!({"corner": low, "length": mm(length_x), "width": mm(width_y),
               "height": mm(height_z)}),
    ))
}

/// The feature frame of a placed primitive (`kind` names it in reasons): three rows of a 3×4
/// local-to-model transform.
fn frame(definition: &Value, kind: &str) -> Result<[[f64; 4]; 3], String> {
    let rows = definition
        .get("placement")
        .and_then(Value::as_array)
        .filter(|rows| rows.len() == 3)
        .ok_or_else(|| format!("a {kind} primitive without a placement is not mapped yet"))?;
    let mut frame = [[0.0f64; 4]; 3];
    for (row, values) in frame.iter_mut().zip(rows) {
        let values = values
            .as_array()
            .filter(|values| values.len() == 4)
            .ok_or("its placement is malformed")?;
        for (cell, value) in row.iter_mut().zip(values) {
            *cell = value
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or("its placement is malformed")?;
        }
    }
    Ok(frame)
}

/// Maps a cylinder or cone primitive whose operation is `definition`. Each stands on its
/// feature frame's origin and runs along the frame's z axis, a cone with its first radius at
/// the origin; the placement gives that frame in the model as three rows of a 3×4 transform.
pub(crate) fn placed(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Value, String> {
    let solid = definition.get("solid").ok_or("its solid is malformed")?;
    let kind = solid.get("kind").and_then(Value::as_str).unwrap_or("");
    if !matches!(kind, "cylinder" | "cone") {
        return Err(format!("{kind} primitives are not mapped yet"));
    }
    let full = number(solid.get("angle"))
        .is_some_and(|angle| (angle - std::f64::consts::TAU).abs() < 1e-9);
    if !full {
        return Err(format!(
            "a part-turn {kind} is not mapped yet: SolidCraft's {kind} is always whole"
        ));
    }
    let frame = frame(definition, kind)?;
    let [r0, r1, r2] = frame;
    let base = [r0[3], r1[3], r2[3]];
    let axis = unit([r0[2], r1[2], r2[2]]).ok_or("its placement is malformed")?;
    let height = length(solid.get("height"), "height")?;
    let operation = operation(definition.get("op"))?;
    if kind == "cylinder" {
        let radius = length(solid.get("radius"), "radius")?;
        return Ok(primitive(
            feature,
            ctx,
            operation,
            "cylinder",
            "Cylinder",
            json!({"base": base, "axis": axis, "radius": mm(radius), "height": mm(height)}),
        ));
    }
    if !crate::VersionGate::ConePrimitive.supported(ctx.target_version) {
        return Err(format!(
            "a cone needs SolidCraft 0.24 patch 1 or newer (target {})",
            ctx.target_version.minor()
        ));
    }
    let radius = |key: &str| {
        number(solid.get(key))
            .filter(|radius| *radius >= 0.0)
            .ok_or_else(|| format!("its {key} is malformed"))
    };
    let (bottom, top) = (radius("radius1")?, radius("radius2")?);
    if bottom == 0.0 && top == 0.0 {
        return Err("its radii are malformed".to_owned());
    }
    Ok(primitive(
        feature,
        ctx,
        operation,
        "cone",
        "Cone",
        json!({"base": base, "axis": axis, "radius": mm(bottom), "top_radius": mm(top),
               "height": mm(height)}),
    ))
}

fn primitive(
    feature: &Value,
    ctx: &mut Context,
    operation: &'static str,
    kind: &str,
    default_name: &str,
    fields: Value,
) -> Value {
    let body_names = body_names(feature, ctx, operation);
    let id = ctx.id();
    ctx.builds = true;
    let mut out = json!({
        "id": id,
        "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("{default_name}{id}")),
        "type": kind,
        "suppressed": false,
        "operation": operation,
    });
    if let (Some(out), Value::Object(fields)) = (out.as_object_mut(), fields) {
        out.extend(fields);
        if let Some(names) = body_names {
            out.insert("body_names".to_owned(), json!(names));
        }
    }
    out
}

fn length(value: Option<&Value>, what: &str) -> Result<f64, String> {
    number(value)
        .filter(|length| *length > 0.0)
        .ok_or_else(|| format!("its {what} is malformed"))
}

fn number_text(value: f64) -> String {
    super::helpers::clean(value)
}

fn mm(length: f64) -> String {
    format!("{} mm", super::helpers::clean(length))
}
