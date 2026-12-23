//! Coils, which the design states as a helical sweep of a section given by size, projected
//! for the existing coil mapper.
use super::json::{kind, payload, vector, xyz};
use super::{parameters::Binder, Plan};
use serde_json::{json, Value};

pub(super) fn project(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    binder: &Binder<'_>,
) -> Result<(Value, Vec<String>), String> {
    super::helix::readable(operation)?;
    let helix = operation
        .get("helix")
        .ok_or("its helical construction is not resolved")?;
    let placement = helix
        .get("placement")
        .filter(|placement| {
            placement
                .get("resolved_in")
                .and_then(Value::as_object)
                .is_some_and(serde_json::Map::is_empty)
        })
        .and_then(|placement| placement.get("resolved"))
        .ok_or("a coil whose placement cadmpeg keeps in native form is not mapped yet")?;
    let frame = |key: &str| {
        placement
            .get(key)
            .and_then(vector)
            .ok_or("its placement is malformed")
    };
    let (origin, x, axis) = (frame("origin")?, frame("x_axis")?, frame("z_axis")?);
    let start = helix.get("start").ok_or("its diameter is not stated")?;
    if kind(start) != Some("radius") {
        return Err("a coil that starts at a point or a circle is not mapped yet".into());
    }
    let span = start.get("radius").ok_or("its diameter is not stated")?;
    let span_value = binder.number(payload(span))?;
    let diameter = match kind(span) {
        Some("diameter") => span_value,
        Some("radius") => span_value * 2.0,
        _ => return Err("its diameter is malformed".into()),
    };
    // The start is the frame's x axis, turned about the helix axis by the stated angle.
    let angle = match start.get("angle") {
        Some(angle) => binder.number(angle)?,
        None => 0.0,
    };
    let across = [
        axis[1] * x[2] - axis[2] * x[1],
        axis[2] * x[0] - axis[0] * x[2],
        axis[0] * x[1] - axis[1] * x[0],
    ];
    let (sin, cos) = angle.sin_cos();
    let radial: [f64; 3] = std::array::from_fn(|i| {
        x.get(i).copied().unwrap_or(0.0) * cos + across.get(i).copied().unwrap_or(0.0) * sin
    });

    let shape = helix.get("shape").ok_or("its extent is not stated")?;
    let mut taper = 0.0;
    let extent = match kind(shape) {
        Some("spiral") => json!({"kind": "spiral"}),
        Some("helix") => {
            if let Some(stated) = payload(shape).get("taper") {
                taper = match kind(stated) {
                    Some("angle" | "growth") => binder.number(payload(stated))?,
                    _ => return Err(
                        "a tapered coil is not mapped yet: SolidCraft's coil has no taper option"
                            .into(),
                    ),
                };
            }
            let law = payload(shape)
                .get("law")
                .ok_or("its extent is not stated")?;
            let number = |key: &str| {
                payload(law)
                    .get(key)
                    .ok_or_else(|| format!("its {key} is not stated"))
                    .and_then(|value| binder.number(value))
            };
            match kind(law) {
                Some("pitch_height") => json!({"kind": "height_pitch",
                    "height": number("height")?, "pitch": number("pitch")?}),
                Some("pitch_turns") => json!({"kind": "revolutions_pitch",
                    "revolutions": number("turns")?, "pitch": number("pitch")?}),
                Some("height_turns") => json!({"kind": "revolutions_height",
                    "revolutions": number("turns")?, "height": number("height")?}),
                _ => return Err("its helix parameter law is not supported yet".into()),
            }
        }
        _ => return Err("its helix shape is not supported yet".into()),
    };

    let section = operation
        .get("section")
        .ok_or("its section is not stated")?;
    let stated = section.get("shape").ok_or("its section is not stated")?;
    let size = |key: &str| {
        payload(stated)
            .get(key)
            .ok_or_else(|| "its section size is not stated".to_owned())
            .and_then(|value| binder.number(value))
    };
    let profile = match kind(stated) {
        Some("circle") => {
            let outer = size("diameter")?;
            let mut round = json!({"kind": "circular", "diameter": outer});
            if payload(stated).get("inner_diameter").is_some() {
                let inner = size("inner_diameter")?;
                if inner <= 0.0 || inner >= outer {
                    return Err("a coil of hollow section is not mapped yet when its inner \
                                diameter is zero or not smaller than its outer diameter"
                        .into());
                }
                if let Some(fields) = round.as_object_mut() {
                    fields.insert("inner_diameter".into(), json!(inner));
                }
            }
            round
        }
        Some("square") => json!({"kind": "square", "size": size("size")?}),
        Some("triangle") => {
            let inward = payload(stated).get("apex").and_then(Value::as_str) == Some("inward");
            let name = if inward {
                "internal_triangle"
            } else {
                "external_triangle"
            };
            json!({"kind": name, "size": size("size")?})
        }
        _ => return Err("its section is not supported yet".into()),
    };
    let section_placement = section
        .get("placement")
        .and_then(Value::as_str)
        .ok_or("its section position is not stated")?;
    // A right-hand helix turns clockwise seen from its base, along its axis.
    let clockwise = match helix.pointer("/hand/value").and_then(Value::as_str) {
        Some("right") => true,
        Some("left") => false,
        _ => return Err("its turning sense is not stated".into()),
    };

    let output = operation.get("output").ok_or("its result is not stated")?;
    if output
        .get("body")
        .is_some_and(|body| kind(body) != Some("solid"))
    {
        return Err("this coil result form is not supported yet".into());
    }
    let result = match super::ops::extrude_op(output, feature, plan)? {
        "new_body" => json!({"kind": "new_body"}),
        "join" | "cut" | "intersect" if profile.get("inner_diameter").is_some() => {
            return Err(
                "a coil of hollow section that joins, cuts, or intersects a body is not \
                        mapped yet: cutting its inside could also remove material that was \
                        there before"
                    .into(),
            )
        }
        op @ ("join" | "cut" | "intersect") => json!({"kind": "boolean", "operation": op}),
        _ => return Err("its result is not stated".into()),
    };
    Ok((
        json!({"kind": "coil", "value": {"construction": {
            "placement": {"kind": "explicit", "origin": xyz(origin), "axis": xyz(axis),
                "radial": xyz(radial)},
            "diameter": diameter, "extent": extent, "section": profile,
            "section_placement": section_placement, "clockwise": clockwise, "taper": taper},
            "result": result}}),
        Vec::new(),
    ))
}

#[cfg(test)]
mod tests;
