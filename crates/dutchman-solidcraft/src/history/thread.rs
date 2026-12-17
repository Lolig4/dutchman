//! Cosmetic thread annotations on resolved cylindrical faces.

use dutchman_core::{Report, Severity};
use serde_json::{json, Value};

use super::sketch::{dot, number, unit, v3, V3};
use super::{describe, name, Context};

pub(super) fn map(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
    report: &mut Report,
) -> Result<Value, String> {
    let face_definition = definition;
    let bridged = design_definition(feature, definition, ctx)?;
    let definition = bridged.as_ref().unwrap_or(definition);
    if definition.get("modeled").and_then(Value::as_bool) == Some(true) {
        // A nominal designation is not a helical construction recipe. Hand, class
        // and diameters alone do not establish the exact groove profile. The nominal
        // target profile omits tolerance allowances. An annotation on the unthreaded
        // prefix would discard real geometry.
        let designation = definition
            .get("designation")
            .and_then(Value::as_str)
            .filter(|text| text.len() <= 128)
            .map(|text| format!(" {text:?}"))
            .unwrap_or_default();
        report.push_coded(
            Severity::Degraded,
            describe(feature),
            "history/modeled-thread-retained",
            format!(
                "Modeled thread{designation} kept in the imported final geometry; an exact groove profile with tolerance allowances cannot be reproduced by the target modeled thread, so an exact editable thread is not supported yet"
            ),
        );
        return Err("a modeled thread requires an exact groove profile with tolerance allowances; an exact editable thread is not supported yet".to_owned());
    }
    // Extended ThreadSpec records carry nominal size separately from the class
    // diameters. Keep the annotation nominal and use class diameters only for geometry.
    let mut normalized;
    let definition = if let Some(spec) = definition.get("standard").filter(|v| v.is_object()) {
        let size = spec
            .get("size")
            .and_then(Value::as_str)
            .ok_or("its thread standard does not resolve a nominal size")?;
        let (nominal, _, _) = designation_size(size)?;
        normalized = definition.clone();
        if let Some(fields) = normalized.as_object_mut() {
            fields.insert("designation".to_owned(), json!(size));
            fields.insert("diameter".to_owned(), json!(nominal));
            fields.insert(
                "standard".to_owned(),
                spec.get("standard").cloned().unwrap_or(Value::Null),
            );
        }
        &normalized
    } else {
        definition
    };
    let diameter = number(definition.get("diameter")).filter(|v| *v > 0.0);
    let pitch = number(definition.get("pitch")).filter(|v| *v > 0.0);
    let (diameter, pitch) = diameter
        .zip(pitch)
        .ok_or("cosmetic threads require a resolved diameter and pitch")?;
    let standard = definition
        .get("standard")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    let unified = matches!(
        standard.as_deref(),
        Some("unc" | "unf" | "unef" | "ansi unified screw threads")
    );
    if standard.as_deref().is_some_and(|s| {
        !matches!(s, "iso" | "metric" | "iso metric" | "iso metric profile") && !unified
    }) {
        return Err("only ISO metric cosmetic threads are supported yet".to_owned());
    }
    let designation = if let Some(source) = definition.get("designation").and_then(Value::as_str) {
        let (major, lead, inch) = designation_size(source)?;
        if !rounded_value_agrees(diameter, major)
            || !(rounded_value_agrees(pitch, lead)
                || (inch && rounded_value_agrees(pitch, 25.4 / lead)))
        {
            let pitch_units = if inch { "mm or TPI" } else { "mm" };
            return Err(format!(
                "its thread designation {source:?} specifies diameter {major} mm and pitch {lead} mm, but its numbers give diameter {diameter} mm and pitch {pitch} {pitch_units}; CADIR thread lengths must be in millimeters; check the source thread table and decoder unit conversion"
            ));
        }
        if inch || unified {
            unified_gate(ctx)?;
            unified_name(source, major)?
        } else {
            // Write the table's nominal size, never the rounded secondary numbers.
            format!("M{major}x{lead}")
        }
    } else {
        if unified {
            unified_gate(ctx)?;
            return Err(
                "a UNC/UNF/UNEF cosmetic thread requires a designation that names its size"
                    .to_owned(),
            );
        }
        if pitch >= diameter {
            return Err("cosmetic threads require a resolved diameter and pitch".to_owned());
        }
        format!("M{diameter}x{pitch}")
    };
    let (mut face, radius, axis, radial) = cylinder_point(
        feature,
        ctx,
        definition.get("face").ok_or("its thread face is missing")?,
    )?;
    let nominal = definition
        .get("designation")
        .and_then(Value::as_str)
        .and_then(|source| designation_size(source).ok())
        .map_or(diameter, |(major, _, _)| major);
    let on_axis = [0, 1, 2].map(|i| {
        face.get(i).copied().unwrap_or(0.0) - radial.get(i).copied().unwrap_or(0.0) * radius
    });
    let target_key = if thread_face_reversed(face_definition, ctx) {
        "minor_diameter"
    } else {
        "major_diameter"
    };
    // A face read from the thread's input state is the cylinder before the thread, whatever
    // made it (a sketch, a revolve or an imported body). Fusion resizes it to the class
    // diameter, so the resize is proven from those two radii alone.
    let input_resize = ((definition.pointer("/face/kind").and_then(Value::as_str)
        == Some("historical")
        || input_witness(definition.get("face").unwrap_or(&Value::Null), ctx).is_some())
        && ctx.target_version >= crate::SolidCraftVersion::V0_54_1)
        .then(|| number(definition.get(target_key)))
        .flatten()
        .map(|diameter| diameter / 2.0)
        .filter(|after| {
            *after > 0.0 && (after - radius).abs() > 1e-4 && (after - radius).abs() <= 0.03 * radius
        });
    if input_resize.is_none()
        && number(definition.get(target_key))
            .is_some_and(|diameter| diameter > 0.0 && (diameter / 2.0 - radius).abs() > 1e-4)
    {
        report.push_coded(Severity::Degraded, describe(feature),
            "history/thread-face-resize-unproven",
            "The face was resized by the thread; its class diameter does not match the resolved face, so reconstructing that resize is not supported yet");
    }
    let class_radius = [target_key]
        .into_iter()
        .filter_map(|key| number(definition.get(key)))
        .any(|diameter| diameter > 0.0 && (diameter / 2.0 - radius).abs() <= 1e-6);
    let extended = class_radius && ctx.target_version >= crate::SolidCraftVersion::V0_54_1;
    // Without a stated class diameter, only the thread's own input state can prove the
    // resize: exactly one coaxial cylinder just before it, within 3 % of the face.
    let from_input_only = number(definition.get(target_key)).is_none()
        && ctx.target_version >= crate::SolidCraftVersion::V0_54_1;
    if let Some(after) = input_resize {
        // The resize must pass the existing complete replay checks before it can replace
        // the retained source geometry.
        ctx.topological_replay_required = true;
        let radial_offset = ((after - radius) * 1e9).round() / 1e9;
        let offset = if thread_face_reversed(face_definition, ctx) {
            -radial_offset
        } else {
            radial_offset
        };
        let body = single_live_body(ctx);
        let id = ctx.id();
        let mut resize = json!({"id": id, "type": "offset_face", "suppressed": false,
            "name": format!("{} size", name(feature).unwrap_or("Thread")),
            "faces": [face], "distance": format!("{offset} mm")});
        if let (Some(body), Some(fields)) = (body, resize.as_object_mut()) {
            fields.insert("body".to_owned(), json!(body));
        }
        ctx.extra.push(resize);
        // The annotation picks the face where the resize leaves it.
        face = std::array::from_fn(|i| {
            face.get(i).copied().unwrap_or(0.0)
                + radial.get(i).copied().unwrap_or(0.0) * radial_offset
        });
    } else if let Some(sketched) = resized_by_thread(ctx, on_axis, axis, radius, nominal, extended)
        .or_else(|| {
            // The cylinder as it was just before the thread proves the resize whatever made
            // it (an imported body, a revolve, a sketch the reader does not resolve).
            (extended || from_input_only)
                .then(|| input_radius(feature, ctx, on_axis, axis, radius))
                .flatten()
        })
    {
        if extended || from_input_only {
            // A geometric inference must pass the existing complete replay checks before
            // it can replace the retained source geometry.
            ctx.topological_replay_required = true;
        }
        // Fusion sizes the face to the thread class's diameter (the middle of its
        // tolerance range), where the sketch kept the nominal size. A SolidCraft cosmetic
        // thread changes nothing, so the same resize is written as its own offset-face
        // feature on the sketched cylinder, just before the annotation.
        let radial_offset = ((radius - sketched) * 1e9).round() / 1e9;
        let offset = if thread_face_reversed(face_definition, ctx) {
            -radial_offset
        } else {
            radial_offset
        };
        let nominal_point = [
            face[0] + radial[0] * (-radial_offset),
            face[1] + radial[1] * (-radial_offset),
            face[2] + radial[2] * (-radial_offset),
        ];
        let body = single_live_body(ctx);
        let id = ctx.id();
        let mut resize = json!({"id": id, "type": "offset_face", "suppressed": false,
            "name": format!("{} size", name(feature).unwrap_or("Thread")),
            "faces": [nominal_point], "distance": format!("{offset} mm")});
        if let (Some(body), Some(fields)) = (body, resize.as_object_mut()) {
            fields.insert("body".to_owned(), json!(body));
        }
        ctx.extra.push(resize);
    } else if (class_radius
        && (resized_by_thread(ctx, on_axis, axis, radius, nominal, true).is_some()
            || input_radius(feature, ctx, on_axis, axis, radius).is_some()))
        || (from_input_only && (radius - nominal / 2.0).abs() > 1e-4)
    {
        report.push_coded(Severity::Degraded, describe(feature),
            "history/thread-face-resize-unproven",
            "The face may have been resized by the thread; no supported resize from an earlier cylinder was proven, so the cosmetic annotation keeps today's geometry");
    }
    let length = match definition.pointer("/extent/kind").and_then(Value::as_str) {
        Some("through") => None,
        Some("blind") => Some(
            number(definition.pointer("/extent/length"))
                .filter(|v| *v > 0.0)
                .ok_or("its thread length is not resolved")?,
        ),
        _ => return Err("its cosmetic thread extent is not resolved".to_owned()),
    };
    let id = ctx.id();
    let mut out = json!({"id": id, "type": "thread", "name": name(feature).unwrap_or("Thread"),
        "suppressed": false, "face": face, "designation": designation});
    if unified
        || definition
            .get("designation")
            .and_then(Value::as_str)
            .and_then(|source| designation_size(source).ok())
            .is_some_and(|(_, _, inch)| inch)
    {
        if let Some(fields) = out.as_object_mut() {
            fields.insert("form".to_owned(), json!("unified"));
        }
    }
    if definition.pointer("/face/kind").and_then(Value::as_str) == Some("historical") {
        if let (Some(body), Some(fields)) = (single_live_body(ctx), out.as_object_mut()) {
            fields.insert("body".to_owned(), json!(body));
        }
    }
    if let Some(length) = length {
        if let Some(fields) = out.as_object_mut() {
            fields.insert("length".to_owned(), json!(format!("{length} mm")));
        }
    }
    if definition.get("modeled").and_then(Value::as_bool).is_none() {
        report.push(Severity::Degraded, describe(feature),
            "its source does not resolve whether the thread is modeled; kept as a cosmetic annotation, without reconstructing helical geometry");
    }
    Ok(out)
}

/// Pair the richer design record with its legacy projection by identity. Only literal
/// class dimensions and an explicitly identified input face can establish a resize.
fn design_definition(
    feature: &Value,
    definition: &Value,
    ctx: &Context,
) -> Result<Option<Value>, String> {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return Ok(None);
    };
    let mut records = ctx
        .design
        .get("features")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|row| row.get("id").and_then(Value::as_str) == Some(id));
    let Some(record) = records.next() else {
        return Ok(None);
    };
    if record
        .pointer("/definition/operation/kind")
        .and_then(Value::as_str)
        != Some("thread")
    {
        return Ok(None);
    }
    let refused = "its design thread and model-history projection disagree; reconstructing its class diameter is not supported yet";
    if records.next().is_some() {
        return Err(refused.to_owned());
    }
    let thread = record
        .pointer("/definition/operation/value")
        .ok_or(refused)?;
    fn literal(value: &Value) -> Option<&Value> {
        (value.get("kind").and_then(Value::as_str) == Some("literal"))
            .then(|| value.get("value"))
            .flatten()
    }
    for (source, target) in [
        ("/spec/standard/size", "designation"),
        ("/spec/pitch", "pitch"),
        ("/spec/modeled", "modeled"),
    ] {
        if let Some(value) = thread.pointer(source) {
            if literal(value) != definition.get(target) {
                return Err(refused.to_owned());
            }
        }
    }
    let mut out = definition.clone();
    for key in ["major_diameter", "minor_diameter"] {
        if let Some(value) = thread.pointer(&format!("/spec/{key}")) {
            let value = literal(value)
                .filter(|v| number(Some(v)).is_some_and(|n| n > 0.0))
                .ok_or(refused)?;
            if definition.get(key).is_some_and(|old| old != value) {
                return Err(refused.to_owned());
            }
            if let Some(fields) = out.as_object_mut() {
                fields.insert(key.to_owned(), value.clone());
            }
        }
    }
    let selection = thread.get("face").ok_or(refused)?;
    let input = selection.pointer("/at/kind").and_then(Value::as_str) == Some("input");
    let picks = selection.pointer("/picks/value").and_then(Value::as_array);
    let resolved = picks
        .filter(|picks| picks.len() == 1)
        .and_then(|picks| picks.first())
        .and_then(|pick| pick.get("resolved"))
        .and_then(Value::as_array);
    let ids = definition
        .pointer("/face/value/faces")
        .or_else(|| {
            (definition.pointer("/face/kind").and_then(Value::as_str) == Some("faces"))
                .then(|| definition.pointer("/face/value"))
                .flatten()
        })
        .and_then(Value::as_array);
    let same_face = selection.pointer("/picks/kind").and_then(Value::as_str) == Some("named")
        && resolved.zip(ids).is_some_and(|(resolved, ids)| {
            resolved.len() == 1
                && ids.len() == 1
                && resolved.first().is_some_and(|face| {
                    face.get("kind").and_then(Value::as_str) == Some("face")
                        && face.get("value") == ids.first()
                })
        });
    if resolved.is_some() && ids.is_some() && !same_face {
        return Err(refused.to_owned());
    }
    // The legacy face is final geometry even when this input pick resolves to it.
    // Its radius can already be the class radius. The captured witness, not that
    // final surface, establishes the cylinder SolidCraft must resize.
    if input && input_witness(selection, ctx).is_some() {
        if let Some(fields) = out.as_object_mut() {
            fields.insert("face".to_owned(), selection.clone());
        }
    }
    Ok(Some(out))
}

// The outward normal of an internal cylindrical face points toward its axis.
fn thread_face_reversed(definition: &Value, ctx: &Context) -> bool {
    definition
        .pointer("/face/value/faces")
        .or_else(|| definition.pointer("/face/value"))
        .and_then(Value::as_array)
        .and_then(|ids| ids.first())
        .and_then(Value::as_str)
        .and_then(|id| ctx.row("faces", id))
        .and_then(|face| face.get("reversed"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Compare at the precision actually stated by a secondary table value, with a small
/// floating-point allowance for unit conversion. Integer values provide no evidence of
/// decimal rounding, so they must match exactly (apart from arithmetic roundoff).
fn rounded_value_agrees(stated: f64, nominal: f64) -> bool {
    let roundoff = 8.0 * f64::EPSILON * stated.abs().max(nominal.abs());
    if (stated - nominal).abs() <= roundoff {
        return true;
    }
    let text = stated.to_string();
    let Some((_, decimals)) = text.split_once('.') else {
        return false;
    };
    if decimals.contains(['e', 'E']) {
        return false;
    }
    let Ok(places) = i32::try_from(decimals.len()) else {
        return false;
    };
    let scale = 10_f64.powi(places);
    ((nominal * scale).round() / scale - stated).abs() <= roundoff
}

/// Read nominal dimensions from the designation, not from rounded table numbers.
fn designation_size(source: &str) -> Result<(f64, f64, bool), String> {
    if source.len() > 128 {
        return Err("its cosmetic thread designation is too long".to_owned());
    }
    let upper = source.trim().to_ascii_uppercase();
    if let Some(metric) = upper.strip_prefix('M') {
        if metric
            .chars()
            .any(|c| !(c.is_ascii_digit() || c.is_whitespace() || matches!(c, 'X' | '×' | '.')))
        {
            return Err("a cosmetic thread designation with additional class or hand controls is not supported yet".to_owned());
        }
        return super::hole::metric_thread(&upper, None)
            .filter(|(d, p)| d.is_finite() && p.is_finite() && *p > 0.0 && p < d)
            .map(|(d, p)| (d, p, false))
            .ok_or_else(|| {
                "its cosmetic thread designation does not resolve a nominal size".to_owned()
            });
    }
    let (upper, _) = split_class(&upper);
    let unified = upper
        .strip_suffix(" UNC")
        .or_else(|| upper.strip_suffix(" UNF"))
        .or_else(|| upper.strip_suffix(" UNEF"));
    let parsed = unified.and_then(|size| {
        let (diameter, tpi) = size.trim().split_once('-')?;
        let inches = if let Some((n, d)) = diameter.split_once('/') {
            let n = n.parse::<f64>().ok()?;
            let d = d.parse::<f64>().ok()?;
            (d > 0.0).then_some(n / d)?
        } else if let Some(gauge) = numbered_size(diameter) {
            gauge
        } else {
            diameter.parse::<f64>().ok()?
        };
        let tpi = tpi.parse::<f64>().ok()?;
        let major = inches * 25.4;
        let pitch = 25.4 / tpi;
        (major.is_finite() && pitch.is_finite() && pitch > 0.0 && pitch < major)
            .then_some((major, pitch, true))
    });
    parsed.ok_or_else(|| "its cosmetic thread designation is not supported yet".to_owned())
}

/// Refuses a Unified thread on a target without Unified thread support.
fn unified_gate(ctx: &Context) -> Result<(), String> {
    if crate::VersionGate::UnifiedThread.supported(ctx.target_version) {
        return Ok(());
    }
    Err("Unified threads need SolidCraft 0.50 or newer".to_owned())
}

/// Splits a trailing ASME B1.1 class (`-2A` external, `-2B` internal) off an upper-case
/// designation such as `1/4-20 UNC-2A`.
fn split_class(upper: &str) -> (&str, Option<&str>) {
    if let Some((rest, class)) = upper.rsplit_once('-') {
        let series = rest.rsplit(char::is_whitespace).next().unwrap_or_default();
        if matches!(series, "UNC" | "UNF" | "UNEF")
            && matches!(class, "1A" | "2A" | "3A" | "1B" | "2B" | "3B")
        {
            return (rest, Some(class));
        }
    }
    (upper, None)
}

/// A Unified designation in SolidCraft's spelling (solidcraft#20136): `<size>-<TPI> <series>`
/// with a leading hash on a numbered size and the source's class, when it states one. A
/// source with no class gives none; SolidCraft takes the side from the face.
fn unified_name(source: &str, major: f64) -> Result<String, String> {
    let upper = source.trim().to_ascii_uppercase();
    let (body, class) = split_class(&upper);
    let parts = body
        .rsplit_once(char::is_whitespace)
        .and_then(|(size, series)| {
            let (diameter, tpi) = size.trim().split_once('-')?;
            Some((diameter.trim(), tpi.trim(), series))
        });
    let (diameter, tpi, series) =
        parts.ok_or("its cosmetic thread designation is not supported yet")?;
    let size = match numbered_size(diameter) {
        Some(inches) if (inches * 25.4 - major).abs() < 1e-6 => {
            format!("#{}", diameter.trim_start_matches('#'))
        }
        _ => diameter.to_owned(),
    };
    Ok(match class {
        Some(class) => format!("{size}-{tpi} {series}-{class}"),
        None => format!("{size}-{tpi} {series}"),
    })
}

/// Unified numbered screw sizes #0 to #12 give a gauge number, not inches: the major
/// diameter is 0.060 + 0.013 x N inches. A bare integer 0..=12 or one with a leading
/// hash is a gauge; fractions, decimals and inch marks are not.
fn numbered_size(text: &str) -> Option<f64> {
    let digits = text.trim().strip_prefix('#').unwrap_or(text.trim());
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let gauge = digits.parse::<u32>().ok().filter(|n| *n <= 12)?;
    Some(0.060 + 0.013 * f64::from(gauge))
}

/// An unresolved named input pick can still prove the pre-thread cylinder.
/// Resolved face picks continue through the existing identity-based path.
fn input_witness<'a>(selection: &'a Value, ctx: &Context) -> Option<&'a Value> {
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
        || selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named")
    {
        return None;
    }
    let picks = selection.pointer("/picks/value")?.as_array()?;
    let [pick] = picks.as_slice() else {
        return None;
    };
    if pick.pointer("/target/kind").and_then(Value::as_str) == Some("face")
        && pick
            .pointer("/target/value")
            .and_then(Value::as_str)
            .and_then(|id| ctx.row("faces", id))
            .is_some()
    {
        return None;
    }
    let surface = pick.pointer("/witness/surface")?;
    (surface.get("kind").and_then(Value::as_str) == Some("cylinder")).then_some(surface)
}

/// A cosmetic annotation does not change topology. Its final face can therefore supply a
/// pick, unlike a cut or blend. Require a complete cylindrical band between two circular
/// rims, so the midpoint is proven inside the selected face, away from its boundaries.
fn cylinder_point(
    feature: &Value,
    ctx: &Context,
    selection: &Value,
) -> Result<(V3, f64, V3, V3), String> {
    if selection.get("kind").and_then(Value::as_str) == Some("historical") {
        return historical_cylinder_point(feature, ctx, selection);
    }
    if let Some(witness) = input_witness(selection, ctx) {
        let missing = "its thread requires exactly one resolved cylindrical face";
        let origin = v3(witness.get("origin")).ok_or(missing)?;
        let axis = v3(witness.get("axis")).and_then(unit).ok_or(missing)?;
        let radius = number(witness.get("radius"))
            .filter(|r| *r > 0.0)
            .ok_or(missing)?;
        let faces = ctx.arena("faces");
        if faces.len() > 10_000 {
            return Err(missing.to_owned());
        }
        let mut matches = faces.iter().filter_map(|face| {
            let geometry = face
                .get("surface")
                .and_then(Value::as_str)
                .and_then(|id| ctx.row("surfaces", id))?
                .pointer("/geometry/value")?;
            if geometry.get("kind").and_then(Value::as_str) != Some("cylinder") {
                return None;
            }
            let direction = v3(geometry.get("axis")).and_then(unit)?;
            let center = v3(geometry.get("origin"))?;
            let delta = std::array::from_fn(|i| {
                center.get(i).copied().unwrap_or_default()
                    - origin.get(i).copied().unwrap_or_default()
            });
            let along = dot(delta, axis);
            if dot(direction, axis).abs() < 1.0 - 1e-9
                || dot(delta, delta) - along * along > 1e-8
                || (number(geometry.get("radius"))? - radius).abs() > 0.03 * radius
            {
                return None;
            }
            Some((face, geometry))
        });
        let (face, geometry) = matches.next().ok_or(missing)?;
        if matches.next().is_some() {
            return Err(missing.to_owned());
        }
        // The final face is the cylinder after the thread, which a thread class may have
        // resized by up to 3 %. The pick lies on the witness cylinder, the face before it.
        let (mut point, after, axis, radial) = band_point(ctx, face, geometry).ok_or(
            "its thread face needs two resolved complete circular rims on the same cylinder",
        )?;
        for (coordinate, direction) in point.iter_mut().zip(radial) {
            *coordinate += direction * (radius - after);
        }
        return Ok((point, radius, axis, radial));
    }
    let ids = match selection.get("kind").and_then(Value::as_str) {
        Some("faces") => selection.get("value"),
        Some("resolved") => selection.pointer("/value/faces"),
        _ => None,
    }
    .and_then(Value::as_array)
    .filter(|ids| ids.len() == 1)
    .ok_or("its thread requires exactly one resolved cylindrical face")?;
    let face = ids
        .first()
        .and_then(Value::as_str)
        .and_then(|id| ctx.row("faces", id))
        .ok_or("its thread face is missing")?;
    let geometry = face
        .get("surface")
        .and_then(Value::as_str)
        .and_then(|id| ctx.row("surfaces", id))
        .and_then(|s| s.pointer("/geometry/value"))
        .ok_or("its thread surface is missing")?;
    if geometry.get("kind").and_then(Value::as_str) != Some("cylinder") {
        return Err("its thread face is not cylindrical".to_owned());
    }
    band_point(ctx, face, geometry).ok_or_else(|| {
        "its thread face needs two resolved complete circular rims on the same cylinder".to_owned()
    })
}

// The input carrier identifies the unchanged cosmetic face on the one live body.
// Do not require final rims: later cuts can remove or split those boundaries.
fn historical_cylinder_point(
    feature: &Value,
    ctx: &Context,
    selection: &Value,
) -> Result<(V3, f64, V3, V3), String> {
    let missing = "its historical thread face has no resolved input surface geometry yet";
    let state = selection
        .pointer("/value/state")
        .and_then(Value::as_str)
        .and_then(|id| ctx.row("feature_input_topologies", id))
        .ok_or(missing)?;
    if feature.get("id").is_none() || state.get("input_of") != feature.get("id") {
        return Err("its thread input topology belongs to another feature".to_owned());
    }
    let ids = selection
        .pointer("/value/faces")
        .and_then(Value::as_array)
        .filter(|ids| ids.len() == 1)
        .ok_or(missing)?;
    let id = ids.first().ok_or(missing)?;
    let samples = state
        .get("face_geometry")
        .and_then(Value::as_array)
        .filter(|rows| rows.len() <= 10_000)
        .ok_or(missing)?;
    let mut samples = samples.iter().filter(|row| row.get("face") == Some(id));
    let geometry = samples
        .next()
        .and_then(|row| row.get("surface"))
        .ok_or(missing)?;
    if samples.next().is_some() || geometry.get("kind").and_then(Value::as_str) != Some("cylinder")
    {
        return Err("its historical thread face is not a unique cylinder".to_owned());
    }
    let origin = v3(geometry.get("origin")).ok_or(missing)?;
    let axis = v3(geometry.get("axis")).and_then(unit).ok_or(missing)?;
    let radius = number(geometry.get("radius"))
        .filter(|r| *r > 0.0)
        .ok_or(missing)?;
    let radial = v3(geometry.get("ref_direction"))
        .and_then(unit)
        .ok_or(missing)?;
    if dot(radial, axis).abs() > 1e-9 {
        return Err("its historical thread cylinder frame is not perpendicular".to_owned());
    }
    if single_live_body(ctx).is_none() {
        return Err("its historical thread needs one earlier named body".to_owned());
    }
    let point = std::array::from_fn(|i| {
        origin.get(i).copied().unwrap_or_default()
            + radial.get(i).copied().unwrap_or_default() * radius
    });
    Ok((point, radius, axis, radial))
}

fn band_point(ctx: &Context, face: &Value, geometry: &Value) -> Option<(V3, f64, V3, V3)> {
    let origin = v3(geometry.get("origin"))?;
    let axis = unit(v3(geometry.get("axis"))?)?;
    let radial = unit(v3(geometry.get("ref_direction"))?)?;
    let radius = number(geometry.get("radius"))?;
    let loops = face.pointer("/loops/loops")?.as_array()?;
    if loops.len() != 2 {
        return None;
    }
    let mut heights = Vec::new();
    for lp in loops {
        let coedges = ctx
            .row("loops", lp.as_str()?)?
            .pointer("/boundary/coedges")?
            .as_array()?;
        if coedges.len() != 1 {
            return None;
        }
        let edge = ctx
            .row("coedges", coedges.first()?.as_str()?)?
            .get("edge")?
            .as_str()?;
        let edge = ctx.row("edges", edge)?;
        let range = edge.pointer("/carrier/param_range")?.as_array()?;
        if ((number(range.get(1))? - number(range.first())?).abs() - std::f64::consts::TAU).abs()
            > 1e-6
        {
            return None;
        }
        let circle = ctx
            .row("curves", edge.pointer("/carrier/curve")?.as_str()?)?
            .pointer("/geometry/value")?;
        if circle.get("kind")?.as_str()? != "circle"
            || (number(circle.get("radius"))? - radius).abs() > 1e-6
            || dot(unit(v3(circle.get("axis"))?)?, axis).abs() < 1.0 - 1e-9
        {
            return None;
        }
        let center = v3(circle.get("center"))?;
        let delta = [
            center[0] - origin[0],
            center[1] - origin[1],
            center[2] - origin[2],
        ];
        let height = dot(delta, axis);
        if delta
            .iter()
            .zip(axis)
            .any(|(d, a)| (d - height * a).abs() > 1e-6)
        {
            return None;
        }
        heights.push(height);
    }
    let a = *heights.first()?;
    let b = *heights.get(1)?;
    if (a - b).abs() <= 1e-9 {
        return None;
    }
    let mut point = [0.0; 3];
    for (i, coordinate) in point.iter_mut().enumerate() {
        *coordinate = origin.get(i)? + axis.get(i)? * ((a + b) * 0.5) + radial.get(i)? * radius;
    }
    Some((point, radius, axis, radial))
}

/// The one earlier body a pick can be scoped to (SolidCraft 0.45 and later); none when
/// there are several or the target does not scope picks.
fn single_live_body(ctx: &Context) -> Option<String> {
    if ctx.target_version < crate::SolidCraftVersion::V0_45_0 {
        return None;
    }
    let live: std::collections::BTreeSet<_> = ctx
        .named_bodies
        .iter()
        .map(|(_, name)| name)
        .chain(ctx.generated_bodies.iter().map(|(_, name)| name))
        .collect();
    let mut live = live.into_iter();
    match (live.next(), live.next()) {
        (Some(name), None) => Some(name.clone()),
        _ => None,
    }
}

/// The radius the thread's face had just before the thread, from the thread's input state: the
/// one radius among the cylinders coaxial with the face that lies within 3 % of the face's class
/// radius `after` without equalling it. None when no input state is resolved, when a coaxial
/// cylinder already has the class radius (nothing was resized), or when two radii qualify.
fn input_radius(feature: &Value, ctx: &Context, on_axis: V3, axis: V3, after: f64) -> Option<f64> {
    let states = ctx.arena("feature_input_topologies");
    let mut states = states
        .iter()
        .filter(|row| row.get("input_of").is_some() && row.get("input_of") == feature.get("id"));
    let state = states.next()?;
    if states.next().is_some() {
        return None;
    }
    let rows = state.get("face_geometry")?.as_array()?;
    if rows.len() > 10_000 {
        return None;
    }
    let mut candidates: Vec<f64> = Vec::new();
    for row in rows {
        let Some(surface) = row.get("surface") else {
            continue;
        };
        if surface.get("kind").and_then(Value::as_str) != Some("cylinder") {
            continue;
        }
        let (Some(direction), Some(origin), Some(radius)) = (
            v3(surface.get("axis")).and_then(unit),
            v3(surface.get("origin")),
            number(surface.get("radius")),
        ) else {
            continue;
        };
        let delta = [0, 1, 2].map(|i| {
            origin.get(i).copied().unwrap_or(0.0) - on_axis.get(i).copied().unwrap_or(0.0)
        });
        let along = dot(delta, axis);
        if dot(direction, axis).abs() < 1.0 - 1e-9 || dot(delta, delta) - along * along > 1e-8 {
            continue;
        }
        if radius <= 0.0 {
            continue;
        }
        let change = (after - radius).abs();
        if change <= 1e-4 {
            return None;
        }
        if change <= 0.03 * radius && !candidates.iter().any(|r| (r - radius).abs() <= 1e-9) {
            candidates.push(radius);
        }
    }
    match candidates.as_slice() {
        [before] => Some(*before),
        _ => None,
    }
}
/// Fusion can store a cosmetic thread's face at the thread class's diameter (Ø9.85 for an M10
/// thread) while the sketch that made the cylinder keeps the nominal size (Ø10). A SolidCraft
/// cosmetic thread changes nothing, so the sketch's size, not the stored face's, would be rebuilt
/// unless the resize is written too.
/// The sketch's radius when the stored face is slightly smaller than the nominal size (within a
/// class allowance of 3 %) and an earlier mapped sketch made the cylinder at the nominal size:
/// a circle in a sketch across the thread's axis (an extrude), or a line parallel to the axis at
/// the nominal radius in a sketch that holds the axis (a revolve).
fn resized_by_thread(
    ctx: &Context,
    on_axis: V3,
    axis: V3,
    radius: f64,
    nominal: f64,
    extended: bool,
) -> Option<f64> {
    let wanted = nominal / 2.0;
    let shrink = wanted - radius;
    if !extended && !(shrink > 1e-4 && shrink <= 0.03 * wanted) {
        return None;
    }
    let entities = ctx.arena("sketch_entities");
    let drawn = |id: &str, kind: &str| -> Vec<&Value> {
        entities
            .iter()
            .filter(|entity| {
                entity.get("sketch").and_then(Value::as_str) == Some(id)
                    && entity.get("construction").and_then(Value::as_bool) != Some(true)
                    && entity.pointer("/geometry/kind").and_then(Value::as_str) == Some(kind)
            })
            .collect()
    };
    ctx.sketches.iter().find_map(|(id, mapped)| {
        let across = dot(mapped.normal, axis).abs();
        if across >= 1.0 - 1e-9 {
            let circles = drawn(id, "circle");
            if extended && circles.len() != 1 {
                return None;
            }
            circles.into_iter().find_map(|entity| {
                if extended {
                    let center = entity.pointer("/geometry/center")?;
                    let at = mapped.world([number(center.get("u"))?, number(center.get("v"))?]);
                    let delta = [0, 1, 2].map(|i| {
                        at.get(i).copied().unwrap_or(0.0) - on_axis.get(i).copied().unwrap_or(0.0)
                    });
                    let along = dot(delta, axis);
                    if dot(delta, delta) - along * along > 1e-12 {
                        return None;
                    }
                }
                number(entity.pointer("/geometry/radius")).filter(|sketched| {
                    if extended {
                        *sketched > 0.0
                            && (*sketched - radius).abs() > 1e-4
                            && (*sketched - radius).abs() <= 0.03 * radius
                    } else {
                        (*sketched - wanted).abs() <= 1e-6
                    }
                })
            })
        } else if across <= 1e-9 {
            drawn(id, "line")
                .into_iter()
                .find(|entity| {
                    entity
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|entity| revolved_at(mapped, entity, on_axis, axis, wanted))
                })
                .map(|_| wanted)
        } else {
            None
        }
    })
}

/// Whether the sketch line `entity` runs parallel to the axis through `on_axis` along `axis`,
/// at distance `wanted` from it, so revolving it makes a cylinder of that radius.
fn revolved_at(
    mapped: &super::sketch::Mapped,
    entity: &str,
    on_axis: V3,
    axis: V3,
    wanted: f64,
) -> bool {
    let Some(curve) = mapped.curve(entity).filter(|curve| curve.kind == "line") else {
        return false;
    };
    let end = |index: Option<usize>| {
        index
            .and_then(|index| mapped.points.get(index))
            .map(|(_, at)| mapped.world(*at))
    };
    let (Some(a), Some(b)) = (end(curve.start), end(curve.end)) else {
        return false;
    };
    let off_axis = |p: V3| {
        let delta = [0, 1, 2]
            .map(|i| p.get(i).copied().unwrap_or(0.0) - on_axis.get(i).copied().unwrap_or(0.0));
        let along = dot(delta, axis);
        let radial = [0, 1, 2].map(|i| {
            delta.get(i).copied().unwrap_or(0.0) - along * axis.get(i).copied().unwrap_or(0.0)
        });
        (along, radial)
    };
    let ((from, ra), (to, rb)) = (off_axis(a), off_axis(b));
    let gap =
        [0, 1, 2].map(|i| ra.get(i).copied().unwrap_or(0.0) - rb.get(i).copied().unwrap_or(0.0));
    (from - to).abs() > 1e-9
        && (dot(ra, ra).sqrt() - wanted).abs() <= 1e-6
        && dot(gap, gap).sqrt() <= 1e-6
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn model() -> Value {
        json!({
            "faces": [{"id": "f", "surface": "s", "loops": {"loops": ["lo", "hi"]}}],
            "surfaces": [{"id": "s", "geometry": {"kind":"solved", "value": {"kind": "cylinder", "origin": {"x": 0,"y": 0,"z": 0},
                "axis": {"x": 0,"y": 0,"z": 1}, "ref_direction": {"x": 1,"y": 0,"z": 0}, "radius": 1.5}}}],
            "loops": [{"id": "lo", "boundary": {"coedges": ["cl"]}}, {"id": "hi", "boundary": {"coedges": ["ch"]}}],
            "coedges": [{"id": "cl", "edge": "el"}, {"id": "ch", "edge": "eh"}],
            "edges": [{"id": "el", "carrier": {"curve": "a", "param_range": [0, std::f64::consts::TAU]}},
                {"id": "eh", "carrier": {"curve": "b", "param_range": [0, std::f64::consts::TAU]}}],
            "curves": [
                {"id": "a", "geometry": {"kind":"solved", "value": {"kind": "circle", "center": {"x": 0,"y": 0,"z": 0}, "axis": {"x": 0,"y": 0,"z": 1}, "radius": 1.5}}},
                {"id": "b", "geometry": {"kind":"solved", "value": {"kind": "circle", "center": {"x": 0,"y": 0,"z": 8}, "axis": {"x": 0,"y": 0,"z": 1}, "radius": 1.5}}}
            ]
        })
    }

    fn definition() -> Value {
        json!({"modeled": false, "face": {"kind": "faces", "value": ["f"]}, "diameter": 3.0,
            "pitch": 0.5, "extent": {"kind": "blind", "length": 6.0}})
    }

    #[test]
    fn design_class_diameter_uses_the_witness_even_when_the_input_pick_resolves() {
        let mut model = model();
        let witness = model["surfaces"][0]["geometry"]["value"].clone();
        model["surfaces"][0]["geometry"]["value"]["radius"] = json!(1.48);
        for curve in model["curves"].as_array_mut().unwrap() {
            curve["geometry"]["value"]["radius"] = json!(1.48);
        }
        let mut d = definition();
        d["designation"] = json!("M3x0.5");
        d["face"] = json!({"kind":"resolved","value":{"faces":["f"]}});
        let feature = json!({"id":"thread"});
        let design = json!({"features":[{"id":"thread", "definition":{"operation":{
            "kind":"thread", "value":{
                "face":{"at":{"kind":"input"},"picks":{"kind":"named","value":[{
                    "target":{"kind":"native","value":{}},
                    "resolved":[{"kind":"face","value":"f"}],
                    "witness":{"surface":witness}
                }]}},
                "spec":{"major_diameter":{"kind":"literal","value":2.96},
                    "pitch":{"kind":"literal","value":0.5},
                    "modeled":{"kind":"literal","value":false},
                    "standard":{"size":{"kind":"literal","value":"M3x0.5"}}}
            }
        }}}]});
        for target in ["0.55.0", "0.53.0"] {
            let mut ctx = Context::testing(&model);
            ctx.target_version = target.parse().unwrap();
            ctx.design = &design;
            let mut report = Report::default();
            let out = map(&feature, &d, &mut ctx, &mut report).unwrap();
            if target == "0.55.0" {
                assert_eq!(ctx.extra.len(), 1);
                assert_eq!(ctx.extra[0]["distance"], "-0.02 mm");
                assert_eq!(ctx.extra[0]["faces"][0], json!([1.5, 0.0, 4.0]));
                assert_eq!(out["face"], json!([1.48, 0.0, 4.0]));
                assert!(ctx.topological_replay_required);
                assert!(report.losses().is_empty());
            } else {
                assert!(ctx.extra.is_empty());
                assert!(format!("{report:?}").contains("thread-face-resize-unproven"));
            }
        }
        {
            let mut model = model.clone();
            model["faces"][0]["reversed"] = json!(true);
            let mut design = design.clone();
            design["features"][0]["definition"]["operation"]["value"]["spec"]["major_diameter"]
                ["value"] = json!(3.02);
            design["features"][0]["definition"]["operation"]["value"]["spec"]["minor_diameter"] =
                json!({"kind":"literal","value":2.96});
            let mut ctx = Context::testing(&model);
            ctx.design = &design;
            ctx.target_version = "0.55.0".parse().unwrap();
            map(&feature, &d, &mut ctx, &mut Report::default()).unwrap();
            assert_eq!(ctx.extra[0]["distance"], "0.02 mm");
        }
        // A different identity, a result-state selection, or an unresolved dimension
        // cannot establish the input-to-class resize.
        {
            let mut design = design.clone();
            design["features"][0]["definition"]["operation"]["value"]["face"]["at"]["kind"] =
                json!("result");
            let mut ctx = Context::testing(&model);
            ctx.design = &design;
            ctx.target_version = "0.55.0".parse().unwrap();
            map(&feature, &d, &mut ctx, &mut Report::default()).unwrap();
            assert!(ctx.extra.is_empty());
        }
        for (pointer, value) in [
            (
                "/features/0/definition/operation/value/face/picks/value/0/resolved/0/value",
                json!("other"),
            ),
            (
                "/features/0/definition/operation/value/spec/major_diameter",
                json!({"kind":"parameter","value":"p"}),
            ),
            (
                "/features/0/definition/operation/value/spec/pitch/value",
                json!(0.6),
            ),
        ] {
            let mut design = design.clone();
            *design.pointer_mut(pointer).unwrap() = value;
            let mut ctx = Context::testing(&model);
            ctx.design = &design;
            assert!(map(&feature, &d, &mut ctx, &mut Report::default()).is_err());
            assert!(ctx.extra.is_empty());
        }
    }

    #[test]
    fn cosmetic_thread_without_standard_keeps_exact_size_and_length() {
        let model = model();
        let mut ctx = Context::testing(&model);
        let out = map(
            &json!({"name": "Thread 1"}),
            &definition(),
            &mut ctx,
            &mut Report::default(),
        )
        .unwrap();
        assert_eq!(out["type"], "thread");
        assert_eq!(out["designation"], "M3x0.5");
        assert_eq!(out["length"], "6 mm");
        assert_eq!(out["face"], json!([1.5, 0.0, 4.0]));
        let mut through = definition();
        through["extent"] = json!({"kind": "through"});
        assert!(map(&json!({}), &through, &mut ctx, &mut Report::default())
            .unwrap()
            .get("length")
            .is_none());
    }

    #[test]
    fn rounded_metric_table_values_keep_the_designations_nominal_size() {
        let model = model();
        for (designation, diameter, pitch, expected) in [
            ("M3.175x0.5", 3.18, 0.5, "M3.175x0.5"),
            (
                "M3.5x0.6",
                3.5000000000000004,
                0.6000000000000001,
                "M3.5x0.6",
            ),
            ("M3", 3.0, 0.5, "M3x0.5"),
        ] {
            let mut d = definition();
            d["designation"] = json!(designation);
            d["diameter"] = json!(diameter);
            d["pitch"] = json!(pitch);
            let out = map(
                &json!({}),
                &d,
                &mut Context::testing(&model),
                &mut Report::default(),
            )
            .unwrap();
            assert_eq!(out["designation"], expected);
        }
    }

    #[test]
    fn unlabeled_inch_numbers_are_not_guessed_from_the_designation() {
        let reason = unified_result_for("0.50.0", "1/2-28 UNEF", 0.5, 28.0).unwrap_err();
        assert!(reason.contains("diameter 12.7 mm"), "{reason}");
        assert!(
            reason.contains("CADIR thread lengths must be in millimeters"),
            "{reason}"
        );
        let out = unified_result_for("0.50.0", "1/2-28 UNEF", 12.7, 25.4 / 28.0).unwrap();
        assert_eq!(out["designation"], "1/2-28 UNEF");
    }

    #[test]
    fn explicit_unef_standard_keeps_pitch_class_and_length() {
        let model = model();
        for pitch in [25.4 / 32.0, 32.0] {
            let mut d = unified_definition("3/8-32 UNEF-2A", 9.525, pitch);
            d["standard"] = json!("UNEF");
            for (extent, length) in [
                (json!({"kind": "blind", "length": 5.0}), Some("5 mm")),
                (json!({"kind": "through"}), None),
            ] {
                d["extent"] = extent;
                let mut ctx = Context::testing(&model);
                ctx.target_version = "0.63.0".parse().unwrap();
                let out = map(&json!({}), &d, &mut ctx, &mut Report::default()).unwrap();
                assert_eq!(out["designation"], "3/8-32 UNEF-2A");
                assert_eq!(out["form"], "unified");
                assert_eq!(out.get("length").and_then(Value::as_str), length);
            }
        }
    }

    #[test]
    fn explicit_unef_standard_requires_a_designation() {
        let model = model();
        let mut d = unified_definition("3/8-32 UNEF-2A", 9.525, 32.0);
        d["standard"] = json!("UNEF");
        d.as_object_mut().unwrap().remove("designation");
        let mut ctx = Context::testing(&model);
        ctx.target_version = "0.63.0".parse().unwrap();
        let reason = map(&json!({}), &d, &mut ctx, &mut Report::default()).unwrap_err();
        assert_eq!(
            reason,
            "a UNC/UNF/UNEF cosmetic thread requires a designation that names its size"
        );
    }

    #[test]
    fn explicit_unef_standard_still_refuses_conflicts_and_older_targets() {
        let model = model();
        for (target, diameter, pitch, expected) in [
            ("0.49.1", 9.525, 32.0, "Unified threads need"),
            ("0.63.0", 10.0, 32.0, "specifies diameter"),
            ("0.63.0", 9.525, 30.0, "specifies diameter"),
        ] {
            let mut d = unified_definition("3/8-32 UNEF-2A", diameter, pitch);
            d["standard"] = json!("UNEF");
            let mut ctx = Context::testing(&model);
            ctx.target_version = target.parse().unwrap();
            let reason = map(&json!({}), &d, &mut ctx, &mut Report::default()).unwrap_err();
            assert!(reason.contains(expected), "{reason}");
        }
    }

    fn unified_definition(designation: &str, diameter: f64, pitch: f64) -> Value {
        let mut d = definition();
        d["standard"] = json!("ANSI Unified Screw Threads");
        d["designation"] = json!(designation);
        d["diameter"] = json!(diameter);
        d["pitch"] = json!(pitch);
        d
    }

    fn unified_result(designation: &str, diameter: f64, pitch: f64) -> Result<Value, String> {
        let model = model();
        map(
            &json!({}),
            &unified_definition(designation, diameter, pitch),
            &mut Context::testing(&model),
            &mut Report::default(),
        )
    }

    const UNIFIED_CASES: [(&str, f64, f64); 8] = [
        ("2-56 UNC", 2.1844, 0.4536),
        ("#2-56 UNC", 2.1844, 0.4536),
        ("#10-32 UNF", 4.826, 0.79375),
        ("#0-80 UNF", 1.524, 0.3175),
        ("12-24 UNC", 5.4864, 1.0583),
        ("1/4-20 UNC", 6.35, 1.27),
        ("1/4-28 UNF", 6.35, 0.907),
        ("1/4-20 UNC-2B", 6.35, 1.27),
    ];

    fn unified_result_for(
        target: &str,
        designation: &str,
        diameter: f64,
        pitch: f64,
    ) -> Result<Value, String> {
        let model = model();
        let mut ctx = Context::testing(&model);
        ctx.target_version = target.parse().unwrap();
        map(
            &json!({}),
            &unified_definition(designation, diameter, pitch),
            &mut ctx,
            &mut Report::default(),
        )
    }

    #[test]
    fn unified_threads_are_refused_before_050() {
        for (designation, diameter, pitch) in UNIFIED_CASES {
            let reason = unified_result_for("0.49.1", designation, diameter, pitch).unwrap_err();
            assert_eq!(
                reason, "Unified threads need SolidCraft 0.50 or newer",
                "{designation}"
            );
        }
        for minor in 19..=49 {
            let reason =
                unified_result_for(&format!("0.{minor}.0"), "1/4-20 UNC", 6.35, 1.27).unwrap_err();
            assert!(reason.contains("0.50 or newer"), "0.{minor}: {reason}");
        }
        let model = model();
        let mut ctx = Context::testing(&model);
        ctx.target_version = "0.49.1".parse().unwrap();
        let mut d = unified_definition("1/4-20 UNC", 6.35, 1.27);
        d.as_object_mut().unwrap().remove("designation");
        let reason = map(&json!({}), &d, &mut ctx, &mut Report::default()).unwrap_err();
        assert!(reason.contains("0.50 or newer"), "{reason}");
    }

    #[test]
    fn a_quarter_twenty_unc_thread_is_a_thread_feature_on_050_and_falls_back_on_049() {
        let written = unified_result_for("0.50.0", "1/4-20 UNC", 6.35, 1.27).unwrap();
        assert_eq!(written["type"], "thread");
        assert_eq!(written["designation"], "1/4-20 UNC");
        let newer = unified_result_for("0.51.0", "1/4-20 UNC", 6.35, 1.27).unwrap();
        assert_eq!(newer["type"], "thread");
        let reason = unified_result_for("0.49.1", "1/4-20 UNC", 6.35, 1.27).unwrap_err();
        assert!(reason.contains("0.50 or newer"), "{reason}");
    }

    #[test]
    fn a_supporting_target_gets_solidcrafts_unified_designation() {
        for (designation, diameter, pitch, expected) in [
            ("2-56 UNC", 2.1844, 0.4536, "#2-56 UNC"),
            ("#2-56 UNC-2A", 2.1844, 0.4536, "#2-56 UNC-2A"),
            ("#10-32 UNF", 4.826, 0.79375, "#10-32 UNF"),
            ("1/4-20 UNC", 6.35, 1.27, "1/4-20 UNC"),
            ("1/4-20 unc-2a", 6.35, 1.27, "1/4-20 UNC-2A"),
            ("1/4-28 UNF-3A", 6.35, 0.907, "1/4-28 UNF-3A"),
            ("1/4-20 UNC-2B", 6.35, 1.27, "1/4-20 UNC-2B"),
            ("5/16-18 UNC-1B", 7.94, 1.411, "5/16-18 UNC-1B"),
        ] {
            let out = unified_result(designation, diameter, pitch)
                .unwrap_or_else(|reason| panic!("{designation}: {reason}"));
            assert_eq!(out["type"], "thread");
            assert_eq!(out["designation"], expected, "{designation}");
            assert_eq!(out["form"], "unified", "{designation}");
        }
        // A wrong size is still refused.
        let reason = unified_result("#2-56 UNC-2A", 6.35, 0.4536).unwrap_err();
        assert!(reason.contains("specifies diameter 2.18"), "{reason}");
    }

    #[test]
    fn numbered_unified_sizes_use_the_gauge_diameter() {
        for (designation, diameter, pitch) in UNIFIED_CASES {
            let (major, lead, inch) = designation_size(designation).unwrap();
            assert!(inch && (major - diameter).abs() < 1e-9, "{designation}");
            assert!((lead - pitch).abs() < 1e-3, "{designation}");
        }
        assert!(designation_size("13-20 UNC").is_ok_and(|(major, _, _)| major > 300.0));
        assert!(designation_size("#13-20 UNC").is_err());
    }

    #[test]
    fn a_wrong_size_for_a_numbered_thread_is_still_refused() {
        let model = model();
        let mut d = definition();
        d["standard"] = json!("ANSI Unified Screw Threads");
        d["designation"] = json!("2-56 UNC");
        d["diameter"] = json!(50.8);
        d["pitch"] = json!(0.4536);
        let reason = map(
            &json!({}),
            &d,
            &mut Context::testing(&model),
            &mut Report::default(),
        )
        .unwrap_err();
        assert!(reason.contains("specifies diameter 2.18"), "{reason}");
    }

    #[test]
    fn contradictory_table_values_name_both_sizes() {
        let model = model();
        for (designation, diameter, pitch) in [
            ("M3x0.6", 3.0, 0.5),
            ("M3x0.5", 4.0, 0.5),
            ("M3", 3.0, 0.6),
            ("1/4-20 UNC", 6.35, 1.5),
        ] {
            let mut d = definition();
            d["designation"] = json!(designation);
            d["diameter"] = json!(diameter);
            d["pitch"] = json!(pitch);
            let reason = map(
                &json!({}),
                &d,
                &mut Context::testing(&model),
                &mut Report::default(),
            )
            .unwrap_err();
            assert!(reason.contains(designation), "{reason}");
            assert!(reason.contains("specifies diameter"), "{reason}");
            assert!(
                reason.contains(&format!(
                    "numbers give diameter {diameter} mm and pitch {pitch}"
                )),
                "{reason}"
            );
        }
        assert!(!rounded_value_agrees(3.1, 3.0));
        assert!(!rounded_value_agrees(4.0, 3.5));
    }

    fn class_sized_model(face_radius: f64, sketch_radius: f64) -> Value {
        let mut model = model();
        model["surfaces"][0]["geometry"]["value"]["radius"] = json!(face_radius);
        for curve in model["curves"].as_array_mut().unwrap() {
            curve["geometry"]["value"]["radius"] = json!(face_radius);
        }
        model["sketch_entities"] = json!([{"id": "e", "sketch": "s", "construction": false,
            "geometry": {"kind": "circle", "center": {"u": 0.0, "v": 0.0}, "radius": sketch_radius}}]);
        model
    }

    fn flat_sketch() -> super::super::sketch::Mapped {
        super::super::sketch::Mapped {
            feature: 1,
            normal: [0.0, 0.0, 1.0],
            origin: [0.0, 0.0, 0.0],
            x_dir: [1.0, 0.0, 0.0],
            y_dir: [0.0, 1.0, 0.0],
            points: Vec::new(),
            point_displacement: 0.0,
            shapes: Default::default(),
        }
    }

    #[test]
    fn a_thread_whose_face_is_smaller_than_the_nominal_sketch_resizes_the_face_first() {
        // An M10 thread: the sketch is the nominal 10 mm, Fusion's stored face the class's 9.85 mm.
        let mut d = definition();
        d["designation"] = json!("M10x1.5");
        d["diameter"] = json!(10.0);
        d["pitch"] = json!(1.5);
        let model = class_sized_model(4.925, 5.0);
        let mut ctx = Context::testing(&model);
        ctx.sketches.insert("s".to_owned(), flat_sketch());
        let out = map(&json!({}), &d, &mut ctx, &mut Report::default()).unwrap();
        assert_eq!(out["type"], "thread");
        assert_eq!(out["designation"], "M10x1.5");
        assert_eq!(ctx.extra.len(), 1);
        let resize = &ctx.extra[0];
        assert_eq!(resize["type"], "offset_face");
        // The pick lies on the sketched 10 mm cylinder; the move is inward to the stored size.
        let pick = resize["faces"][0][0].as_f64().unwrap();
        assert!((pick - 5.0).abs() < 1e-9, "{pick}");
        assert_eq!(resize["faces"][0][2], 4.0);
        assert_eq!(resize["distance"], "-0.075 mm");
        // A face that matches the sketch, no such sketch, or a tapped hole's much smaller
        // face (not a class allowance) needs no resize.
        for (face, sketch, with_sketch) in [(5.0, 5.0, true), (4.925, 5.0, false), (4.2, 5.0, true)]
        {
            let model = class_sized_model(face, sketch);
            let mut ctx = Context::testing(&model);
            if with_sketch {
                ctx.sketches.insert("s".to_owned(), flat_sketch());
            }
            assert!(map(&json!({}), &d, &mut ctx, &mut Report::default()).is_ok());
            assert!(ctx.extra.is_empty());
        }
    }

    #[test]
    fn class_diameter_resizes_external_and_internal_cosmetic_faces() {
        for (internal, face_radius, sketch_radius, distance) in [
            (false, 3.933, 3.862, "0.071 mm"),
            (true, 3.22275, 3.2, "-0.02275 mm"),
        ] {
            let mut d = definition();
            d["standard"] =
                json!({"standard": "ISO Metric profile", "size": "M8x1.25", "class": "6g"});
            d["diameter"] = json!(7.866);
            d["pitch"] = json!(1.25);
            d["major_diameter"] = json!(7.866);
            d["minor_diameter"] = json!(6.4455);
            for (target, sketch, expected) in [
                ("0.54.1", sketch_radius, true),
                ("0.53.0", sketch_radius, false),
                ("0.54.1", face_radius, false),
            ] {
                let mut model = class_sized_model(face_radius, sketch);
                model["faces"][0]["reversed"] = json!(internal);
                let mut ctx = Context::testing(&model);
                ctx.target_version = target.parse().unwrap();
                ctx.sketches.insert("s".to_owned(), flat_sketch());
                let out = map(&json!({}), &d, &mut ctx, &mut Report::default()).unwrap();
                assert_eq!(out["type"], "thread");
                assert_eq!(!ctx.extra.is_empty(), expected, "{target} {internal}");
                if expected {
                    assert_eq!(ctx.extra[0]["distance"], distance);
                    assert!((ctx.extra[0]["faces"][0][0].as_f64().unwrap() - sketch).abs() < 1e-9);
                    assert!(ctx.topological_replay_required);
                    assert_eq!(out["face"][0], face_radius);
                }
            }
        }
    }

    /// A revolve profile drawn on the XZ plane: one line from `a` to `b` (sketch u = x, v = z).
    fn revolve_sketch(a: [f64; 2], b: [f64; 2]) -> super::super::sketch::Mapped {
        use super::super::sketch::{Curve, Shape};
        let mut mapped = flat_sketch();
        mapped.normal = [0.0, -1.0, 0.0];
        mapped.y_dir = [0.0, 0.0, 1.0];
        mapped.points = vec![("p0".to_owned(), a), ("p1".to_owned(), b)];
        mapped.shapes.insert(
            "e".to_owned(),
            Shape::Curve(Curve {
                pieces: Vec::new(),
                index: 0,
                id: "c0".to_owned(),
                kind: "line",
                start: Some(0),
                end: Some(1),
                center: None,
            }),
        );
        mapped
    }

    fn revolved_model(face_radius: f64, construction: bool) -> Value {
        let mut model = class_sized_model(face_radius, 1.5);
        model["sketch_entities"] = json!([{"id": "e", "sketch": "s", "construction": construction,
            "geometry": {"kind": "line", "start": {"u": 1.5, "v": 0.0}, "end": {"u": 1.5, "v": 8.0}}}]);
        model
    }

    #[test]
    fn a_thread_on_a_revolved_shank_smaller_than_the_profile_resizes_the_face_first() {
        // An M3 shank revolved from a profile line at the nominal 1.5 mm radius; Fusion stored
        // the threaded face at the class's 2.9312 mm diameter. Without the resize the replayed
        // body keeps 3 mm and comes out about 2.57 mm3 larger over an 8 mm shank.
        let mut d = definition();
        d["designation"] = json!("M3x0.5");
        let model = revolved_model(1.4656, false);
        let mut ctx = Context::testing(&model);
        ctx.sketches
            .insert("s".to_owned(), revolve_sketch([1.5, 0.0], [1.5, 8.0]));
        let out = map(&json!({}), &d, &mut ctx, &mut Report::default()).unwrap();
        assert_eq!(out["type"], "thread");
        assert_eq!(out["designation"], "M3x0.5");
        assert_eq!(ctx.extra.len(), 1);
        let resize = &ctx.extra[0];
        assert_eq!(resize["type"], "offset_face");
        let pick = resize["faces"][0][0].as_f64().unwrap();
        assert!((pick - 1.5).abs() < 1e-9, "{pick}");
        assert_eq!(resize["faces"][0][2], 4.0);
        assert_eq!(resize["distance"], "-0.0344 mm");
        // A face that matches the profile, a construction line, a line at another radius, a
        // line across the axis or one not parallel to it needs no resize.
        for (face, construction, a, b) in [
            (1.5, false, [1.5, 0.0], [1.5, 8.0]),
            (1.4656, true, [1.5, 0.0], [1.5, 8.0]),
            (1.4656, false, [1.6, 0.0], [1.6, 8.0]),
            (1.4656, false, [1.5, 4.0], [-1.5, 4.0]),
            (1.4656, false, [1.5, 0.0], [-1.5, 8.0]),
        ] {
            let model = revolved_model(face, construction);
            let mut ctx = Context::testing(&model);
            ctx.sketches.insert("s".to_owned(), revolve_sketch(a, b));
            assert!(map(&json!({}), &d, &mut ctx, &mut Report::default()).is_ok());
            assert!(ctx.extra.is_empty(), "{face} {construction} {a:?} {b:?}");
        }
    }

    #[test]
    fn unspecified_construction_keeps_an_annotation_and_reports_the_gap() {
        let model = model();
        let mut d = definition();
        d.as_object_mut().unwrap().remove("modeled");
        let mut report = Report::default();
        let out = map(&json!({}), &d, &mut Context::testing(&model), &mut report).unwrap();
        assert_eq!(out["type"], "thread");
        assert!(report.losses()[0]
            .detail
            .contains("does not resolve whether the thread is modeled"));
    }

    #[test]
    fn modeled_thread_keeps_its_designation_in_a_degraded_loss_without_picking_a_face() {
        let model = json!({});
        for designation in [Some("M3x0.5"), None] {
            let mut d = definition();
            d["modeled"] = json!(true);
            d["designation"] = json!(designation);
            let mut report = Report::default();
            let reason =
                map(&json!({}), &d, &mut Context::testing(&model), &mut report).unwrap_err();
            assert!(reason.contains("exact groove profile"));
            let loss = &report.losses()[0];
            assert_eq!(loss.severity, Severity::Degraded);
            assert_eq!(
                loss.code.as_deref(),
                Some("history/modeled-thread-retained")
            );
            assert!(loss.detail.contains("imported final geometry"));
            if let Some(designation) = designation {
                assert!(loss.detail.contains(designation));
            }
        }
    }

    #[test]
    fn modeled_thread_with_resolved_spec_still_requires_an_exact_target_profile() {
        let model = json!({});
        for hand in ["left", "right"] {
            for class in [Some("6g"), None] {
                let mut d = definition();
                d["modeled"] = json!(true);
                d["hand"] = json!(hand);
                d["standard"] =
                    json!({"standard": "ISO metric", "size": "M8x1.25", "class": class});
                d["major_diameter"] = json!(8.0);
                d["minor_diameter"] = json!(6.5);
                d["pitch_diameter"] = json!(7.2);
                d["pitch"] = json!(1.25);
                let mut report = Report::default();
                let mut ctx = Context::testing(&model);
                let reason = map(&json!({}), &d, &mut ctx, &mut report).unwrap_err();
                assert!(reason.contains("exact groove profile"));
                assert!(reason.contains("tolerance allowances"));
                assert!(!reason.contains("hand"));
                assert!(ctx.extra.is_empty());
                assert_eq!(
                    report.losses()[0].code.as_deref(),
                    Some("history/modeled-thread-retained")
                );
            }
        }
    }

    #[test]
    fn historical_thread_uses_its_own_cylinder_on_one_live_body() {
        let mut model = model();
        let surface = model["surfaces"][0]["geometry"]["value"].clone();
        model["feature_input_topologies"] = json!([{"id": "state", "input_of": "thread",
            "face_geometry": [{"face": "old", "surface": surface, "reversed": false}]}]);
        model["faces"] = json!([]); // Later cuts need not retain a complete final band.
        let mut d = definition();
        d["face"] = json!({"kind": "historical", "value": {"state": "state", "faces": ["old"]}});
        let feature = json!({"id": "thread"});
        let run = |model: &Value| {
            let mut ctx = Context::testing(model);
            ctx.named_bodies
                .push(("body".to_owned(), "Body".to_owned()));
            map(&feature, &d, &mut ctx, &mut Report::default())
        };
        let out = run(&model).unwrap();
        assert_eq!(out["body"], "Body");
        model["feature_input_topologies"][0]["input_of"] = json!("other");
        assert!(run(&model).unwrap_err().contains("another feature"));
        model["feature_input_topologies"][0]["input_of"] = json!("thread");
        model["feature_input_topologies"][0]["face_geometry"][0]["surface"]["radius"] = json!(-1.0);
        assert!(run(&model).is_err());
    }

    fn input_witness_thread() -> (Value, Value) {
        let mut model = model();
        model["surfaces"][0]["geometry"]["value"]["radius"] = json!(3.9625);
        for curve in model["curves"].as_array_mut().unwrap() {
            curve["geometry"]["value"]["radius"] = json!(3.9625);
        }
        let mut d = definition();
        d["face"] = json!({"at": {"kind": "input", "anchor": "evaluation#before-thread"},
        "picks": {"kind": "named", "value": [{
            "target": {"kind": "face", "value": "unresolved-face"},
            "witness": {"surface": model["surfaces"][0]["geometry"]["value"]}
        }]}});
        d["designation"] = json!("M8x1.25");
        d["diameter"] = json!(8.0);
        d["pitch"] = json!(1.25);
        d["major_diameter"] = json!(7.866);
        (model, d)
    }

    #[test]
    fn input_pick_witness_resizes_the_unique_cylinder() {
        let (model, d) = input_witness_thread();
        for target in ["0.54.1", "0.53.0"] {
            let mut ctx = Context::testing(&model);
            ctx.target_version = target.parse().unwrap();
            let mut report = Report::default();
            let out = map(&json!({"id": "thread"}), &d, &mut ctx, &mut report).unwrap();
            if target == "0.54.1" {
                assert_eq!(ctx.extra.len(), 1);
                assert_eq!(ctx.extra[0]["type"], "offset_face");
                assert_eq!(ctx.extra[0]["distance"], "-0.0295 mm");
                assert_eq!(ctx.extra[0]["faces"][0], json!([3.9625, 0.0, 4.0]));
                assert!((out["face"][0].as_f64().unwrap() - 3.933).abs() < 1e-9);
                assert!(ctx.topological_replay_required);
            } else {
                assert!(ctx.extra.is_empty());
                assert!(format!("{report:?}").contains("thread-face-resize-unproven"));
            }
        }
    }

    #[test]
    fn input_pick_witness_finds_the_cylinder_the_thread_resized() {
        let (mut model, d) = input_witness_thread();
        model["surfaces"][0]["geometry"]["value"]["radius"] = json!(3.933);
        for curve in model["curves"].as_array_mut().unwrap() {
            curve["geometry"]["value"]["radius"] = json!(3.933);
        }
        let mut ctx = Context::testing(&model);
        ctx.target_version = "0.54.1".parse().unwrap();
        let mut report = Report::default();
        map(&json!({"id": "thread"}), &d, &mut ctx, &mut report).unwrap();
        assert_eq!(ctx.extra.len(), 1);
        assert_eq!(ctx.extra[0]["distance"], "-0.0295 mm");
        let pick = ctx.extra[0]["faces"][0].as_array().unwrap();
        assert!((pick[0].as_f64().unwrap() - 3.9625).abs() < 1e-9);
    }

    #[test]
    fn input_pick_witness_refuses_two_matching_cylinders() {
        let (mut model, d) = input_witness_thread();
        let mut other = model["faces"][0].clone();
        other["id"] = json!("other");
        model["faces"].as_array_mut().unwrap().push(other);
        let ctx = Context::testing(&model);
        assert_eq!(
            cylinder_point(&json!({"id": "thread"}), &ctx, &d["face"]).unwrap_err(),
            "its thread requires exactly one resolved cylindrical face"
        );
    }

    #[test]
    fn input_pick_witness_refuses_a_non_cylinder_and_no_match() {
        let (mut model, mut d) = input_witness_thread();
        model["faces"] = json!([]);
        for kind in ["cylinder", "plane"] {
            if kind == "plane" {
                model = input_witness_thread().0;
            }
            let ctx = Context::testing(&model);
            d["face"]["picks"]["value"][0]["witness"]["surface"]["kind"] = json!(kind);
            assert_eq!(
                cylinder_point(&json!({"id": "thread"}), &ctx, &d["face"]).unwrap_err(),
                "its thread requires exactly one resolved cylindrical face"
            );
        }
    }

    #[test]
    fn historical_thread_resizes_its_input_cylinder_to_the_class_diameter() {
        // An imported body's cylinder (r 3.9625) that Fusion's M8x1.25 6g thread stores at the
        // class major diameter 7.866 (r 3.933); no sketch drew it.
        let mut model = model();
        let mut surface = model["surfaces"][0]["geometry"]["value"].clone();
        surface["radius"] = json!(3.9625);
        model["feature_input_topologies"] = json!([{"id": "state", "input_of": "thread",
            "face_geometry": [{"face": "old", "surface": surface, "reversed": false}]}]);
        model["faces"] = json!([]);
        let mut d = definition();
        d["face"] = json!({"kind": "historical", "value": {"state": "state", "faces": ["old"]}});
        d["designation"] = json!("M8x1.25");
        d["diameter"] = json!(8.0);
        d["pitch"] = json!(1.25);
        d["major_diameter"] = json!(7.866);
        let feature = json!({"id": "thread"});
        fn run<'a>(
            model: &'a Value,
            feature: &Value,
            d: &Value,
            target: &str,
        ) -> (Value, Context<'a>, Report) {
            let mut ctx = Context::testing(model);
            ctx.target_version = target.parse().unwrap();
            ctx.named_bodies
                .push(("body".to_owned(), "Body".to_owned()));
            let mut report = Report::default();
            let out = map(feature, d, &mut ctx, &mut report).unwrap();
            (out, ctx, report)
        }
        let (out, ctx, report) = run(&model, &feature, &d, "0.54.1");
        assert_eq!(ctx.extra.len(), 1, "{report:?}");
        assert_eq!(ctx.extra[0]["type"], "offset_face");
        assert_eq!(ctx.extra[0]["distance"], "-0.0295 mm");
        assert_eq!(ctx.extra[0]["body"], "Body");
        let radial = |point: &Value| point[0].as_f64().unwrap().hypot(point[1].as_f64().unwrap());
        assert!((radial(&ctx.extra[0]["faces"][0]) - 3.9625).abs() < 1e-9);
        assert!((radial(&out["face"]) - 3.933).abs() < 1e-9);
        assert!(ctx.topological_replay_required);
        assert!(!format!("{report:?}").contains("thread-face-resize-unproven"));
        // Older targets keep today's geometry and say why.
        let (_, ctx, report) = run(&model, &feature, &d, "0.53.0");
        assert!(ctx.extra.is_empty());
        assert!(format!("{report:?}").contains("thread-face-resize-unproven"));
        // A class diameter more than 3 % away is not a thread class resize.
        model["feature_input_topologies"][0]["face_geometry"][0]["surface"]["radius"] = json!(5.0);
        let (_, ctx, _) = run(&model, &feature, &d, "0.54.1");
        assert!(ctx.extra.is_empty());
    }

    #[test]
    fn thread_without_class_diameter_resizes_from_its_only_input_cylinder() {
        // Fusion states the face after the thread (r 3.933) and the cylinder just before it
        // (r 3.9625), but no class diameter: the input state alone proves the resize.
        let mut model = model();
        model["surfaces"][0]["geometry"]["value"]["radius"] = json!(3.933);
        for curve in 0..2 {
            model["curves"][curve]["geometry"]["value"]["radius"] = json!(3.933);
        }
        let mut surface = model["surfaces"][0]["geometry"]["value"].clone();
        surface["radius"] = json!(3.9625);
        model["feature_input_topologies"] = json!([{"id": "state", "input_of": "thread",
            "face_geometry": [{"face": "old", "surface": surface, "reversed": false}]}]);
        let mut d = definition();
        d["designation"] = json!("M8x1.25");
        d["diameter"] = json!(8.0);
        d["pitch"] = json!(1.25);
        let feature = json!({"id": "thread"});
        let run = |model: &Value, target: &str| {
            let mut ctx = Context::testing(model);
            ctx.target_version = target.parse().unwrap();
            let mut report = Report::default();
            map(&feature, &d, &mut ctx, &mut report).unwrap();
            (ctx.extra.clone(), ctx.topological_replay_required)
        };
        let (extra, replay) = run(&model, "0.54.1");
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0]["type"], "offset_face");
        assert_eq!(extra[0]["distance"], "-0.0295 mm");
        assert!(replay);
        // Older targets keep today's geometry.
        assert!(run(&model, "0.53.0").0.is_empty());
        // Two different candidate radii prove nothing.
        let mut other = model["feature_input_topologies"][0]["face_geometry"][0].clone();
        other["face"] = json!("other");
        other["surface"]["radius"] = json!(3.95);
        model["feature_input_topologies"][0]["face_geometry"]
            .as_array_mut()
            .unwrap()
            .push(other);
        assert!(run(&model, "0.54.1").0.is_empty());
    }

    #[test]
    fn thread_without_class_or_input_reports_unproven_sizing() {
        let mut model = model();
        model["surfaces"][0]["geometry"]["value"]["radius"] = json!(3.933);
        for curve in 0..2 {
            model["curves"][curve]["geometry"]["value"]["radius"] = json!(3.933);
        }
        let mut d = definition();
        d["designation"] = json!("M8x1.25");
        d["diameter"] = json!(8.0);
        d["pitch"] = json!(1.25);
        let mut ctx = Context::testing(&model);
        ctx.target_version = "0.54.1".parse().unwrap();
        let mut report = Report::default();
        map(&json!({}), &d, &mut ctx, &mut report).unwrap();
        assert!(ctx.extra.is_empty());
        assert!(report
            .losses()
            .iter()
            .any(|loss| loss.code.as_deref() == Some("history/thread-face-resize-unproven")));
    }

    #[test]
    fn cosmetic_thread_refuses_unproven_or_conflicting_data() {
        let model = model();
        let mut ctx = Context::testing(&model);
        for (field, value, reason) in [
            ("pitch", Value::Null, "resolved diameter and pitch"),
            (
                "designation",
                json!("M3x0.6"),
                "specifies diameter 3 mm and pitch 0.6 mm",
            ),
            (
                "standard",
                json!("UNC"),
                "requires a designation that names its size",
            ),
            ("standard", json!("Trapezoidal metric"), "ISO metric"),
            ("designation", json!("M3x0.5-LH"), "class or hand"),
            ("extent", Value::Null, "extent is not resolved"),
            (
                "face",
                json!({"kind": "native", "value": "face"}),
                "resolved cylindrical face",
            ),
            (
                "face",
                json!({"kind": "historical", "value": {"state": "s", "faces": ["f"]}}),
                "no resolved input surface geometry",
            ),
        ] {
            let mut d = definition();
            d[field] = value;
            assert!(map(&json!({}), &d, &mut ctx, &mut Report::default())
                .unwrap_err()
                .contains(reason));
        }
        let mut incomplete = model.clone();
        incomplete["edges"][0]["carrier"]["param_range"] = json!([0, 1]);
        assert!(map(
            &json!({}),
            &definition(),
            &mut Context::testing(&incomplete),
            &mut Report::default()
        )
        .unwrap_err()
        .contains("complete circular rims"));
    }
}
