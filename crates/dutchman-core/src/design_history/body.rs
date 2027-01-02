//! Design body and face operands adapted to the history mapper rows.
use super::json::{kind, number, payload, text, vector, xyz};
use super::{parameters::Binder, sketch::Sketches, Plan};
use serde_json::{json, Value};
use std::collections::BTreeSet;
type Projection = Result<(Value, Vec<String>), String>;

pub(super) fn project(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    _binder: &Binder<'_>,
) -> Projection {
    let label = kind(operation).ok_or("its body operation is missing")?;
    let value = payload(operation);
    let mut dependencies = Vec::new();
    let row = match label {
        "combine" | "split" => {
            let normalized = normalize(operation)?;
            let label = kind(&normalized).ok_or("its split kind is missing")?;
            let mut row = payload(&normalized).clone();
            if label == "combine" {
                let (target, target_dependencies) =
                    combine_selection(row.pointer("/operands/target"), feature, plan)?;
                let (tools, tool_dependencies) =
                    combine_selection(row.pointer("/operands/tools"), feature, plan)?;
                dependencies.extend(target_dependencies);
                dependencies.extend(tool_dependencies);
                if let Some(fields) = row.as_object_mut() {
                    fields.insert("operands".into(), json!({"target":target,"tools":tools}));
                }
            } else {
                // Splitting input faces only partitions them, so a selection the mapper
                // cannot use is handed on: the mapper leaves the step out with its reason.
                let targets = if label == "split_face" {
                    historical_split(row.get("targets"), feature, plan)
                        .unwrap_or_else(|_| json!({"kind":"unresolved"}))
                } else if row
                    .pointer("/targets/picks/value")
                    .and_then(Value::as_array)
                    .is_some_and(|picks| {
                        matches!(picks.as_slice(), [pick]
                        if kind(pick.get("target").unwrap_or(&Value::Null)) == Some("native")
                            && pick.get("resolved").is_none())
                    })
                {
                    // Keep the unresolved target for the mapper's unique consumed
                    // body proof. It must not be guessed from the final geometry.
                    json!({"kind":"native"})
                } else {
                    let bodies = split_targets(row.get("targets"))?;
                    if let Some(state) = plan.input_topologies.iter().find(|state| {
                        state.get("input_of").and_then(Value::as_str) == Some(feature)
                            && bodies.iter().all(|id| {
                                state
                                    .get("bodies")
                                    .and_then(Value::as_array)
                                    .is_some_and(|held| held.iter().any(|v| v.as_str() == Some(id)))
                            })
                    }) {
                        json!({"kind":"historical","value":{"state":state.get("id"),"bodies":bodies}})
                    } else {
                        json!({"kind":"bodies","value":bodies})
                    }
                };
                let tool = row
                    .get("tool")
                    .ok_or("its splitting tool is not resolved")?;
                let tool = match kind(tool) {
                    Some("plane") => match tool.pointer("/value/plane") {
                        Some(Value::String(id)) => {
                            let datum = plan
                                .features
                                .get(id)
                                .ok_or("its splitting datum is missing")?;
                            if datum
                                .pointer("/definition/operation/kind")
                                .and_then(Value::as_str)
                                != Some("datum")
                            {
                                return Err("its splitting feature is not a datum plane".into());
                            }
                            tool.clone()
                        }
                        Some(plane) => {
                            let placed = || "its splitting plane is not placed";
                            let origin = vector(plane.get("origin").ok_or_else(placed)?)
                                .ok_or_else(placed)?;
                            let normal = vector(plane.get("normal").ok_or_else(placed)?)
                                .filter(|normal| normal.iter().any(|n| *n != 0.0))
                                .ok_or_else(placed)?;
                            json!({"kind":"plane","value":{"plane":
                                {"origin":xyz(origin),"normal":xyz(normal)}}})
                        }
                        None => return Err("its splitting datum identity is missing".into()),
                    },
                    Some("body") => {
                        json!({"kind":"body","value":{"kind":"bodies","value":selection(Some(payload(tool)))?}})
                    }
                    Some("faces") if label == "split_face" => {
                        match historical(Some(payload(tool)), feature, plan) {
                            Ok(faces) => json!({"kind":"faces","value":faces}),
                            Err(reason) if reason == "its input topology is missing" => {
                                json!({"kind":"faces","value":{"kind":"unresolved"}})
                            }
                            Err(_) => {
                                json!({"kind":"faces","value":{"kind":"historical_partial"}})
                            }
                        }
                    }
                    Some("faces")
                        if tool.pointer("/value/at/kind").and_then(Value::as_str)
                            == Some("current") =>
                    {
                        return Err(
                            "a splitting face selection in this form is not supported yet".into(),
                        );
                    }
                    Some("faces") => {
                        match historical(Some(payload(tool)), feature, plan) {
                            Ok(faces) => json!({"kind":"faces","value":faces}),
                            // Only the witness plane is known: cut where the source recorded it.
                            Err(reason) => match witness_plane(payload(tool)) {
                                Some(plane) => plane,
                                None if reason == "its input topology is missing" => return Err(
                                    "a splitting face selection in this form is not supported yet"
                                        .into(),
                                ),
                                None => return Err(reason),
                            },
                        }
                    }
                    Some("sketch") if label == "split_face" => {
                        json!({"kind":"path","value":tool})
                    }
                    Some("path") => {
                        let selection = payload(tool);
                        let picks = selection
                            .pointer("/picks/value")
                            .and_then(Value::as_array)
                            .filter(|picks| {
                                picks.len() <= 1000
                                    && selection.pointer("/at/kind").and_then(Value::as_str)
                                        == Some("input")
                                    && selection.pointer("/picks/kind").and_then(Value::as_str)
                                        == Some("named")
                            });
                        let path = picks.and_then(|picks| picks.first()).and_then(|pick| {
                            let target = pick.get("target")?;
                            match kind(target)? {
                                "sketch_entity" => {
                                    let sketch = sketches.sketch_of(payload(target).as_str()?)?;
                                    let curves: Option<Vec<_>> = picks?.iter().map(|pick| {
                                        let target = pick.get("target")?;
                                        let id = payload(target).as_str()?;
                                        (kind(target) == Some("sketch_entity")
                                            && pick.as_object().is_some_and(|fields| fields.keys().all(|key| matches!(key.as_str(), "target" | "native")))).then_some(id)
                                    }).collect();
                                    Some(json!({"kind":"sketch_curves","value":{"sketch":sketch,"curves":curves?}}))
                                }
                                "native" => Some(json!({"kind":"native"})),
                                _ => None,
                            }
                        }).unwrap_or_else(|| json!({"kind":"unresolved"}));
                        json!({"kind":"path","value":path})
                    }
                    Some("sketch") => {
                        let sketch = payload(tool)
                            .as_str()
                            .ok_or("its splitting sketch is not resolved")?;
                        let carrier = super::ops::carrier(sketch, feature, plan, sketches)?;
                        return Ok((
                            json!({"kind":label,"value":{"targets":targets,"tool":tool,"method":row.get("method")}}),
                            vec![carrier.to_owned()],
                        ));
                    }
                    _ if label == "split_face" => json!({"kind":"unresolved"}),
                    _ => return Err("its splitting tool is not resolved".into()),
                };
                if let Some(fields) = row.as_object_mut() {
                    fields.insert("targets".into(), targets);
                    fields.insert("tool".into(), tool);
                }
            }
            json!({"kind":label,"value":row})
        }
        "transform_bodies" => {
            super::ops::refuse_stated(
                value,
                &[
                    "bodies",
                    "transformation",
                    "mode",
                    "native_options",
                    "source_settings",
                ],
                &[],
            )?;
            let bodies = moved_bodies(value.get("bodies"))?;
            let mode = value
                .get("mode")
                .ok_or("its move or copy mode is not resolved")?;
            let copies = match kind(mode) {
                Some("move") => 0.0,
                Some("copy") => {
                    if number(
                        mode.get("divisions")
                            .ok_or("its copy divisions are not resolved")?,
                    )? != 1.0
                    {
                        return Err("divided body copies are not supported yet".into());
                    }
                    let n = number(mode.get("count").ok_or("its copy count is not resolved")?)?;
                    if n.fract() != 0.0 || !(1.0..=100_000.0).contains(&n) {
                        return Err("its copy count is not supported yet".into());
                    }
                    n
                }
                _ => return Err("its move or copy mode is not resolved".into()),
            };
            let (translation, rotation) = motion(
                value
                    .get("transformation")
                    .ok_or("its body transform is absent")?,
            )?;
            let mut selection = json!({"kind":"bodies","value":bodies});
            // A sole captured input can carry a local identity distinct from its
            // producer's result. Keep that state binding for the body mapper.
            if let Some(state) = plan.input_topologies.iter().find(|state| {
                text(state, "input_of") == Some(feature)
                    && state
                        .get("bodies")
                        .and_then(Value::as_array)
                        .is_some_and(|held| {
                            held.len() == 1
                                && bodies.len() == 1
                                && held.first().and_then(Value::as_str)
                                    == bodies.first().map(String::as_str)
                        })
            }) {
                selection =
                    json!({"kind":"historical","value":{"state":state.get("id"),"bodies":bodies}});
            }
            let mut row =
                json!({"bodies":selection,"copies":copies as u64,"translation":xyz(translation)});
            if let (Some(rotation), Some(fields)) = (rotation, row.as_object_mut()) {
                fields.insert("rotation".into(), rotation);
            }
            json!({"kind":"move_body","value":row})
        }
        // A copy of whole bodies that stays where they are.
        "extract" => {
            super::ops::refuse_stated(
                value,
                &["source", "native_options", "source_settings"],
                &[],
            )?;
            let bodies = moved_bodies(value.get("source"))
                .map_err(|why| why.replacen("moved", "copied", 1))?;
            json!({"kind":"move_body","value":{"bodies":{"kind":"bodies","value":bodies},
                "copies":1,"translation":xyz([0.0; 3])}})
        }
        "move_faces" => {
            super::ops::refuse_stated(
                value,
                &[
                    "faces",
                    "transformation",
                    "native_options",
                    "source_settings",
                ],
                &[],
            )?;
            let (translation, rotation) = motion(
                value
                    .get("transformation")
                    .ok_or("the motion of its faces is not given")?,
            )?;
            let motion = if let Some(rotation) = rotation {
                if translation.iter().any(|n| *n != 0.0) {
                    return Err("the motion of its faces is not resolved".into());
                }
                json!({"kind":"rotate","axis_origin":rotation.get("origin"),"axis_dir":rotation.get("direction"),"angle":rotation.get("angle")})
            } else {
                let [x, y, z] = translation;
                let distance = x.hypot(y).hypot(z);
                if distance == 0.0 {
                    return Err("the motion of its faces is not resolved".into());
                }
                json!({"kind":"translate","direction":xyz(translation.map(|n| n / distance)),"distance":distance})
            };
            json!({"kind":"move_face","value":{"faces":historical(value.get("faces"), feature, plan)?,"motion":motion}})
        }
        "delete_faces" => {
            super::ops::refuse_stated(
                value,
                &["faces", "heal", "native_options", "source_settings"],
                &[],
            )?;
            let heal = match value.get("heal").and_then(kind) {
                Some("open") => false,
                Some("extend") => true,
                _ => return Err("whether it heals the gap is not given".into()),
            };
            let faces = match historical(value.get("faces"), feature, plan) {
                Err(_)
                    if plan.recorded_deletes.contains(feature) && unpicked(value.get("faces")) =>
                {
                    json!({"kind":"recorded","value":{}})
                }
                read => read?,
            };
            json!({"kind":"delete_face","value":{"faces":faces,"heal":heal}})
        }
        "delete_bodies" => {
            super::ops::refuse_stated(
                value,
                &["bodies", "retain", "native_options", "source_settings"],
                &[],
            )?;
            let mode = text(value, "retain")
                .filter(|mode| matches!(*mode, "delete_selected" | "keep_selected"))
                .ok_or("which bodies it removes is not given")?;
            let mut picks = value
                .get("bodies")
                .cloned()
                .ok_or("its removed bodies are not given")?;
            // A body picked in an earlier state is removed whole as it stands now: its identity,
            // which has to be among the input bodies, says which one it is.
            if let Some(at) = picks.get_mut("at").filter(|at| kind(at) == Some("pinned")) {
                *at = json!({"kind":"input"});
            }
            let bodies = input_bodies(&picks, feature, plan)?;
            let state = plan
                .input_topologies
                .iter()
                .find(|state| text(state, "input_of") == Some(feature))
                .ok_or("its input topology is missing")?;
            json!({"kind":"delete_body","value":{"mode":mode,"bodies":
                {"kind":"historical","value":{"state":state.get("id"),"bodies":bodies}}}})
        }
        "replace_faces" => {
            super::ops::refuse_stated(
                value,
                &["faces", "replacement", "native_options", "source_settings"],
                &[],
            )?;
            json!({"kind":"replace_face","value":{
                "faces":historical(value.get("faces"), feature, plan)?,
                "replacement":historical(value.get("replacement"), feature, plan)?}})
        }
        _ => return Err(format!("a {label} is not projected yet")),
    };
    dependencies.sort();
    dependencies.dedup();
    Ok((row, dependencies))
}
/// The plane a splitting tool states only as a witness: one native pick whose surface is a
/// plane, naming no face. `None` for any other selection.
fn witness_plane(selection: &Value) -> Option<Value> {
    super::ops::refuse_stated(selection, &["at", "picks"], &[]).ok()?;
    if selection.pointer("/at/kind")?.as_str()? != "input"
        || selection.pointer("/picks/kind")?.as_str()? != "named"
    {
        return None;
    }
    let [pick] = selection.pointer("/picks/value")?.as_array()?.as_slice() else {
        return None;
    };
    super::ops::refuse_stated(pick, &["target", "native", "witness"], &[]).ok()?;
    if kind(pick.get("target")?) != Some("native") || pick.get("resolved").is_some() {
        return None;
    }
    let witness = pick.get("witness")?;
    super::ops::refuse_stated(witness, &["surface"], &[]).ok()?;
    let surface = witness
        .get("surface")
        .filter(|surface| kind(surface) == Some("plane"))?;
    let origin = vector(surface.get("origin")?)?;
    let normal = vector(surface.get("normal")?)?;
    if normal == [0.0; 3] || !origin.iter().chain(&normal).all(|n| n.is_finite()) {
        return None;
    }
    Some(json!({"kind":"plane","value":{"plane":{"origin":xyz(origin),"normal":xyz(normal)}}}))
}

/// Whether the selection names faces of its input state, none of which the source resolved.
fn unpicked(selection: Option<&Value>) -> bool {
    selection.is_some_and(|value| {
        value.get("at") == Some(&json!({"kind":"input"}))
            && value
                .pointer("/picks/value")
                .and_then(Value::as_array)
                .is_some_and(|picks| {
                    !picks.is_empty()
                        && picks.iter().all(|pick| {
                            pick.pointer("/target/kind").and_then(Value::as_str) == Some("native")
                                && pick.get("resolved").is_none()
                                && pick.get("resolution").is_none()
                        })
                })
    })
}

pub(super) fn historical(
    selection: Option<&Value>,
    feature: &str,
    plan: &Plan,
) -> Result<Value, String> {
    historical_selection(selection, feature, plan, false)
}
/// A split works on every face its picks resolve to, so its targets may name several, and a
/// pick's native name beside its resolved face is only provenance.
fn historical_split(
    selection: Option<&Value>,
    feature: &str,
    plan: &Plan,
) -> Result<Value, String> {
    historical_selection(selection, feature, plan, true)
}
fn historical_selection(
    selection: Option<&Value>,
    feature: &str,
    plan: &Plan,
    split: bool,
) -> Result<Value, String> {
    let mut states = plan
        .input_topologies
        .iter()
        .filter(|s| text(s, "input_of") == Some(feature));
    let state = states.next().ok_or("its input topology is missing")?;
    if states.next().is_some() {
        return Err("its input topology is ambiguous".into());
    }
    let faces = named_with_resolved_native(
        selection,
        "face",
        split,
        super::json::state_input_after(state),
        split,
    )?;
    let held = state
        .get("faces")
        .and_then(Value::as_array)
        .ok_or("its input faces are missing")?;
    if faces
        .iter()
        .any(|id| !held.iter().any(|v| v.as_str() == Some(id)))
    {
        return Err("some of its faces are not resolved in its input topology".into());
    }
    Ok(
        json!({"kind":"historical","value":{"state":state.get("id"),"faces":faces,"native":"design input faces"}}),
    )
}
fn moved_bodies(value: Option<&Value>) -> Result<Vec<String>, String> {
    let value = value.ok_or("its moved bodies are not given")?;
    if value.pointer("/at/kind").and_then(Value::as_str) != Some("input")
        || value.get("native").is_some()
    {
        return Err("its moved bodies are not selected at input".into());
    }
    let picks = value
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|v| !v.is_empty() && v.len() <= 10_000)
        .ok_or("its moved bodies are not given")?;
    let mut bodies = Vec::new();
    for pick in picks {
        if pick.pointer("/target/kind").and_then(Value::as_str) == Some("native") {
            return Err("a native body reference is not supported yet".into());
        }
        if pick.get("context").is_some()
            || pick.get("domain").is_some()
            || pick.get("native").is_some()
        {
            return Err("moved body instances are not supported yet".into());
        }
        let resolved = pick
            .get("resolved")
            .and_then(Value::as_array)
            .filter(|v| !v.is_empty())
            .ok_or("its moved body identities are not resolved")?;
        for body in resolved {
            if kind(body) != Some("body") {
                return Err("its selection does not resolve only to bodies".into());
            }
            bodies.push(
                payload(body)
                    .as_str()
                    .ok_or("its moved body identity is absent")?
                    .to_owned(),
            );
        }
    }
    Ok(bodies)
}
/// The feature a body pick names by its result, when the pick states no identity of its own.
pub(super) fn named_feature(pick: &Value) -> Option<&str> {
    let target = pick.get("target")?;
    (kind(target) == Some("feature_result") && pick.get("resolved").is_none())
        .then(|| payload(target).as_str())
        .flatten()
}

/// The one body an earlier feature made, while the consumer's input still holds it.
fn feature_body<'a>(
    producer: &str,
    feature: &str,
    held: &[Value],
    plan: &'a Plan,
) -> Result<&'a str, String> {
    let earlier = matches!(
        (plan.positions.get(producer), plan.positions.get(feature)),
        (Some(producer), Some(feature)) if producer < feature
    );
    if !earlier {
        return Err("its target body is named by a feature that does not come earlier".into());
    }
    let made = plan
        .target_producers
        .get(producer)
        .ok_or("its target body is named by a feature without a stored result")?;
    let [body] = made.as_slice() else {
        return Err(format!(
            "its target body is named by a feature that made {} bodies; exactly one is supported",
            made.len()
        ));
    };
    if !held.iter().any(|v| v.as_str() == Some(body)) {
        return Err(
            "its target body no longer exists before this feature: an earlier feature consumed it"
                .into(),
        );
    }
    Ok(body)
}

/// Resolve operands against the consumer's exact stored evaluation. Native text is
/// provenance; only resolved topology or an edge/face witness can prove ownership.
pub(super) fn input_bodies(
    value: &Value,
    feature: &str,
    plan: &Plan,
) -> Result<Vec<String>, String> {
    super::ops::refuse_stated(value, &["at", "picks"], &[])?;
    let mut states = plan
        .input_topologies
        .iter()
        .filter(|s| text(s, "input_of") == Some(feature));
    let state = states.next().ok_or("its input topology is missing")?;
    if states.next().is_some() {
        return Err("its input topology is ambiguous".into());
    }
    if !value
        .get("at")
        .is_some_and(|at| super::json::at_input(at, super::json::state_input_after(state)))
    {
        return Err("its body selection is not at its input state".into());
    }
    let held = state
        .get("bodies")
        .and_then(Value::as_array)
        .filter(|v| v.len() <= 10_000)
        .ok_or("its input bodies are missing")?;
    let picks = value
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 10_000
                && value.pointer("/picks/kind").and_then(Value::as_str) == Some("named")
        })
        .ok_or("its body picks are missing or exceed the limit")?;
    let refusal = "a native body reference is not supported yet: its body is not resolved in this feature's earlier input evaluation; provide a resolved input body or face/edge witness";
    let mut bodies = BTreeSet::new();
    for pick in picks {
        super::ops::refuse_stated(pick, &["target", "resolved", "witness", "native"], &[])?;
        if let Some(producer) = named_feature(pick).filter(|_| pick.get("witness").is_none()) {
            let body = feature_body(producer, feature, held, plan)?;
            if !bodies.insert(body.to_owned()) {
                return Err("its body selection repeats a body".into());
            }
            continue;
        }
        let resolved = pick.get("resolved").and_then(Value::as_array);
        let entity = match resolved.map(Vec::as_slice) {
            Some([entity]) => Some(entity),
            Some(_) => return Err("its body pick must resolve to one identity".into()),
            None => pick.get("target"),
        }
        .ok_or(refusal)?;
        let mut body = (kind(entity) == Some("body"))
            .then(|| payload(entity).as_str())
            .flatten()
            .filter(|id| held.iter().any(|v| v.as_str() == Some(id)));
        if body.is_none() && kind(entity) == Some("face") {
            body = state
                .get("face_owners")
                .and_then(Value::as_array)
                .and_then(|owners| {
                    owners
                        .iter()
                        .find(|row| row.get("face") == Some(payload(entity)))
                })
                .and_then(|row| text(row, "body"));
        }
        if body.is_none() {
            let face_selection =
                json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}});
            if let Ok(faces) =
                super::extent::input_faces(&face_selection, feature, &plan.input_topologies)
            {
                let face = faces.pointer("/value/faces/0");
                body = state
                    .get("face_owners")
                    .and_then(Value::as_array)
                    .and_then(|owners| owners.iter().find(|row| row.get("face") == face))
                    .and_then(|row| text(row, "body"));
            }
        }
        if body.is_none() {
            let edges = state
                .get("edges")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if let Ok(edge) = super::ops::resolve_blend_edge(pick, state, edges) {
                let faces = state
                    .get("edge_geometry")
                    .and_then(Value::as_array)
                    .and_then(|rows| rows.iter().find(|r| text(r, "edge") == Some(edge)))
                    .and_then(|r| r.get("faces"))
                    .and_then(Value::as_array);
                let owners: BTreeSet<_> = state
                    .get("face_owners")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter(|row| {
                        faces
                            .is_some_and(|faces| row.get("face").is_some_and(|f| faces.contains(f)))
                    })
                    .filter_map(|row| text(row, "body"))
                    .collect();
                if owners.len() == 1 {
                    body = owners.into_iter().next();
                }
            }
        }
        let body = body
            .filter(|id| held.iter().any(|v| v.as_str() == Some(id)))
            .ok_or(refusal)?;
        if !bodies.insert(body.to_owned()) {
            return Err("its body selection repeats a body".into());
        }
    }
    Ok(bodies.into_iter().collect())
}

pub(super) fn selection(value: Option<&Value>) -> Result<Vec<String>, String> {
    named(value, "body")
}
/// A split's targets: one pick may resolve to several bodies, and every one is a target. A
/// native name beside a resolved body is only provenance.
fn split_targets(value: Option<&Value>) -> Result<Vec<String>, String> {
    named_with_resolved_native(value, "body", true, None, true)
}
fn named(value: Option<&Value>, expected: &str) -> Result<Vec<String>, String> {
    named_with_resolved_native(value, expected, false, None, false)
}
fn named_with_resolved_native(
    value: Option<&Value>,
    expected: &str,
    allow_native: bool,
    input_after: Option<&str>,
    several: bool,
) -> Result<Vec<String>, String> {
    let value = value.ok_or("its body selection is missing")?;
    if value.as_object().is_none_or(|fields| {
        fields
            .keys()
            .any(|key| !matches!(key.as_str(), "at" | "picks"))
    }) {
        return Err("body selection options are not supported yet".into());
    }
    if !value
        .get("at")
        .is_some_and(|at| super::json::at_input(at, input_after))
        || value.get("native").is_some()
    {
        return Err("its body selection is not at its input state".into());
    }
    // Preserve a plain-language duplicate reason even when the typed selection
    // reader rejects repeated resolved identities before projection can inspect them.
    if let Some(picks) = value
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .filter(|picks| picks.len() <= 10_000)
    {
        let mut seen = BTreeSet::new();
        for pick in picks {
            if let Some(resolved) = pick
                .get("resolved")
                .and_then(Value::as_array)
                .filter(|rows| several || rows.len() == 1)
            {
                for target in resolved
                    .iter()
                    .filter(|target| kind(target) == Some(expected))
                {
                    if let Some(id) = payload(target).as_str() {
                        if !seen.insert(id) {
                            return Err("its body selection repeats a body".into());
                        }
                    }
                }
            }
        }
    }
    super::json::readable::<cadmpeg_ir::design::selection::OrderedSelection>(value)
        .map_err(|error| format!("its body selection is not completely readable: {error}"))?;
    let picks = value.get("picks").ok_or("its body picks are missing")?;
    if value
        .get("at")
        .and_then(Value::as_object)
        .is_none_or(|v| v.len() != 1)
        || picks.as_object().is_none_or(|v| v.len() != 2)
        || kind(picks) != Some("named")
    {
        return Err("its body picks are not resolved".into());
    }
    let picks = payload(picks)
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 10_000)
        .ok_or("its body picks are empty or exceed the selection limit")?;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for pick in picks {
        let target = pick.get("target").ok_or("its body target is missing")?;
        // A native target's source name sits beside it. It is provenance: the resolved
        // identity alone binds the body.
        let known: &[&str] = if allow_native && kind(target) == Some("native") {
            &["target", "resolved", "native"]
        } else {
            &["target", "resolved"]
        };
        super::ops::refuse_stated(pick, known, &[])?;
        if kind(target) == Some("native") && !(allow_native && pick.get("resolved").is_some()) {
            return Err(format!(
                "a native {expected} reference is not supported yet"
            ));
        }
        let ids: Vec<&str> = if let Some(resolved) = pick.get("resolved") {
            let resolved = resolved
                .as_array()
                .ok_or("its selection identities are malformed")?;
            if resolved.is_empty() || (!several && resolved.len() != 1) {
                return Err("its selection must resolve to one identity per pick".into());
            }
            let mut ids = Vec::new();
            for entity in resolved {
                if kind(entity) != Some(expected) {
                    return Err("its selection resolves to another topology kind".into());
                }
                ids.push(
                    payload(entity)
                        .as_str()
                        .ok_or("its body identity is missing")?,
                );
            }
            ids
        } else {
            if target.as_object().is_none_or(|v| v.len() != 2) || kind(target) != Some(expected) {
                return Err("its selection does not name bodies".into());
            }
            vec![payload(target)
                .as_str()
                .ok_or("its body identity is missing")?]
        };
        for id in ids {
            let id = (!id.is_empty())
                .then_some(id)
                .ok_or("its body identity is missing")?;
            if !seen.insert(id) {
                return Err("its body selection repeats a body".into());
            }
            out.push(id.to_owned());
        }
    }
    Ok(out)
}

/// Whether `pick` names topology of the kind `expected`: by a target [`topology_target`] takes,
/// or by the identity `native_picks` proved, stated as its target and as what it resolved to.
pub(super) fn picks_topology(pick: &Value, expected: &str) -> bool {
    let target = pick.get("target").unwrap_or(&Value::Null);
    topology_target(target, expected)
        || (kind(target) == Some(expected)
            && pick
                .get("resolved")
                .and_then(Value::as_array)
                .is_some_and(|rows| rows.as_slice() == std::slice::from_ref(target)))
}

/// A producer target with a resolved topology identity. The caller still proves
/// that identity belongs to the selected state.
pub(super) fn topology_target(target: &Value, expected: &str) -> bool {
    kind(target) == Some("feature_result")
        || (kind(target) == Some("entity")
            && target.pointer("/value/kind").and_then(Value::as_str) == Some("generated")
            && target.pointer("/value/value/kind").and_then(Value::as_str) == Some(expected))
}

// Resolved topology identifies the operand; the target may name its producer.
fn selection_kind(pick: &Value) -> Option<&Value> {
    match pick.get("resolved") {
        Some(value) => {
            // A split target may resolve to several entities: they are all one kind.
            let entities = value.as_array()?;
            let first = entities.first()?.get("kind")?;
            entities
                .iter()
                .all(|entity| entity.get("kind") == Some(first))
                .then_some(first)
        }
        None => pick.pointer("/target/kind"),
    }
}

/// The plane of the model's own origin that `target` names, by a point and its normal.
fn origin_plane(target: &Value) -> Option<Value> {
    if target.get("container").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let normal = match target.get("entity")?.as_str()? {
        "xy_plane" => [0.0, 0.0, 1.0],
        "xz_plane" => [0.0, 1.0, 0.0],
        "yz_plane" => [1.0, 0.0, 0.0],
        _ => return None,
    };
    Some(json!({"origin": super::json::xyz([0.0; 3]), "normal": super::json::xyz(normal)}))
}

fn normalize(operation: &Value) -> Result<Value, String> {
    let value = payload(operation);
    // Split replay does not prove kept-side semantics. The writer uses stored
    // vertices only to name both pieces; that is not a rebuilt-result check.
    // Keep opaque options refused even when their values look like typed facts.
    let plane = value
        .pointer("/mode/tools")
        .filter(|tools| kind(operation) == Some("split") && kind(tools) == Some("plane"));
    for key in ["native_options", "source_settings"] {
        // A plane has no edge to extend from.
        let extended = json!({"f3d:extend_splitting_tool":
            {"kind":"bool","value":{"kind":"literal","value":true}}});
        if plane.is_some() && key == "source_settings" && value.get(key) == Some(&extended) {
            continue;
        }
        if value
            .get(key)
            .is_none_or(|v| v.as_object().is_none_or(|v| !v.is_empty()))
        {
            return Err(format!("split {key} is not supported yet"));
        }
    }
    if kind(operation) == Some("combine") {
        if value.get("new_component").is_some() {
            return Err("a Boolean destination is not supported yet".into());
        }
        let keep = match text(value, "tools_after") {
            Some("kept") => true,
            Some("consumed") => false,
            _ => return Err("its Boolean tool disposition is not supported yet".into()),
        };
        return Ok(
            json!({"kind":"combine","value":{"operands":{"target":value.get("target"),"tools":value.get("tools")},"op":value.get("op").and_then(kind),"keep_tools":keep}}),
        );
    }
    let mode = value.get("mode").ok_or("its split mode is missing")?;
    if kind(mode) != Some("by_tools") {
        return Err("its split mode or kept pieces are not supported yet".into());
    }
    let targets = mode.get("targets").ok_or("its split targets are missing")?;
    let picks = targets
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .ok_or("its split targets are not named")?;
    let target_kind = picks
        .first()
        .and_then(selection_kind)
        .and_then(Value::as_str)
        .ok_or("its split target kind is missing")?;
    let label = match target_kind {
        "body" | "native" => "split_body",
        "face" => "split_face",
        _ => return Err("its split targets are not supported yet".into()),
    };
    // Every piece stays, as the bodies or the faces the target is cut into.
    let pieces = if label == "split_face" {
        "faces"
    } else {
        "bodies"
    };
    if mode
        .get("kept")
        .is_some_and(|kept| *kept != json!({"kind":"all","value":{"form":pieces}}))
    {
        return Err("its split mode or kept pieces are not supported yet".into());
    }
    let tools = mode.get("tools").ok_or("its splitting tools are missing")?;
    if plane.is_some() && label == "split_body" && mode.get("method").is_none() {
        // A typed pick needs no proof from the source's own record of it.
        let mut stated = tools.clone();
        if let Some(pick) = stated.pointer_mut("/inputs/0/reference/value/picks/value/0") {
            if matches!(
                pick.pointer("/target/kind").and_then(Value::as_str),
                Some("datum" | "principal")
            ) {
                pick.as_object_mut().map(|fields| fields.remove("native"));
            }
        }
        let datum = super::datum::coincident_target(&stated)
            .and_then(|target| match kind(target)? {
                "datum" => target.pointer("/value/feature").cloned(),
                "principal" => origin_plane(payload(target)),
                _ => None,
            })
            .ok_or("its splitting plane is not one datum plane")?;
        return Ok(
            json!({"kind":label,"value":{"targets":targets,"extend":true,
            "tool":{"kind":"plane","value":{"plane":datum}}}}),
        );
    }
    if kind(tools) != Some("geometry") {
        return Err("its splitting tool is not supported yet".into());
    }
    let selection = tools
        .get("tools")
        .ok_or("its splitting selection is missing")?;
    let tool_picks = selection
        .pointer("/picks/value")
        .and_then(Value::as_array)
        .ok_or("its splitting tools are not named")?;
    let tool_kind = tool_picks
        .first()
        .and_then(selection_kind)
        .and_then(Value::as_str)
        .ok_or("its splitting tool kind is missing")?;
    let tool = match tool_kind {
        "body" => json!({"kind":"body","value":selection}),
        // An unresolved native tool may be faces: keep it, so the writer names the native
        // reference it cannot resolve instead of an opaque unsupported tool.
        "face" => json!({"kind":"faces","value":selection}),
        "native" if label != "split_face" => json!({"kind":"faces","value":selection}),
        "feature_result" => {
            let planes = named(Some(selection), "feature_result")?;
            if planes.len() != 1 {
                return Err("multiple splitting datum planes are not supported yet".into());
            }
            json!({"kind":"plane","value":{"plane":planes.first()}})
        }
        "sketch_entity" => json!({"kind":"path","value":selection}),
        "edge" if label == "split_face" => json!({"kind":"path","value":selection}),
        "native" if label == "split_face" => json!({"kind":"path","value":selection}),
        "sketch" => {
            let sketches = named(Some(selection), "sketch")?;
            if sketches.len() != 1 {
                return Err("multiple splitting sketches are not supported yet".into());
            }
            json!({"kind":"sketch","value":sketches.first()})
        }
        _ if label == "split_face" => json!({"kind":"unsupported"}),
        _ => return Err("its splitting tool is not supported yet".into()),
    };
    let extend = match tools.get("extend") {
        Some(v) if v == &json!({"kind":"extended"}) => true,
        Some(v) if v == &json!({"kind":"off"}) => false,
        _ => return Err("its splitting tool extension is not supported yet".into()),
    };
    // Sketch curves are swept along the normal of their sketch.
    let method = if tool_kind == "sketch_entity" && label == "split_body" {
        json!({"kind":"project","value":{"kind":"sketch_normal"}})
    } else {
        json!({"kind":"intersect"})
    };
    // A body that faces or planes cut has no other way to be cut, so the source need not say it.
    let stated = mode.get("method");
    let implied = label == "split_body" && tool_kind != "sketch_entity" && stated.is_none();
    if !implied && stated != Some(&method) {
        return Err("its split method is not supported yet".into());
    }
    let mut mapped = json!({"targets":targets,"tool":tool});
    if label == "split_face" {
        if let Some(fields) = mapped.as_object_mut() {
            fields.insert(
                "method".into(),
                json!({"kind":"surface_intersection","extend":extend}),
            );
        }
    } else if let Some(fields) = mapped.as_object_mut() {
        fields.insert("extend".into(), json!(extend));
    }
    Ok(json!({"kind":label,"value":mapped}))
}

fn resolved(value: Option<&Value>) -> Result<&Value, String> {
    let value = value.ok_or("its transform construction is absent")?;
    if value
        .get("resolved_in")
        .and_then(Value::as_object)
        .is_some_and(|v| !v.is_empty())
    {
        return Err("configured body transforms are not supported yet".into());
    }
    value
        .get("resolved")
        .ok_or_else(|| "its transform construction is not resolved".into())
}
fn point(value: &Value) -> Result<[f64; 3], String> {
    vector(value)
        .filter(|v| v.iter().all(|n| n.is_finite()))
        .ok_or_else(|| "its body transform has no finite coordinates".into())
}
/// A rigid matrix as the shift after a turn about an axis through the origin, by its direction
/// and angle; no turn where it turns nothing. Refuses a matrix that is not rigid.
pub fn fixed_motion(matrix: &Value) -> Result<([f64; 3], Option<([f64; 3], f64)>), String> {
    let rows: [[f64; 4]; 3] = serde_json::from_value(matrix.clone())
        .map_err(|_| "its body transform matrix is not readable".to_owned())?;
    let shift = rows.map(|[_, _, _, by]| by);
    let [[a, b, c, _], [d, e, f, _], [g, h, i, _]] = rows;
    let axes = [[a, b, c], [d, e, f], [g, h, i]];
    if axes == [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
        return Ok((shift, None));
    }
    let dot = |[a, b, c]: [f64; 3], [d, e, f]: [f64; 3]| a * d + b * e + c * f;
    let [x, y, z] = axes;
    let square = [dot(x, x), dot(y, y), dot(z, z)];
    let hand = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    let rigid = square.iter().all(|n| (n - 1.0).abs() <= RIGID)
        && [dot(x, y), dot(y, z), dot(z, x)]
            .iter()
            .all(|n| n.abs() <= RIGID);
    if !rigid || !shift.iter().all(|n| n.is_finite()) {
        return Err("a fixed body transform that scales or skews is not supported yet".into());
    }
    if hand < 0.0 {
        return Err("a fixed body transform that mirrors is not supported yet".into());
    }
    // The quaternion of the turn from its largest part, exact near half a turn too.
    let (w, v) = if a + e + i > 0.0 {
        (1.0 + a + e + i, [h - f, c - g, d - b])
    } else if a >= e && a >= i {
        (h - f, [1.0 + a - e - i, b + d, c + g])
    } else if e >= i {
        (c - g, [b + d, 1.0 + e - a - i, f + h])
    } else {
        (d - b, [c + g, f + h, 1.0 + i - a - e])
    };
    let length = dot(v, v).sqrt();
    let angle = 2.0 * length.atan2(w);
    if length == 0.0 || !angle.is_finite() {
        return Ok((shift, None));
    }
    Ok((shift, Some((v.map(|n| n / length), angle))))
}

/// How far the axes of a rigid matrix may be from unit length and square to each other.
const RIGID: f64 = 1e-9;

fn motion(value: &Value) -> Result<([f64; 3], Option<Value>), String> {
    let steps = value
        .get("steps")
        .and_then(Value::as_array)
        .ok_or("its transform steps are absent")?;
    // The composed motion says no more than the one fixed matrix it repeats.
    if let Some(composed) = value.get("resolved") {
        let [step] = steps.as_slice() else {
            return Err("composed body transform caches are not supported yet".into());
        };
        if kind(step) != Some("fixed") || payload(step) != composed {
            return Err("composed body transform caches are not supported yet".into());
        }
    }
    if steps.is_empty() {
        return Err("its body transform is not resolved".into());
    }
    let mut translation = [0.0; 3];
    let mut rotation = None;
    for step in steps {
        let v = payload(step);
        let delta = match kind(step) {
            Some("translate") => {
                let direction = point(resolved(v.get("direction"))?)?;
                let [x, y, z] = direction;
                let norm = x.hypot(y).hypot(z);
                if norm == 0.0 || !norm.is_finite() {
                    return Err("its body direction is not resolved".into());
                }
                let distance = number(
                    v.get("distance")
                        .ok_or("its body distance is not resolved")?,
                )?;
                // The typed construction already requires a unit direction. Preserve
                // its stored coefficients rather than normalizing them a second time.
                direction.map(|n| n * distance)
            }
            Some("components") => {
                let frame = resolved(v.get("frame"))?;
                let axes = ["x_axis", "y_axis", "z_axis"]
                    .map(|key| point(frame.get(key).unwrap_or(&Value::Null)));
                let [x_axis, y_axis, z_axis] = axes;
                let axes = [x_axis?, y_axis?, z_axis?];
                let mut basis = axes.iter();
                while let Some(axis) = basis.next() {
                    let norm = axis.iter().map(|n| n * n).sum::<f64>();
                    if (norm - 1.0).abs() > 1e-9
                        || basis.clone().any(|other| {
                            axis.iter()
                                .zip(other)
                                .map(|(a, b)| a * b)
                                .sum::<f64>()
                                .abs()
                                > 1e-9
                        })
                    {
                        return Err("its body component frame is not orthonormal".into());
                    }
                }
                let values = v
                    .get("delta")
                    .and_then(Value::as_array)
                    .ok_or("its body components are absent")?;
                let [x, y, z] = values.as_slice() else {
                    return Err("its body components are absent".into());
                };
                let mut delta = [0.0; 3];
                for (axis, length) in axes.iter().zip([number(x)?, number(y)?, number(z)?]) {
                    for (d, a) in delta.iter_mut().zip(axis) {
                        *d += a * length;
                    }
                }
                delta
            }
            Some("point_to_point") => {
                let from = point(resolved(v.get("from"))?)?;
                let to = point(resolved(v.get("to"))?)?;
                let mut delta = [0.0; 3];
                for ((d, t), f) in delta.iter_mut().zip(to).zip(from) {
                    *d = t - f;
                }
                delta
            }
            Some("rotate") if rotation.is_none() && translation.iter().all(|n| *n == 0.0) => {
                let axis = resolved(v.get("axis"))?;
                let origin = point(
                    axis.get("origin")
                        .ok_or("its rotation pivot is not resolved")?,
                )?;
                let direction = point(
                    axis.get("direction")
                        .ok_or("its rotation axis is not resolved")?,
                )?;
                let angle = number(v.get("angle").ok_or("its rotation angle is not resolved")?)?;
                rotation =
                    Some(json!({"origin":xyz(origin),"direction":xyz(direction),"angle":angle}));
                [0.0; 3]
            }
            Some("fixed") => {
                let (shift, turn) = fixed_motion(v)?;
                if let Some((direction, angle)) = turn {
                    if rotation.is_some() || translation.iter().any(|n| *n != 0.0) {
                        return Err(
                            "a body transform that turns after another motion is not supported yet"
                                .into(),
                        );
                    }
                    rotation = Some(
                        json!({"origin":xyz([0.0; 3]),"direction":xyz(direction),"angle":angle}),
                    );
                }
                shift
            }
            Some(other) => return Err(format!("a {other} body transform is not supported yet")),
            None => return Err("its body transform kind is absent".into()),
        };
        for (t, d) in translation.iter_mut().zip(delta) {
            *t += d;
        }
    }
    if translation.iter().any(|n| !n.is_finite()) {
        return Err("its body transform exceeds finite coordinates".into());
    }
    Ok((translation, rotation))
}

#[cfg(test)]
mod topology_target_tests {
    use super::*;

    #[test]
    fn generated_targets_keep_their_topology_kind() {
        let face = json!({"kind":"entity","value":{"kind":"generated","value":{
            "kind":"face","feature":"test:design:feature#1","index":0}}});
        let _: cadmpeg_ir::design::selection::SetSelection = serde_json::from_value(json!({
            "at":{"kind":"input"},"picks":{"kind":"named","value":[{
                "target":face,"resolved":[{"kind":"face","value":"test:geometry:face#1"}]}]}
        }))
        .unwrap();
        assert!(topology_target(&face, "face"));
        assert!(!topology_target(&face, "body"));
        assert!(!topology_target(&face, "edge"));
        assert!(!topology_target(
            &json!({"kind":"native","value":{}}),
            "face"
        ));
    }
}

#[cfg(test)]
mod tests;

/// Bind combine operands to stored result identities, never to display names or
/// a guessed single output. The downstream mapper proves the producer replayed.
fn combine_selection(
    value: Option<&Value>,
    feature: &str,
    plan: &Plan,
) -> Result<(Value, Vec<String>), String> {
    let refusal = "a named combine body has no unique earlier stored result";
    let value = value.ok_or(refusal)?;
    if value.pointer("/at/kind").and_then(Value::as_str) == Some("pinned") {
        return super::pattern::generated_seeds(value, feature, plan)
            .map(|(selection, _)| (selection, Vec::new()));
    }
    // Preserve every operand accepted before named-body support was added.
    // In particular, final IDs and pinned producer selections keep their original
    // tool naming, retention and version gates in the SolidCraft mapper.
    if let Ok(bodies) = selection(Some(value)) {
        return Ok((json!({"kind":"bodies","value":bodies}), Vec::new()));
    }
    // Read the neutral resolved identities without replacing a native target with
    // a topology reference (topology references are not typed selection targets).
    if let Ok(bodies) = input_bodies(value, feature, plan) {
        let state = plan
            .input_topologies
            .iter()
            .find(|s| text(s, "input_of") == Some(feature))
            .ok_or("its input topology is missing")?;
        return Ok((
            json!({"kind":"historical","value":{"state":state.get("id"),"bodies":bodies}}),
            Vec::new(),
        ));
    }
    let bodies = named_with_resolved_native(Some(value), "body", true, None, false)
        .map_err(|_| "a native body reference is not supported yet: no resolved body in an earlier evaluation".to_owned())?;
    // The state stored before the step holds the body under the same identity: that names it
    // whichever steps made and changed it since. A body of another component is in no state of
    // this one's steps, but the whole design says which component made it.
    let held = || {
        let held = plan.combine_inputs.get(feature);
        let known = |id: &String| {
            plan.foreign_bodies.contains(id) || held.is_some_and(|held| held.contains(id))
        };
        let named = !bodies.is_empty() && bodies.iter().all(known);
        named.then(|| (json!({"kind":"bodies","value":bodies}), Vec::new()))
    };
    produced(&bodies, feature, plan).or_else(|why| held().ok_or(why))
}

/// The one earlier step whose stored result first holds each of `bodies`, which knows the name
/// it gave the body.
fn produced(bodies: &[String], feature: &str, plan: &Plan) -> Result<(Value, Vec<String>), String> {
    let refusal = "a named combine body has no unique earlier stored result";
    let consumer = plan.positions.get(feature).ok_or(refusal)?;
    let mut references = Vec::new();
    let mut dependencies = Vec::new();
    for body in bodies {
        let mut producers = BTreeSet::new();
        for state in &plan.result_topologies {
            let Some(producer) = state.get("output_of").and_then(Value::as_str) else {
                continue;
            };
            if plan
                .positions
                .get(producer)
                .is_some_and(|position| position < consumer)
                && state
                    .get("members")
                    .and_then(Value::as_array)
                    .is_some_and(|members| {
                        members.iter().any(|member| {
                            member.get("kind").and_then(Value::as_str) == Some("body")
                                && member.get("id").and_then(Value::as_str) == Some(body.as_str())
                        })
                    })
            {
                producers.insert(producer);
            }
        }
        if producers.len() != 1 {
            return Err(refusal.into());
        }
        let producer = producers.into_iter().next().ok_or(refusal)?;
        references.push(json!({"feature":producer,"local_id":body}));
        dependencies.push(producer.to_owned());
    }
    Ok((
        json!({"kind":"generated","value":{"bodies":references}}),
        dependencies,
    ))
}
