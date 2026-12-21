//! Dress-up operands projected onto their own stored input topology.
use super::json::{at_input, kind, payload, state_input_after};
use super::ops::refuse_stated;
use super::parameters::Binder;
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) fn project(
    family: &str,
    op: &Value,
    feature: &str,
    topologies: &[Value],
    binder: &Binder<'_>,
) -> Result<(Value, Vec<String>), String> {
    let faces = match family {
        "shell" => op.get("removed"),
        "draft" => op.pointer("/sets/0/faces"),
        _ => None,
    };
    if faces
        .is_some_and(|faces| faces.pointer("/at/kind").and_then(Value::as_str) == Some("current"))
    {
        return Err(match family {
            "shell" => "shell requires faces from its own input topology",
            _ => "a draft requires faces from its own input topology",
        }
        .into());
    }
    let mut states = topologies
        .iter()
        .filter(|state| state.get("input_of").and_then(Value::as_str) == Some(feature));
    let state = states.next();
    let missing_state = || match family {
        "draft" => "a draft requires faces from its own input topology".to_owned(),
        "shell" => "shell requires faces from its own input topology".to_owned(),
        _ => "its dress-up input state is missing".to_owned(),
    };
    if states.next().is_some() {
        return Err("its historical input topology is ambiguous".into());
    }
    let select = |selection: Option<&Value>| {
        let selection = selection.ok_or("its input faces are not given")?;
        let Some(state) = state else {
            if family == "offset" {
                return Ok(json!({"kind":"unresolved","value":{
                    "operand":"faces", "reason":missing_state(), "source":selection
                }}));
            }
            return Err(missing_state());
        };
        selection_ids(selection, "face", state, feature)
    };
    let row = match family {
        "shell" => {
            refuse_stated(
                op,
                &[
                    "removed",
                    "bodies",
                    "thickness",
                    "faces",
                    "join",
                    "face_meeting",
                    "native_options",
                    "source_settings",
                ],
                &[],
            )?;
            if op
                .get("faces")
                .and_then(Value::as_array)
                .is_some_and(|v| !v.is_empty())
            {
                return Err("variable shell thickness is not supported yet".into());
            }
            if op.get("face_meeting").is_some() {
                return Err("this shell offset mode is not supported yet".into());
            }
            let thickness = op
                .get("thickness")
                .ok_or("its shell thickness is not resolved")?;
            let mut row = match kind(thickness) {
                Some("symmetric") => json!({"removed_faces": select(op.get("removed"))?,
                    "thickness": binder.number(payload(thickness))?,
                    "mode": "both_sides"}),
                Some("one_side") => {
                    let thickness = payload(thickness);
                    let outward = match thickness.get("side").and_then(kind) {
                        Some("inside") => false,
                        Some("outside") => true,
                        _ => return Err("its shell direction is not resolved".into()),
                    };
                    json!({"removed_faces": select(op.get("removed"))?, "thickness": binder.number(thickness.get("value").ok_or("its shell thickness is not resolved")?)?, "outward": outward})
                }
                _ => return Err("this shell offset mode is not supported yet".into()),
            };
            if let Some(join) = op.get("join") {
                if kind(join) != Some("sharp") {
                    return Err("this shell corner continuation is not supported yet".into());
                }
                row.as_object_mut()
                    .ok_or("its shell is malformed")?
                    .insert("join".into(), json!("intersection"));
            }
            if let Some(bodies) = op.get("bodies") {
                row.as_object_mut().ok_or("its shell is malformed")?.insert(
                    "bodies".into(),
                    selection_ids(bodies, "body", state.ok_or_else(missing_state)?, feature)?,
                );
            }
            row
        }
        "offset" => {
            refuse_stated(
                op,
                &["sets", "result", "native_options", "source_settings"],
                &[],
            )?;
            if op.get("result").and_then(kind) != Some("move") {
                return Err("only face offsets are supported by this internal reader yet".into());
            }
            let set = single_set(op)?;
            refuse_stated(set, &["faces", "distance"], &[])?;
            json!({"faces": select(set.get("faces"))?, "motion": {"kind": "offset", "distance": binder.number(set.get("distance").ok_or("the distance its faces move is not resolved")?)?}})
        }
        "draft" => {
            refuse_stated(
                op,
                &[
                    "sets",
                    "pull",
                    "neutral",
                    "native_options",
                    "source_settings",
                ],
                &[],
            )?;
            let set = single_set(op)?;
            refuse_stated(set, &["faces", "angle"], &[])?;
            let angle = set.get("angle").ok_or("its draft angle is not resolved")?;
            if kind(angle) != Some("one") {
                return Err("a two-sided or symmetric draft is not supported yet".into());
            }
            let angle = binder.number(payload(angle))?;
            let neutral = op.get("neutral").ok_or("its neutral plane is not given")?;
            let inputs = neutral
                .get("inputs")
                .and_then(Value::as_array)
                .ok_or("its neutral plane is not given")?;
            let [input] = inputs.as_slice() else {
                return Err("only fixed-plane drafts are supported yet".into());
            };
            let plane = input
                .pointer("/reference/value")
                .filter(|_| {
                    input.pointer("/reference/kind").and_then(Value::as_str) == Some("picks")
                })
                .ok_or("only fixed-plane drafts are supported yet")?;
            // A pull with an independent direction cannot use the mapper's implicit-normal rule.
            let pull = op
                .get("pull")
                .ok_or("its draft direction is not resolved")?;
            if pull
                .get("inputs")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            {
                return Err("a draft with a pull direction of its own is not supported yet".into());
            }
            let plane_row = select(Some(plane))?;
            let faces = plane_row
                .pointer("/value/faces")
                .and_then(Value::as_array)
                .ok_or("its neutral face is not given")?;
            let [face] = faces.as_slice() else {
                return Err(
                    "a neutral plane named by more than one face is not supported yet".into(),
                );
            };
            let geometry = state
                .and_then(|state| state.get("face_geometry"))
                .and_then(Value::as_array)
                .ok_or("its neutral face's side is not stated by its input topology")?;
            let mut matches = geometry.iter().filter(|row| row.get("face") == Some(face));
            let geometry = matches
                .next()
                .ok_or("its neutral face's side is not stated by its input topology")?;
            if matches.next().is_some() {
                return Err("its historical input topology is ambiguous".into());
            }
            match geometry.pointer("/surface/kind").and_then(Value::as_str) {
                Some("plane") => {}
                // A surface the decode does not state says nothing about the face's side.
                None | Some("unknown") => {
                    return Err(
                        "its neutral face's side is not stated by its input topology".into(),
                    )
                }
                Some(_) => {
                    return Err("a neutral face that is not planar is not supported yet".into())
                }
            }
            let mut normal = geometry
                .pointer("/surface/normal")
                .and_then(super::json::vector)
                .ok_or("its draft direction is not resolved")?;
            match geometry.get("reversed").and_then(Value::as_bool) {
                Some(true) => {
                    for component in &mut normal {
                        *component = -*component;
                    }
                }
                Some(false) => {}
                None => {
                    return Err(
                        "its neutral face's side is not stated by its input topology".into(),
                    )
                }
            }
            let direction =
                if let Some(direction) = pull.get("resolved").and_then(super::json::vector) {
                    direction
                } else {
                    // A perpendicular construction on this neutral plane states the
                    // implicit pull even when no cached direction was stored.
                    let inputs = pull
                        .get("inputs")
                        .and_then(Value::as_array)
                        .ok_or("its draft direction is not resolved")?;
                    let [input] = inputs.as_slice() else {
                        return Err("its draft direction is not resolved".into());
                    };
                    if input.pointer("/role/subject").and_then(Value::as_str) != Some("whole")
                        || input.pointer("/role/relation/kind").and_then(Value::as_str)
                            != Some("perpendicular")
                        || input.pointer("/reference/kind").and_then(Value::as_str) != Some("built")
                        || input
                            .pointer("/reference/value/kind")
                            .and_then(Value::as_str)
                            != Some("plane")
                        || input.pointer("/reference/value/inputs") != neutral.get("inputs")
                    {
                        return Err("its draft direction is not resolved".into());
                    }
                    let mut direction = normal;
                    if input.get("reversed").and_then(Value::as_bool) == Some(true) {
                        for component in &mut direction {
                            *component = -*component;
                        }
                    }
                    direction
                };
            let same = normal == direction;
            let opposite = normal.iter().zip(direction.iter()).all(|(a, b)| *a == -*b);
            if !same && !opposite {
                return Err("a draft with a pull direction of its own is not supported yet".into());
            }
            json!({"faces": select(set.get("faces"))?, "angle": angle, "outward": opposite ^ (angle < 0.0), "anchor": {"kind": "neutral_plane", "plane": select(Some(plane))?}})
        }
        _ => return Err(format!("a {family} is not projected yet")),
    };
    Ok((
        json!({"kind": if family == "offset" { "move_face" } else { family }, "value": row}),
        Vec::new(),
    ))
}
fn single_set(op: &Value) -> Result<&Value, String> {
    match op.get("sets").and_then(Value::as_array).map(Vec::as_slice) {
        Some([set]) => Ok(set),
        _ => Err("several dress-up sets are not supported yet".into()),
    }
}

/// Preserve selection order; reject instances, partial rules and picks at another state.
fn selection_ids(
    selection: &Value,
    target_kind: &str,
    topology: &Value,
    feature: &str,
) -> Result<Value, String> {
    super::ops::refuse_stated(selection, &["at", "picks"], &[])?;
    if !selection
        .get("at")
        .is_some_and(|at| at_input(at, state_input_after(topology)))
    {
        return Err(format!(
            "its {target_kind} pick can't be matched to the model before it"
        ));
    }
    let picks = selection
        .get("picks")
        .ok_or("its dress-up picks are missing")?;
    let picks = match kind(picks) {
        Some("named") => payload(picks).as_array(),
        Some("rule") => payload(picks).get("resolved").and_then(Value::as_array),
        _ => None,
    }
    .filter(|p| !p.is_empty() && p.len() <= 10_000)
    .ok_or("its dress-up picks are not completely resolved")?;
    let arena = if target_kind == "face" {
        "faces"
    } else {
        "bodies"
    };
    let members = topology
        .get(arena)
        .and_then(Value::as_array)
        .ok_or("its input topology is missing")?;
    let mut ids = Vec::new();
    let mut seen = BTreeSet::new();
    for pick in picks {
        super::ops::refuse_stated(pick, &["target", "resolved"], &[])?;
        let target = pick.get("target").ok_or("its dress-up target is missing")?;
        let identity = if let Some(resolved) = pick.get("resolved") {
            let [identity] = resolved
                .as_array()
                .map(Vec::as_slice)
                .ok_or("its dress-up identities are malformed")?
            else {
                return Err("its dress-up selection needs one identity per pick".into());
            };
            if !super::body::topology_target(target, target_kind) {
                return Err("its dress-up selection is not a feature result".into());
            }
            identity
        } else {
            target
        };
        let id = payload(identity)
            .as_str()
            .ok_or("its dress-up target has no id")?;
        if kind(identity) != Some(target_kind)
            || !members.iter().any(|member| member.as_str() == Some(id))
            || !seen.insert(id)
        {
            return Err("its dress-up picks are not unique members of its input topology".into());
        }
        ids.push(id);
    }
    if target_kind == "body" {
        Ok(json!({"kind":"bodies","value":ids}))
    } else {
        Ok(
            json!({"kind":"historical","value":{"state":format!("{feature}:design-input"),"faces":ids,"native":"design input faces"}}),
        )
    }
}

#[cfg(test)]
mod tests;

/// Keep the thin-wall payload in design for the writer bridge, while projecting its
/// ordinary extrusion operands through the same reader as a solid extrusion.
pub(super) fn thin_operands(
    op: &Value,
    feature: &str,
    plan: &super::Plan,
    sketches: &super::sketch::Sketches<'_>,
) -> Result<(Value, Option<Value>), String> {
    let mut operands = op.clone();
    let fields = operands
        .as_object_mut()
        .ok_or("its operation is malformed")?;
    let output = fields
        .get_mut("output")
        .and_then(Value::as_object_mut)
        .ok_or("its output is not stated")?;
    output.insert("body".into(), json!({"kind": "solid"}));
    let selection = op.get("profile").ok_or("it states no profile")?;
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
        || selection.get("native").is_some()
    {
        return Err("its profile is read in a state other than its input".into());
    }
    let picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|p| !p.is_empty() && p.len() <= 10_000)
        .ok_or("its profile is not a named pick")?;
    if selection.pointer("/picks/kind").and_then(Value::as_str) != Some("named") {
        return Err("its profile is not a named pick".into());
    }
    if picks
        .iter()
        .all(|p| p.pointer("/target/kind").and_then(Value::as_str) == Some("sketch"))
    {
        return Ok((operands, None));
    }
    let mut ids = Vec::new();
    let mut sketch = None;
    let mut seen = BTreeSet::new();
    for pick in picks {
        refuse_stated(pick, &["target"], &[])?;
        let target = pick.get("target").ok_or("its profile target is missing")?;
        if kind(target) != Some("sketch_entity") {
            return Err("its thin profile is not a sketch curve selection".into());
        }
        let id = payload(target)
            .as_str()
            .ok_or("its profile entity is missing")?;
        let owner = sketches
            .sketch_of(id)
            .ok_or("its profile entity has no sketch")?;
        if sketch.is_some_and(|s| s != owner) || !seen.insert(id) {
            return Err("its thin profile is not unique curves of one sketch".into());
        }
        sketch = Some(owner);
        ids.push(id);
    }
    let sketch = sketch.ok_or("its thin profile selects no curves")?;
    super::ops::carrier(sketch, feature, plan, sketches)?;
    fields.insert("profile".into(), json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"sketch","value":sketch}}]}}));
    Ok((
        operands,
        Some(
            json!({"kind":"planar","value":{"kind":"sketch_entities","value":{"sketch":sketch,"entities":ids}}}),
        ),
    ))
}
