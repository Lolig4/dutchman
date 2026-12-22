//! Shells selected on the feature's historical input, never on its final faces.

use serde_json::{json, Value};

use super::sketch::number;
use super::{face_profile, name, Context};

pub(super) fn map(feature: &Value, definition: &Value, ctx: &mut Context) -> Result<Value, String> {
    let selection = definition
        .get("removed_faces")
        .ok_or("its removed faces are not given")?;
    let points = match selection.get("kind").and_then(Value::as_str) {
        Some("historical") => face_profile::interior_points(feature,
            selection.get("value").unwrap_or(&Value::Null), ctx)?,
        found @ Some("native" | "unresolved") => return Err(super::unsupported_selection("face", found)),
        Some("historical_partial") => return Err("some shell input faces are not resolved yet".to_owned()),
        _ => return Err("shell requires faces from its own input topology; final-body faces are not supported yet".to_owned()),
    };
    let thickness = number(definition.get("thickness"))
        .filter(|v| *v > 0.0)
        .ok_or("its shell thickness is not resolved")?;
    // BothSides states the direction itself; the one-sided outward flag is
    // optional in CADIR and must never be defaulted when no mode states it.
    let direction = match definition.get("mode").and_then(Value::as_str) {
        Some("both_sides") => "both",
        None | Some("skin") => match definition.get("outward").and_then(Value::as_bool) {
            Some(true) => "outside",
            Some(false) => "inside",
            None => return Err("its shell direction is not resolved".to_owned()),
        },
        _ => return Err("this shell offset mode is not supported yet".to_owned()),
    };
    if definition
        .get("join")
        .is_some_and(|v| !v.is_null() && v.as_str() != Some("intersection"))
    {
        return Err("this shell corner continuation is not supported yet".to_owned());
    }
    let body = if let Some(selection) = definition.get("bodies").filter(|v| !v.is_null()) {
        let names = super::modify::body_names(feature, selection, ctx)?;
        match names.as_slice() {
            [name] => Some(name.clone()),
            _ => return Err("shelling several bodies at once is not supported yet".to_owned()),
        }
    } else {
        // SolidCraft can choose the unique earlier body. With several it needs an
        // explicit source scope so an overlapping face cannot select another body.
        let names: std::collections::BTreeSet<_> = ctx
            .named_bodies
            .iter()
            .map(|(_, name)| name)
            .chain(ctx.generated_bodies.iter().map(|(_, name)| name))
            .collect();
        match names.into_iter().collect::<Vec<_>>().as_slice() {
            [name] => Some((*name).clone()),
            _ => return Err("its shell target is not a unique earlier named body".to_owned()),
        }
    };
    let id = ctx.id();
    let mut out = json!({"id": id,
        "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("Shell{id}")),
        "type": "shell", "suppressed": false, "faces": points,
        "thickness": format!("{thickness} mm"),
        "direction": direction, "tangent_chain": false});
    if let (Some(body), Some(fields)) = (body, out.as_object_mut()) {
        fields.insert("body".to_owned(), json!(body));
    }
    Ok(out)
}
