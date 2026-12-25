//! Rigid body motion uses only CADIR's resolved transform and earlier body identities.
//! SolidCraft rotates about the world origin, then translates. Fold an explicit
//! CADIR pivot into the translation as t + p - R p.

use serde_json::{json, Value};

use super::sketch::{cross, dot, number, v3};
use super::{modify, name, Context};

pub(super) fn map(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
    preceding: &[Value],
) -> Result<Value, String> {
    if !crate::VersionGate::MoveBody.supported(ctx.target_version) {
        return Err("body moves require SolidCraft 0.45 or newer; choose a newer target to keep this feature editable".into());
    }
    let copy = match definition.get("copies").and_then(Value::as_u64) {
        None | Some(0) => false,
        Some(1) => true,
        Some(_) => {
            return Err("a move that makes several copies of a body is not supported yet".into())
        }
    };
    let selection = definition
        .get("bodies")
        .ok_or("its moved bodies are not given")?;
    // A native selection names no body. It is the one body the source records as changed,
    // when the recorded body centers then show that body moving by this translation.
    let native = selection.get("kind").and_then(Value::as_str) == Some("native");
    let (bodies, native_slot) = if native {
        let (slot, name) = match modify::native_body(feature, ctx) {
            Ok(found) => found,
            Err(why) => modify::import_native_body(feature, ctx)?.ok_or(why)?,
        };
        (vec![name], Some(slot))
    } else {
        modify::bring_in_other_history_bodies(feature, selection, ctx)?;
        (modify::body_names(feature, selection, ctx)?, None)
    };
    if bodies
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        != bodies.len()
    {
        return Err("it selects one moved body twice".into());
    }
    // An import carrying `_bodies` restates final geometry. Its body is already
    // moved; only a captured historical import (`_step`) supplies an input here.
    if preceding.iter().any(|earlier| {
        earlier.get("_bodies").is_some()
            && earlier
                .get("body_names")
                .and_then(Value::as_array)
                .is_some_and(|names| {
                    names
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|name| bodies.iter().any(|body| body == name))
                })
    }) {
        return Err("its moved body is available only in the final geometry; moving it without a captured pre-move body is not supported yet".into());
    }
    let mut translation = v3(definition.get("translation"))
        .ok_or("its body translation is not resolved; unresolved point-to-point motion is not supported yet")?;
    let mut rotation_fields = None;
    if let Some(rotation) = definition.get("rotation").filter(|v| !v.is_null()) {
        let pivot = v3(rotation.get("origin")).ok_or("its rotation pivot is not resolved")?;
        let axis = v3(rotation.get("direction")).ok_or("its rotation axis is not resolved")?;
        let [x, y, z] = axis;
        let norm = x.hypot(y).hypot(z);
        if !norm.is_finite() || norm == 0.0 {
            return Err("its rotation axis has no finite direction".into());
        }
        let axis = axis.map(|v| v / norm);
        let angle = number(rotation.get("angle")).ok_or("its rotation angle is not resolved")?;
        let (sin, cos) = angle.sin_cos();
        let perpendicular = cross(axis, pivot);
        let parallel = dot(axis, pivot) * (1.0 - cos);
        for (((t, p), k), c) in translation
            .iter_mut()
            .zip(pivot)
            .zip(axis)
            .zip(perpendicular)
        {
            *t += p - (p * cos + c * sin + k * parallel);
        }
        rotation_fields = Some((axis, angle));
    }
    if translation.iter().any(|v| !v.is_finite()) {
        return Err("its body transform exceeds finite coordinates".into());
    }
    if let Some(slot) = native_slot {
        if rotation_fields.is_some() || copy {
            return Err(
                "a rotating or copying move of a native body selection is not supported yet".into(),
            );
        }
        modify::proves_translation(feature, slot, translation, ctx)?;
    }
    let copy_name = if copy {
        Some(copy_name(feature, &bodies, ctx)?)
    } else {
        None
    };
    let id = ctx.id();
    let mut out = json!({
        "id": id, "name": name(feature).map(str::to_owned).unwrap_or_else(|| format!("Move{id}")),
        "type": "move", "suppressed": false, "bodies": bodies,
        "translate": translation.map(|v| format!("{v} mm")), "copy": copy,
    });
    if let (Some((output, copy_name)), Some(fields)) = (copy_name, out.as_object_mut()) {
        // SolidCraft names the copy by the feature's stored name when that name is free.
        fields.insert("body_names".into(), json!([copy_name]));
        if let Some(by) = feature.get("id").and_then(Value::as_str) {
            // A later step may pick the copy as what this one made, by the body's own id.
            ctx.generated_bodies
                .push(((by.to_owned(), output.clone()), copy_name.clone()));
        }
        ctx.named_bodies.push((output, copy_name));
    }
    if let (Some((axis, angle)), Some(fields)) = (rotation_fields, out.as_object_mut()) {
        fields.insert("rotate_axis".into(), json!(axis));
        fields.insert("angle".into(), json!(format!("{angle} rad")));
    }
    Ok(out)
}

/// The recorded shape of a copy made in place, imported where the copy can't be written from
/// its source: the fallback for a pasted body, whose import no longer follows that source.
/// None when the feature is another move, or the source records no new body for it.
pub(super) fn recorded_copy(
    feature: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Option<Value> {
    let in_place = definition.get("copies").and_then(Value::as_u64) == Some(1)
        && v3(definition.get("translation")) == Some([0.0; 3])
        && definition.get("rotation").is_none_or(Value::is_null);
    let by = feature.get("id").and_then(Value::as_str)?;
    let new = in_place.then(|| made(feature, ctx))?;
    let [new] = new.as_slice() else {
        return None;
    };
    if ctx.named_bodies.iter().any(|(id, _)| id == new) {
        return None;
    }
    let recorded = ctx.states()?.recorded(by)?;
    let body = recorded.after.into_iter().find(|body| &body.id == new)?;
    let slot = super::recorded::slot(new)?;
    let label = format!(
        "{} import of body {slot} (recorded shape)",
        name(feature).unwrap_or("Copy")
    );
    let held = body.records.bodies.first();
    let base = held
        .and_then(|body| body.name.as_deref())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("Body")
        .to_owned();
    let mut named = base.clone();
    let mut n = 2;
    while ctx.body_name_taken(&named) {
        named = format!("{base} ({n})");
        n += 1;
    }
    let model = ctx.source?;
    let step =
        super::base::recorded_step("recorded body", &label, model, &body.id, body.records).ok()?;
    ctx.generated_bodies
        .push(((by.to_owned(), new.clone()), named.clone()));
    ctx.named_bodies.push((new.clone(), named.clone()));
    ctx.builds = true;
    let mut import = json!({"id": ctx.id(), "name": label, "type": "import", "suppressed": false,
        "file": format!("{label}.step"), "step": "", "body_names": [named]});
    import
        .as_object_mut()?
        .insert(super::base::STEP.to_owned(), Value::String(step));
    Some(import)
}

/// The copy a move makes of its one selected body: the feature's one output that no earlier
/// feature named, under the source's own name for it when that name is free.
pub(super) fn copy_name(
    feature: &Value,
    bodies: &[String],
    ctx: &Context,
) -> Result<(String, String), String> {
    let [source] = bodies else {
        return Err("copying several bodies in one move is not supported yet: CADIR does not pair each copy with its source".into());
    };
    let outputs = made(feature, ctx);
    let [output] = outputs.as_slice() else {
        return Err("its copied body is not its one output".into());
    };
    if ctx.named_bodies.iter().any(|(id, _)| id == output) {
        return Err("its copied body is not its one output".into());
    }
    let base = ctx
        .row("bodies", output)
        .and_then(|row| row.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(|| source.clone(), str::to_owned);
    let mut name = base.clone();
    let mut n = 2;
    while ctx.body_name_taken(&name) {
        name = format!("{base} ({n})");
        n += 1;
    }
    Ok((output.clone(), name))
}

/// The bodies `feature` made: its outputs, else those the stored states hold after it and not
/// before it. A step that pastes a copy states no output.
fn made(feature: &Value, ctx: &Context) -> Vec<String> {
    let outputs = feature.get("outputs").and_then(Value::as_array);
    let outputs: Vec<String> = outputs
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if !outputs.is_empty() {
        return outputs;
    }
    let id = feature.get("id").and_then(Value::as_str);
    let Some(recorded) = id.and_then(|id| ctx.states()?.recorded(id)) else {
        return outputs;
    };
    let after = recorded.after.iter().map(|body| body.id.as_str());
    appeared(recorded.before.iter().map(|body| body.id.as_str()), after)
}

/// The ids of `after` that `before` lacks.
fn appeared<'i>(
    before: impl Iterator<Item = &'i str>,
    after: impl Iterator<Item = &'i str>,
) -> Vec<String> {
    let before: std::collections::BTreeSet<&str> = before.collect();
    let new = after.filter(|id| !before.contains(id));
    new.map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_names_only_the_selected_earlier_bodies() {
        let model = json!({});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies.extend([
            ("chosen".into(), "Chosen".into()),
            ("other".into(), "Other".into()),
        ]);
        let definition = json!({"bodies": {"kind": "bodies", "value": ["chosen"]},
            "translation": {"x": 3.0, "y": 0.0, "z": 0.0}});
        let moved = map(&json!({}), &definition, &mut ctx, &[]).unwrap();
        assert_eq!(moved["bodies"], json!(["Chosen"]));
        assert_eq!(ctx.named_bodies.len(), 2);
        let final_import =
            json!({"type": "import", "_bodies": ["chosen"], "body_names": ["Chosen"]});
        assert!(map(&json!({}), &definition, &mut ctx, &[final_import])
            .unwrap_err()
            .contains("pre-move body"));
        let captured = json!({"type": "import", "_step": "captured", "body_names": ["Chosen"]});
        assert!(map(&json!({}), &definition, &mut ctx, &[captured]).is_ok());
        let mut duplicated = definition;
        duplicated["bodies"]["value"] = json!(["chosen", "chosen"]);
        assert!(map(&json!({}), &duplicated, &mut ctx, &[])
            .unwrap_err()
            .contains("twice"));
    }

    #[test]
    fn a_pasted_copy_is_what_its_step_made_with_or_without_a_component() {
        for component in [None, Some("part")] {
            let model = json!({});
            let mut ctx = Context::testing(&model);
            ctx.named_bodies.push(("body".into(), "Block".into()));
            let definition = json!({"bodies": {"kind": "bodies", "value": ["body"]},
                "copies": 1, "translation": {"x": 0.0, "y": 0.0, "z": 0.0}});
            let mut feature = json!({"id": "paste", "outputs": ["brep:entity#16"]});
            if let Some(component) = component {
                feature["product_definition"] = json!(component);
            }
            let copied = map(&feature, &definition, &mut ctx, &[]).unwrap();
            assert_eq!(copied["type"], json!("move"));
            assert_eq!(copied["copy"], json!(true));
            assert_eq!(copied["bodies"], json!(["Block"]));
            let key = ("paste".to_owned(), "brep:entity#16".to_owned());
            assert_eq!(ctx.generated_bodies, [(key, "Block (2)".to_owned())]);
        }
    }

    #[test]
    fn a_body_that_appeared_is_one_the_state_before_lacks() {
        let new = appeared(["a", "b"].into_iter(), ["b", "c"].into_iter());
        assert_eq!(new, ["c"]);
    }

    #[test]
    fn a_copying_move_names_its_one_output() {
        let model = json!({});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies.push(("body".into(), "Block".into()));
        let definition = json!({"bodies": {"kind": "bodies", "value": ["body"]},
            "copies": 1, "translation": {"x": 0.0, "y": 0.0, "z": 0.0}});
        let feature = json!({"outputs": ["copy"]});
        let moved = map(&feature, &definition, &mut ctx, &[]).unwrap();
        assert_eq!(moved["copy"], json!(true));
        assert_eq!(moved["bodies"], json!(["Block"]));
        assert_eq!(moved["body_names"], json!(["Block (2)"]));
        assert!(ctx
            .named_bodies
            .contains(&("copy".to_owned(), "Block (2)".to_owned())));
        // The output is the copy only when no earlier feature named it.
        let again = map(&feature, &definition, &mut ctx, &[]).unwrap_err();
        assert!(again.contains("not its one output"), "{again}");
        for (outputs, copies, reason) in [
            (json!([]), 1, "not its one output"),
            (json!(["a", "b"]), 1, "not its one output"),
            (json!(["fresh"]), 2, "several copies"),
        ] {
            let mut definition = definition.clone();
            definition["copies"] = json!(copies);
            let error = map(&json!({"outputs": outputs}), &definition, &mut ctx, &[]).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn unresolved_or_unrepresentable_motion_never_becomes_a_zero_move() {
        let model = json!({});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies.push(("body".into(), "Block".into()));
        let base = json!({"bodies": {"kind": "bodies", "value": ["body"]},
            "translation": {"x": 0.0, "y": 0.0, "z": 0.0}});
        let mut missing = base.clone();
        missing.as_object_mut().unwrap().remove("translation");
        assert!(map(&json!({}), &missing, &mut ctx, &[])
            .unwrap_err()
            .contains("point-to-point"));
        for rotation in [
            json!({"origin": {"x": 0.0, "y": 0.0, "z": 0.0},
                "direction": {"x": 0.0, "y": 0.0, "z": 0.0}, "angle": 1.0}),
            json!({"direction": {"x": 0.0, "y": 0.0, "z": 1.0}, "angle": 1.0}),
            json!({"origin": {"x": f64::MAX, "y": f64::MAX, "z": 0.0},
                "direction": {"x": 0.0, "y": 0.0, "z": 1.0}, "angle": std::f64::consts::PI}),
        ] {
            let mut definition = base.clone();
            definition["rotation"] = rotation;
            assert!(map(&json!({}), &definition, &mut ctx, &[]).is_err());
        }
    }
}
