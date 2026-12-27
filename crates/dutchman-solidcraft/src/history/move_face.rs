//! Planar faces and whole cylinders moved along their normal, as SolidCraft's offset-face feature.
//!
//! CADIR gives the faces as faces of the feature's own input topology, known by the geometry of
//! the edges around them ([`super::face_profile`]). SolidCraft picks a face by a point on it, on
//! the body as it rebuilds it before the feature, so each face is written as a point inside it.
//! Its offset is a distance along the outward normal, which is the motion CADIR calls an offset.
//! For current targets, the unique earlier named body in this part scopes the pick so an
//! overlapping local face in another part cannot capture it. Ambiguous ownership is refused.
//! SolidCraft 0.52 adds translation and rotation of one proven planar or whole cylindrical face.

use std::collections::BTreeSet;

use serde_json::{json, Map, Value};

use super::sketch::{number, unit, v3};
use super::{face_profile, name, Context};

const TRANSLATE_REFUSAL: &str = "translating faces along a direction is not supported yet; only a move along the face normal is";
const ROTATE_REFUSAL: &str = "rotating faces is not supported yet";

pub(super) fn map(feature: &Value, definition: &Value, ctx: &mut Context) -> Result<Value, String> {
    let refusal = match definition.pointer("/motion/kind").and_then(Value::as_str) {
        Some("translate") => Some(TRANSLATE_REFUSAL),
        Some("rotate") => Some(ROTATE_REFUSAL),
        _ => None,
    };
    if refusal.is_none() {
        if let Some(parts) = by_body(definition, ctx) {
            return each_body(feature, &parts, ctx);
        }
    }
    map_motion(feature, definition, ctx).map_err(|reason| refusal.map_or(reason, str::to_owned))
}

/// `definition` once for each body that owns some of its faces, with those faces alone. `None`
/// where one body owns them all or the input state does not give each face one owner.
fn by_body(definition: &Value, ctx: &Context) -> Option<Vec<Value>> {
    let selection = definition.pointer("/faces/value")?;
    let faces = selection.get("faces")?.as_array()?;
    let owners = ctx
        .row(
            "feature_input_topologies",
            selection.get("state")?.as_str()?,
        )?
        .get("face_owners")?
        .as_array()?;
    let mut groups: Vec<(&Value, Vec<&Value>)> = Vec::new();
    for face in faces {
        let mut rows = owners.iter().filter(|row| row.get("face") == Some(face));
        let body = rows.next()?.get("body")?;
        if rows.next().is_some() {
            return None;
        }
        match groups.iter_mut().find(|(known, _)| *known == body) {
            Some((_, group)) => group.push(face),
            None => groups.push((body, vec![face])),
        }
    }
    if groups.len() < 2 || !crate::VersionGate::ScopedBodies.supported(ctx.target_version) {
        return None;
    }
    groups
        .into_iter()
        .map(|(_, group)| {
            let mut part = definition.clone();
            *part.pointer_mut("/faces/value/faces")? = json!(group);
            Some(part)
        })
        .collect()
}

/// SolidCraft offsets the faces of one body at a time, so an offset over several bodies is one
/// feature for each. They touch different bodies, so their order does not matter.
fn each_body(feature: &Value, parts: &[Value], ctx: &mut Context) -> Result<Value, String> {
    let mut mapped = parts
        .iter()
        .map(|part| map_motion(feature, part, ctx))
        .collect::<Result<Vec<_>, _>>()?;
    let last = mapped.pop().ok_or("its face selection is empty")?;
    ctx.extra.extend(mapped);
    Ok(last)
}

fn map_motion(feature: &Value, definition: &Value, ctx: &mut Context) -> Result<Value, String> {
    let motion = definition
        .get("motion")
        .ok_or("the motion of its faces is not given")?;
    let kind = motion.get("kind").and_then(Value::as_str);
    let affine = matches!(kind, Some("translate" | "rotate"))
        && crate::VersionGate::TransformFace.supported(ctx.target_version);
    let distance = match motion.get("kind").and_then(Value::as_str) {
        Some("offset") => {
            number(motion.get("distance")).ok_or("the distance its faces move is not resolved")?
        }
        Some("translate" | "rotate") if affine => 0.0,
        Some("translate") => return Err(TRANSLATE_REFUSAL.to_owned()),
        Some("rotate") => return Err(ROTATE_REFUSAL.to_owned()),
        _ => return Err("the motion of its faces is not resolved".to_owned()),
    };
    let selection = definition.get("faces").ok_or("its faces are not given")?;
    let owner = if ctx.target_version >= crate::SolidCraftVersion::V0_45_0 {
        owner_body(feature, selection, ctx)?
    } else {
        None
    };
    let points = match selection.get("kind").and_then(Value::as_str) {
        Some("historical") if affine => {
            let value = selection.get("value").unwrap_or(&Value::Null);
            face_profile::transform_points(feature, value, ctx)?
        }
        Some("historical") => {
            let value = selection.get("value").unwrap_or(&Value::Null);
            // A whole cylinder (a hole wall or a boss) moves along its normals as a change of
            // its radius; any other curved face, or part of a cylinder, stays refused.
            match face_profile::planar_points(feature, value, ctx) {
                Ok(points) => points,
                Err(refused) if crate::VersionGate::TransformFace.supported(ctx.target_version) => {
                    face_profile::transform_points(feature, value, ctx).map_err(|_| refused)?
                }
                Err(refused) => return Err(refused),
            }
        }
        found @ Some("native" | "unresolved") => {
            return Err(super::unsupported_selection("face", found))
        }
        Some("historical_partial") => {
            return Err("some of its faces are not resolved in its input topology".to_owned())
        }
        _ => return Err("moved faces must come from the feature's own input topology".to_owned()),
    };
    // A part's local coordinates can overlap another part evaluated earlier. Scope
    // the pick to its live historical body, never to a body inferred from the point
    // or the feature's final output. Older targets retain their existing encoding.
    let body = if ctx.target_version >= crate::SolidCraftVersion::V0_45_0 {
        if owner.is_some() {
            owner
        } else {
            // Import and historical source IDs can name the same live written body.
            // Keep those aliases for identity resolution, but count each body once.
            let live: BTreeSet<_> = ctx
                .named_bodies
                .iter()
                .map(|(_, name)| name)
                .chain(ctx.generated_bodies.iter().map(|(_, name)| name))
                .collect();
            let mut live = live.into_iter();
            match (live.next(), live.next()) {
            (Some(name), None) => Some(name.clone()),
            _ => return Err("its offset face target is not a unique earlier named body; selecting among several input bodies is not supported yet".to_owned()),
        }
        }
    } else {
        None
    };
    if affine {
        let [point] = points.as_slice() else {
            return Err("transforming several faces is not supported yet".into());
        };
        let mut fields = Map::new();
        fields.insert("translate".into(), json!(["0 mm", "0 mm", "0 mm"]));
        fields.insert("rotate_axis".into(), json!([0.0, 0.0, 1.0]));
        fields.insert("origin".into(), json!([0.0, 0.0, 0.0]));
        fields.insert("angle".into(), json!("0 rad"));
        if kind == Some("translate") {
            let direction = v3(motion.get("direction"))
                .and_then(unit)
                .ok_or("the direction its faces move is not resolved")?;
            let distance = number(motion.get("distance"))
                .ok_or("the distance its faces move is not resolved")?;
            let translate = direction.map(|v| v * distance);
            if translate.iter().any(|v| !v.is_finite()) {
                return Err("its face translation exceeds finite coordinates".into());
            }
            fields.insert(
                "translate".into(),
                json!(translate.map(|v| format!("{v} mm"))),
            );
        } else {
            let axis = v3(motion.get("axis_dir"))
                .and_then(unit)
                .ok_or("its rotation axis is not resolved")?;
            let origin =
                v3(motion.get("axis_origin")).ok_or("its rotation pivot is not resolved")?;
            let angle = number(motion.get("angle")).ok_or("its rotation angle is not resolved")?;
            fields.insert("rotate_axis".into(), json!(axis));
            fields.insert("origin".into(), json!(origin));
            fields.insert("angle".into(), json!(format!("{angle} rad")));
        }
        face_profile::transform_proof(
            feature,
            selection.get("value").unwrap_or(&Value::Null),
            ctx,
            if kind == Some("rotate") {
                ROTATE_REFUSAL
            } else {
                TRANSLATE_REFUSAL
            },
        )?;
        let id = ctx.id();
        fields.insert("id".into(), json!(id));
        fields.insert("type".into(), json!("transform_face"));
        fields.insert(
            "name".into(),
            json!(name(feature)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("MoveFace{id}"))),
        );
        fields.insert("suppressed".into(), json!(false));
        fields.insert("face".into(), json!(point));
        fields.insert("body".into(), json!(body));
        return Ok(Value::Object(fields));
    }
    let id = ctx.id();
    let mut out = Map::new();
    out.insert("type".to_owned(), json!("offset_face"));
    out.insert("suppressed".to_owned(), json!(false));
    out.insert("faces".to_owned(), json!(points));
    if let Some(body) = body {
        out.insert("body".to_owned(), json!(body));
    }
    out.insert("distance".to_owned(), json!(format!("{distance} mm")));
    out.insert("id".to_owned(), json!(id));
    out.insert(
        "name".to_owned(),
        json!(name(feature)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("MoveFace{id}"))),
    );
    Ok(Value::Object(out))
}

/// The written body that owns every selected face, when the input state holds several bodies,
/// or one body that owns them all and is named. `None` otherwise for a state of one body or
/// none. The state's `face_owners` bind each face to one body;
/// faces of two bodies, an unowned face, or a body that is not one named earlier refuse.
pub(super) fn owner_body(
    feature: &Value,
    selection: &Value,
    ctx: &mut Context,
) -> Result<Option<String>, String> {
    let Some(state) = selection
        .pointer("/value/state")
        .and_then(Value::as_str)
        .and_then(|state| ctx.row("feature_input_topologies", state))
    else {
        return Ok(None);
    };
    let held = state
        .get("bodies")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if let [body] = held {
        // The history may hold bodies the source no longer has here, so the only body the
        // input state holds is still worth naming.
        return Ok(sole_owner(feature, selection, state, body, ctx));
    }
    if held.is_empty() {
        return Ok(None);
    }
    let faces = selection
        .pointer("/value/faces")
        .and_then(Value::as_array)
        .filter(|faces| !faces.is_empty())
        .ok_or("its face selection is empty")?;
    let owners = state
        .get("face_owners")
        .and_then(Value::as_array)
        .filter(|owners| !owners.is_empty())
        .ok_or("its offset face input topology holds several bodies without face ownership; this is not supported yet")?;
    let mut owner: Option<&Value> = None;
    for face in faces {
        let mut found = owners
            .iter()
            .filter(|row| row.get("face") == Some(face))
            .filter_map(|row| row.get("body"));
        let (Some(body), None) = (found.next(), found.next()) else {
            return Err("one of its faces has no single owner body in its input topology; this is not supported yet".to_owned());
        };
        if owner.is_some_and(|known| known != body) {
            return Err("its faces belong to several bodies; moving faces of several bodies is not supported yet".to_owned());
        }
        owner = Some(body);
    }
    let owner = owner.ok_or("its face selection is empty")?;
    // A body an earlier feature named by this very id is here already, whatever the slots that
    // feature affected say: importing its recorded shape would hold it twice.
    let mut known = ctx
        .named_bodies
        .iter()
        .filter(|(id, _)| owner.as_str() == Some(id) && held.contains(owner));
    if let (Some((id, name)), None) = (known.next(), known.next()) {
        if ctx.body_name_shared(id, name) {
            return Err("its body name is not unique".to_owned());
        }
        return Ok(Some(name.clone()));
    }
    let chosen = json!({"value": {"bodies": [owner]}});
    const NOT_NAMED: &str =
        "its faces' owner body is not one body an earlier feature named; this is not supported yet";
    let names = match super::modify::slot_bodies(feature, held, &chosen, ctx) {
        Some(names) => names,
        None => {
            // A body of another component's history, which no feature here made: the source
            // records it as the body this feature works on, and it comes in as an import.
            let slot = owner
                .as_str()
                .and_then(super::recorded::slot)
                .filter(|slot| !super::modify::slot_claimed(feature, *slot, ctx));
            let imported = match slot {
                Some(slot) => super::base::import_recorded_slot(feature, slot, ctx)?,
                None => None,
            };
            return imported.map(Some).ok_or_else(|| NOT_NAMED.to_owned());
        }
    };
    match names.as_slice() {
        [(_, name)] => Ok(Some(name.clone())),
        _ => Err(NOT_NAMED.to_owned()),
    }
}

/// The name of `body`, the only one `state` holds, when it owns every selected face.
fn sole_owner(
    feature: &Value,
    selection: &Value,
    state: &Value,
    body: &Value,
    ctx: &Context,
) -> Option<String> {
    let faces = selection.pointer("/value/faces")?.as_array()?;
    let owners = state.get("face_owners")?.as_array()?;
    let owned = !faces.is_empty()
        && faces.iter().all(|face| {
            let mut found = owners.iter().filter(|row| row.get("face") == Some(face));
            matches!((found.next(), found.next()), (Some(row), None) if row.get("body") == Some(body))
        });
    if !owned {
        return None;
    }
    let mut known = ctx
        .named_bodies
        .iter()
        .filter(|(id, _)| body.as_str() == Some(id));
    if let (Some((id, name)), None) = (known.next(), known.next()) {
        return (!ctx.body_name_shared(id, name)).then(|| name.clone());
    }
    let chosen = json!({"value": {"bodies": [body]}});
    match super::modify::slot_bodies(feature, std::slice::from_ref(body), &chosen, ctx)?.as_slice() {
        [(_, name)] => Some(name.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_of_several_bodies_are_offset_one_body_at_a_time() {
        let model = json!({"model": {"feature_input_topologies": [{"id": "state", "face_owners": [
            {"face": "a", "body": "1"}, {"face": "b", "body": "2"}, {"face": "c", "body": "1"}]}]}});
        let ctx = Context::testing(&model["model"]);
        let faces = |faces: Value| {
            let definition = json!({"motion": {"kind": "offset", "distance": 2.0},
                "faces": {"kind": "historical", "value": {"state": "state", "faces": faces}}});
            let parts = by_body(&definition, &ctx)?;
            assert!(parts
                .iter()
                .all(|part| part["motion"] == definition["motion"]));
            Some(
                parts
                    .iter()
                    .map(|part| part["faces"]["value"]["faces"].clone())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            faces(json!(["a", "b", "c"])),
            Some(vec![json!(["a", "c"]), json!(["b"])])
        );
        assert_eq!(faces(json!(["a", "c"])), None);
        assert_eq!(faces(json!(["a", "unowned"])), None);
    }

    #[test]
    fn unresolved_face_transforms_keep_their_original_refusal() {
        let model = json!({});
        for (motion, expected) in [
            (json!({"kind": "rotate", "axis_origin": {"x":0.0,"y":0.0,"z":0.0},
                "axis_dir": {"x":0.0,"y":0.0,"z":1.0}, "angle":0.1}),
                "rotating faces is not supported yet"),
            (json!({"kind": "translate", "direction": {"x":1.0,"y":0.0,"z":0.0}, "distance":2.0}),
                "translating faces along a direction is not supported yet; only a move along the face normal is"),
        ] {
            let mut ctx = Context::testing(&model);
            ctx.target_version = crate::SolidCraftVersion::V0_52_0;
            let definition = json!({"motion": motion, "faces": {"kind": "native", "value": "synthetic"}});
            assert_eq!(map(&json!({}), &definition, &mut ctx), Err(expected.to_owned()));
        }
    }

    #[test]
    fn a_face_of_a_body_named_by_its_own_id_needs_no_import() {
        let model = json!({"feature_input_topologies": [{"id": "input",
            "bodies": ["test:brep:entity#1", "test:brep:entity#2"],
            "face_owners": [{"face": "f1", "body": "test:brep:entity#1"},
                {"face": "f2", "body": "test:brep:entity#2"}]}]});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies = vec![
            ("test:brep:entity#1".to_owned(), "Lid".to_owned()),
            ("test:brep:entity#2".to_owned(), "Base".to_owned()),
        ];
        // No feature says which slots it affected, so only the id tells the body.
        let feature = json!({"id": "delete", "ordinal": 5});
        let pick = |face: &str| json!({"value": {"state": "input", "faces": [face]}});
        for (face, name) in [("f1", "Lid"), ("f2", "Base")] {
            let owner = owner_body(&feature, &pick(face), &mut ctx).unwrap();
            assert_eq!(owner.as_deref(), Some(name));
        }
        assert!(ctx.imported_slots.is_empty());
        // One no feature named is still not guessed.
        ctx.named_bodies.pop();
        assert!(owner_body(&feature, &pick("f2"), &mut ctx).is_err());
    }

    #[test]
    fn the_only_body_of_the_input_state_is_the_target_among_several_live_names() {
        let model = json!({"feature_input_topologies": [{"id": "input",
            "bodies": ["test:brep:entity#2"],
            "face_owners": [{"face": "f", "body": "test:brep:entity#2"}]}]});
        let mut ctx = Context::testing(&model);
        ctx.target_version = crate::SolidCraftVersion::V0_52_0;
        // "Lid" is still a body of the history, though the source has it elsewhere by now.
        ctx.named_bodies = vec![
            ("test:brep:entity#1".to_owned(), "Lid".to_owned()),
            ("test:brep:entity#2".to_owned(), "Base".to_owned()),
        ];
        let feature = json!({"id": "offset", "ordinal": 5});
        let pick = |face: &str| json!({"value": {"state": "input", "faces": [face]}});
        let owner = owner_body(&feature, &pick("f"), &mut ctx).unwrap();
        assert_eq!(owner.as_deref(), Some("Base"));
        // A face the state gives no owner is left to the caller, as before.
        assert_eq!(owner_body(&feature, &pick("g"), &mut ctx), Ok(None));
    }

    #[test]
    fn affine_face_moves_are_never_written_as_normal_offsets() {
        // A raw matrix has no decoded motion or pivot. Do not infer a normal
        // offset or decompose the matrix here, even on a target with Transform Face.
        // A body Move would move unrelated faces too.
        for transform in [
            json!([
                [1.0, 2e-31, 0.0, -7.0],
                [-2e-31, 1.0, 0.0, 3.0],
                [0.0, 0.0, 1.0, 0.0]
            ]),
            json!([
                [0.0, -1.0, 0.0, -7.0],
                [1.0, 0.0, 0.0, 3.0],
                [0.0, 0.0, 1.0, 0.0]
            ]),
        ] {
            let model = json!({});
            let mut ctx = Context::testing(&model);
            let definition = json!({"motion": {"kind": "transform", "transform": transform}});
            assert_eq!(
                map(&json!({}), &definition, &mut ctx),
                Err("the motion of its faces is not resolved".to_owned())
            );
        }
    }
}
