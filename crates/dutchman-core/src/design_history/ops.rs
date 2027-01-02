//! The operations projected: extrusions and revolutions of whole sketches, blends, and (in `hole`) holes and threads.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use super::json::{kind, literal, payload, text, vector, xyz};
use super::parameters::Binder;
use super::sketch::Sketches;
use super::{extent, Plan};

type Projection = Result<(Value, Vec<String>), String>;

/// The model-history operation of a design operation, with the ids of the feature rows it
/// reads. An operation outside the projected kinds, or one stating an operand not projected
/// yet, is an `Err` naming what stops it.
/// Whether a `stored` operation holds geometry from outside the recorded history.
pub(super) fn is_imported_solid(stored: &Value) -> bool {
    matches!(
        stored.get("origin").and_then(kind),
        Some("imported" | "snapshot")
    )
}

pub(super) fn project(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Projection {
    let normalized = super::native_picks::normalize(operation, feature, &plan.input_topologies);
    let operation = &normalized;
    if kind(operation) == Some("native")
        && text(payload(operation), "kind") == Some("dutchman:validation-refused")
    {
        return Err(operation
            .pointer("/value/source_settings/dutchman:validation_reason/value/value")
            .and_then(Value::as_str)
            .unwrap_or("this feature failed the source model's checks")
            .to_owned());
    }
    match kind(operation) {
        Some("curve") => Err(curve_refusal(payload(operation))),
        Some("sweep") => super::sweep::project(payload(operation), feature, plan, sketches, binder),
        Some("loft") => super::loft::project(payload(operation), feature, plan, sketches, binder),
        Some("helical_sweep") => {
            super::helix::project(payload(operation), feature, plan, sketches, binder)
        }
        Some("extrude")
            if operation
                .pointer("/value/output/body/kind")
                .and_then(Value::as_str)
                == Some("thin") =>
        {
            let (operands, profile) =
                super::dress_up::thin_operands(payload(operation), feature, plan, sketches)?;
            let (mut row, dependencies) = extrude(&operands, feature, plan, sketches, binder)?;
            if let Some(profile) = profile {
                if let Some(fields) = row.get_mut("value").and_then(Value::as_object_mut) {
                    fields.insert("profile".into(), profile);
                }
            }
            Ok((row, dependencies))
        }
        Some("extrude") => extrude(payload(operation), feature, plan, sketches, binder),
        Some("revolve") => revolve(payload(operation), feature, plan, sketches, binder),
        Some(kind @ ("fillet" | "chamfer")) => blend(
            kind,
            payload(operation),
            feature,
            &plan.input_topologies,
            plan.blend_results.get(feature),
            plan.unevaluated_blends.contains(feature),
            binder,
        ),
        Some("hole") => {
            let operation = payload(operation);
            let datum = operation
                .get("start")
                .filter(|start| {
                    start.pointer("/at/kind").and_then(Value::as_str) == Some("input")
                        && start.get("native").is_none()
                        && start.pointer("/picks/kind").and_then(Value::as_str) == Some("named")
                })
                .and_then(|start| start.pointer("/picks/value"))
                .and_then(Value::as_array)
                .filter(|picks| picks.len() == 1)
                .and_then(|picks| picks.first())
                .filter(|pick| pick.as_object().is_some_and(|fields| fields.len() == 1))
                .and_then(|pick| pick.get("target"))
                .filter(|target| kind(target) == Some("datum"));
            if let Some(datum) = datum {
                let source = datum
                    .pointer("/value/feature")
                    .and_then(Value::as_str)
                    .ok_or("its hole start datum has no feature identity")?;
                if !plan
                    .positions
                    .get(source)
                    .zip(plan.positions.get(feature))
                    .is_some_and(|(before, current)| before < current)
                {
                    return Err("its hole start datum is not an earlier resolved plane".into());
                }
                let mut operands = operation.clone();
                if let Some(fields) = operands.as_object_mut() {
                    fields.remove("start");
                }
                let (mut row, mut dependencies) =
                    super::hole::project(&operands, feature, plan, sketches, binder)?;
                if let Some(fields) = row.get_mut("value").and_then(Value::as_object_mut) {
                    fields.insert("start".into(), datum.clone());
                }
                dependencies.push(source.to_owned());
                Ok((row, dependencies))
            } else {
                super::hole::project(operation, feature, plan, sketches, binder)
            }
        }
        Some("thread") => super::hole::thread(payload(operation), feature),
        Some("pattern") => {
            super::pattern::project(payload(operation), feature, plan, sketches, binder)
        }
        Some(family @ ("shell" | "draft" | "offset")) => super::dress_up::project(
            family,
            payload(operation),
            feature,
            &plan.input_topologies,
            binder,
        ),
        Some("sheet_metal") => {
            super::sheet::project(payload(operation), feature, plan, sketches, binder)
        }
        Some("stored") => {
            let value = payload(operation);
            refuse_stated(
                value,
                &[
                    "bodies",
                    "tessellations",
                    "origin",
                    "native_options",
                    "source_settings",
                ],
                &[],
            )?;
            if value.get("origin").and_then(kind) == Some("base")
                && value.get("bodies").and_then(Value::as_array).is_some_and(Vec::is_empty)
                && value.get("tessellations").and_then(Value::as_array).is_some_and(|ids| !ids.is_empty())
            {
                return Ok((json!({"kind":"mesh_import","value":{"tessellations":{
                    "kind":"tessellations","value":value.get("tessellations")}}}), Vec::new()));
            }
            if value
                .get("tessellations")
                .and_then(Value::as_array)
                .is_none_or(|v| !v.is_empty())
            {
                return Err("stored tessellations are not supported yet".into());
            }
            // An imported or copied solid has no construction step to bring over; a base
            // feature is the source's own step and keeps its body selection.
            if is_imported_solid(value) {
                return Ok((json!({"kind":"stored_geometry","value":{}}), Vec::new()));
            }
            if let Some(helper) = super::shape_binder::project(value, feature, &plan.features) {
                return Ok(helper);
            }
            let bodies = match value.get("bodies") {
                Some(bodies) => {
                    json!({"kind":"resolved","value":{"bodies":bodies,"native":"design stored bodies"}})
                }
                None => json!({"kind":"unresolved"}),
            };
            Ok((
                json!({"kind":"base_feature","value":{"bodies":bodies}}),
                Vec::new(),
            ))
        }
        Some("primitive") => {
            let value = payload(operation);
            let (row, mut dependencies) = super::primitive::project(value, feature, plan, binder)?;
            // A primitive attached to a datum carries the resolved frame; the edge says the
            // datum is used.
            if let Some(placement) = value.get("placement") {
                dependencies.extend(datum_references(placement, &plan.features));
            }
            Ok((row, dependencies))
        }
        Some(
            "move_faces" | "delete_faces" | "replace_faces" | "transform_bodies" | "extract"
            | "split" | "combine" | "delete_bodies",
        ) => super::body::project(operation, feature, plan, sketches, binder),
        Some("unresolved") if text(payload(operation), "family") == Some("thread") => Err("threads whose construction is unresolved are not supported yet: the source's thread record was not decoded, so its designation, size, faces, and whether it is cosmetic or modeled are unknown".into()),
        Some("unresolved") => Err(super::json::kind_reason(
            "the source states only its family",
            text(payload(operation), "family"),
        )),
        // Spreadsheet cells are read by the scope parameter binder. The timeline
        // row itself changes no geometry.
        Some("spreadsheet") => {
            Ok((json!({"kind": "tree_node", "value": {}}), Vec::new()))
        }
        // Readers retain tree structure as a native operation in design. It has no
        // geometry recipe; parameters are read independently from the design arena.
        Some("native")
            if text(payload(operation), "kind").and_then(|kind| kind.rsplit(':').next())
                == Some("tree_node") =>
        {
            Ok((json!({"kind": "tree_node", "value": {}}), Vec::new()))
        }
        Some("native")
            if text(payload(operation), "kind").and_then(|kind| kind.rsplit(':').next())
                == Some("mirror_shape") =>
        {
            Err("replacing a source shape with its mirror is not supported yet; SolidCraft mirrors keep the original body".into())
        }
        Some("native")
            if matches!(
                text(payload(operation), "kind").and_then(|kind| kind.rsplit(':').next()),
                Some("JointOrigin" | "As-built" | "As-built Joint")
            ) =>
        {
            // These records carry assembly intent rather than a body recipe. Keep
            // their source identity so the mapper can classify them as helpers.
            let source_kind = text(payload(operation), "kind")
                .and_then(|kind| kind.rsplit(':').next())
                .ok_or("the source operation kind is not stated")?;
            Ok((json!({"kind":"native","value":{"kind":source_kind,"parameters":{}}}), Vec::new()))
        }
        Some("native") if matches!(text(payload(operation), "kind"),
            Some("onshape:derived" | "onshape:importDerived")) =>
        {
            Err("this Derived insert is not supported yet: the design reader did not supply its referenced Part Studio as a design, so no companion can be written; the final geometry is kept. Export the referenced Part Studio as STEP and convert it separately".into())
        }
        Some("native") if text(payload(operation), "kind")
            .and_then(|name| name.strip_prefix("inventor:class_"))
            .is_some_and(|class| class.len() == 8 && class.bytes().all(|byte| byte.is_ascii_hexdigit())) =>
        {
            let class = text(payload(operation), "kind")
                .and_then(|name| name.strip_prefix("inventor:class_"))
                .ok_or("its native record class is missing")?;
            Err(format!("InventorClass:{class} is not supported yet: cadmpeg retained its native construction; keep the original geometry and report this record class with the feature ID"))
        }
        // Report the typed kind, never the editable feature name.
        Some("native") => Err(super::json::kind_reason(
            "the source states only its own kind",
            text(payload(operation), "kind"),
        )),
        // Placing an occurrence moves no body: its pose lives in the assembly, so the step
        // stands as the same component marker the source's own component record gives.
        Some("place") => {
            let value = payload(operation);
            refuse_stated(
                value,
                &[
                    "occurrence",
                    "placement",
                    "base",
                    "native_options",
                    "source_settings",
                ],
                PLACEMENT_REFUSALS,
            )?;
            if text(value, "occurrence").is_none() {
                return Err("the occurrence it places is not resolved".into());
            }
            fixed_placement(value)?;
            known_options(value, PLACE_OPTIONS)?;
            Ok((json!({"kind": "insert_component", "value": {}}), Vec::new()))
        }
        Some("place_set") => {
            let value = payload(operation);
            refuse_stated(
                value,
                &["occurrences", "native_options", "source_settings"],
                PLACEMENT_REFUSALS,
            )?;
            if !value
                .get("occurrences")
                .and_then(Value::as_array)
                .is_some_and(|ids| !ids.is_empty() && ids.iter().all(|id| id.is_string()))
            {
                return Err("the occurrences it places are not resolved".into());
            }
            known_options(value, PLACE_SET_OPTIONS)?;
            Ok((json!({"kind": "insert_component", "value": {}}), Vec::new()))
        }
        Some("component_pattern") => {
            Err("repeating components along a layout is not supported yet".into())
        }
        Some("mirror_components") => {
            Err("mirroring components across a plane is not supported yet".into())
        }
        Some(other) => Err(format!("a {other} is not projected yet")),
        None => Err("its operation is malformed".to_owned()),
    }
}

/// What a placement states beyond the occurrence it names, each refused by name.
const PLACEMENT_REFUSALS: &[(&str, &str)] = &[
    ("scale", "a scale of its own"),
    ("constraints", "constraints of its own"),
    ("packaged", "whether the occurrence is free to move"),
];

/// The source options a placement states as facts about the move it records: who owned the
/// occurrence before and after, and the stored matrices. They move no body.
const PLACE_OPTIONS: &[&str] = &[
    "f3d:source_owner",
    "f3d:target_owner",
    "f3d:source_world_transform_cm",
    "f3d:target_transform_cm",
    "f3d:target_owner_collection",
];

/// The records of an insert that join no occurrence: the occurrences it does name are placed,
/// and the decoder reports the others as unread.
const PLACE_SET_OPTIONS: &[&str] = &["f3d:insert_members"];

/// A placement that states its own pose is read only as a stored matrix in the parent's
/// frame: the occurrence's pose lives in the assembly and the step moves no body. A
/// placement built from inputs or from steps other than a stored matrix, a base other than
/// the parent, or a base with no placement is refused by name.
fn fixed_placement(value: &Value) -> Result<(), String> {
    let base = value.get("base").filter(|base| stated(base));
    let Some(placement) = value.get("placement").filter(|placement| stated(placement)) else {
        return match base {
            None => Ok(()),
            Some(_) => Err(
                "it states what its placement is relative to, which is not projected yet".into(),
            ),
        };
    };
    if base.and_then(Value::as_str) != Some("parent") {
        return Err(
            "it states a placement of its own that is not relative to the parent, which is not projected yet"
                .into(),
        );
    }
    let fixed = placement.get("inputs").is_none_or(|inputs| !stated(inputs))
        && ["solution", "mode", "resolved", "resolved_in"]
            .iter()
            .all(|key| placement.get(*key).is_none_or(|v| !stated(v)))
        && placement
            .get("after")
            .and_then(Value::as_array)
            .is_some_and(|steps| {
                !steps.is_empty()
                    && steps
                        .iter()
                        .all(|step| step.get("kind").and_then(Value::as_str) == Some("fixed"))
            });
    if fixed {
        Ok(())
    } else {
        Err(
            "it states a placement of its own that is not a stored matrix, which is not projected yet"
                .into(),
        )
    }
}

/// Refuses any stated source option outside `known`, naming it.
fn known_options(value: &Value, known: &[&str]) -> Result<(), String> {
    let Some(options) = value.get("native_options").and_then(Value::as_object) else {
        return Ok(());
    };
    match options.keys().find(|key| !known.contains(&key.as_str())) {
        None => Ok(()),
        Some(key) => Err(format!(
            "it states the source option {key}, which is not established, so it is not projected yet"
        )),
    }
}

/// The datum features `value` names, each once.
pub(super) fn datum_references(
    value: &Value,
    features: &std::collections::BTreeMap<String, Value>,
) -> std::collections::BTreeSet<String> {
    let mut references = Vec::new();
    crate::assembly::strings(value, &mut references);
    references
        .into_iter()
        .filter(|reference| {
            features
                .get(*reference)
                .and_then(|feature| feature.pointer("/definition/operation"))
                .is_some_and(|operation| kind(operation) == Some("datum"))
        })
        .map(str::to_owned)
        .collect()
}

/// Name the typed recipe without assigning semantics to a native label.
fn curve_refusal(curve: &Value) -> String {
    let definition = curve.get("definition").unwrap_or(&Value::Null);
    let family = kind(definition).unwrap_or("unstated");
    if family == "native" {
        let name = payload(definition).as_str().unwrap_or("unstated");
        return format!(
            "a native {name} curve is not supported yet: its typed definition does not establish its construction or whether it changes body topology"
        );
    }
    format!("a {family} curve operation is not projected yet; keep the original geometry")
}

/// The whole sketch a profile names, and the feature row that carries it.
pub(super) fn profile<'a>(
    selection: Option<&'a Value>,
    feature: &str,
    plan: &'a Plan,
    sketches: &Sketches<'_>,
) -> Result<(&'a str, &'a str), String> {
    let selection = selection.ok_or("it states no profile")?;
    // Native annotations are informative; named picks still need input-state membership.
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
        return Err("its profile is read in a state other than its input".to_owned());
    }
    if selection.get("native").is_some() {
        return Err("its profile has a native selection, which is not projected yet".to_owned());
    }
    let picks = selection.get("picks").unwrap_or(&Value::Null);
    if kind(picks) != Some("named") {
        return Err("its profile is not a named pick".to_owned());
    }
    let named = payload(picks).as_array().map_or(&[][..], Vec::as_slice);
    let pick = named.first().ok_or("its profile names no sketch")?;
    let target = pick.get("target").unwrap_or(&Value::Null);
    let sketch = match kind(target) {
        Some("sketch") => payload(target)
            .as_str()
            .ok_or("its whole-sketch profile identity is not stated as text")?,
        Some("sketch_region" | "sketch_loop_region") => text(payload(target), "sketch")
            .ok_or("its profile region does not state its sketch identity")?,
        Some("sketch_entity") => {
            let id = payload(target)
                .as_str()
                .ok_or("its profile entity identity is not stated as text")?;
            sketches
                .sketch_of(id)
                .ok_or("its profile entity does not resolve to one sketch")?
        }
        _ => {
            return Err(
                "its profile target is not a sketch, sketch region, or sketch entity".into(),
            )
        }
    };
    let entity_profile = named
        .iter()
        .any(|pick| pick.pointer("/target/kind").and_then(Value::as_str) == Some("sketch_entity"));
    for pick in named {
        let target = pick.get("target").unwrap_or(&Value::Null);
        if entity_profile && kind(target) != Some("sketch_entity") {
            return Err("mixed curve and region profile picks are not supported yet".into());
        }
        let same = match kind(target) {
            Some("sketch") => payload(target).as_str() == Some(sketch),
            Some("sketch_region" | "sketch_loop_region") => {
                text(payload(target), "sketch") == Some(sketch)
            }
            Some("sketch_entity") => {
                payload(target)
                    .as_str()
                    .and_then(|id| sketches.sketch_of(id))
                    == Some(sketch)
            }
            Some("native") => {
                super::json::native_pick_text(pick).is_some()
                    && named
                        .first()
                        .and_then(|p| p.pointer("/target/kind"))
                        .and_then(Value::as_str)
                        == Some("sketch")
            }
            _ => false,
        };
        if !same
            || pick.as_object().is_none_or(|p| {
                p.keys()
                    .any(|k| k != "target" && !(kind(target) == Some("native") && k == "native"))
            })
        {
            return Err("its profile picks are not boundaries of one sketch".to_owned());
        }
    }
    sketches.profile_selection(selection, sketch)?;
    let carrier = carrier(sketch, feature, plan, sketches)?;
    let (sketch, _) = plan
        .sketch_features
        .get_key_value(sketch)
        .ok_or("its profile sketch is not part of the history")?;
    Ok((sketch.as_str(), carrier))
}

/// The feature row that carries `sketch`, once it is proven available before `feature`.
pub(super) fn carrier<'a>(
    sketch: &str,
    feature: &str,
    plan: &'a Plan,
    sketches: &Sketches<'_>,
) -> Result<&'a str, String> {
    let carrier = plan
        .sketch_features
        .get(sketch)
        .ok_or_else(|| format!("its profile sketch {sketch} is not part of the history"))?;
    // An input selection can only see a preceding sketch, including a sketch
    // synthesized immediately before its owner. Never turn a forward reference
    // into an apparently editable feature with different evaluation semantics.
    let consumer = plan
        .positions
        .get(feature)
        .ok_or("its feature is not in the timeline")?;
    let producer = plan
        .positions
        .get(carrier)
        .or_else(|| {
            plan.owned.iter().find_map(|(owner, owned)| {
                owned
                    .iter()
                    .any(|id| id == sketch)
                    .then(|| plan.positions.get(owner))
                    .flatten()
            })
        })
        .ok_or("its profile sketch has no timeline position")?;
    if producer > consumer || (producer == consumer && carrier == feature) {
        return Err(
            "its input profile names a sketch that is not available before this feature".to_owned(),
        );
    }
    sketches
        .build(sketch)
        .map_err(|reason| format!("its profile sketch {sketch} is not projected: {reason}"))?;
    Ok(carrier)
}

/// The Boolean of a feature's output: `Some` when the design states one.
fn operation_of(output: &Value) -> Result<Option<&'static str>, String> {
    let Some(boolean) = output.get("boolean") else {
        return Ok(None);
    };
    match kind(boolean) {
        Some("new_body") => Ok(Some("new_body")),
        Some("apply") => {
            // With no target list SolidCraft applies this Boolean to every body
            // in the part at this step, exactly the meaning of design "all".
            // This does not depend on final-body identities or topology caches.
            if boolean
                .get("targets")
                .is_some_and(|targets| kind(targets) != Some("all"))
            {
                return Err(
                    "its named Boolean targets are not supported yet for this operation".to_owned(),
                );
            }
            let op = boolean.get("op").and_then(kind);
            match op {
                Some("join") => Ok(Some("join")),
                Some("cut") => Ok(Some("cut")),
                Some("intersect") => Ok(Some("intersect")),
                Some(other) => Err(format!("a {other} combination is not projected yet")),
                None => Err("its combination is malformed".to_owned()),
            }
        }
        _ => Err("its combination is malformed".to_owned()),
    }
}

/// The Boolean of an output. A combination the design does not state is written as the model
/// row's own unresolved state, which the mapper refuses with its own reason.
pub(super) fn required_op(output: &Value) -> Result<&'static str, String> {
    Ok(operation_of(output)?.unwrap_or("unresolved"))
}

/// Whether selected targets can be omitted by a writer that applies to every input body.
/// Unread picks need exactly one stored input state holding exactly one body. Named picks
/// must prove the complete input-body set; neither proof uses final bodies or the timeline.
pub(super) fn unscoped_targets(
    targets: &Value,
    feature: &str,
    plan: &Plan,
) -> Result<bool, String> {
    if targets == &json!({"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}}) {
        let mut inputs = plan
            .input_topologies
            .iter()
            .filter(|state| text(state, "input_of") == Some(feature));
        return Ok(match (inputs.next(), inputs.next()) {
            (Some(input), None) => {
                input
                    .get("bodies")
                    .and_then(Value::as_array)
                    .is_some_and(|bodies| {
                        bodies.len() == 1 && bodies.first().is_some_and(Value::is_string)
                    })
            }
            _ => false,
        });
    }
    if targets.pointer("/picks/kind").and_then(Value::as_str) == Some("named") {
        all_input_bodies(targets, feature, plan)?;
        return Ok(true);
    }
    Ok(false)
}

/// Preserve the output, omitting targets only after proving the writer's unscoped Boolean
/// is equivalent. Callers with explicit-target support can keep their original refusal or
/// projection when this proof fails.
pub(super) fn unscoped_output(output: &Value, feature: &str, plan: &Plan) -> Result<Value, String> {
    let mut output = output.clone();
    if let Some(boolean) = output
        .get_mut("boolean")
        .filter(|b| kind(b) == Some("apply"))
    {
        if let Some(targets) = boolean.get("targets") {
            if unscoped_targets(targets, feature, plan)? {
                if let Some(fields) = boolean.as_object_mut() {
                    fields.remove("targets");
                }
            }
        }
    }
    Ok(output)
}

/// The operation for a writer whose Boolean has no explicit target list.
pub(super) fn input_op(output: &Value, feature: &str, plan: &Plan) -> Result<&'static str, String> {
    required_op(&unscoped_output(output, feature, plan)?)
}

/// A mapper that cuts every input body may omit an explicit target list only
/// after proving that the list names exactly the complete input-body set.
pub(super) fn all_input_bodies(targets: &Value, feature: &str, plan: &Plan) -> Result<(), String> {
    // A repeated historical member cannot prove a complete unique target set.
    // Diagnose that state before typed pick decoding obscures it with a different
    // selection-schema error. Ambiguous states still use the normal checks below.
    let mut inputs = plan
        .input_topologies
        .iter()
        .filter(|state| text(state, "input_of") == Some(feature));
    if let (Some(input), None) = (inputs.next(), inputs.next()) {
        if let Some(bodies) = input
            .get("bodies")
            .and_then(Value::as_array)
            .filter(|bodies| bodies.len() <= 10_000)
        {
            let mut seen = std::collections::BTreeSet::new();
            if bodies
                .iter()
                .filter_map(Value::as_str)
                .any(|id| !seen.insert(id))
            {
                return Err("its input body set repeats an identity; selecting only some input bodies is not supported yet".into());
            }
        }
    }

    let mut selection = targets.clone();
    if let Some(fields) = selection.as_object_mut() {
        if fields.get("kind").and_then(Value::as_str) == Some("selected") {
            fields.remove("kind");
        }
    }
    let selected = super::body::input_bodies(&selection, feature, plan)?;
    let mut states = plan
        .input_topologies
        .iter()
        .filter(|state| state.get("input_of").and_then(Value::as_str) == Some(feature));
    let state = states
        .next()
        .ok_or("its Boolean input topology is missing")?;
    if states.next().is_some() {
        return Err("its Boolean input topology is ambiguous".into());
    }
    let held = state
        .get("bodies")
        .and_then(Value::as_array)
        .ok_or("its Boolean input bodies are missing")?;
    // The mapper applies to every input body. This is equivalent only when
    // the explicit selection names exactly that set, never a subset.
    if held.len() != selected.len()
        || !selected
            .iter()
            .all(|id| held.iter().any(|body| body.as_str() == Some(id.as_str())))
        || !held.iter().all(|body| {
            body.as_str()
                .is_some_and(|id| selected.iter().any(|s| s == id))
        })
    {
        return Err("a Boolean targeting only some input bodies is not supported yet".into());
    }
    Ok(())
}

// Keep proof collection and its sole reader on the same exact output contract.
pub(super) fn reads_join_proof(output: &Value) -> bool {
    output
        == &json!({"body":{"kind":"solid"},"boolean":{"kind":"apply",
        "op":{"kind":"join"},"targets":{"kind":"selected","at":{"kind":"input"},
        "picks":{"kind":"unread"}}}})
}

/// Why a target stays unread in a design that can hold bodies of other components.
pub(super) const OTHER_COMPONENTS: &str =
    "its target body isn't stated in the file, and a body of another component could be the target";

/// Whether all steps that can build a body belong to one component. A sketch or datum
/// of another component builds none, so it does not hide whose the saved bodies are.
pub(super) fn one_component_builds(plan: &Plan) -> bool {
    let mut builders = plan.owners.iter().filter(|(id, _)| {
        !matches!(
            step_operation(id, plan).and_then(kind),
            Some("sketch" | "datum")
        )
    });
    let first = builders.next().map(|(_, owner)| owner);
    builders.all(|(_, owner)| Some(owner) == first)
}

/// Whether a body of another component can exist beside the feature's own. The component that
/// owns a step does not say whose body the step changes, so such a body can be its target.
pub(super) fn other_components_may_build(plan: &Plan) -> bool {
    plan.split_out || !one_component_builds(plan)
}

/// Whether the timeline alone proves one body before a feature whose source stores no input
/// state. A stored state always decides over the timeline.
///
/// After a possible split the saved bodies confirm one body only if no piece went missing
/// later. The feature itself may remove a piece: it then took that piece as a target, and the
/// writer still requires exactly one rebuilt body before a hole. A later hole may remove a
/// piece that a cut or join left. Where only holes could have split the body, this assumes
/// that no later hole removes one of the pieces completely.
pub(super) fn sole_body_without_state(feature: &str, plan: &Plan) -> bool {
    let Some(position) = plan.positions.get(feature) else {
        return false;
    };
    if other_components_may_build(plan)
        || plan
            .input_topologies
            .iter()
            .any(|state| text(state, "input_of") == Some(feature))
    {
        return false;
    }
    let Some(before) = stated_bodies(plan, Some(*position)) else {
        return false;
    };
    if before.count != 1 {
        return false;
    }
    // After a possible split a saved sheet may come from a step that states no result form
    // and is counted as a body, so the saved solids no longer show how many pieces there are.
    if before.may_split && plan.saves_sheet && !every_result_states_solid(plan) {
        return false;
    }
    // The saved bodies only contradict or confirm the timeline. They never say how many
    // bodies an earlier step met.
    let all = stated_bodies(plan, None);
    // A general body is not proven to be a solid or a sheet, so it can be one more solid.
    // It never confirms a count: after a possible split it may be one of the pieces.
    let general = plan.saved_general_count;
    match (plan.final_body_count, all) {
        (Some(saved), Some(all)) if before.may_split => {
            general == 0
                && saved == all.count
                && later_steps_keep_pieces(*position, !before.split_by_boolean, plan)
        }
        (Some(saved), Some(all)) => saved
            .checked_add(general)
            .is_some_and(|possible| possible <= all.count),
        _ => !before.may_split,
    }
}

/// Whether every step that starts a body states that the body is a solid.
fn every_result_states_solid(plan: &Plan) -> bool {
    plan.positions.keys().all(|id| {
        step_operation(id, plan).is_none_or(|operation| {
            operation.pointer("/value/output/boolean").and_then(kind) != Some("new_body")
                || operation.pointer("/value/output/body").and_then(kind) == Some("solid")
        })
    })
}

/// Whether no step after `position` can join two pieces of a body or remove a whole piece, so
/// the saved bodies also count the pieces that a step before `position` left. A hole can remove
/// a small piece, so a later hole counts as safe only where `holes_only` could split the body.
fn later_steps_keep_pieces(position: usize, holes_only: bool, plan: &Plan) -> bool {
    plan.positions
        .iter()
        .filter(|(_, at)| **at > position)
        .all(|(id, _)| {
            let Some(operation) = step_operation(id, plan) else {
                return false;
            };
            match kind(operation) {
                Some("sketch" | "datum" | "fillet" | "chamfer") => true,
                Some("hole") => {
                    holes_only
                        || plan
                            .features
                            .get(id)
                            .is_some_and(|row| matches!(super::suppressed(row), Ok(Some(true))))
                }
                Some("extrude" | "revolve") => {
                    operation.pointer("/value/output/boolean").and_then(kind) == Some("new_body")
                        || plan
                            .features
                            .get(id)
                            .is_some_and(|row| matches!(super::suppressed(row), Ok(Some(true))))
                }
                _ => false,
            }
        })
}

/// The bodies that the steps of a timeline state.
struct StatedBodies {
    count: usize,
    /// A join, cut, or hole can leave its one body in separate pieces.
    may_split: bool,
    /// A join, cut, or intersection could have done it, not only holes.
    split_by_boolean: bool,
}

/// The bodies that the steps before `end`, or all steps, state. `None` where a step's effect on
/// the bodies is not known, or the source doesn't say whether the step is active.
fn stated_bodies(plan: &Plan, end: Option<usize>) -> Option<StatedBodies> {
    let mut steps: Vec<_> = plan
        .positions
        .iter()
        .filter(|(_, position)| end.is_none_or(|end| **position < end))
        .collect();
    steps.sort_by_key(|(_, position)| **position);
    let mut bodies = StatedBodies {
        count: 0,
        may_split: false,
        split_by_boolean: false,
    };
    for (id, _) in steps {
        let operation = step_operation(id, plan)?;
        // Sketches and datums cannot add a body, suppressed or not.
        if matches!(kind(operation), Some("sketch" | "datum")) {
            continue;
        }
        if super::suppressed(plan.features.get(id)?).ok()?? {
            continue;
        }
        match kind(operation)? {
            "extrude" | "revolve" if operation.pointer("/value/profile").is_some() => {
                // A sheet is not a body that a solid cut or a hole can take, and the saved
                // count holds solids only.
                if operation
                    .pointer("/value/output/body")
                    .is_some_and(|body| kind(body) != Some("solid"))
                {
                    return None;
                }
                let boolean = operation.pointer("/value/output/boolean")?;
                match (kind(boolean)?, boolean.get("op").and_then(kind)) {
                    ("new_body", _) => bodies.count = bodies.count.checked_add(1)?,
                    ("apply", Some("join" | "cut" | "intersect")) if bodies.count == 1 => {
                        bodies.may_split = true;
                        bodies.split_by_boolean = true;
                    }
                    _ => return None,
                }
            }
            "fillet" | "chamfer" if bodies.count == 1 => {}
            "hole" if bodies.count == 1 => bodies.may_split = true,
            _ => return None,
        }
    }
    Some(bodies)
}

fn step_operation<'p>(id: &str, plan: &'p Plan) -> Option<&'p Value> {
    plan.features.get(id)?.pointer("/definition/operation")
}

/// An unread join is unambiguous only before any possible body-producing feature.
/// Unknown earlier operations count as possible bodies; never infer emptiness from
/// a failed projection or from missing topology caches.
pub(super) fn extrude_op(
    output: &Value,
    feature: &str,
    plan: &Plan,
) -> Result<&'static str, String> {
    let Some(boolean) = output.get("boolean") else {
        return required_op(output);
    };
    if kind(boolean) == Some("apply")
        && boolean
            .pointer("/targets/picks/kind")
            .and_then(Value::as_str)
            == Some("named")
    {
        return input_op(output, feature, plan);
    }
    if let Ok(op) = input_op(output, feature, plan) {
        return Ok(op);
    }
    if kind(boolean) != Some("apply")
        || boolean.get("op").and_then(kind) != Some("join")
        || boolean
            .pointer("/targets/picks/kind")
            .and_then(Value::as_str)
            != Some("unread")
    {
        return required_op(output);
    }
    if reads_join_proof(output) && plan.proven_joins.contains_key(feature) {
        return Ok("join");
    }
    let refusal = "unread join targets are not supported yet when an earlier body may exist";
    let position = plan.positions.get(feature).ok_or(refusal)?;
    let earlier_body = plan.positions.iter().any(|(id, earlier)| {
        earlier < position
            && plan.owners.get(id) == plan.owners.get(feature)
            && !matches!(
                plan.features
                    .get(id)
                    .and_then(|f| f.pointer("/definition/operation"))
                    .and_then(kind),
                Some("sketch" | "datum")
            )
    });
    let cached_body = plan.input_topologies.iter().any(|state| {
        state.get("input_of").and_then(Value::as_str) == Some(feature)
            && state
                .get("bodies")
                .and_then(Value::as_array)
                .is_some_and(|b| !b.is_empty())
    });
    if earlier_body || cached_body {
        return Err(refusal.into());
    }
    if output.get("body") != Some(&json!({"kind":"solid"}))
        || boolean
            != &json!({"kind":"apply", "op":{"kind":"join"},
            "targets":{"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}}})
    {
        return Err("unread join targets with these output settings are not supported yet".into());
    }
    Ok("new_body")
}

/// The operation of an extrude whose Boolean takes part with some of the input bodies only, or
/// with bodies the design does not name. Named ones are kept in `row` for the mapper to limit
/// the step to; the stored bodies after the step show whether it took the right ones.
fn partial_op(
    output: &Value,
    feature: &str,
    plan: &Plan,
    row: &mut Map<String, Value>,
) -> Option<&'static str> {
    let boolean = output.get("boolean").filter(|v| kind(v) == Some("apply"))?;
    let mut selection = boolean.get("targets")?.clone();
    let mut unscoped = output.clone();
    unscoped
        .get_mut("boolean")?
        .as_object_mut()?
        .remove("targets");
    let op = operation_of(&unscoped).ok()??;
    selection.as_object_mut()?.remove("kind");
    // A pick of a body that was split since resolves to every piece, and all of them take part.
    // Taking part twice is taking part: a body picked again adds nothing.
    let mut picked: Vec<Value> = Vec::new();
    let mut split = std::collections::BTreeSet::new();
    if let Some(picks) = selection
        .pointer_mut("/picks/value")
        .and_then(Value::as_array_mut)
    {
        let mut single = Vec::new();
        for pick in picks.drain(..) {
            let Some(pieces) = pick
                .get("resolved")
                .and_then(Value::as_array)
                .filter(|pieces| !pieces.is_empty())
                .filter(|pieces| pieces.iter().all(|piece| kind(piece) == Some("body")))
            else {
                single.push(pick);
                continue;
            };
            if pieces.len() > 1 {
                split.extend(
                    pieces
                        .iter()
                        .filter_map(|piece| payload(piece).as_str())
                        .map(str::to_owned),
                );
            }
            for piece in pieces {
                if picked.contains(piece) {
                    continue;
                }
                picked.push(piece.clone());
                let mut one = pick.clone();
                if let Some(fields) = one.as_object_mut() {
                    fields.insert("resolved".to_owned(), json!([piece]));
                }
                single.push(one);
            }
        }
        *picks = single;
    }
    match super::body::input_bodies(&selection, feature, plan) {
        Ok(bodies) => {
            let mut targets = json!({"kind": "bodies", "value": bodies});
            if !split.is_empty() {
                targets["pieces"] = json!(split);
            }
            row.insert("targets".to_owned(), targets);
        }
        // Picks that name something unknown must not turn into every body the step touches.
        Err(_) if selection.pointer("/picks/kind").and_then(Value::as_str) == Some("named") => {
            return None;
        }
        Err(_) => {}
    }
    Some(op)
}

/// Whether the output is a solid. A form the design leaves unstated is left unstated.
fn solid(output: &Value) -> Result<Option<bool>, String> {
    match output.get("body").and_then(kind) {
        None => Ok(None),
        Some("solid") => Ok(Some(true)),
        Some("sheet") => Ok(Some(false)),
        Some(other) => Err(format!("a {other} result is not projected yet")),
    }
}

/// Whether the design states a value: present, and not null or empty.
pub(super) fn stated(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        _ => true,
    }
}

/// Refuses every stated operand outside `known`, the operand keys the projection understands
/// for the operation. A key in `named` is refused with its own description; any other stated
/// key is refused by name, so an operand added to the design later is refused, not ignored.
pub(super) fn refuse_stated(
    operation: &Value,
    known: &[&str],
    named: &[(&str, &str)],
) -> Result<(), String> {
    let Some(fields) = operation.as_object() else {
        return Err("its operation is malformed".to_owned());
    };
    if operation
        .pointer("/resolution/reason")
        .and_then(Value::as_str)
        == Some(super::native_picks::DISAGREEMENT)
    {
        return Err(super::native_picks::DISAGREEMENT.to_owned());
    }
    for (key, what) in named {
        if fields.get(*key).is_some_and(stated) {
            return Err(format!("it states {what}, which is not projected yet"));
        }
    }
    for (key, value) in fields {
        if !known.contains(&key.as_str()) && stated(value) {
            return Err(format!("it states {key}, which is not projected yet"));
        }
    }
    Ok(())
}

/// The operand keys of an extrusion that the projection reads or ignores by design.
pub(super) const EXTRUDE_KEYS: &[&str] = &[
    "profile",
    "direction",
    "origin",
    "span",
    "draft",
    "output",
    "native_options",
    "source_settings",
    "outside",
];

/// The operand keys of a revolution that the projection reads or ignores by design.
pub(super) const REVOLVE_KEYS: &[&str] = &[
    "profile",
    "axis",
    "span",
    "output",
    "native_options",
    "source_settings",
];

/// The one native pick of a profile that resolves to a face, with the source's own record of
/// the profile beside it. Neither the record nor a witness adds to that resolved identity.
fn native_face_pick(selection: &Value) -> Option<&Value> {
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input")
        || selection.get("native").is_some()
    {
        return None;
    }
    let picks = selection.get("picks")?;
    if kind(picks) != Some("named") {
        return None;
    }
    let [pick] = payload(picks).as_array()?.as_slice() else {
        return None;
    };
    if pick.pointer("/target/kind").and_then(Value::as_str) != Some("native") {
        return None;
    }
    let [face] = pick.get("resolved")?.as_array()?.as_slice() else {
        return None;
    };
    (kind(face) == Some("face")).then_some(pick)
}

/// The boundary of the one face a native profile pick resolves to, which is the profile. The
/// recorded surface of that face proves it is a plane: a profile is a planar region of the
/// state before the feature.
fn native_face_profile(pick: &Value, feature: &str, plan: &Plan) -> Result<Value, String> {
    refuse_stated(pick, &["target", "resolved", "witness", "native"], &[])?;
    let face = pick
        .pointer("/resolved/0/value")
        .and_then(Value::as_str)
        .filter(|face| !face.is_empty())
        .ok_or("its profile face identity is missing")?;
    let mut states = plan
        .input_topologies
        .iter()
        .filter(|state| text(state, "input_of") == Some(feature));
    let state = states.next().ok_or("its input topology is missing")?;
    if states.next().is_some() {
        return Err("its input topology is ambiguous".into());
    }
    let held = state
        .get("faces")
        .and_then(Value::as_array)
        .ok_or("its input faces are missing")?;
    if !held.iter().any(|id| id.as_str() == Some(face)) {
        return Err("its profile face is not resolved in its input topology".into());
    }
    let surface = state
        .get("face_geometry")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .find(|row| row.get("face").and_then(Value::as_str) == Some(face))
        })
        .and_then(|row| row.get("surface"))
        .ok_or("its profile face has no recorded surface, so its shape is not proven")?;
    if kind(surface) != Some("plane") {
        return Err(format!(
            "its profile face is a {}, not a plane, so its boundary is no planar profile",
            kind(surface).unwrap_or("unknown").replace('_', " ")
        ));
    }
    Ok(
        json!({"kind":"historical","value":{"state":state.get("id"),"faces":[face],"native":"design input faces"}}),
    )
}

/// Face profiles retain their input membership proof; sketch profiles retain their carrier.
// Preserve an explicitly native profile as a refusal operand, rather than losing
// the entire extrude and the stored-body fallback diagnostics with it.
fn native_profile(selection: &Value) -> Option<Value> {
    if selection.pointer("/at/kind")?.as_str()? != "input" || selection.get("native").is_some() {
        return None;
    }
    let picks = selection.get("picks")?;
    if kind(picks) != Some("named") {
        return None;
    }
    let picks = payload(picks).as_array()?;
    if picks.len() != 1 {
        return None;
    }
    let pick = picks.first()?;
    // Only the target and the source's name for it: resolved identities, contexts and
    // domains are other operands, which a bare native profile would lose.
    if pick
        .as_object()?
        .keys()
        .any(|key| !matches!(key.as_str(), "target" | "native"))
    {
        return None;
    }
    let text = super::json::native_pick_text(pick)?;
    // Some readers retain the complete historical operand in a native pick.
    // Keep its stored state and fallback names rather than substituting input topology.
    if text.len() <= 100_000 {
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            if kind(&value) == Some("historical_faces")
                && value.pointer("/value/state").is_some_and(Value::is_string)
                && value
                    .pointer("/value/faces")
                    .and_then(Value::as_array)
                    .is_some_and(|faces| {
                        !faces.is_empty()
                            && faces.len() <= 10_000
                            && faces.iter().all(Value::is_string)
                    })
                && value
                    .pointer("/value/native")
                    .and_then(Value::as_array)
                    .is_some_and(|names| {
                        names.len() <= 10_000 && names.iter().all(Value::is_string)
                    })
            {
                return Some(value);
            }
        }
    }
    Some(json!({"kind":"native","value":text}))
}

// A bare feature-result pick names its producer, not a sketch inferred from it.
// Preserve that identity so the mapper checks its earlier active planar mapping.
fn feature_profile(selection: &Value) -> Option<&str> {
    if selection.as_object()?.len() != 2
        || selection.pointer("/at/kind")?.as_str()? != "input"
        || selection.pointer("/picks/kind")?.as_str()? != "named"
    {
        return None;
    }
    let [pick] = selection.pointer("/picks/value")?.as_array()?.as_slice() else {
        return None;
    };
    if pick.as_object()?.len() != 1 {
        return None;
    }
    let target = pick.get("target")?;
    (kind(target) == Some("feature_result"))
        .then(|| payload(target).as_str())
        .flatten()
}

/// A native pick within a sketch, with that sketch and the row that carries it: the pick names
/// curves the sketch no longer has, or a region nothing tells from the others.
fn native_in_sketch(
    selection: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
) -> Option<(Value, Vec<String>)> {
    let picks = selection.pointer("/picks/value")?.as_array()?;
    let mut sketch = None;
    let mut names = Vec::new();
    for pick in picks {
        // What the source calls the pick: a text, or the numbers of its own records.
        names.push(match super::json::native_pick_text(pick) {
            Some(name) => name.to_owned(),
            None => payload(pick.pointer("/native/value")?).to_string(),
        });
        let within = pick.pointer("/target/value/within")?;
        let named = payload(within)
            .as_str()
            .filter(|_| kind(within) == Some("sketch"))?;
        if sketch.is_some_and(|sketch| sketch != named) {
            return None;
        }
        sketch = Some(named);
    }
    let sketch = sketch?;
    let carrier = carrier(sketch, feature, plan, sketches).ok()?;
    Some((
        json!({"kind": "sketch_selection", "value": {"sketch": sketch, "selections": names}}),
        vec![carrier.to_owned()],
    ))
}

/// The sketch regions of a selection that names faces of a body beside them, without the faces.
fn regions_beside_faces(selection: &Value) -> Option<Value> {
    let picks = selection.pointer("/picks/value")?.as_array()?;
    let is_region = |pick: &&Value| {
        pick.pointer("/target/kind").and_then(Value::as_str) == Some("sketch_region")
    };
    let is_face = |pick: &Value| {
        pick.get("resolved")
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                !rows.is_empty() && rows.iter().all(|row| kind(row) == Some("face"))
            })
    };
    let (regions, others): (Vec<&Value>, Vec<&Value>) = picks.iter().partition(is_region);
    if regions.is_empty() || others.is_empty() || !others.into_iter().all(is_face) {
        return None;
    }
    let mut named = selection.clone();
    *named.pointer_mut("/picks/value")? = json!(regions);
    Some(named)
}

/// The faces a selection rule came to, as faces picked one by one. `None` when the source does
/// not say which face each of them is.
fn faces_of_rule(selection: &Value) -> Option<Value> {
    let picks = selection
        .get("picks")
        .filter(|picks| kind(picks) == Some("rule"))?;
    let found = payload(picks).get("resolved")?.as_array()?;
    let known = |pick: &Value| {
        let faces = pick.get("resolved").and_then(Value::as_array);
        faces.is_some_and(|faces| {
            !faces.is_empty() && faces.iter().all(|face| kind(face) == Some("face"))
        })
    };
    if found.is_empty() || !found.iter().all(known) {
        return None;
    }
    let mut named = selection.clone();
    *named.get_mut("picks")? = json!({"kind": "named", "value": found});
    Some(named)
}

/// A feature's profile. `several` says that it takes one stated boundary that is several
/// regions side by side.
pub(super) fn swept_profile(
    selection: Option<&Value>,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    several: bool,
) -> Result<(Value, Vec<String>), String> {
    if let Some(selected) = plan.spatial_profiles.selection(feature, plan) {
        return selected;
    }
    if let Some(producer) = selection.and_then(feature_profile) {
        return Ok((
            json!({"kind":"feature","value":producer}),
            vec![producer.to_owned()],
        ));
    }
    if let Some(pick) = selection.and_then(native_face_pick) {
        return Ok((native_face_profile(pick, feature, plan)?, Vec::new()));
    }
    if let Some(native) = selection.and_then(native_profile) {
        // The bodies stored on both sides of the step can tell which region of the sketch it is.
        let measured = selection
            .filter(|_| kind(&native) == Some("native"))
            .filter(|_| plan.recorded_extrudes.contains(feature))
            .and_then(|selection| native_in_sketch(selection, feature, plan, sketches));
        return Ok(measured.unwrap_or((native, Vec::new())));
    }
    if let Some(faces) = selection.and_then(faces_of_rule) {
        return Ok((
            super::body::historical(Some(&faces), feature, plan)?,
            Vec::new(),
        ));
    }
    if selection
        .and_then(|v| v.pointer("/picks/value"))
        .and_then(Value::as_array)
        .is_some_and(|picks| picks.iter().any(|pick| pick.get("resolved").is_some()))
    {
        return Ok((
            super::body::historical(selection, feature, plan)?,
            Vec::new(),
        ));
    }
    let (sketch, carrier) = profile(selection, feature, plan, sketches)?;
    let selection = sketches.profile_selection(selection.unwrap_or(&Value::Null), sketch)?;
    let mut selected = sketches.selected_regions(&selection, sketch, several);
    // A failed boundary proof is not an editable sweep operand. Retain its
    // specific refusal instead of counting the feature as successfully projected.
    if let Some(region) = selected
        .pointer("/value/regions")
        .and_then(Value::as_array)
        .and_then(|regions| {
            regions
                .iter()
                .find(|region| kind(region) == Some("unresolved"))
        })
    {
        return Err(region
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("its selected region boundary is not resolved")
            .to_owned());
    }

    // Complete, hole-free boundaries use the legacy profile mapper's nesting proof,
    // regardless of the curve kinds. Trimmed regions retain their boundary proof.
    selected = super::sketch::whole_loops_as_profiles(selected);
    Ok((selected, vec![carrier.to_owned()]))
}

/// Restates an extrude's taper on the sides of its projected extent.
fn extrude_draft(
    draft: &Value,
    span: Option<&Value>,
    row: &mut Map<String, Value>,
    binder: &Binder<'_>,
) -> Result<(), String> {
    const UNSUPPORTED: &str =
        "this taper's neutral plane, inner loops, or span is not supported yet";
    let _: cadmpeg_ir::design::ops::swept::ExtrudeDraft = serde_json::from_value(draft.clone())
        .map_err(|error| format!("its taper is not completely readable: {error}"))?;
    if draft.get("neutral").and_then(Value::as_str) != Some("origin") {
        return Err(UNSUPPORTED.into());
    }
    match draft.pointer("/holes/kind").and_then(Value::as_str) {
        Some("with_region") => {}
        Some("with_outer") => {
            row.insert("inner_wire_taper".into(), json!("same_as_outer"));
        }
        _ => return Err(UNSUPPORTED.into()),
    }
    // CADIR's positive draft narrows material; the writer's positive taper grows it
    // outward. Convert the convention once for each travel side.
    let angle = |key: &str| {
        draft
            .get(key)
            .map(|value| binder.number(value).map(|angle| 0.0 - angle))
            .transpose()
    };
    let (to_end, to_start) = (angle("end")?, angle("start")?);
    let span = span.ok_or(UNSUPPORTED)?;
    let from_start = span.pointer("/end/kind").and_then(Value::as_str) == Some("at_origin");
    let extent = row
        .get_mut("extent")
        .and_then(Value::as_object_mut)
        .ok_or(UNSUPPORTED)?;
    let drafted = |side: Option<Value>, angle: f64| -> Result<Value, String> {
        let mut side = side.ok_or(UNSUPPORTED)?;
        side.as_object_mut()
            .ok_or(UNSUPPORTED)?
            .insert("draft".into(), json!(angle));
        Ok(side)
    };
    match extent.get("kind").and_then(Value::as_str) {
        Some("one_sided") => {
            if !from_start
                && span.pointer("/end/kind").and_then(Value::as_str) == Some("amount")
                && binder.number(span.pointer("/end/value").ok_or(UNSUPPORTED)?)? <= 0.0
            {
                return Err("a taper against the profile normal is not supported yet".into());
            }
            let angle = if from_start { to_start } else { to_end };
            let side = drafted(
                extent.remove("side"),
                angle.ok_or("its taper angle is not resolved")?,
            )?;
            extent.insert("side".into(), side);
        }
        Some("symmetric") => {
            let angle = to_end.ok_or("its taper angle is not resolved")?;
            let side = extent.remove("side");
            // Two unbounded ends that each state a taper stay independent sides.
            match to_start {
                Some(other) if span.get("kind").and_then(Value::as_str) == Some("between") => {
                    extent.insert("kind".into(), json!("two_sided"));
                    extent.insert("first".into(), drafted(side.clone(), angle)?);
                    extent.insert("second".into(), drafted(side, other)?);
                }
                _ => {
                    extent.insert("side".into(), drafted(side, angle)?);
                }
            }
        }
        Some("two_sided") => {
            let first = drafted(extent.remove("first"), to_end.unwrap_or(0.0))?;
            let second = drafted(extent.remove("second"), to_start.unwrap_or(0.0))?;
            extent.insert("first".into(), first);
            extent.insert("second".into(), second);
        }
        _ => return Err(UNSUPPORTED.into()),
    }
    Ok(())
}

/// Name the unsupported wire variant and schema fields, without operand values.
pub(super) fn extrusion_direction_refusal(direction: &Value) -> String {
    let fields = |value: &Value| {
        let mut names = value
            .as_object()
            .map(|fields| fields.keys().map(String::as_str).collect::<Vec<_>>())
            .unwrap_or_default();
        names.sort_unstable();
        names.join(", ")
    };
    format!(
        "its extrusion direction kind {} is not supported yet (fields: [{}]; payload fields: [{}])",
        kind(direction).unwrap_or("unstated"),
        fields(direction),
        fields(payload(direction)),
    )
}

/// Normalize without overflowing or underflowing the source vector's length.
fn extrusion_unit(v: [f64; 3]) -> Result<[f64; 3], String> {
    if !v.iter().all(|part| part.is_finite()) {
        return Err("its extrusion vector or profile normal is not supported yet".into());
    }
    let scale = v
        .iter()
        .fold(0.0_f64, |largest, part| largest.max(part.abs()));
    if scale == 0.0 {
        return Err("its extrusion vector or profile normal is not supported yet".into());
    }
    let scaled = v.map(|part| part / scale);
    let [x, y, z] = scaled;
    let length = x.hypot(y).hypot(z);
    Ok(scaled.map(|part| part / length))
}

fn extrude(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Projection {
    // The mapper nests closed sketch loops alternately, matching this explicit rule.
    let mut operation = operation.clone();
    if operation.get("loops").and_then(Value::as_str) == Some("alternate") {
        if let Some(fields) = operation.as_object_mut() {
            fields.remove("loops");
        }
    }
    let operation = &operation;
    if let Some(mode) = operation.get("mode").filter(|v| !v.is_null()) {
        let name = mode.as_str().or_else(|| kind(mode)).unwrap_or("unresolved");
        return Err(format!(
            "its extrusion mode {name:.80} is not supported yet; its equivalence to a SolidCraft extrusion is not established"
        ));
    }
    refuse_stated(
        operation,
        EXTRUDE_KEYS,
        &[
            ("loops", "a loop nesting"),
            ("fit", "a profile fit"),
            ("sheet_cut", "a sheet cut"),
        ],
    )?;
    // A profile the source did not read is an unresolved profile, as for a revolve: the
    // mapper names it, and may stand in the stored result when the source proves the sketch
    // absent from its design.
    let (selected, dependencies) = match operation.get("profile") {
        Some(profile)
            if profile.pointer("/picks/kind").and_then(Value::as_str) == Some("unread") =>
        {
            (json!({"kind": "unresolved"}), Vec::new())
        }
        // The stored bodies on both sides of the step can still give the profile: the mapper
        // reads it from them, or refuses the native one by its reason.
        profile => match swept_profile(profile, feature, plan, sketches, true)
            .or_else(|reason| {
                // Those bodies then also judge a boundary closed over the rounding of its pieces.
                if !plan.recorded_extrudes.contains(feature) {
                    return Err(reason);
                }
                let closed = swept_profile(profile, feature, plan, &sketches.over_rounding(), true)
                    .map_err(|_| reason)?;
                plan.over_rounding.borrow_mut().insert(feature.to_owned());
                Ok(closed)
            })
            .or_else(|reason| {
                let regions = profile
                    .filter(|_| plan.recorded_extrudes.contains(feature))
                    .and_then(regions_beside_faces)
                    .ok_or_else(|| reason.clone())?;
                let read = swept_profile(Some(&regions), feature, plan, sketches, true)
                    .map_err(|_| reason)?;
                plan.beside_faces.borrow_mut().insert(feature.to_owned());
                Ok::<_, String>(read)
            }) {
            Err(reason) if plan.recorded_extrudes.contains(feature) => {
                let picked = profile.and_then(|it| native_in_sketch(it, feature, plan, sketches));
                picked.unwrap_or_else(|| {
                    // `refused` is what to say where those bodies do not give it either.
                    let native = json!({"kind": "native", "value": reason, "refused": reason});
                    (native, Vec::new())
                })
            }
            selected => selected?,
        },
    };
    let output = operation.get("output").unwrap_or(&Value::Null);
    let mut row = Map::new();
    if let Some(outside) = operation.get("outside") {
        row.insert("outside".to_owned(), outside.clone());
    }
    row.insert(
        "profile".to_owned(),
        // Spatial sections must reach the writer's source-body confirmation
        // path as spatial operands. A planar wrapper hides that requirement
        // from history admission even though the extrude mapper unwraps it.
        if matches!(
            kind(&selected),
            Some("spatial_sketch_profiles" | "spatial_sketch_pieces")
        ) {
            selected
        } else {
            json!({"kind": "planar", "value": selected})
        },
    );
    // The model row cannot leave a direction or a start out; what the design does not state
    // is written as the row's own unresolved state, which the mapper refuses by name.
    row.insert("start".to_owned(), json!({"kind": "unresolved"}));
    let mut reversed = match operation.get("direction") {
        None => None,
        // Pieces of 3D sketch curves give a plane, not which of its two sides is the front; only
        // the bodies stored on both sides of the step can tell a wrong one.
        Some(direction)
            if kind(direction) == Some("profile_normal")
                && plan.spatial_profiles.states_no_side(feature)
                && !plan.recorded_extrudes.contains(feature) =>
        {
            return Err("its direction is the normal of a 3D sketch profile that does not state which way it faces".into());
        }
        Some(direction) if kind(direction) == Some("profile_normal") => {
            match direction.get("reversed").map(literal) {
                None => Some(false),
                Some(Some(Value::Bool(state))) => Some(*state),
                Some(_) => {
                    return Err(
                        "its direction is bound to a parameter, which is not projected yet"
                            .to_owned(),
                    )
                }
            }
        }
        Some(direction) if kind(direction) == Some("along") => {
            // Resolve by sketch identity using the same frame as the profile mapper; a profile
            // of 3D sketch curves has the plane it was read in.
            let normal = match plan.spatial_profiles.normal(feature) {
                Some(normal) => Some(normal),
                None => {
                    let (sketch, _) = profile(operation.get("profile"), feature, plan, sketches)?;
                    sketches.normal(sketch)
                }
            }
            .ok_or("its profile normal is not resolved")?;
            let travel = direction
                .pointer("/direction/resolved")
                .and_then(vector)
                .ok_or("its extrusion vector is not resolved")?;
            let normal = extrusion_unit(normal)?;
            let travel = extrusion_unit(travel)?;
            let dot: f64 = normal.iter().zip(travel).map(|(a, b)| a * b).sum();
            // The design projector has no shared angular tolerance. Permit only
            // roundoff near parallel unit vectors, with a dot-product error of 1e-12.
            if dot.abs() >= 1.0 - 1e-12 {
                Some(dot < 0.0)
            } else {
                let angle = dot.clamp(-1.0, 1.0).acos().to_degrees();
                return Err(format!(
                    "its extrusion direction kind along is {angle:.9} degrees from the profile normal; oblique extrusion is not supported yet"
                ));
            }
        }
        Some(direction) => return Err(extrusion_direction_refusal(direction)),
    };
    match operation.get("origin") {
        None => {}
        Some(origin) if kind(origin) == Some("profile_plane") => {
            row.insert("start".to_owned(), json!({"kind": "profile_plane"}));
        }
        Some(origin) if kind(origin) == Some("faces") => {
            let origin = payload(origin);
            refuse_stated(origin, &["faces", "offset"], &[])?;
            let face = extent::faces(origin.get("faces"), feature, plan)?;
            let offset = origin
                .get("offset")
                .map(|v| binder.number(v))
                .transpose()?
                .unwrap_or(0.0);
            row.insert(
                "start".to_owned(),
                json!({"kind":"from_face","face":face,"offset":offset}),
            );
        }
        Some(origin) if kind(origin) == Some("plane") => {
            row.insert(
                "start".to_owned(),
                json!({"kind":"from_plane","plane":extent::plane(&extent::on_datum(payload(origin), feature, plan))?}),
            );
        }
        Some(origin) if kind(origin) == Some("offset") => {
            let offset = binder.number(payload(origin))?;
            // CADIR measures the origin along the stated direction; the model view
            // measures it along the sketch normal. Do this before a span against
            // the direction reverses travel: that does not move the origin.
            let offset = match reversed {
                Some(true) => -offset,
                Some(false) => offset,
                // Preserve the existing unresolved-direction refusal in the mapper.
                None => offset,
            };
            row.insert(
                "start".to_owned(),
                json!({"kind": "offset_profile_plane", "offset": offset}),
            );
        }
        Some(_) => {
            return Err(
                "its origin is not the profile plane, which is all that is projected yet"
                    .to_owned(),
            )
        }
    }
    if let Some(span) = operation.get("span") {
        let span = &extent::ending_on_datums(span, feature, plan);
        let heights = plan.symmetric_heights.get(feature);
        let span = &extent::measured(span, heights.map(Vec::as_slice), binder);
        let (extent, against) = extent::extrude_selected(span, binder, |selection| {
            extent::faces(Some(selection), feature, plan)
        })?;
        row.insert("extent".to_owned(), extent);
        if against {
            let Some(state) = reversed else {
                return Err(
                    "its direction is not stated, so a span against it cannot be placed".to_owned(),
                );
            };
            reversed = Some(!state);
        }
    }
    if let Some(draft) = operation.get("draft") {
        extrude_draft(draft, operation.get("span"), &mut row, binder)?;
    }
    match reversed {
        Some(true) => {
            row.insert(
                "direction".to_owned(),
                json!({"kind": "reversed_profile_normal"}),
            );
        }
        Some(false) => {
            row.insert("direction".to_owned(), json!({"kind": "profile_normal"}));
        }
        None => {
            row.insert("direction".to_owned(), json!({"kind": "unresolved"}));
        }
    }
    // The writer tries both sides of such a plane against the recorded bodies.
    if operation.get("direction").and_then(kind) == Some("profile_normal")
        && plan.spatial_profiles.states_no_side(feature)
    {
        if let Some(Value::Object(direction)) = row.get_mut("direction") {
            direction.insert("side".to_owned(), json!("unstated"));
        }
    }
    let op = match extrude_op(output, feature, plan) {
        Err(reason) if plan.recorded_extrudes.contains(feature) => {
            let op = partial_op(output, feature, plan, &mut row);
            op.ok_or(reason)?
        }
        op => op?,
    };
    row.insert("op".to_owned(), json!(op));
    if let Some(solid) = solid(output)? {
        row.insert("solid".to_owned(), json!(solid));
    }
    if !row.contains_key("extent") {
        return Err("it states no extent".to_owned());
    }
    Ok((json!({"kind": "extrude", "value": row}), dependencies))
}

fn revolve(
    operation: &Value,
    feature: &str,
    plan: &Plan,
    sketches: &Sketches<'_>,
    binder: &Binder<'_>,
) -> Projection {
    // The mapper nests closed sketch loops alternately, matching this explicit rule.
    let mut operation = operation.clone();
    if operation.get("loops").and_then(Value::as_str) == Some("alternate") {
        if let Some(fields) = operation.as_object_mut() {
            fields.remove("loops");
        }
    }
    let operation = &operation;
    refuse_stated(
        operation,
        REVOLVE_KEYS,
        &[("loops", "a loop nesting"), ("fit", "a profile fit")],
    )?;
    let (selected, mut dependencies) = match operation.get("profile") {
        Some(profile)
            if profile.pointer("/picks/kind").and_then(Value::as_str) != Some("unread") =>
        {
            swept_profile(Some(profile), feature, plan, sketches, true)?
        }
        _ => (json!({"kind":"unresolved"}), Vec::new()),
    };
    let output = operation.get("output").unwrap_or(&Value::Null);
    let mut construction = Map::new();
    if let Some(settings) = operation.get("source_settings").and_then(Value::as_object) {
        for key in [
            "face_maker_class",
            "fuse_order",
            "allow_multi_profile_faces",
        ] {
            if let Some(setting) = settings.get(&format!("freecad:{key}")) {
                let value = setting
                    .get("value")
                    .and_then(literal)
                    .ok_or("its revolve construction option is not resolved")?;
                construction.insert(key.to_owned(), value.clone());
            }
        }
    }
    // A revolve names its profile without the planar wrapper an extrude puts around it.
    construction.insert("profile".to_owned(), selected);
    if let Some(axis) = operation.get("axis") {
        // The design states a construction; only what it resolved to is read.
        let resolved = axis.get("resolved");
        let origin = resolved
            .and_then(|axis| axis.get("origin"))
            .and_then(vector);
        let direction = resolved
            .and_then(|axis| axis.get("direction"))
            .and_then(vector);
        if let (Some(origin), Some(direction)) = (origin, direction) {
            let mut projected = json!({"origin": xyz(origin), "direction": xyz(direction)});
            if let Some(inputs) = axis.get("inputs").and_then(Value::as_array) {
                if let [input] = inputs.as_slice() {
                    if input.pointer("/role/subject").and_then(Value::as_str) == Some("whole")
                        && input.pointer("/role/relation/kind").and_then(Value::as_str)
                            == Some("coincident")
                        && input.pointer("/reference/kind").and_then(Value::as_str) == Some("picks")
                        && input
                            .pointer("/reference/value/picks/value")
                            .and_then(Value::as_array)
                            .is_some_and(|picks| {
                                !picks.is_empty()
                                    && picks.iter().all(|pick| {
                                        pick.pointer("/target/kind").and_then(Value::as_str)
                                            == Some("sketch_entity")
                                    })
                            })
                    {
                        let selection = input
                            .pointer("/reference/value")
                            .ok_or("its axis selection is missing")?;
                        let (sketch, carrier) = profile(Some(selection), feature, plan, sketches)
                            .map_err(|reason| {
                            format!("its revolve axis sketch reference is not projected: {reason}")
                        })?;
                        if !dependencies.iter().any(|id| id == carrier) {
                            dependencies.push(carrier.to_owned());
                        }
                        let picks = selection
                            .pointer("/picks/value")
                            .and_then(Value::as_array)
                            .ok_or("its axis curves are missing")?;
                        let curves: Result<Vec<_>, _> = picks
                            .iter()
                            .map(|pick| {
                                if pick.pointer("/target/kind").and_then(Value::as_str)
                                    != Some("sketch_entity")
                                {
                                    return Err("its axis does not name sketch curves");
                                }
                                pick.pointer("/target/value")
                                    .cloned()
                                    .ok_or("its axis curve is missing")
                            })
                            .collect();
                        let curves = curves?;
                        if let Some(object) = projected.as_object_mut() {
                            object.insert(
                                "reference".to_owned(),
                                json!({"kind":"sketch_curves","value":{"sketch":sketch,"curves":curves}}),
                            );
                        }
                    }
                }
            }
            construction.insert("axis".to_owned(), projected);
        }
    }
    if let Some(span) = operation.get("span") {
        construction.insert("extent".to_owned(), extent::revolve(span, binder)?);
    }
    if let Some(solid) = solid(output)? {
        construction.insert("solid".to_owned(), json!(solid));
    }
    if let Some(missing) = ["profile", "axis", "extent"].into_iter().find(|key| {
        construction
            .get(*key)
            .is_none_or(|v| kind(v) == Some("unresolved"))
    }) {
        construction.insert("kind".into(), json!(missing));
    }
    let mut row = Map::new();
    row.insert(
        "construction".to_owned(),
        json!({"kind": if construction.get("profile").is_some_and(|p| kind(p) != Some("unresolved")) && construction.contains_key("axis") && construction.contains_key("extent") {"resolved"} else {"unresolved"}, "value": construction}),
    );
    // Surface revolves do not write a Boolean operation, so only solid results can use
    // the proof that omitting targets preserves an apply operation.
    let op = if output.get("body").and_then(kind) == Some("sheet") {
        required_op(output)?
    } else {
        input_op(output, feature, plan)?
    };
    row.insert("op".to_owned(), json!(op));
    Ok((json!({"kind": "revolve", "value": row}), dependencies))
}

/// Every blend container uses the same corner semantics, including controls, sets,
/// sections and legacy groups. Validate before admitting the field through its gate.
fn refuse_blend_stated(
    kind: &str,
    operation: &Value,
    known: &[&str],
    named: &[(&str, &str)],
) -> Result<(), String> {
    if let Some(style) = operation.get("corner_style").filter(|v| !v.is_null()) {
        // SolidCraft's ordinary fillet already uses rolling-ball corners.
        // Keep other corner treatments explicit rather than silently dropping them.
        match (kind, super::json::kind(style)) {
            ("fillet", Some("rolling_ball")) => {}
            ("fillet", Some("setback")) => {
                return Err("setback fillet corners are not supported yet".into());
            }
            // The source's default chamfer corner is what SolidCraft's ordinary chamfer does.
            ("chamfer", Some("native")) => match style.get("value").and_then(Value::as_str) {
                Some("f3d:chamfer") => {}
                Some("f3d:miter") => {
                    return Err("mitered chamfer corners are not supported yet".into());
                }
                Some("f3d:blend") => {
                    return Err("blended chamfer corners are not supported yet".into());
                }
                _ => return Err("its corner style is not supported yet".into()),
            },
            _ => return Err("its corner style is not supported yet".into()),
        }
    }
    let mut known = known.to_vec();
    known.push("corner_style");
    refuse_stated(operation, &known, named)
}

/// Preserve resolved blend groups; never infer historical picks from the final body.
fn blend(
    kind: &str,
    operation: &Value,
    feature: &str,
    topologies: &[Value],
    after: Option<&Value>,
    unevaluated: bool,
    binder: &Binder<'_>,
) -> Projection {
    if let Some(propagation) = operation.pointer("/source_settings/dutchman:tangent_propagation") {
        if !matches!(
            propagation.pointer("/value/value").and_then(Value::as_str),
            Some("off" | "resolved")
        ) {
            return Err("its tangent propagation is not a resolved complete edge list yet".into());
        }
    }
    // Current cadmpeg writes typed sets; normalize only the operands this reader
    // can represent, then use the same topology and dimension checks below.
    if let Some(sets) = operation.get("sets").and_then(Value::as_array) {
        refuse_blend_stated(
            kind,
            operation,
            &[
                "sets",
                "controls",
                "corner_style",
                "native_options",
                "source_settings",
            ],
            &[],
        )?;
        if let Some(controls) = operation.get("controls") {
            let mut known = vec!["corners", "limits", "transitions"];
            // The source's default edge overflow is what SolidCraft's ordinary fillet does.
            if controls.get("overflow").and_then(super::json::kind) == Some("default") {
                known.push("overflow");
            }
            refuse_blend_stated(kind, controls, &known, &[])?;
            for field in ["corners", "limits", "transitions"] {
                if controls
                    .get(field)
                    .and_then(Value::as_array)
                    .is_some_and(|v| !v.is_empty())
                {
                    return Err(format!("its blend {field} are not supported yet"));
                }
            }
        }
        let mut groups = Vec::new();
        let mut flip = None;
        for set in sets {
            let mut row =
                json!({"edges": set.get("edges").ok_or("its input edges are not given")?});
            let size = if kind == "fillet" {
                refuse_blend_stated(kind, set, &["kind", "edges", "section", "hold"], &[])?;
                if super::json::kind(set) != Some("edges") {
                    return Err("face blends are not supported yet".into());
                }
                if set
                    .get("hold")
                    .and_then(Value::as_array)
                    .is_some_and(|v| v.iter().any(|v| !v.is_null()))
                {
                    return Err("held blends are not supported yet".into());
                }
                let section = set.get("section").ok_or("its blend section is missing")?;
                refuse_blend_stated(kind, section, &["size", "weight", "profile"], &[])?;
                if section
                    .get("profile")
                    .is_some_and(|v| super::json::kind(v) != Some("circular"))
                {
                    return Err("its blend profile is not supported yet".into());
                }
                if let Some(weight) = section.get("weight") {
                    if let Some(map) = row.as_object_mut() {
                        map.insert("tangency_weight".to_owned(), weight.clone());
                    }
                }
                section.get("size").ok_or("its blend size is missing")?
            } else {
                refuse_blend_stated(kind, set, &["edges", "size", "flip", "reference"], &[])?;
                if set.get("reference").is_some() {
                    return Err("its chamfer reference face is not supported yet: SolidCraft has no reference-face selector for distance2 or angle; flip only switches the face facing most upward and the other face".into());
                }
                if let Some(value) = set.get("flip") {
                    if flip.as_ref().is_some_and(|previous| previous != value) {
                        return Err("different chamfer directions are not supported yet".into());
                    }
                    flip = Some(value.clone());
                }
                set.get("size").ok_or("its blend size is missing")?
            };
            let dimension = match super::json::kind(size) {
                Some("radius") => json!({"kind":"constant","radius":payload(size)}),
                Some("chord") => json!({"kind":"chordal","chord_length":payload(size)}),
                Some("distance") => json!({"kind":"distance","distance":payload(size)}),
                Some("distances") => {
                    json!({"kind":"two_distances","first":payload(size).get("first"),"second":payload(size).get("second")})
                }
                Some("distance_angle") => {
                    json!({"kind":"distance_angle","distance":payload(size).get("distance"),"angle":payload(size).get("angle")})
                }
                Some("native") if kind == "fillet" => {
                    return Err(super::json::kind_reason(
                        "fillets other than constant-radius or chord-length are not supported yet",
                        payload(size).as_str(),
                    ))
                }
                Some("offsets") if kind == "fillet" => {
                    if section_weight(set, binder)? != Some(1.0) {
                        return Err("two-offset fillets without a tangency weight of 1 are not supported yet".into());
                    }
                    json!({"kind":"asymmetric","offset_one":payload(size).get("first"),"offset_two":payload(size).get("second")})
                }
                Some("variable") if kind == "fillet" => {
                    // Keep the typed stations, including their source start selection
                    // and interpolation, for the second pass below to evaluate.
                    json!({"kind":"variable", "stations":payload(size)})
                }
                _ => return Err("its blend dimension law is not supported yet".into()),
            };
            if let Some(map) = row.as_object_mut() {
                map.insert(
                    (if kind == "fillet" { "radius" } else { "spec" }).to_owned(),
                    dimension,
                );
            }
            groups.push(row);
        }
        let mut normalized = json!({"groups":groups});
        if let Some(flip) = flip {
            if let Some(map) = normalized.as_object_mut() {
                map.insert("flip_direction".to_owned(), flip);
            }
        }
        return blend(
            kind,
            &normalized,
            feature,
            topologies,
            after,
            unevaluated,
            binder,
        );
    }
    refuse_blend_stated(
        kind,
        operation,
        &[
            "groups",
            "corner_style",
            "flip_direction",
            "native_options",
            "source_settings",
        ],
        &[("setbacks", "vertex setbacks, which are not supported yet")],
    )?;
    let groups = operation
        .get("groups")
        .and_then(Value::as_array)
        .filter(|groups| !groups.is_empty() && groups.len() <= 256)
        .ok_or("its edge groups are missing or exceed the blend limit")?;
    let mut rows = Vec::new();
    for group in groups {
        refuse_blend_stated(
            kind,
            group,
            &["edges", "radius", "spec", "tangency_weight"],
            &[("setbacks", "vertex setbacks, which are not supported yet")],
        )?;
        let edges = group.get("edges").ok_or("its input edges are not given")?;
        let mut row = group
            .as_object()
            .ok_or("its edge group is malformed")?
            .clone();
        // The accepted corner default is already represented by SolidCraft's fillet.
        row.remove("corner_style");
        let carried = unevaluated
            .then(|| carrier_edges(edges))
            .flatten()
            .transpose()?;
        let (edges, runs_on) = match carried {
            Some(edges) => (edges, None),
            None => blend_edges(edges, feature, topologies, after)?,
        };
        row.insert("edges".to_owned(), edges);
        // The state stored after the blend keeps every tangent edge that goes on from these:
        // the blend takes only the edges its selection names.
        if runs_on == Some(false) {
            // SolidCraft keeps a variable fillet's radius law on the whole tangent chain.
            if group.pointer("/radius/kind").and_then(Value::as_str) == Some("variable") {
                return Err("its variable radius runs along the tangent chain, so a blend of only the edges it names is not supported yet".to_owned());
            }
            row.insert("tangent_chain".to_owned(), json!(false));
        }
        let key = if kind == "fillet" { "radius" } else { "spec" };
        let dimension = group
            .get(key)
            .ok_or_else(|| format!("its {key} is not given"))?;
        let fields: &[&str] = match super::json::kind(dimension) {
            Some("constant") if kind == "fillet" => &["radius"],
            Some("chordal") if kind == "fillet" => &["chord_length"],
            Some("distance") if kind == "chamfer" => &["distance"],
            Some("two_distances") if kind == "chamfer" => &["first", "second"],
            Some("distance_angle") if kind == "chamfer" => &["distance", "angle"],
            Some("asymmetric") if kind == "fillet" => &["offset_one", "offset_two"],
            Some("variable") if kind == "fillet" => &[],
            _ => return Err("its blend dimension law is not supported yet".to_owned()),
        };
        let mut converted = dimension
            .as_object()
            .ok_or("its blend dimension is malformed")?
            .clone();
        for field in fields {
            let value = dimension
                .get(*field)
                .ok_or("its blend dimension is missing")?;
            converted.insert((*field).to_owned(), json!(binder.number(value)?));
        }
        if super::json::kind(dimension) == Some("variable") {
            let stations = dimension
                .get("stations")
                .ok_or("its variable radius stations are missing")?;
            converted.insert(
                "stations".to_owned(),
                variable_stations(stations, group.get("edges"), binder)?,
            );
        }
        row.insert(key.to_owned(), Value::Object(converted));
        if let Some(weight) = group.get("tangency_weight").filter(|v| !v.is_null()) {
            row.insert("tangency_weight".to_owned(), json!(binder.number(weight)?));
        }
        rows.push(row);
    }
    let mut result = Map::new();
    result.insert("groups".to_owned(), json!(rows));
    if let Some(flip) = operation.get("flip_direction") {
        result.insert(
            "flip_direction".to_owned(),
            literal(flip)
                .filter(|v| v.is_boolean())
                .ok_or("its chamfer direction is bound to a parameter, which is not projected yet")?
                .clone(),
        );
    } else if kind == "chamfer" {
        // The history row always states the chamfer side; an unstated one is not reversed.
        result.insert("flip_direction".to_owned(), json!(false));
    }
    Ok((json!({"kind": kind, "value": result}), Vec::new()))
}

fn section_weight(set: &Value, binder: &Binder<'_>) -> Result<Option<f64>, String> {
    set.pointer("/section/weight")
        .map(|weight| binder.number(weight))
        .transpose()
}

/// A variable radius law with its station fractions and radii evaluated and its stated start
/// named by vertex. The stations keep their source order and placement form.
fn variable_stations(
    stations: &Value,
    edges: Option<&Value>,
    binder: &Binder<'_>,
) -> Result<Value, String> {
    let mut out = stations
        .as_object()
        .ok_or("its variable radius stations are malformed")?
        .clone();
    if let Some(points) = out.get_mut("points").and_then(Value::as_array_mut) {
        if points.len() > 256 {
            return Err("its variable radius stations exceed the blend limit".into());
        }
        for point in points {
            if let Some(fraction) = point
                .pointer_mut("/at/value/fraction")
                .filter(|v| !v.is_null())
            {
                let number = binder.number(fraction)?;
                *fraction = json!(number);
            }
            if let Some(value) = point.get_mut("value").filter(|v| !v.is_null()) {
                let number = binder.number(value)?;
                *value = json!(number);
            }
        }
    }
    if let Some(start) = out.get_mut("chain_start").filter(|v| !v.is_null()) {
        // An unresolved start stays stated, so the writer can tell it from a missing one.
        let vertex = stated_vertex(start, edges);
        *start = match vertex {
            Some(vertex) => json!({"vertex": vertex}),
            None => json!({}),
        };
    }
    Ok(Value::Object(out))
}

/// The one vertex a chain start picks, in the same state as the set's edges.
fn stated_vertex(start: &Value, edges: Option<&Value>) -> Option<String> {
    if start.get("at")? != edges?.get("at")? {
        return None;
    }
    let picks = start
        .pointer(match start.pointer("/picks/kind")?.as_str()? {
            "named" => "/picks/value",
            "rule" => "/picks/value/resolved",
            _ => return None,
        })?
        .as_array()?;
    let [pick] = picks.as_slice() else {
        return None;
    };
    if ["context", "domain"]
        .iter()
        .any(|key| pick.get(*key).is_some_and(|v| !v.is_null()))
    {
        return None;
    }
    if let Some(rows) = pick.get("resolved").and_then(Value::as_array) {
        let mut vertices = rows.iter().filter(|row| kind(row) == Some("vertex"));
        if let Some(row) = vertices.next() {
            return match vertices.next() {
                Some(_) => None,
                None => payload(row).as_str().map(str::to_owned),
            };
        }
    }
    let target = pick.get("target")?;
    (kind(target) == Some("vertex"))
        .then(|| payload(target).as_str().map(str::to_owned))
        .flatten()
}

/// The picks a blend selection states, in source order, and whether the blend takes only them.
/// A rule's cached result is used when it is stated. Without one, only seeds of an explicit rule
/// are the edges themselves: a rule whose result the source does not state is refused by name,
/// unless the state stored after the blend proves whether it ran on from them. A pick that is an
/// alias of another in the same selection adds no edge; one that did not resolve is refused.
fn blend_picks<'a>(
    selection: &'a Value,
    before: Option<&Value>,
    after: Option<&Value>,
) -> Result<(Vec<&'a Value>, Option<bool>), String> {
    const EMPTY: &str = "its input edge selection is empty or exceeds the blend limit";
    let value = selection.pointer("/picks/value");
    let mut runs_on = None;
    let listed = if selection.pointer("/picks/kind").and_then(Value::as_str) == Some("rule") {
        let stated = value
            .and_then(|rule| rule.get("resolved"))
            .and_then(Value::as_array)
            .filter(|picks| !picks.is_empty());
        match stated {
            Some(picks) => picks.iter().collect(),
            None => {
                let (seeds, proven) = rule_seeds(value, before, after)?;
                runs_on = proven;
                seeds
            }
        }
    } else {
        value
            .and_then(Value::as_array)
            .ok_or(EMPTY)?
            .iter()
            .collect()
    };
    if listed.is_empty() || listed.len() > 256 {
        return Err(EMPTY.to_owned());
    }
    let mut picks = Vec::new();
    for pick in listed {
        match pick.pointer("/resolution/kind").and_then(Value::as_str) {
            None => picks.push(pick),
            Some("alias") => {}
            Some("unresolved") => {
                if pick.pointer("/resolution/reason").and_then(Value::as_str)
                    == Some(super::native_picks::DISAGREEMENT)
                {
                    return Err(super::native_picks::DISAGREEMENT.to_owned());
                }
                return Err("one of its edge picks did not resolve to a single edge in its input state, which is not supported yet".to_owned());
            }
            Some(_) => {
                return Err(
                    "one of its edge picks has a resolution that is not supported yet".to_owned(),
                )
            }
        }
    }
    if picks.is_empty() {
        return Err(EMPTY.to_owned());
    }
    Ok((picks, runs_on))
}

/// The seeds of a rule that states no result, where they are the whole selection.
fn rule_seeds<'a>(
    rule: Option<&'a Value>,
    before: Option<&Value>,
    after: Option<&Value>,
) -> Result<(Vec<&'a Value>, Option<bool>), String> {
    const UNSTATED: &str = "its edge selection does not state whether it extends past its picks, which is not supported yet";
    let terms = rule
        .and_then(|rule| rule.get("terms"))
        .and_then(Value::as_array)
        .filter(|terms| !terms.is_empty() && terms.len() <= 256)
        .ok_or("its input edge selection is empty or exceeds the blend limit")?;
    if rule
        .and_then(|rule| rule.get("excluded"))
        .and_then(Value::as_array)
        .is_some_and(|excluded| !excluded.is_empty())
    {
        return Err("its edge selection removes edges by a rule whose result is not stated, which is not supported yet".to_owned());
    }
    let mut seeds = Vec::new();
    let mut runs_on = None;
    for term in terms {
        if term.pointer("/rule/kind").and_then(Value::as_str) != Some("explicit") {
            return Err("its edge selection is a rule (edges of faces, loops, or other) whose result is not stated, which is not supported yet".to_owned());
        }
        match term.pointer("/propagation/kind").and_then(Value::as_str) {
            Some("off") => {}
            // SolidCraft's fillet and chamfer run on along tangent edges from the edges they
            // are given, as the source's blend does, so the seeds are the picks.
            Some("connected") => connected_by_tangency(term.pointer("/propagation/value"))?,
            Some("minimal") => {
                return Err("its edge selection continues past its picks only where it cannot end otherwise, which is not supported yet".to_owned())
            }
            _ => {
                // Where the source does not state whether the blend runs on from the picks,
                // the state stored after it says which edges it took.
                let edges = term
                    .get("seeds")
                    .and_then(Value::as_array)
                    .and_then(|seeds| picked_edges(seeds));
                let proven = match (edges, before) {
                    (Some(edges), Some(before)) => {
                        super::face_edges::runs_on_from(&edges, before, after)
                    }
                    _ => None,
                };
                runs_on = super::face_edges::agree(runs_on, proven.ok_or_else(|| UNSTATED.to_owned())?)?;
            }
        }
        seeds.extend(
            term.get("seeds")
                .and_then(Value::as_array)
                .ok_or("its input edge selection is empty or exceeds the blend limit")?,
        );
    }
    Ok((seeds, runs_on))
}

/// The edges a term's seeds name, where every one of them is a whole edge.
fn picked_edges(seeds: &[Value]) -> Option<Vec<&str>> {
    seeds
        .iter()
        .map(|seed| {
            let target = seed.get("target")?;
            (kind(target) == Some("edge"))
                .then(|| payload(target).as_str())
                .flatten()
        })
        .collect()
}

/// Whether a connected propagation is the tangent chain SolidCraft runs a blend on along: one
/// that asks for tangent (G1) continuity or states none, with no angle or gap tolerance of its
/// own. A stricter or looser continuity, a tolerance, or a continuity the source names without
/// a meaning is refused by name.
fn connected_by_tangency(propagation: Option<&Value>) -> Result<(), String> {
    let stated = |key: &str| {
        propagation
            .and_then(|value| value.get(key))
            .is_some_and(|value| !value.is_null())
    };
    if stated("angle") || stated("gap") {
        return Err("its edge selection extends its picks along a tangent chain with its own angle or gap tolerance, which is not supported yet".to_owned());
    }
    if stated("continuity")
        && propagation
            .and_then(|value| value.pointer("/continuity/kind"))
            .and_then(Value::as_str)
            != Some("g1")
    {
        return Err("its edge selection extends its picks along a chain of a continuity other than tangent, which is not supported yet".to_owned());
    }
    Ok(())
}

/// The edges a blend group states, and whether it takes only them (`Some(false)`), as the state
/// stored after the blend shows where the source does not state it.
fn blend_edges(
    selection: &Value,
    feature: &str,
    topologies: &[Value],
    after: Option<&Value>,
) -> Result<(Value, Option<bool>), String> {
    // An explicitly unread operand is a known blend with an unresolved pick.
    // Keep its dimensions and kind so the writer can explain the refusal.
    if selection == &json!({"at":{"kind":"input"},"picks":{"kind":"unread"}}) {
        return Ok((json!({"kind":"unresolved"}), None));
    }
    if kind(selection) == Some("historical") {
        return Ok((selection.clone(), None));
    }
    if !matches!(
        selection.pointer("/at/kind").and_then(Value::as_str),
        Some("input" | "pinned")
    ) || !matches!(
        selection.pointer("/picks/kind").and_then(Value::as_str),
        Some("named" | "rule")
    ) {
        return Err("its blend selection has no resolved historical input topology; unnamed or final-body edge picks are not projected yet".to_owned());
    }
    let read = super::face_edges::stated(selection, feature, topologies, after)?;
    let (selection, named_runs_on) = match &read {
        Some(read) => (&read.selection, read.runs_on),
        None => (selection, None),
    };
    let (picks, picked_runs_on) = blend_picks(
        selection,
        super::face_edges::input_state(feature, topologies),
        after,
    )?;
    let runs_on = super::face_edges::agree(named_runs_on, picked_runs_on)?;
    if selection.pointer("/at/kind").and_then(Value::as_str) == Some("input") {
        if let Some(edges) = super::native_picks::generated_edges(&picks) {
            return Ok((json!({"kind":"generated","value":{"edges":edges}}), runs_on));
        }
    }
    let matches_input = |state: &&Value| {
        text(state, "input_of") == Some(feature)
            && if selection.pointer("/at/kind").and_then(Value::as_str) == Some("pinned") {
                state.get("selection_at") == selection.get("at")
            } else {
                state.get("selection_at").is_none()
            }
    };
    if topologies.len() > 10_000 {
        return Err("its input topology exceeds the blend resolution limit".to_owned());
    }
    let mut inputs = topologies.iter().filter(matches_input);
    let input = inputs.next();
    if inputs.next().is_some() {
        return Err("its historical input topology is ambiguous".to_owned());
    }
    // Evaluation deltas can retain input membership and symbolic names without
    // legacy edge samples. Preserve bounded face picks for proof on the rebuilt
    // body before this blend, rather than demanding absent legacy geometry.
    if input.is_none_or(|state| {
        state
            .get("edge_geometry")
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    }) && selection.pointer("/at/kind").and_then(Value::as_str) == Some("input")
    {
        let bounded: Option<Vec<&Value>> = picks
            .iter()
            .map(|pick| {
                let entity = pick.pointer("/target/value")?;
                (pick.pointer("/target/kind")?.as_str()? == "entity"
                    && kind(entity) == Some("bounded")
                    && pick.get("context").is_none_or(Value::is_null)
                    && pick.get("domain").is_none_or(Value::is_null))
                .then(|| payload(entity))
            })
            .collect();
        if let Some(edges) = bounded {
            return Ok((
                json!({"kind":"faces_edge","value":{"edges":edges}}),
                runs_on,
            ));
        }
    }
    if input.is_none() && selection.pointer("/at/kind").and_then(Value::as_str) == Some("pinned") {
        return Err("its selected input topology does not uniquely belong to this feature".into());
    }
    let state = input.ok_or("its resolved historical input topology is missing")?;
    let members = state
        .get("edges")
        .and_then(Value::as_array)
        .filter(|members| members.len() <= 10_000)
        .ok_or("its input edges are missing")?;
    for key in ["entity_names", "edge_geometry"] {
        if state
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|rows| rows.len() > 10_000)
        {
            return Err("its input topology exceeds the blend resolution limit".into());
        }
    }
    let edges: Result<Vec<_>, _> = picks
        .iter()
        .map(|pick| resolve_blend_edge(pick, state, members))
        .collect();
    let mut edges = edges?;
    let mut seen = std::collections::HashSet::new();
    edges.retain(|id| seen.insert(*id));
    Ok((
        json!({"kind": "historical", "value": {"state": state.get("id").ok_or("its input topology has no id")?, "edges": edges, "native": "design input edges"}}),
        runs_on,
    ))
}

/// With no stored input state, a picked id names an edge of the final body only, so it cannot
/// be joined to the body before the blend. Keep each pick's witness carrier, for the writer to
/// find on the body it rebuilds. `None` unless every pick is a whole edge with a carrier.
fn carrier_edges(selection: &Value) -> Option<Result<Value, String>> {
    if selection.pointer("/at/kind").and_then(Value::as_str) != Some("input") {
        return None;
    }
    let picks = selection
        .pointer(match selection.pointer("/picks/kind")?.as_str()? {
            "named" => "/picks/value",
            "rule" => "/picks/value/resolved",
            _ => return None,
        })?
        .as_array()
        .filter(|picks| !picks.is_empty() && picks.len() <= 256)?;
    let mut edges = Vec::new();
    for pick in picks {
        if ["context", "domain"]
            .iter()
            .any(|key| pick.get(*key).is_some_and(|v| !v.is_null()))
        {
            return None;
        }
        let target = pick.get("target")?;
        let producer = match kind(target)? {
            "native" => None,
            "entity" => {
                let name = payload(target);
                if kind(name) != Some("generated") || kind(payload(name)) != Some("edge") {
                    return None;
                }
                Some(payload(name).get("feature")?.as_str()?)
            }
            _ => return None,
        };
        let curves = pick
            .pointer("/witness/curves")?
            .as_array()
            .filter(|curves| !curves.is_empty())?;
        let curve = match curves.as_slice() {
            [curve] if matches!(kind(curve), Some("line" | "circle")) => curve,
            _ => return Some(Err(
                "its edge witness is not a single line or circle carrier, which is not supported yet"
                    .to_owned(),
            )),
        };
        let mut edge = json!({ "curve": curve });
        if let (Some(row), Some(producer)) = (edge.as_object_mut(), producer) {
            row.insert("feature".to_owned(), json!(producer));
        }
        edges.push(edge);
    }
    Some(Ok(json!({"kind":"carrier_edge","value":{"edges":edges}})))
}

// Resolve only whole edges in the consumer's stored input state. A native name is
// provenance, never an edge id; geometry must identify exactly one member.
pub(super) fn resolve_blend_edge<'a>(
    pick: &Value,
    state: &'a Value,
    members: &'a [Value],
) -> Result<&'a str, String> {
    let refusal =
        "its blend selection is not a whole named edge, which is all that is projected yet";
    if ["context", "domain"]
        .iter()
        .any(|key| pick.get(*key).is_some_and(|v| !v.is_null()))
    {
        return Err(refusal.into());
    }
    let target = pick.get("target").ok_or(refusal)?;
    let resolved = pick.get("resolved").and_then(Value::as_array);
    if let Some(rows) = resolved {
        if rows.len() > 256 {
            return Err("its resolved edge list exceeds the blend limit".into());
        }
        let ids: Vec<_> = rows
            .iter()
            .filter(|row| kind(row) == Some("edge"))
            .filter_map(|row| payload(row).as_str())
            .collect();
        if let [id] = ids.as_slice() {
            if let Some(member) = members
                .iter()
                .filter_map(Value::as_str)
                .find(|member| member == id)
            {
                return Ok(member);
            }
        } else if !ids.is_empty() {
            return Err("its whole-edge pick resolves to multiple edges".into());
        }
    }
    let names = state.get("entity_names").and_then(Value::as_array);
    // Only some of the questions below need every name by its entity.
    let rows_of = std::cell::OnceCell::new();
    let by_entity = || {
        let mut rows_of: HashMap<&str, Vec<&Value>> = HashMap::new();
        for row in names.into_iter().flatten() {
            if let Some(id) = row.pointer("/entity/value").and_then(Value::as_str) {
                rows_of.entry(id).or_default().push(row);
            }
        }
        rows_of
    };
    let named = |id: &str, name: &Value| {
        rows_of
            .get_or_init(by_entity)
            .get(id)
            .is_some_and(|rows| rows.iter().any(|row| row.get("name") == Some(name)))
    };
    if matches!(kind(target), Some("edge" | "entity")) {
        let exact: Vec<_> = members
            .iter()
            .filter_map(Value::as_str)
            .filter(|id| {
                if kind(target) == Some("edge") {
                    payload(target).as_str() == Some(*id)
                } else {
                    named(id, payload(target))
                }
            })
            .collect();
        match exact.as_slice() {
            [id] => return Ok(*id),
            [] => {}
            _ => return Err("its historical input topology is ambiguous".into()),
        }
    }
    // Exact stored native names take precedence over geometric witnesses.
    if kind(target) == Some("native") {
        if let Some(native) = pick.get("native").filter(|name| !name.is_null()) {
            let bearers: HashSet<&str> = names
                .into_iter()
                .flatten()
                .filter(|row| {
                    row.get("native") == Some(native)
                        && row.pointer("/entity/kind").and_then(Value::as_str) == Some("edge")
                })
                .filter_map(|row| row.pointer("/entity/value").and_then(Value::as_str))
                .collect();
            let matches: Vec<_> = members
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| bearers.contains(id))
                .collect();
            match matches.as_slice() {
                [id] => return Ok(*id),
                [] => {}
                _ => return Err("its historical input topology is ambiguous".into()),
            }
        }
    }
    if members.is_empty() {
        return Err("its selected edges are not in its historical input topology".into());
    }
    if kind(target) == Some("entity") && kind(payload(target)) == Some("bounded") {
        let candidates = super::edge_names::Names::new(state)
            .and_then(|names| names.bounded(payload(target), state, members))
            .ok_or("its bounded edge name is missing input topology or exceeds the blend resolution limit")?;
        return match candidates.as_slice() {
            [id] => checked_blend_edge(pick, state, id),
            [] => Err("its selected edges are not in its historical input topology".into()),
            _ => Err("its historical input topology is ambiguous".into()),
        };
    }
    let mut sampled: HashMap<&str, Vec<&Value>> = HashMap::new();
    let geometry = state.get("edge_geometry").and_then(Value::as_array);
    for sample in geometry.into_iter().flatten() {
        if let Some(edge) = sample.get("edge").and_then(Value::as_str) {
            sampled.entry(edge).or_default().push(sample);
        }
    }
    let samples = |id: &str| sampled.get(id).map_or(&[][..], Vec::as_slice);
    let mut candidates = Vec::new();
    for id in members.iter().filter_map(Value::as_str) {
        let matches = match kind(target) {
            Some("edge") => payload(target).as_str() == Some(id),
            Some("entity") => {
                let name = payload(target);
                match kind(name) {
                    Some("generated" | "blend" | "instance") => {
                        named(id, name)
                            || resolved.is_some_and(|rows| {
                                rows.len() == 1
                                    && rows.first().is_some_and(|row| {
                                        kind(row) == Some("edge")
                                            && payload(row).as_str() == Some(id)
                                    })
                            })
                    }
                    _ => false,
                }
            }
            Some("native") => pick.get("witness").is_some_and(|witness| {
                samples(id)
                    .iter()
                    .any(|sample| blend_witness_matches(witness, sample))
            }),
            _ => false,
        };
        if matches {
            candidates.push(id);
        }
    }
    if candidates.is_empty()
        && kind(target) == Some("native")
        && pick.get("witness").is_none_or(Value::is_null)
    {
        return Err("its native or generated edge identity has no resolved source geometry, which is not supported yet; its edge pick has no resolved input edge or witness".into());
    }
    match candidates.as_slice() {
        [id] => Ok(*id),
        [] if kind(target) == Some("native") => Err("its witness differs from the input edge endpoints, point, direction, or curve kind (or that geometry is missing)".into()),
        [] => Err("its selected edges are not in its historical input topology".into()),
        _ => Err("its historical input topology is ambiguous".into()),
    }
}

/// An edge found by the faces beside it. A witness whose two endpoints lie elsewhere
/// contradicts it. A witness that states less, or an edge without a sample, does not.
fn checked_blend_edge<'a>(pick: &Value, state: &Value, id: &'a str) -> Result<&'a str, String> {
    let position = |value: &Value| {
        let [x, y, z] = ["x", "y", "z"].map(|axis| value.get(axis).and_then(Value::as_f64));
        Some([x?, y?, z?])
    };
    let ends = pick
        .pointer("/witness/endpoints")
        .and_then(Value::as_array)
        .and_then(|ends| match ends.as_slice() {
            [a, b] => Some([position(a)?, position(b)?]),
            _ => None,
        });
    let sample = state
        .get("edge_geometry")
        .and_then(Value::as_array)
        .and_then(|samples| {
            samples
                .iter()
                .find(|sample| sample.get("edge").and_then(Value::as_str) == Some(id))
        })
        .and_then(|sample| {
            Some([
                position(sample.get("start")?)?,
                position(sample.get("end")?)?,
            ])
        });
    if let Some(([a, b], [start, end])) = ends.zip(sample) {
        let close = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1e-8);
        if !(close(a, start) && close(b, end) || close(a, end) && close(b, start)) {
            return Err(
                "its witness has other endpoints than the input edge between its named faces"
                    .into(),
            );
        }
    }
    Ok(id)
}

fn blend_witness_matches(witness: &Value, sample: &Value) -> bool {
    let close = |a: &Value, b: &Value| {
        ["x", "y", "z"].iter().all(|axis| {
            a.get(*axis)
                .and_then(Value::as_f64)
                .zip(b.get(*axis).and_then(Value::as_f64))
                .is_some_and(|(a, b)| a.is_finite() && b.is_finite() && (a - b).abs() <= 1e-8)
        })
    };
    // Endpoints alone cannot distinguish different arcs with the same ends. Require
    // the cached interior point as well; unsupported witnesses remain named refusals.
    let Some(ends) = witness
        .get("endpoints")
        .and_then(Value::as_array)
        .filter(|v| v.len() == 2)
    else {
        return false;
    };
    let (Some(a), Some(b), Some(start), Some(end), Some(point), Some(interior)) = (
        ends.first(),
        ends.get(1),
        sample.get("start"),
        sample.get("end"),
        witness.get("point"),
        sample.get("interior"),
    ) else {
        return false;
    };
    let direction_matches = witness
        .get("direction")
        .filter(|v| !v.is_null())
        .is_none_or(|direction| {
            sample.get("tangent").is_some_and(|tangent| {
            close(direction, tangent) || {
                let opposite = json!({"x": -tangent.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                    "y": -tangent.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                    "z": -tangent.get("z").and_then(Value::as_f64).unwrap_or(0.0)});
                close(direction, &opposite)
            }
        })
        });
    let curves_match = witness
        .get("curves")
        .and_then(Value::as_array)
        .is_none_or(|curves| {
            curves.len() <= 1
                && curves.iter().all(|curve| {
                    let mut curve = curve;
                    for _ in 0..64 {
                        if kind(curve) != Some("transformed") {
                            break;
                        }
                        let Some(basis) = curve.pointer("/value/basis") else {
                            return false;
                        };
                        curve = basis;
                    }
                    kind(curve).is_some_and(|kind| {
                        sample.get("curve_kind").and_then(Value::as_str) == Some(kind)
                    })
                })
        });
    direction_matches
        && curves_match
        && close(point, interior)
        && ((close(a, start) && close(b, end)) || (close(a, end) && close(b, start)))
}

/// Remove only typed operands whose documented meaning leaves the profile unchanged.
/// Native maps have no universal default: never infer one from a false or zero value.
pub(super) fn without_no_effect_options(operation: &Value) -> (Value, Vec<&'static str>) {
    let mut result = operation.clone();
    let mut ignored = Vec::new();
    let name = kind(operation);
    if !matches!(name, Some("extrude" | "revolve")) {
        return (result, ignored);
    }
    let Some(data) = result.get_mut("value").and_then(Value::as_object_mut) else {
        return (result, ignored);
    };
    if name == Some("extrude") && data.get("outside").and_then(literal) == Some(&Value::Bool(false))
    {
        data.remove("outside");
        ignored.push("outside=false");
    }
    if data
        .get("fit")
        .and_then(Value::as_object)
        .is_some_and(|fit| {
            ["outer", "inner"]
                .iter()
                .all(|key| fit.get(*key).and_then(literal).and_then(Value::as_f64) == Some(0.0))
                && fit.iter().all(|(key, value)| match key.as_str() {
                    "outer" | "inner" => literal(value).and_then(Value::as_f64) == Some(0.0),
                    // Join laws have no corners to join when neither loop is offset.
                    "outer_join" | "inner_join" => true,
                    _ => false,
                })
        })
    {
        data.remove("fit");
        ignored.push("zero profile fit");
    }
    if name == Some("extrude")
        && data
            .get("draft")
            .and_then(Value::as_object)
            .is_some_and(|draft| {
                ["start", "end"].iter().all(|key| {
                    draft.get(*key).and_then(literal).and_then(Value::as_f64) == Some(0.0)
                }) && draft.iter().all(|(key, value)| match key.as_str() {
                    "start" | "end" => literal(value).and_then(Value::as_f64) == Some(0.0),
                    "neutral" => matches!(value.as_str(), Some("origin" | "start")),
                    "holes" => matches!(kind(value), Some("with_region" | "with_outer")),
                    _ => false,
                })
            })
    {
        data.remove("draft");
        ignored.push("zero draft");
    }
    (result, ignored)
}

#[cfg(test)]
mod blend_tests {
    use super::*;

    #[test]
    fn inventor_scoped_generated_names_keep_the_released_edge_proof() {
        let pick = json!({"target":{"kind":"native","value":{"within":{"kind":"feature","value":"producer"}}},
            "native":{"codec":"inventor","value":{"kind":"text","value":
                "inventor:nmx:synthetic:sketch-entity:point:role:18"}}});
        let selection =
            |pick: Value| json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}});
        let (mapped, _) = blend_edges(&selection(pick.clone()), "blend", &[], None).unwrap();
        assert_eq!(mapped["kind"], "generated");
        assert_eq!(mapped["value"]["edges"][0]["feature"], "producer");
        for (pointer, value) in [
            ("/native/codec", json!("other")),
            ("/target/value/within/kind", json!("sketch")),
            ("/native/value/value", json!("opaque")),
            (
                "/native/value/value",
                json!("inventor:nmx:synthetic:sketch-entity:point:role:99"),
            ),
        ] {
            let mut bad = pick.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(blend_edges(&selection(bad), "blend", &[], None).is_err());
        }
        for field in ["context", "domain", "witness", "resolved"] {
            let mut bad = pick.clone();
            bad[field] = json!({});
            assert!(blend_edges(&selection(bad), "blend", &[], None).is_err());
        }
        let mixed = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick,{"target":{"kind":"native"}}]}});
        assert!(blend_edges(&mixed, "blend", &[], None).is_err());
    }

    #[test]
    fn unknown_or_bound_tangent_propagation_is_not_a_complete_list() {
        for setting in [
            json!({"kind":"text","value":{"kind":"literal","value":"on"}}),
            json!({"kind":"text","value":{"kind":"parameter","value":"p"}}),
        ] {
            let operation = json!({"source_settings":{"dutchman:tangent_propagation":setting}});
            let refusal = blend(
                "fillet",
                &operation,
                "f",
                &[],
                None,
                false,
                &Binder::new(&Value::Null),
            )
            .unwrap_err();
            assert!(
                refusal.contains("not a resolved complete edge list"),
                "{refusal}"
            );
        }
    }

    #[test]
    fn unread_input_edges_keep_the_chamfer_and_its_dimensions() {
        let operation = json!({"sets":[{
            "edges":{"at":{"kind":"input"},"picks":{"kind":"unread"}},
            "size":{"kind":"distances","value":{
                "first":{"kind":"literal","value":0.4},
                "second":{"kind":"literal","value":0.8}}},
            "flip":{"kind":"literal","value":false}
        }],"controls":{"corners":[],"limits":[],"transitions":[]},
            "native_options":{},"source_settings":{}});
        let (row, _) = blend(
            "chamfer",
            &operation,
            "f",
            &[],
            None,
            false,
            &Binder::new(&Value::Null),
        )
        .unwrap();
        assert_eq!(row["kind"], "chamfer");
        assert_eq!(row["value"]["groups"][0]["edges"]["kind"], "unresolved");
        assert_eq!(
            row["value"]["groups"][0]["spec"],
            json!({"kind":"two_distances","first":0.4,"second":0.8})
        );
        let mut native = operation["sets"][0]["edges"].clone();
        native["native"] = json!(["unresolved source selection"]);
        assert!(blend_edges(&native, "f", &[], None).is_err());
        let current = json!({"at":{"kind":"current"},"picks":{"kind":"unread"}});
        assert!(blend_edges(&current, "f", &[], None).is_err());
    }

    #[test]
    fn exact_blend_names_do_not_bypass_recorded_resolution() {
        let native = json!({"codec":"synthetic","value":{"kind":"text","value":"edge"}});
        let state = json!({"edges":["synthetic:design:edge#a","synthetic:design:edge#b"],
            "entity_names":[{"entity":{"kind":"edge","value":"synthetic:design:edge#a"},"native":native}]});
        for target in [
            json!({"kind":"native","value":{}}),
            json!({"kind":"entity","value":{"kind":"generated","value":{"kind":"edge","feature":"synthetic:design:feature#1"}}}),
        ] {
            let mut pick = json!({"target":target,"native":native,"resolved":[
                {"kind":"edge","value":"synthetic:design:edge#a"},
                {"kind":"edge","value":"synthetic:design:edge#b"}]});
            let _: cadmpeg_ir::design::selection::Picked =
                serde_json::from_value(pick.clone()).unwrap();
            assert!(
                resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap())
                    .unwrap_err()
                    .contains("multiple edges")
            );
            pick["resolved"] = json!([{"kind":"edge","value":"synthetic:design:edge#b"}]);
            assert_eq!(
                resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
                "synthetic:design:edge#b"
            );
        }
    }

    #[test]
    fn native_blend_names_resolve_only_one_input_edge() {
        // Synthetic CADIR input-state names; no native CAD bytes are read.
        let native = json!({"codec":"synthetic","value":{"kind":"text","value":"edge pick"}});
        let pick = json!({"target":{"kind":"native","value":{}},"native":native});
        for count in 0..=2 {
            let rows: Vec<_> = ["a", "b"]
                .into_iter()
                .take(count)
                .map(|id| json!({"entity":{"kind":"edge","value":id},"native":native}))
                .collect();
            let state = json!({"edges":["a","b"],"entity_names":rows});
            let result = resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap());
            match count {
                1 => assert_eq!(result.unwrap(), "a"),
                2 => assert!(result.unwrap_err().contains("ambiguous")),
                _ => assert!(result.unwrap_err().contains("no resolved source geometry")),
            }
            let mut other_codec = pick.clone();
            other_codec["native"]["codec"] = json!("other");
            assert!(
                resolve_blend_edge(&other_codec, &state, state["edges"].as_array().unwrap())
                    .is_err()
            );
            assert!(resolve_blend_edge(&pick, &state, &[]).is_err());
        }
    }

    #[test]
    fn exact_native_name_precedes_ambiguous_geometric_witnesses() {
        let native = json!({"codec":"synthetic","value":{"kind":"text","value":"edge"}});
        let sample = |id| json!({"edge":id,"start":{"x":0.,"y":0.,"z":0.},"end":{"x":2.,"y":0.,"z":0.},"interior":{"x":1.,"y":0.,"z":0.}});
        let a = sample("a");
        let state = json!({"edges":["a","b"],"edge_geometry":[a,sample("b")],"entity_names":[{"entity":{"kind":"edge","value":"a"},"native":native}]});
        let pick = json!({"target":{"kind":"native"},"native":native,"witness":{"endpoints":[a["start"],a["end"]],"point":a["interior"],"curves":[]}});
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "a"
        );
        let mut unnamed = state.clone();
        unnamed["entity_names"] = json!([]);
        assert!(
            resolve_blend_edge(&pick, &unnamed, unnamed["edges"].as_array().unwrap())
                .unwrap_err()
                .contains("ambiguous")
        );
    }

    #[test]
    fn current_blend_targets_resolve_only_unique_input_edges() {
        let face = json!({"kind":"generated","value":{"kind":"face","feature":"f","index":0}});
        let bounded = json!({"kind":"bounded","value":{"faces":[face],"ends":[]}});
        let sample = json!({"edge":"e","faces":["a"],"start":{"x":0.,"y":0.,"z":0.},"end":{"x":2.,"y":0.,"z":0.},"interior":{"x":1.,"y":0.,"z":0.}});
        let witness = json!({"point":sample["interior"],"endpoints":[sample["start"],sample["end"]],"curves":[]});
        let base = json!({"edges":["e"],"entity_names":[{"entity":{"kind":"face","value":"a"},"name":face}],"edge_geometry":[sample]});
        let mut picks = vec![
            json!({"target":{"kind":"edge","value":"e"}}),
            json!({"target":{"kind":"entity","value":bounded}}),
            json!({"target":{"kind":"native"},"witness":witness}),
        ];
        for name in [
            json!({"kind":"generated","value":{"kind":"edge","feature":"f","index":0}}),
            json!({"kind":"blend","value":{"feature":"f","between":[]}}),
            json!({"kind":"instance","value":{"feature":"f","instance":[1],"of":bounded}}),
        ] {
            let mut state = base.clone();
            state["entity_names"]
                .as_array_mut()
                .unwrap()
                .push(json!({"entity":{"kind":"edge","value":"e"},"name":name}));
            let pick = json!({"target":{"kind":"entity","value":name}});
            assert_eq!(
                resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
                "e"
            );
            assert!(resolve_blend_edge(&pick, &base, base["edges"].as_array().unwrap()).is_err());
            picks.push(json!({"target":{"kind":"entity","value":name},"resolved":[{"kind":"edge","value":"e"}]}));
        }
        for pick in picks {
            assert_eq!(
                resolve_blend_edge(&pick, &base, base["edges"].as_array().unwrap()).unwrap(),
                "e"
            );
            assert!(resolve_blend_edge(&pick, &base, &[])
                .unwrap_err()
                .contains("not in"));
        }
        for pick in [
            json!({"target":{"kind":"entity","value":bounded}}),
            json!({"target":{"kind":"native"},"witness":witness}),
        ] {
            let mut state = base.clone();
            state["edges"] = json!(["e", "other"]);
            let mut other = sample.clone();
            other["edge"] = json!("other");
            state["edge_geometry"].as_array_mut().unwrap().push(other);
            assert!(
                resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap())
                    .unwrap_err()
                    .contains("ambiguous")
            );
        }
        for field in ["context", "domain"] {
            let mut pick = json!({"target":{"kind":"edge","value":"e"}});
            pick[field] = json!({});
            assert!(resolve_blend_edge(&pick, &base, base["edges"].as_array().unwrap()).is_err());
        }
        assert!(!blend_witness_matches(
            &json!({"endpoints":witness["endpoints"]}),
            &sample
        ));
    }

    // A synthetic input has two edge pieces between the same named side faces.
    // Each endpoint's face incidence is topological, independent of its coordinates.
    fn bounded_input() -> (Value, Value) {
        let face =
            |i| json!({"kind":"generated","value":{"kind":"face","feature":"base","index":i}});
        let sample = |id: &str, cap: &str, x: f64| {
            json!({
            "edge":id,"faces":["left","right"],
            "ends_faces":{"start":["left","right",cap],"end":["left","right","top"]},
            "start":{"x":x,"y":0.,"z":0.},"end":{"x":x,"y":0.,"z":2.},
            "interior":{"x":x,"y":0.,"z":1.}})
        };
        let state = json!({"edges":["a","b"],"entity_names":[
            {"entity":{"kind":"face","value":"left"},"name":face(0)},
            {"entity":{"kind":"face","value":"right"},"name":face(1)},
            {"entity":{"kind":"face","value":"bottom-a"},"name":face(2)},
            {"entity":{"kind":"face","value":"bottom-b"},"name":face(3)},
            {"entity":{"kind":"face","value":"top"},"name":face(4)}],
            "edge_geometry":[sample("a","bottom-a",0.),sample("b","bottom-b",3.)]});
        let pick = json!({"target":{"kind":"entity","value":{"kind":"bounded","value":{
            "faces":[face(0),face(1)],"ends":[face(2),face(4)]}}}});
        (state, pick)
    }

    #[test]
    fn bounded_edges_with_named_ends_resolve_one_candidate_or_narrow_several() {
        let (mut state, pick) = bounded_input();
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "a"
        );
        // A unique candidate is kept even without any end-vertex adjacency.
        state["edges"] = json!(["a"]);
        state["edge_geometry"][0]
            .as_object_mut()
            .unwrap()
            .remove("ends_faces");
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "a"
        );
    }

    #[test]
    fn bounded_edges_ignore_absent_end_names_and_empty_narrowings() {
        let (mut state, mut pick) = bounded_input();
        pick["target"]["value"]["value"]["ends"] =
            json!([{"kind":"generated","value":{"kind":"face","feature":"absent"}}]);
        assert!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap())
                .unwrap_err()
                .contains("ambiguous")
        );
        // A real named end face which meets neither candidate must not remove both.
        state["entity_names"].as_array_mut().unwrap().push(json!({
            "entity":{"kind":"face","value":"elsewhere"},"name":pick["target"]["value"]["value"]["ends"][0]}));
        assert!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap())
                .unwrap_err()
                .contains("ambiguous")
        );
        // Missing endpoint incidence is likewise no evidence to select one edge.
        state["edge_geometry"][0]
            .as_object_mut()
            .unwrap()
            .remove("ends_faces");
        state["edge_geometry"][1]
            .as_object_mut()
            .unwrap()
            .remove("ends_faces");
        assert!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap())
                .unwrap_err()
                .contains("ambiguous")
        );
        // An absent end name must not prevent another end name narrowing successfully.
        let (state, original) = bounded_input();
        pick["target"]["value"]["value"]["ends"]
            .as_array_mut()
            .unwrap()
            .push(original["target"]["value"]["value"]["ends"][0].clone());
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "a"
        );
    }

    #[test]
    fn bounded_edges_match_every_face_name_without_requiring_equal_face_counts() {
        let (mut state, mut pick) = bounded_input();
        // Both left and right carry the same semantic face name. One face matching
        // that name is enough; a candidate can also border additional faces.
        state["entity_names"][1]["name"] = state["entity_names"][0]["name"].clone();
        state["edge_geometry"][0]["faces"] = json!(["right", "extra", "another"]);
        pick["target"]["value"]["value"]["faces"]
            .as_array_mut()
            .unwrap()
            .pop();
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "a"
        );
        // An unmatched side face is mandatory, unlike an unmatched end name.
        pick["target"]["value"]["value"]["faces"][0]["value"]["feature"] = json!("absent");
        assert!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap())
                .unwrap_err()
                .contains("not in")
        );
    }

    #[test]
    fn bounded_edges_keep_exact_and_resolved_id_precedence_but_refuse_conflicting_witnesses() {
        let (mut state, mut pick) = bounded_input();
        // The faces/ends would select a; a stored exact name and then a resolved
        // member each select b. A nonmember resolved id cannot override the state.
        state["entity_names"].as_array_mut().unwrap().push(json!({
            "entity":{"kind":"edge","value":"b"},"name":pick["target"]["value"]}));
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "b"
        );
        pick["resolved"] = json!([{"kind":"edge","value":"a"}]);
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "a"
        );
        pick["resolved"] = json!([{"kind":"edge","value":"outside"}]);
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "b"
        );
        // Identity wins over a witness of another edge.
        let other = &state["edge_geometry"][0];
        pick["witness"] = json!({"endpoints":[other["start"],other["end"]]});
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "b"
        );
        // Without an identity the faces select a.
        state["entity_names"].as_array_mut().unwrap().pop();
        pick.as_object_mut().unwrap().remove("resolved");
        let members = state["edges"].as_array().unwrap();
        assert_eq!(resolve_blend_edge(&pick, &state, members).unwrap(), "a");
        // A witness that states no endpoints, or another interior point, is no contradiction.
        pick["witness"] = json!({"point":{"x":0.,"y":0.,"z":0.5}});
        assert_eq!(resolve_blend_edge(&pick, &state, members).unwrap(), "a");
        let b = &state["edge_geometry"][1];
        pick["witness"] = json!({"endpoints":[b["start"],b["end"]]});
        assert!(resolve_blend_edge(&pick, &state, members)
            .unwrap_err()
            .contains("other endpoints"));
    }

    #[test]
    fn bounded_edges_apply_source_indexes_before_end_narrowing() {
        let (mut state, mut pick) = bounded_input();
        pick["target"]["value"]["value"]["index"] = json!(7);
        // No table entry states an edge discriminator: it cannot mean edge #7.
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "a"
        );
        let mut other = pick["target"]["value"].clone();
        other["value"]["index"] = json!(8);
        for (id, index) in [("a", 8), ("b", 7)] {
            let mut name = other.clone();
            name["value"]["index"] = json!(index);
            // Different ends avoid exact-name precedence; adjacency still matches.
            name["value"]["ends"] = json!([]);
            state["entity_names"].as_array_mut().unwrap().push(json!({
                "entity":{"kind":"edge","value":id},"name":name}));
        }
        assert_eq!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap()).unwrap(),
            "b"
        );
        pick["target"]["value"]["value"]["index"] = json!(9);
        assert!(
            resolve_blend_edge(&pick, &state, state["edges"].as_array().unwrap())
                .unwrap_err()
                .contains("not in")
        );
    }

    #[test]
    fn bounded_blend_picks_survive_input_states_without_legacy_geometry() {
        let face = |role| {
            json!({"kind":"generated","value":{
            "kind":"face","feature":"boss","role":{"kind":role}}})
        };
        let bounded = json!({"kind":"bounded","value":{
            "faces":[face("start"),face("side")],"ends":[]}});
        let pick = json!({"target":{"kind":"entity","value":bounded}});
        let selection = json!({"at":{"kind":"input"},
            "picks":{"kind":"named","value":[pick]}});
        let mut state = json!({"id":"before","input_of":"blend","edges":["e"]});
        for geometry in [Value::Null, json!([])] {
            state["edge_geometry"] = geometry;
            let (projected, _) = blend_edges(&selection, "blend", &[state.clone()], None).unwrap();
            assert_eq!(projected["kind"], "faces_edge");
            assert_eq!(projected["value"]["edges"], json!([bounded["value"]]));
        }
        assert!(
            blend_edges(&selection, "blend", &[state.clone(), state.clone()], None)
                .unwrap_err()
                .contains("ambiguous")
        );
        // Stored samples remain authoritative when available.
        state["edge_geometry"] = json!([{"edge":"e"}]);
        assert!(blend_edges(&selection, "blend", &[state], None).is_err());
        let mut pinned = selection.clone();
        pinned["at"] = json!({"kind":"pinned","value":"earlier"});
        assert!(blend_edges(&pinned, "blend", &[], None).is_err());
        let mut scoped = selection;
        scoped["picks"]["value"][0]["domain"] = json!({});
        assert!(blend_edges(&scoped, "blend", &[], None).is_err());
    }

    #[test]
    fn blend_rules_without_a_stated_result_read_only_what_they_state() {
        let sample = |id: &str, x: f64| json!({"edge":id,"start":{"x":x,"y":0.,"z":0.},"end":{"x":x+1.,"y":0.,"z":0.},"interior":{"x":x+0.5,"y":0.,"z":0.},"tangent":{"x":1.,"y":0.,"z":0.},"curve_kind":"line"});
        let state = json!({"id":"before","input_of":"blend","edges":["e1","e2"],"edge_geometry":[sample("e1",0.),sample("e2",5.)]});
        let seed = |id: &str| json!({"target":{"kind":"edge","value":id}});
        let rule = |term: Value, excluded: Value| json!({"at":{"kind":"input"},"picks":{"kind":"rule","value":{"terms":[term],"excluded":excluded}}});
        let term = |kind: Value, propagation: Option<Value>| {
            let mut term = json!({"rule":kind,"seeds":[seed("e1"),seed("e2")]});
            if let Some(propagation) = propagation {
                term["propagation"] = propagation;
            }
            term
        };
        let read = |selection: &Value| {
            blend_edges(selection, "blend", std::slice::from_ref(&state), None)
                .map(|(edges, _)| edges)
        };
        // Accepted: explicit seeds with propagation off are the edges.
        let off = rule(
            term(json!({"kind":"explicit"}), Some(json!({"kind":"off"}))),
            json!([]),
        );
        assert_eq!(read(&off).unwrap()["value"]["edges"], json!(["e1", "e2"]));
        // Accepted: an empty cached result falls back to the same seeds.
        let mut empty = off.clone();
        empty["picks"]["value"]["resolved"] = json!([]);
        assert_eq!(read(&empty).unwrap()["value"]["edges"], json!(["e1", "e2"]));
        // Accepted: an alias adds no edge of its own.
        let mut alias = off.clone();
        alias["picks"]["value"]["terms"][0]["seeds"][1] =
            json!({"target":{"kind":"edge","value":"e1"},"resolution":{"kind":"alias"}});
        assert_eq!(read(&alias).unwrap()["value"]["edges"], json!(["e1"]));
        // A stated chain result is still used.
        let mut chained = rule(
            term(
                json!({"kind":"explicit"}),
                Some(json!({"kind":"connected","value":{}})),
            ),
            json!([]),
        );
        chained["picks"]["value"]["resolved"] = json!([seed("e1"), seed("e2")]);
        assert_eq!(
            read(&chained).unwrap()["value"]["edges"],
            json!(["e1", "e2"])
        );
        // Accepted: seeds on a tangent chain, with no stated result, are the edges SolidCraft
        // runs the blend on along from.
        for value in [
            json!({}),
            json!({"continuity":{"kind":"g1"}}),
            json!({"continuity":{"kind":"g1"},"angle":null,"gap":null}),
        ] {
            let chain = rule(
                term(
                    json!({"kind":"explicit"}),
                    Some(json!({"kind":"connected","value":value})),
                ),
                json!([]),
            );
            assert_eq!(read(&chain).unwrap()["value"]["edges"], json!(["e1", "e2"]));
        }
        // Refused by name: the chain, the rule, the removal and the unresolved pick.
        let refused = |selection: Value, needle: &str| {
            let message = read(&selection).unwrap_err();
            assert!(message.contains(needle), "{message}");
        };
        for (value, needle) in [
            (json!({"continuity":{"kind":"g2"}}), "other than tangent"),
            (
                json!({"continuity":{"kind":"native","value":"x"}}),
                "other than tangent",
            ),
            (json!({"continuity":{}}), "other than tangent"),
            (json!({"angle":{"kind":"literal","value":0.1}}), "tolerance"),
            (json!({"gap":{"kind":"literal","value":0.1}}), "tolerance"),
        ] {
            refused(
                rule(
                    term(
                        json!({"kind":"explicit"}),
                        Some(json!({"kind":"connected","value":value})),
                    ),
                    json!([]),
                ),
                needle,
            );
        }
        refused(
            rule(
                term(json!({"kind":"explicit"}), Some(json!({"kind":"minimal"}))),
                json!([]),
            ),
            "only where it cannot end",
        );
        refused(
            rule(term(json!({"kind":"explicit"}), None), json!([])),
            "whether it extends",
        );
        refused(
            rule(
                term(
                    json!({"kind":"of","value":{"kind":"edge"}}),
                    Some(json!({"kind":"off"})),
                ),
                json!([]),
            ),
            "names faces",
        );
        refused(
            rule(
                term(json!({"kind":"explicit"}), Some(json!({"kind":"off"}))),
                json!([term(json!({"kind":"explicit"}), None)]),
            ),
            "removes edges",
        );
        let mut unresolved = off;
        unresolved["picks"]["value"]["terms"][0]["seeds"][0]["resolution"] =
            json!({"kind":"unresolved","reason":"not_found"});
        refused(unresolved, "did not resolve");
        refused(
            json!({"at":{"kind":"input"},"picks":{"kind":"rule","value":{"terms":[],"excluded":[]}}}),
            "empty",
        );
    }

    #[test]
    fn the_stored_body_tells_whether_a_pick_runs_on_along_its_tangent_chain() {
        // Two straight edges that go on into one another from one vertex: a blend of the first
        // takes the second too where it runs on along tangent edges.
        let line = |id: &str, from: f64, to: f64, start: &str, end: &str| {
            json!({"edge": id, "curve_kind": "line",
                "start": {"x": from, "y": 0., "z": 0.}, "end": {"x": to, "y": 0., "z": 0.},
                "interior": {"x": (from + to) / 2., "y": 0., "z": 0.},
                "tangent": {"x": 1., "y": 0., "z": 0.},
                "ends_vertices": {"start": start, "end": end}})
        };
        let state = json!({"id": "before", "input_of": "blend", "edges": ["a", "b"],
            "edge_geometry": [line("a", 0., 5., "v", "w"), line("b", 5., 10., "w", "x")]});
        let after = |edges: Value| json!({"id": "blend:design-result", "output_of": "blend", "edges": edges});
        let operation = json!({"groups": [{
            "edges": {"at":{"kind":"input"},"picks":{"kind":"rule","value":{
                "terms":[{"rule":{"kind":"explicit"},
                    "seeds":[{"target":{"kind":"edge","value":"a"}}]}],
                "excluded":[]}}},
            "radius": {"kind":"constant","radius":{"kind":"literal","value":1.0}}}]});
        let read = |stored: Option<&Value>| {
            blend(
                "fillet",
                &operation,
                "blend",
                std::slice::from_ref(&state),
                stored,
                false,
                &Binder::new(&Value::Null),
            )
            .map(|(row, _)| row["value"]["groups"][0].clone())
        };
        // The tangent edge is still there: the blend takes only the edge its selection names.
        assert_eq!(
            read(Some(&after(json!(["b"])))).unwrap()["tangent_chain"],
            false
        );
        // It is gone: the blend ran on along the chain, which SolidCraft does by default.
        let mut gone = after(json!(["other"]));
        // An edge with a new id and no known course may be what is left of it.
        assert!(read(Some(&gone))
            .unwrap_err()
            .contains("whether it extends"));
        gone["edge_geometry"] = json!([line("other", 20., 25., "y", "z")]);
        assert!(read(Some(&gone)).unwrap().get("tangent_chain").is_none());
        // A state with no edges left is not the state this blend left.
        assert!(read(Some(&after(json!([]))))
            .unwrap_err()
            .contains("whether it extends"));
        // With nothing stored after it, whether the blend ran on stays open.
        assert!(read(None).unwrap_err().contains("whether it extends"));
        // A variable radius keeps SolidCraft's tangent chain, so it cannot take only the edges
        // its selection names.
        let mut variable = operation.clone();
        variable["groups"][0]["radius"] = json!({"kind": "variable", "stations": {
            "points": [
                {"at":{"kind":"parameter","value":{"along":{"kind":"chain"},
                    "fraction":{"kind":"literal","value":0.0}}},
                    "value":{"kind":"literal","value":2.0}},
                {"at":{"kind":"parameter","value":{"along":{"kind":"chain"},
                    "fraction":{"kind":"literal","value":1.0}}},
                    "value":{"kind":"literal","value":5.0}}],
            "law": {"kind": "linear"}}});
        let refusal = blend(
            "fillet",
            &variable,
            "blend",
            std::slice::from_ref(&state),
            Some(&after(json!(["b"]))),
            false,
            &Binder::new(&Value::Null),
        )
        .unwrap_err();
        assert!(refusal.contains("tangent chain"), "{refusal}");
    }

    #[test]
    fn native_blend_picks_prove_input_edges_and_rule_results() {
        let sample = json!({"edge":"input-edge","start":{"x":0.,"y":0.,"z":0.},"end":{"x":2.,"y":0.,"z":0.},"interior":{"x":1.,"y":0.,"z":0.},"tangent":{"x":1.,"y":0.,"z":0.},"curve_kind":"line"});
        let witness = json!({"point":sample["interior"],"endpoints":[sample["start"],sample["end"]],"direction":sample["tangent"],"curves":[{"kind":"line","value":{}}]});
        let state = json!({"id":"before","input_of":"blend","edges":["input-edge"],"edge_geometry":[sample]});
        let mut pick = json!({"target":{"kind":"native"},"resolved":[{"kind":"edge","value":"input-edge"}],"witness":witness});
        let selection =
            |pick: &Value| json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[pick]}});
        let check = |pick: &Value| {
            blend_edges(
                &selection(pick),
                "blend",
                std::slice::from_ref(&state),
                None,
            )
            .map(|(edges, _)| edges)
        };
        assert_eq!(
            check(&pick).unwrap()["value"]["edges"],
            json!(["input-edge"])
        );
        pick["resolved"][0]["value"] = json!("final-only");
        assert_eq!(
            check(&pick).unwrap()["value"]["edges"],
            json!(["input-edge"])
        );
        let rule = json!({"at":{"kind":"input"},"picks":{"kind":"rule","value":{"terms":[{"seeds":[{"target":{"kind":"native"}}]}],"excluded":[],"resolved":[pick]}}});
        assert_eq!(
            blend_edges(&rule, "blend", std::slice::from_ref(&state), None)
                .unwrap()
                .0["value"]["edges"],
            json!(["input-edge"])
        );
        for field in ["point", "direction", "endpoints", "curves"] {
            let mut bad = pick.clone();
            bad["witness"][field] = match field {
                "endpoints" => json!([sample["start"], sample["start"]]),
                "curves" => json!([{"kind":"circle"}]),
                _ => json!({"x":0.,"y":1.,"z":0.}),
            };
            assert!(check(&bad).unwrap_err().contains("differs"), "{field}");
        }
        assert!(check(&json!({"target":{"kind":"native"}}))
            .unwrap_err()
            .contains("no resolved input edge or witness"));
    }

    #[test]
    fn variable_fillet_projection_evaluates_stations_and_names_the_start() {
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"edge","value":"edge"}}]}});
        let state = json!({"id":"input","input_of":"blend","edges":["edge"]});
        for start in [None, Some("first"), Some("last"), Some("off_chain")] {
            let mut stations = json!({"points":[
                {"at":{"kind":"parameter","value":{"along":{"kind":"chain"},"fraction":{"kind":"literal","value":0.0}}},"value":{"kind":"literal","value":2.0}},
                {"at":{"kind":"parameter","value":{"along":{"kind":"chain"},"fraction":{"kind":"literal","value":1.0}}},"value":{"kind":"literal","value":5.0}}
            ],"law":{"kind":"linear"}});
            if let Some(start) = start {
                stations["chain_start"] = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"vertex","value":start}}]}});
            }
            let operation = json!({"sets":[{"kind":"edges","edges":selection,"section":{"size":{"kind":"variable","value":stations}}}],"native_options":{},"source_settings":{}});
            let (mapped, _) = blend(
                "fillet",
                &operation,
                "blend",
                std::slice::from_ref(&state),
                None,
                false,
                &Binder::new(&Value::Null),
            )
            .unwrap();
            let mut expected = stations.clone();
            for (index, (fraction, radius)) in [(0.0, 2.0), (1.0, 5.0)].into_iter().enumerate() {
                expected["points"][index]["at"]["value"]["fraction"] = json!(fraction);
                expected["points"][index]["value"] = json!(radius);
            }
            if let Some(start) = start {
                expected["chain_start"] = json!({"vertex": start});
            }
            assert_eq!(
                mapped["value"]["groups"][0]["radius"],
                json!({"kind":"variable","stations":expected})
            );
        }
    }

    #[test]
    fn typed_fillet_sets_keep_their_input_edges_and_radius() {
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"edge","value":"edge"}}]}});
        let mut operation = json!({"sets":[{"kind":"edges","edges":selection,"section":{"size":{"kind":"radius","value":{"kind":"literal","value":2.0}}},"hold":[null,null]}],"controls":{"corners":[],"limits":[],"transitions":[]},"native_options":{},"source_settings":{}});
        let state = json!({"id":"input","input_of":"blend","edges":["edge"]});
        let (row, _) = blend(
            "fillet",
            &operation,
            "blend",
            std::slice::from_ref(&state),
            None,
            false,
            &Binder::new(&Value::Null),
        )
        .unwrap();
        for style in [Value::Null, json!({"kind":"rolling_ball"})] {
            operation["corner_style"] = style;
            let (mapped, _) = blend(
                "fillet",
                &operation,
                "blend",
                std::slice::from_ref(&state),
                None,
                false,
                &Binder::new(&Value::Null),
            )
            .unwrap();
            assert_eq!(mapped, row);
        }
        // Legacy groups have a separate stated-field gate from typed sets.
        let mut legacy = json!({"groups":[{
            "edges":operation["sets"][0]["edges"],
            "radius":{"kind":"constant","radius":{"kind":"literal","value":2.0}}
        }]});
        for style in [Value::Null, json!({"kind":"rolling_ball"})] {
            legacy["corner_style"] = style;
            let (mapped, _) = blend(
                "fillet",
                &legacy,
                "blend",
                std::slice::from_ref(&state),
                None,
                false,
                &Binder::new(&Value::Null),
            )
            .unwrap();
            assert_eq!(mapped, row);
        }
        for location in ["/controls", "/sets/0", "/sets/0/section"] {
            let mut nested = operation.clone();
            nested.as_object_mut().unwrap().remove("corner_style");
            nested.pointer_mut(location).unwrap()["corner_style"] = json!({"kind":"rolling_ball"});
            let (mapped, _) = blend(
                "fillet",
                &nested,
                "blend",
                std::slice::from_ref(&state),
                None,
                false,
                &Binder::new(&Value::Null),
            )
            .unwrap();
            assert_eq!(mapped, row);
        }
        legacy["groups"][0]["corner_style"] = json!({"kind":"rolling_ball"});
        let (mapped, _) = blend(
            "fillet",
            &legacy,
            "blend",
            std::slice::from_ref(&state),
            None,
            false,
            &Binder::new(&Value::Null),
        )
        .unwrap();
        assert_eq!(mapped, row);
        for (style, reason) in [
            (
                json!({"kind":"setback"}),
                "setback fillet corners are not supported yet",
            ),
            (
                json!({"kind":"native","value":"synthetic"}),
                "its corner style is not supported yet",
            ),
        ] {
            operation["corner_style"] = style;
            assert_eq!(
                blend(
                    "fillet",
                    &operation,
                    "blend",
                    std::slice::from_ref(&state),
                    None,
                    false,
                    &Binder::new(&Value::Null),
                )
                .unwrap_err(),
                reason
            );
        }
        assert_eq!(
            row["value"]["groups"][0]["radius"],
            json!({"kind":"constant","radius":2.0})
        );
        assert_eq!(
            row["value"]["groups"][0]["edges"]["value"]["state"],
            "input"
        );
    }

    #[test]
    fn named_blend_edges_resolve_even_with_informative_native_text() {
        let state = json!({"id":"input","input_of":"blend","edges":["edge"]});
        let mut selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"edge","value":"edge"}}]}});
        let expected =
            blend_edges(&selection, "blend", std::slice::from_ref(&state), None).unwrap();
        selection["native"] = json!("synthetic source annotation");
        assert_eq!(
            blend_edges(&selection, "blend", std::slice::from_ref(&state), None).unwrap(),
            expected
        );
        selection["picks"]["value"][0]["target"]["value"] = json!("missing");
        assert!(blend_edges(&selection, "blend", &[state], None)
            .unwrap_err()
            .contains("not in"));
    }

    #[test]
    fn named_blend_edges_use_only_the_features_own_input_state() {
        let selection = json!({"at": {"kind": "input"}, "picks": {"kind": "named", "value": [{"target": {"kind": "edge", "value": "edge"}}]}});
        let state = json!({"id": "input", "input_of": "blend", "edges": ["edge"]});
        let (mapped, _) =
            blend_edges(&selection, "blend", std::slice::from_ref(&state), None).unwrap();
        assert_eq!(mapped["value"]["state"], "input");
        assert_eq!(mapped["value"]["edges"], json!(["edge"]));
        assert!(
            blend_edges(&selection, "other", std::slice::from_ref(&state), None)
                .unwrap_err()
                .contains("missing")
        );
        assert!(
            blend_edges(&selection, "blend", &[state.clone(), state], None)
                .unwrap_err()
                .contains("ambiguous")
        );
        assert!(blend_edges(
            &selection,
            "blend",
            &[json!({"id": "input", "input_of": "blend", "edges": []})],
            None
        )
        .unwrap_err()
        .contains("not in"));
    }

    #[test]
    fn blends_resolve_parameter_dimensions_without_evaluating_expressions() {
        for (kind, key, field, law) in [
            ("fillet", "radius", "radius", "constant"),
            ("chamfer", "spec", "distance", "distance"),
        ] {
            for binding in ["literal", "parameter", "negated"] {
                for resolved in [true, false] {
                    let mut design = json!({"parameters":[{
                        "id":"size", "name":"Blend size",
                        "kind":{"kind":"quantity","value":{"length":1,"mass":0,"angle":0,"time":0}},
                        "unit":[{"symbol":"mm","power":1}],
                        "definition":{"kind":"driven"},
                        "value": if resolved { json!({"kind":"number","value":2.0}) } else { Value::Null }
                    }]});
                    if !resolved {
                        design["parameters"][0]
                            .as_object_mut()
                            .unwrap()
                            .remove("value");
                    }
                    let binder = Binder::new(&design);
                    let mut dimension = json!({"kind":law});
                    dimension[field] = json!({"kind":binding,"value":
                        if binding == "literal" { json!(2.0) } else { json!("size") }});
                    let mut group = json!({"edges":{"kind":"historical","value":{"state":"input","edges":["edge"]}}});
                    group[key] = dimension;
                    let result = blend(
                        kind,
                        &json!({"groups":[group]}),
                        "blend",
                        &[],
                        None,
                        false,
                        &binder,
                    );
                    if resolved || binding == "literal" {
                        let (row, _) = result.unwrap();
                        assert_eq!(
                            row["value"]["groups"][0][key][field],
                            if binding == "negated" { -2.0 } else { 2.0 }
                        );
                        assert_eq!(
                            binder.take(),
                            if binding == "literal" {
                                vec![]
                            } else {
                                vec!["Blend size"]
                            }
                        );
                    } else {
                        let reason = result.unwrap_err();
                        assert!(reason.contains("Blend size"), "{reason}");
                        assert!(reason.contains("no resolved value"), "{reason}");
                    }
                }
            }
        }
    }

    #[test]
    fn design_blends_keep_input_selections_and_literal_dimensions() {
        for (kind, key, law) in [
            (
                "fillet",
                "radius",
                json!({"kind": "constant", "radius": {"kind": "literal", "value": 2.0}}),
            ),
            (
                "chamfer",
                "spec",
                json!({"kind": "distance", "distance": {"kind": "literal", "value": 1.0}}),
            ),
        ] {
            let edges =
                json!({"kind": "historical", "value": {"state": "input", "edges": ["edge"]}});
            let mut group = json!({"edges": edges});
            group[key] = law;
            let operation = json!({"groups": [group]});
            let (mapped, _) = blend(
                kind,
                &operation,
                "blend",
                &[],
                None,
                false,
                &Binder::new(&Value::Null),
            )
            .unwrap();
            assert_eq!(mapped["value"]["groups"][0]["edges"], edges);
            assert!(mapped["value"]["groups"][0][key][if kind == "fillet" {
                "radius"
            } else {
                "distance"
            }]
            .is_number());
            let mut missing = operation.clone();
            missing["groups"][0]["edges"] = json!({"kind": "native", "value": "pick"});
            assert!(blend(
                kind,
                &missing,
                "blend",
                &[],
                None,
                false,
                &Binder::new(&Value::Null)
            )
            .unwrap_err()
            .contains("historical input topology"));
            let mut setback = operation.clone();
            setback["setbacks"] = json!([{"vertex": "corner"}]);
            assert!(blend(
                kind,
                &setback,
                "blend",
                &[],
                None,
                false,
                &Binder::new(&Value::Null)
            )
            .unwrap_err()
            .contains("vertex setbacks"));
            let mut bound = operation;
            bound["groups"][0][key][if kind == "fillet" {
                "radius"
            } else {
                "distance"
            }] = json!({"kind": "parameter", "value": "size"});
            assert!(blend(
                kind,
                &bound,
                "blend",
                &[],
                None,
                false,
                &Binder::new(&Value::Null)
            )
            .unwrap_err()
            .contains("parameter"));
        }
    }
}

#[cfg(test)]
mod face_extent_tests {
    use super::super::tests::{feature_id, sketch_id, square_sketch};
    use super::*;

    #[test]
    fn stated_extrusion_modes_are_named_in_the_refusal() {
        let d = json!({"scopes":[{"definition":"part","roots":["root"]}],"containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
        let plan = Plan::new(&d).unwrap();
        let sketches = Sketches::new(&d);
        for mode in [json!("surface"), json!({"kind":"native"}), json!({})] {
            let why = extrude(
                &json!({"mode":mode}),
                "f",
                &plan,
                &sketches,
                &Binder::new(&d),
            )
            .unwrap_err();
            assert!(why.contains("extrusion mode"));
            assert!(why.contains("not supported yet"));
        }
    }

    #[test]
    fn curve_profiles_keep_selected_entities_and_their_carrier() {
        let (sketch, entities) = square_sketch(1, 1);
        let entity = entities.first().unwrap()["id"].clone();
        let d = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                {"kind":"feature","value":feature_id(1)}, {"kind":"feature","value":feature_id(2)}]}}],
            "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                {"id":feature_id(2),"definition":{"operation":{"kind":"revolve","value":{}}}}],
            "sketches":[sketch],"sketch_entities":entities});
        let plan = Plan::new(&d).unwrap();
        let sketches = Sketches::new(&d);
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"sketch_entity","value":entity}}]}});
        let (selected, dependencies) =
            swept_profile(Some(&selection), &feature_id(2), &plan, &sketches, true).unwrap();
        assert_eq!(selected["value"]["entities"], json!([entity]));
        assert_eq!(dependencies, [feature_id(1)]);
    }

    #[test]
    fn a_profile_of_disjoint_loops_depends_on_the_feature() {
        let (sketch, _) = square_sketch(1, 1);
        let round = |id: &str, u: f64| {
            json!({"id":id,"sketch":sketch_id(1),"construction":false,"definition":{"kind":"free",
                "value":{"kind":"circle","value":{"center":{"u":u,"v":0.0},"radius":1.0}}}})
        };
        let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"sketch_region","value":{"sketch":sketch_id(1),
                "region":{"outer":[{"entity":"a"},{"entity":"b"}],"holes":[]}}}}]}});
        let d = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                {"kind":"feature","value":feature_id(1)}, {"kind":"feature","value":feature_id(2)}]}}],
            "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                {"id":feature_id(2),"definition":{"operation":{"kind":"extrude","value":{"profile":selection}}}}],
            "sketches":[sketch],"sketch_entities":[round("a", 0.0), round("b", 4.0)]});
        let plan = Plan::new(&d).unwrap();
        let sketches = Sketches::new(&d);
        let read =
            |several| swept_profile(Some(&selection), &feature_id(2), &plan, &sketches, several);
        let (selected, _) = read(true).unwrap();
        assert_eq!(selected["value"]["profiles"], json!([0, 1]));
        assert!(read(false)
            .unwrap_err()
            .contains("this feature takes one region"));
    }

    #[test]
    fn a_boundary_closed_over_rounding_is_marked_for_its_bodies_to_confirm() {
        let run = |gap: f64, recorded: bool| {
            let (sketch, mut entities) = square_sketch(1, 1);
            entities[1]["definition"]["value"]["value"]["start"]["v"] = json!(gap);
            let outer: Vec<Value> = entities
                .iter()
                .map(|entity| json!({"entity": entity["id"], "fragment": {"index": 0, "count": 1}}))
                .collect();
            let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
                {"target":{"kind":"sketch_region","value":{"sketch":sketch_id(1),
                    "region":{"outer":outer,"holes":[]}}}}]}});
            let d = json!({"scopes":[{"definition":"part","roots":["root"]}],
                "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                    {"kind":"feature","value":feature_id(1)}, {"kind":"feature","value":feature_id(2)}]}}],
                "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                    {"id":feature_id(2),"definition":{"operation":{"kind":"extrude","value":{"profile":selection}}}}],
                "sketches":[sketch],"sketch_entities":entities});
            let mut plan = Plan::new(&d).unwrap();
            if recorded {
                plan.recorded_extrudes.insert(feature_id(2));
            }
            let sketches = Sketches::new(&d);
            // What else the step lacks does not matter here: the profile is read first.
            let _ = extrude(
                &json!({"profile": selection}),
                &feature_id(2),
                &plan,
                &sketches,
                &Binder::new(&d),
            );
            let marked = plan.over_rounding.borrow().contains(&feature_id(2));
            marked
        };
        assert!(run(5e-7, true));
        assert!(!run(0.0, true));
        assert!(!run(5e-7, false));
    }

    #[test]
    fn regions_beside_a_face_are_marked_for_their_bodies_to_confirm() {
        let run = |beside: Value, recorded: bool| {
            let (sketch, entities) = square_sketch(1, 1);
            let outer: Vec<Value> = entities
                .iter()
                .map(|entity| json!({"entity": entity["id"]}))
                .collect();
            let selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
                {"target":{"kind":"sketch_region","value":{"sketch":sketch_id(1),
                    "region":{"outer":outer,"holes":[]}}}}, beside]}});
            let d = json!({"scopes":[{"definition":"part","roots":["root"]}],
                "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                    {"kind":"feature","value":feature_id(1)}, {"kind":"feature","value":feature_id(2)}]}}],
                "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                    {"id":feature_id(2),"definition":{"operation":{"kind":"extrude","value":{"profile":selection}}}}],
                "sketches":[sketch],"sketch_entities":entities});
            let mut plan = Plan::new(&d).unwrap();
            if recorded {
                plan.recorded_extrudes.insert(feature_id(2));
            }
            let _ = extrude(
                &json!({"profile": selection}),
                &feature_id(2),
                &plan,
                &Sketches::new(&d),
                &Binder::new(&d),
            );
            let marked = plan.beside_faces.borrow().contains(&feature_id(2));
            marked
        };
        let on = |kind: &str| {
            json!({"target":{"kind":"native","value":{}},
                "resolved":[{"kind":kind,"value":"synthetic:geometry:x#1"}]})
        };
        assert!(run(on("face"), true));
        assert!(!run(on("face"), false), "no body can confirm it");
        assert!(!run(on("edge"), true));
        assert!(!run(json!({"target":{"kind":"native","value":{}}}), true));
    }

    #[test]
    fn native_region_picks_use_the_tagged_target_text() {
        let (sketch, entities) = square_sketch(1, 1);
        let d = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                {"kind":"feature","value":feature_id(1)}, {"kind":"feature","value":feature_id(2)}]}}],
            "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                {"id":feature_id(2),"definition":{"operation":{"kind":"revolve","value":{}}}}],
            "sketches":[sketch],"sketch_entities":entities});
        let plan = Plan::new(&d).unwrap();
        let sketches = Sketches::new(&d);
        let mut selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
            {"target":{"kind":"sketch","value":sketch_id(1)}},
            {"target":{"kind":"native","value":{"codec":"f3d","value":{"kind":"text","value":"synthetic-region"}}}}]}});
        let (selected, dependencies) =
            swept_profile(Some(&selection), &feature_id(2), &plan, &sketches, true).unwrap();
        assert_eq!(
            selected,
            json!({"kind":"sketch_selection","value":{"sketch":sketch_id(1),"selections":["synthetic-region"]}})
        );
        assert_eq!(dependencies, [feature_id(1)]);
        selection["picks"]["value"][1]["target"]["value"]["value"]["kind"] = json!("bytes");
        assert!(swept_profile(Some(&selection), &feature_id(2), &plan, &sketches, true).is_err());
    }

    #[test]
    fn a_native_pick_in_a_sketch_keeps_the_sketch_where_the_bodies_are_stored() {
        let (sketch, entities) = square_sketch(1, 1);
        let pick = |sketch: String| {
            json!({"target":{"kind":"native","value":{"within":{"kind":"sketch","value":sketch}}},
                "native":{"value":{"kind":"text","value":"synthetic-region"}}})
        };
        let select = |picks: Vec<Value>| json!({"at":{"kind":"input"},"picks":{"kind":"named","value":picks}});
        let d = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                {"kind":"feature","value":feature_id(1)}, {"kind":"feature","value":feature_id(2)}]}}],
            "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                {"id":feature_id(2),"definition":{"operation":{"kind":"extrude","value":{}}}}],
            "sketches":[sketch],"sketch_entities":entities});
        let mut plan = Plan::new(&d).unwrap();
        let sketches = Sketches::new(&d);
        let one = select(vec![pick(sketch_id(1))]);
        let read = |plan: &Plan, selection: &Value| {
            swept_profile(Some(selection), &feature_id(2), plan, &sketches, true)
        };
        // Without stored bodies to measure against, the pick stays the refusal operand it is.
        assert_eq!(
            read(&plan, &one).unwrap(),
            (
                json!({"kind":"native","value":"synthetic-region"}),
                Vec::new()
            )
        );
        plan.recorded_extrudes.insert(feature_id(2));
        assert_eq!(
            read(&plan, &one).unwrap(),
            (
                json!({"kind":"sketch_selection","value":{"sketch":sketch_id(1),"selections":["synthetic-region"]}}),
                vec![feature_id(1)]
            )
        );
        let mut numbered = one.clone();
        numbered["picks"]["value"][0]["native"]["value"] = json!({"kind":"integers","value":[7]});
        let (kept, _) = native_in_sketch(&numbered, &feature_id(2), &plan, &sketches).unwrap();
        assert_eq!(kept["value"]["selections"], json!(["[7]"]));
        // Two sketches, or one the history does not hold, name no sketch to look in.
        let split = select(vec![pick(sketch_id(1)), pick(sketch_id(3))]);
        assert_eq!(
            native_in_sketch(&split, &feature_id(2), &plan, &sketches),
            None
        );
        let gone = select(vec![pick(sketch_id(3))]);
        assert_eq!(read(&plan, &gone).unwrap().0["kind"], "native");
    }

    #[test]
    fn missing_revolve_operands_keep_the_named_refusal() {
        let d = json!({"scopes":[{"definition":"part","roots":["root"]}],"containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
        let plan = Plan::new(&d).unwrap();
        let sketches = Sketches::new(&d);
        let binder = Binder::new(&d);
        let row = revolve(&json!({"profile":{"at":{"kind":"input"},"picks":{"kind":"unread"}},"output":{"body":{"kind":"solid"},"boolean":{"kind":"new_body"}}}), "f", &plan, &sketches, &binder).unwrap().0;
        assert_eq!(row["value"]["construction"]["kind"], "unresolved");
        assert_eq!(row["value"]["construction"]["value"]["kind"], "profile");
    }

    #[test]
    fn face_origins_and_limits_preserve_historical_operands() {
        let (sketch, entities) = square_sketch(1, 1);
        let d = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                {"kind":"feature","value":feature_id(1)}, {"kind":"feature","value":feature_id(2)}]}}],
            "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                {"id":feature_id(2),"definition":{"operation":{"kind":"extrude","value":{}}}}],
            "sketches":[sketch],"sketch_entities":entities});
        let mut plan = Plan::new(&d).unwrap();
        plan.input_topologies =
            vec![json!({"id":"input","input_of":feature_id(2),"faces":["test:brep:face#1"]})];
        let faces = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"entity","value":{"kind":"generated","value":{"kind":"face","feature":feature_id(1),"index":0}}},"resolved":[{"kind":"face","value":"test:brep:face#1"}]}]}});
        let operation = json!({"profile":super::super::tests::whole_sketch(1),
            "direction":{"kind":"profile_normal"},
            "origin":{"kind":"faces","value":{"faces":faces,"offset":{"kind":"literal","value":2.0}}},
            "span":{"kind":"between","start":{"kind":"at_origin"},"end":{"kind":"to_geometry","value":{
                "target":faces,"offset":{"kind":"translated","value":{"kind":"literal","value":3.0}}}}},
            "output":{"body":{"kind":"solid"},"boolean":{"kind":"new_body"}}});
        let run = |op: &Value, plan: &Plan| {
            extrude(
                op,
                &feature_id(2),
                plan,
                &Sketches::new(&d),
                &Binder::new(&d),
            )
        };
        let (row, dependencies) = run(&operation, &plan).unwrap();
        assert_eq!(row["value"]["start"]["kind"], "from_face");
        assert_eq!(row["value"]["start"]["offset"], 2.0);
        assert_eq!(row["value"]["extent"]["side"]["termination"]["offset"], 3.0);
        assert_eq!(row["value"]["start"]["face"]["value"]["state"], "input");
        assert_eq!(dependencies, vec![feature_id(1)]);
        // Native from-face origins use the same historical witness proof as limits.
        let surface =
            json!({"kind":"plane","origin":{"x":0,"y":0,"z":7},"normal":{"x":0,"y":0,"z":1}});
        plan.input_topologies[0]["face_geometry"] =
            json!([{"face":"test:brep:face#1","surface":surface}]);
        let mut from_face = operation.clone();
        from_face["origin"]["value"]["faces"]["picks"]["value"] = json!([{
            "target":{"kind":"native"},"resolved":[{"kind":"face","value":"final-only"}],
            "witness":{"surface":surface}}]);
        let (from_row, _) = run(&from_face, &plan).unwrap();
        assert_eq!(
            from_row["value"]["start"]["face"]["value"]["faces"],
            json!(["test:brep:face#1"])
        );
        let mut face_profile = operation.clone();
        face_profile["profile"] = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"feature_result","value":feature_id(1)},
            "resolved":[{"kind":"face","value":"test:brep:face#1"}]}]}});
        let (row, dependencies) = run(&face_profile, &plan).unwrap();
        assert_eq!(row["value"]["profile"]["value"]["kind"], "historical");
        assert!(dependencies.is_empty());
        plan.input_topologies.clear();
        assert!(run(&face_profile, &plan).unwrap_err().contains("topology"));
        assert!(run(&operation, &plan).unwrap_err().contains("topology"));
    }
}

#[cfg(test)]
mod native_profile_tests {
    use super::*;
    #[test]
    fn historical_profile_native_record_keeps_the_complete_operand() {
        let original = json!({"kind":"historical_faces","value":{
            "state":"synthetic:model:state#input",
            "faces":["synthetic:model:face#top"],"native":["synthetic cap"]}});
        let mut selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"native","value":{"codec":"synthetic","value":{
                "kind":"text","value":original.to_string()}}}}]}});
        assert_eq!(native_profile(&selection), Some(original.clone()));
        selection["at"]["kind"] = json!("output");
        assert!(native_profile(&selection).is_none());
        // The design wire states the source's name beside the target.
        let beside = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"native","value":{}},
            "native":{"codec":"synthetic","value":{"kind":"text","value":original.to_string()}}}]}});
        assert_eq!(native_profile(&beside), Some(original));
    }

    #[test]
    fn a_rule_names_the_faces_it_came_to() {
        let face = json!({"target":{"kind":"native","value":{}},
            "resolved":[{"kind":"face","value":"test:model:face#1"}]});
        let rule = |found: Value| {
            json!({"at":{"kind":"input"},"picks":{"kind":"rule","value":{
                "terms":[],"excluded":[],"resolved":found}}})
        };
        assert_eq!(
            faces_of_rule(&rule(json!([face]))),
            Some(json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[face]}}))
        );
        assert!(faces_of_rule(&rule(json!([]))).is_none());
        let open = json!({"target":{"kind":"native","value":{}}});
        assert!(faces_of_rule(&rule(json!([face, open]))).is_none());
    }

    #[test]
    fn native_profiles_remain_refusal_operands_without_accepting_contexts() {
        let mut selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"native","value":{"codec":"test","value":{"kind":"text","value":"synthetic:profile#1"}}}
        }]}});
        assert_eq!(
            native_profile(&selection).unwrap(),
            json!({"kind":"native","value":"synthetic:profile#1"})
        );
        selection["picks"]["value"][0]["instance"] = json!("unresolved");
        assert!(native_profile(&selection).is_none());
    }
}

#[cfg(test)]
mod native_face_profile_tests {
    use super::*;

    fn plane() -> Value {
        json!({"kind":"plane","value":{"origin":{"x":0.0,"y":0.0,"z":10.0},
            "normal":{"x":0.0,"y":0.0,"z":1.0}}})
    }

    /// The input state of `consumer` with its top face on `surface`.
    fn plan(surface: Value) -> Plan {
        let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
        let mut plan = Plan::new(&design).unwrap();
        plan.input_topologies = vec![json!({
            "id":"synthetic:model:state#input","input_of":"consumer",
            "faces":["synthetic:model:face#top"],
            "face_geometry":[{"face":"synthetic:model:face#top","surface":surface,
                "reversed":false}]})];
        plan
    }

    fn selection() -> Value {
        json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"native","value":{}},
            "native":{"codec":"f3d","value":{"kind":"integers","value":[3]}},
            "resolved":[{"kind":"face","value":"synthetic:model:face#top"}],
            "witness":{"surface":plane()}}]}})
    }

    fn read(plan: &Plan, selection: &Value) -> Result<Value, String> {
        let design = json!({});
        swept_profile(
            Some(selection),
            "consumer",
            plan,
            &Sketches::new(&design),
            true,
        )
        .map(|(profile, _)| profile)
    }

    #[test]
    fn a_native_profile_that_resolves_to_one_planar_face_is_that_face() {
        let profile = read(&plan(plane()), &selection()).unwrap();
        assert_eq!(profile["kind"], "historical");
        assert_eq!(
            profile["value"]["faces"],
            json!(["synthetic:model:face#top"])
        );
        assert_eq!(profile["value"]["state"], "synthetic:model:state#input");
        // The face's own recorded surface is what proves the profile is planar.
        assert!(
            read(&plan(json!({"kind":"cylinder","value":{}})), &selection())
                .unwrap_err()
                .contains("not a plane")
        );
        let mut unknown = plan(plane());
        unknown.input_topologies[0]["face_geometry"] = json!([]);
        assert!(read(&unknown, &selection())
            .unwrap_err()
            .contains("no recorded surface"));
        let mut elsewhere = plan(plane());
        elsewhere.input_topologies[0]["faces"] = json!(["synthetic:model:face#side"]);
        assert!(read(&elsewhere, &selection())
            .unwrap_err()
            .contains("not resolved in its input topology"));
        let mut absent = plan(plane());
        absent.input_topologies.clear();
        assert!(read(&absent, &selection())
            .unwrap_err()
            .contains("input topology"));
    }

    #[test]
    fn a_native_profile_that_names_no_single_face_is_not_one_face() {
        let mut two = selection();
        two["picks"]["value"][0]["resolved"] = json!([
            {"kind":"face","value":"synthetic:model:face#top"},
            {"kind":"face","value":"synthetic:model:face#side"}]);
        assert!(native_face_pick(&two).is_none());
        let mut edge = selection();
        edge["picks"]["value"][0]["resolved"] =
            json!([{"kind":"edge","value":"synthetic:model:edge#1"}]);
        assert!(native_face_pick(&edge).is_none());
        let mut outside = selection();
        outside["at"]["kind"] = json!("output");
        assert!(native_face_pick(&outside).is_none());
        // A stated operand beside the pick is not silently dropped.
        let mut stated = selection();
        stated["picks"]["value"][0]["context"] = json!({"kind":"body"});
        assert!(read(&plan(plane()), &stated)
            .unwrap_err()
            .contains("context"));
    }
}

#[cfg(test)]
mod sheet_output_tests {
    #[test]
    fn typed_sheet_output_projects_as_a_surface() {
        assert_eq!(
            super::solid(&serde_json::json!({"body":{"kind":"sheet"}})),
            Ok(Some(false))
        );
    }
}

#[cfg(test)]
mod boolean_target_tests {
    use super::*;

    fn target_plan() -> Plan {
        Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]})).unwrap()
    }

    fn revolve_op(output: &Value, plan: &Plan) -> Result<Value, String> {
        let design = json!({});
        let (row, _) = revolve(
            &json!({"output":output}),
            "consumer",
            plan,
            &Sketches::new(&design),
            &Binder::new(&design),
        )?;
        Ok(row["value"]["op"].clone())
    }

    #[test]
    fn revolves_share_the_extrude_proof_for_unread_and_complete_named_targets() {
        let mut plan = target_plan();
        for op in ["join", "cut", "intersect"] {
            let mut output = json!({"body":{"kind":"solid"},"boolean":{"kind":"apply",
                "op":{"kind":op},"targets":{"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}}}});
            plan.input_topologies =
                vec![json!({"input_of":"consumer","bodies":["test:geometry:body#1"]})];
            assert_eq!(revolve_op(&output, &plan).unwrap(), op);
            assert_eq!(extrude_op(&output, "consumer", &plan).unwrap(), op);
            let mut surface = output.clone();
            surface["body"] = json!({"kind":"sheet"});
            assert!(revolve_op(&surface, &plan).is_err());
            for count in [1, 2] {
                let bodies: Vec<_> = (1..=count)
                    .map(|i| format!("test:geometry:body#{i}"))
                    .collect();
                let picks: Vec<_> = bodies
                    .iter()
                    .map(|id| {
                        json!({
                    "target":{"kind":"feature_result","value":"test:design:feature#producer"},
                    "resolved":[{"kind":"body","value":id}]})
                    })
                    .collect();
                plan.input_topologies = vec![json!({"input_of":"consumer","bodies":bodies})];
                output["boolean"]["targets"]["picks"] = json!({"kind":"named","value":picks});
                assert_eq!(revolve_op(&output, &plan).unwrap(), op);
                assert_eq!(extrude_op(&output, "consumer", &plan).unwrap(), op);
            }
            output["boolean"]["targets"]["picks"]["value"]
                .as_array_mut()
                .unwrap()
                .pop();
            assert!(revolve_op(&output, &plan)
                .unwrap_err()
                .contains("only some"));
        }
    }

    #[test]
    fn revolves_keep_unproven_unread_targets_refused_with_the_same_reason() {
        let mut plan = target_plan();
        let targets = json!({"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}});
        for op in ["join", "cut", "intersect"] {
            let mut output = json!({"body":{"kind":"solid"},"boolean":{"kind":"apply",
                "op":{"kind":op},"targets":targets}});
            plan.input_topologies = vec![json!({"input_of":"consumer","bodies":["a"]})];
            assert_eq!(revolve_op(&output, &plan).unwrap(), op);
            let refusal = required_op(&output).unwrap_err();
            for inputs in [
                vec![],
                vec![json!({"input_of":"consumer","bodies":[]})],
                vec![json!({"input_of":"consumer","bodies":["a","b"]})],
                vec![json!({"input_of":"consumer","bodies":["a"]}); 2],
                vec![json!({"input_of":"other","bodies":["a"]})],
            ] {
                plan.input_topologies = inputs;
                assert_eq!(revolve_op(&output, &plan).unwrap_err(), refusal);
            }
            plan.input_topologies = vec![json!({"input_of":"consumer","bodies":["a"]})];
            for at in ["pinned", "current", "native"] {
                output["boolean"]["targets"]["at"] = json!({"kind":at});
                assert_eq!(revolve_op(&output, &plan).unwrap_err(), refusal);
            }
            output["boolean"]["targets"] = targets.clone();
            output["boolean"]["targets"]["native"] = json!({});
            assert_eq!(revolve_op(&output, &plan).unwrap_err(), refusal);
        }
    }

    #[test]
    fn all_targets_apply_to_one_or_two_input_bodies() {
        let mut plan = Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]})).unwrap();
        for bodies in [json!(["body-a"]), json!(["body-a", "body-b"])] {
            plan.input_topologies = vec![json!({"input_of":"consumer","bodies":bodies})];
            for op in ["join", "cut", "intersect"] {
                let output = json!({"boolean":{"kind":"apply",
                    "op":{"kind":op},"targets":{"kind":"all"}}});
                assert_eq!(extrude_op(&output, "consumer", &plan).unwrap(), op);
                assert_eq!(required_op(&output).unwrap(), op);
            }
        }
    }

    #[test]
    fn unsupported_boolean_target_form_keeps_named_refusal() {
        let output = json!({"boolean":{"kind":"apply","op":{"kind":"cut"},
            "targets":{"kind":"native","value":"synthetic"}}});
        assert_eq!(
            required_op(&output).unwrap_err(),
            "its named Boolean targets are not supported yet for this operation"
        );
    }

    #[test]
    fn unread_join_has_one_target_only_with_one_proven_input_body() {
        let mut plan = Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]})).unwrap();
        let output = json!({"body":{"kind":"solid"},"boolean":{"kind":"apply",
            "op":{"kind":"join"},"targets":{"kind":"selected","at":{"kind":"input"},"picks":{"kind":"unread"}}}});
        plan.input_topologies
            .push(json!({"input_of":"consumer","bodies":["body-a"]}));
        assert_eq!(extrude_op(&output, "consumer", &plan).unwrap(), "join");
        plan.input_topologies[0]["bodies"] = json!(["body-a", "body-b"]);
        assert!(extrude_op(&output, "consumer", &plan).is_err());
        plan.input_topologies[0]["bodies"] = json!(["body-a"]);
        plan.input_topologies.push(plan.input_topologies[0].clone());
        assert!(extrude_op(&output, "consumer", &plan).is_err());
    }

    #[test]
    fn explicit_targets_must_equal_the_complete_input_body_set() {
        let mut plan = Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]})).unwrap();
        let output = json!({"body":{"kind":"solid"},"boolean":{"kind":"apply",
            "op":{"kind":"cut"},"targets":{"kind":"selected","at":{"kind":"input"},
            "picks":{"kind":"named","value":[{"target":{"kind":"feature_result","value":"test:design:feature#producer"},"resolved":[{"kind":"body","value":"test:geometry:body#1"}]}]}}}});
        assert!(extrude_op(&output, "consumer", &plan)
            .unwrap_err()
            .contains("missing"));
        plan.input_topologies
            .push(json!({"id":"input","input_of":"consumer",
            "bodies":["test:geometry:body#1"]}));
        assert_eq!(extrude_op(&output, "consumer", &plan).unwrap(), "cut");
        plan.input_topologies[0]["bodies"] =
            json!(["test:geometry:body#1", "test:geometry:body#2"]);
        assert!(extrude_op(&output, "consumer", &plan)
            .unwrap_err()
            .contains("only some"));
        plan.input_topologies[0]["bodies"] = json!(["test:geometry:body#2"]);
        assert!(extrude_op(&output, "consumer", &plan).is_err());
        plan.input_topologies[0]["bodies"] = json!(["test:geometry:body#1"]);
        plan.input_topologies.push(plan.input_topologies[0].clone());
        assert!(extrude_op(&output, "consumer", &plan)
            .unwrap_err()
            .contains("ambiguous"));
    }

    #[test]
    fn a_target_picked_twice_takes_part_once() {
        let mut plan = Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]})).unwrap();
        let bodies = [1, 2, 3].map(|n| format!("test:geometry:body#{n}"));
        plan.input_topologies
            .push(json!({"id":"input","input_of":"consumer","bodies":bodies}));
        let picks = [2, 1, 2].map(|n: usize| {
            json!({"target":{"kind":"native","value":{}},
                "resolved":[{"kind":"body","value":bodies[n]}]})
        });
        let output = json!({"body":{"kind":"solid"},"boolean":{"kind":"apply",
            "op":{"kind":"join"},"targets":{"kind":"selected","at":{"kind":"input"},
            "picks":{"kind":"named","value":picks}}}});
        let mut row = Map::new();
        assert_eq!(
            partial_op(&output, "consumer", &plan, &mut row),
            Some("join")
        );
        assert_eq!(
            row["targets"],
            json!({"kind":"bodies","value":[bodies[1], bodies[2]]})
        );
        // A body split since it was picked: every piece takes part.
        let mut split = output.clone();
        split["boolean"]["targets"]["picks"]["value"] = json!([
            {"target":{"kind":"native","value":{}},"resolved":[
                {"kind":"body","value":bodies[2]},{"kind":"body","value":bodies[0]}]}]);
        let mut row = Map::new();
        assert_eq!(
            partial_op(&split, "consumer", &plan, &mut row),
            Some("join")
        );
        assert_eq!(
            row["targets"],
            json!({"kind":"bodies","value":[bodies[0], bodies[2]],"pieces":[bodies[0], bodies[2]]})
        );
        // One pick that resolves to nothing refuses the step, repeated picks or not.
        let mut unknown = output.clone();
        unknown["boolean"]["targets"]["picks"]["value"][1]
            .as_object_mut()
            .unwrap()
            .remove("resolved");
        let mut row = Map::new();
        assert_eq!(partial_op(&unknown, "consumer", &plan, &mut row), None);
        assert!(row.is_empty());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod feature_profile_tests {
    use super::*;
    #[test]
    fn bare_feature_results_keep_identity_and_contextual_picks_do_not_collapse() {
        let source = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{
            "target":{"kind":"feature_result","value":"test:design:feature#1"}}]}});
        assert_eq!(feature_profile(&source), Some("test:design:feature#1"));
        for case in ["state", "resolved", "instance", "native", "several"] {
            let mut pick = source.clone();
            match case {
                "state" => pick["at"] = json!({"kind":"current"}),
                "resolved" => pick["picks"]["value"][0]["resolved"] = json!([]),
                "instance" => pick["picks"]["value"][0]["instance"] = json!({}),
                "native" => pick["native"] = json!({}),
                _ => {
                    let second = pick["picks"]["value"][0].clone();
                    pick["picks"]["value"].as_array_mut().unwrap().push(second);
                }
            }
            assert_eq!(feature_profile(&pick), None, "{case}");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod revolve_axis_boundary_tests {
    use super::super::tests::{feature_id, sketch_id, square_sketch};
    use super::*;

    #[test]
    fn closed_half_profile_keeps_axis_edge_and_separate_centerline_stays_construction() {
        for separate in [false, true] {
            let (sketch, mut entities) = square_sketch(1, 1);
            for entity in &mut entities {
                entity["construction"] = json!(false);
            }
            let boundary: Vec<_> = entities.iter().map(|e| json!({"entity":e["id"]})).collect();
            let axis_id = if separate {
                let mut axis = entities[3].clone();
                axis["id"] = json!("test:design:sketch-entity#centerline");
                axis["construction"] = json!(true);
                // A separate centerline outside the closed rectangle.
                axis["definition"]["value"]["value"]["start"]["u"] = json!(-2.0);
                axis["definition"]["value"]["value"]["end"]["u"] = json!(-2.0);
                let id = axis["id"].clone();
                entities.push(axis);
                id
            } else {
                entities[3]["id"].clone()
            };
            let profile = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[
                {"target":{"kind":"sketch_region","value":{"sketch":sketch_id(1),"region":{"outer":boundary,"holes":[]}}}}]}});
            let axis_selection = json!({"at":{"kind":"input"},"picks":{"kind":"named","value":[{"target":{"kind":"sketch_entity","value":axis_id}}]}});
            let operation = json!({"profile":profile,"axis":{"resolved":{"origin":{"x":if separate {-2.0} else {0.0},"y":0.0,"z":0.0},"direction":{"x":0.0,"y":1.0,"z":0.0}},
                "inputs":[{"role":{"subject":"whole","relation":{"kind":"coincident"}},"reference":{"kind":"picks","value":axis_selection}}]},
                "output":{"body":{"kind":"solid"},"boolean":{"kind":"new_body"}}});
            let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
                "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                    {"kind":"feature","value":feature_id(1)},{"kind":"feature","value":feature_id(2)}]}}],
                "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                    {"id":feature_id(2),"definition":{"operation":{"kind":"revolve","value":operation}}}],
                "sketches":[sketch],"sketch_entities":entities});
            let plan = Plan::new(&design).unwrap();
            let sketches = Sketches::new(&design);
            let (row, dependencies) = revolve(
                &operation,
                &feature_id(2),
                &plan,
                &sketches,
                &Binder::new(&Value::Null),
            )
            .unwrap();
            assert_eq!(dependencies, [feature_id(1)]);
            assert_eq!(
                row["value"]["construction"]["value"]["profile"]["kind"],
                "sketch_profiles"
            );
            let (sketch_row, curves, _) = sketches.build(&sketch_id(1)).unwrap();
            assert_eq!(sketch_row["profiles"][0].as_array().unwrap().len(), 4);
            assert_eq!(
                curves.iter().filter(|e| e["construction"] == true).count(),
                usize::from(separate)
            );
            if !separate {
                let mut open_operation = operation.clone();
                open_operation["profile"]["picks"]["value"][0]["target"]["value"]["region"]
                    ["outer"]
                    .as_array_mut()
                    .unwrap()
                    .pop();
                let mut open_design = design.clone();
                open_design["features"][1]["definition"]["operation"]["value"] =
                    open_operation.clone();
                let open_plan = Plan::new(&open_design).unwrap();
                let open_sketches = Sketches::new(&open_design);
                assert!(revolve(
                    &open_operation,
                    &feature_id(2),
                    &open_plan,
                    &open_sketches,
                    &Binder::new(&Value::Null)
                )
                .unwrap_err()
                .contains("is not uniquely closed"));
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod profile_endpoint_point_tests {
    use super::super::tests::{feature_id, sketch_id, square_sketch};
    use super::*;

    #[test]
    fn extrudes_and_revolves_ignore_endpoint_and_isolated_points() {
        for family in ["extrude", "revolve"] {
            for selection_kind in ["sketch", "sketch_entity", "sketch_region"] {
                let mut expected = None;
                for isolated in [false, true] {
                    let (sketch, mut entities) = square_sketch(1, 1);
                    let mut points = Vec::new();
                    for (i, entity) in entities.iter().enumerate() {
                        points.push(json!({"id":format!("test:design:sketch-entity#point{i}"),"sketch":sketch_id(1),
                            "definition":{"kind":"free","value":{"kind":"point","value":entity.pointer("/definition/value/value/start")}},
                            "roles":[],"construction":false}));
                    }
                    if isolated {
                        points.push(json!({"id":"test:design:sketch-entity#isolated","sketch":sketch_id(1),
                            "definition":{"kind":"free","value":{"kind":"point","value":{"u":31.0,"v":27.0}}},"roles":[],"construction":false}));
                    }
                    entities.extend(points);
                    let edges: Vec<_> =
                        entities.iter().map(|e| json!({"entity":e["id"]})).collect();
                    let picks = match selection_kind {
                        "sketch" => json!([{"target":{"kind":"sketch","value":sketch_id(1)}}]),
                        "sketch_entity" => json!(entities
                            .iter()
                            .rev()
                            .map(|e| json!({"target":{"kind":"sketch_entity","value":e["id"]}}))
                            .collect::<Vec<_>>()),
                        _ => {
                            json!([{"target":{"kind":"sketch_region","value":{"sketch":sketch_id(1),"region":{"outer":edges,"holes":[]}}}}])
                        }
                    };
                    let operation = json!({"profile":{"at":{"kind":"input"},"picks":{"kind":"named","value":picks}},
                        "axis":{"inputs":[],"resolved":{"origin":{"x":0.0,"y":0.0,"z":0.0},"direction":{"x":0.0,"y":1.0,"z":0.0}}},
                        "output":{"body":{"kind":"solid"},"boolean":{"kind":"new_body"}}});
                    let mut operation = operation;
                    if family == "extrude" {
                        operation.as_object_mut().unwrap().remove("axis");
                    }
                    // A sweep without a stated extent is refused, so state one.
                    operation["span"] = super::super::tests::blind(2.0);
                    let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
                        "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[
                            {"kind":"feature","value":feature_id(1)},{"kind":"feature","value":feature_id(2)}]}}],
                        "features":[{"id":feature_id(1),"definition":{"operation":{"kind":"sketch","value":sketch_id(1)}}},
                            {"id":feature_id(2),"definition":{"operation":{"kind":family,"value":operation}}}],
                        "sketches":[sketch],"sketch_entities":entities});
                    let plan = Plan::new(&design).unwrap();
                    let sketches = Sketches::new(&design);
                    let binder = Binder::new(&Value::Null);
                    let result = if family == "extrude" {
                        extrude(&operation, &feature_id(2), &plan, &sketches, &binder)
                    } else {
                        revolve(&operation, &feature_id(2), &plan, &sketches, &binder)
                    };
                    let (row, dependencies) = result.unwrap();
                    assert_eq!(dependencies, [feature_id(1)]);
                    if let Some(expected) = &expected {
                        assert_eq!(&row, expected, "{family} {selection_kind}: isolated points must leave the region unchanged");
                    } else {
                        expected = Some(row);
                    }
                    let (sketch, _, _) = sketches.build(&sketch_id(1)).unwrap();
                    assert_eq!(sketch["profiles"][0].as_array().unwrap().len(), 4);
                }
            }
        }
    }
}

#[cfg(test)]
mod chamfer_reference_tests {
    use super::*;

    #[test]
    fn explicit_chamfer_reference_faces_name_the_missing_target_selector() {
        let design = Value::Null;
        let binder = Binder::new(&design);
        for size in [
            json!({"kind":"distances","value":{"first":{"kind":"literal","value":1.0},"second":{"kind":"literal","value":2.0}}}),
            json!({"kind":"distance_angle","value":{"distance":{"kind":"literal","value":1.0},"angle":{"kind":"literal","value":0.6}}}),
        ] {
            let operation = json!({"sets":[{"edges":{},"size":size,
                "reference":{"at":{"kind":"input"},"picks":{"kind":"named","value":[{
                    "target":{"kind":"entity","value":"test:geometry:face#1"}}]}}}]});
            let error = blend(
                "chamfer",
                &operation,
                "test:design:feature#1",
                &[],
                None,
                false,
                &binder,
            )
            .unwrap_err();
            assert!(
                error.contains("no reference-face selector for distance2 or angle"),
                "{error}"
            );
        }
    }
}

#[cfg(test)]
mod curve_tests {
    use super::*;

    #[test]
    fn refusals_name_the_typed_recipe_and_native_label() {
        for family in [
            "spline",
            "helix",
            "projection",
            "intersection",
            "bridge",
            "text",
            "constructed",
            "corner",
            "polygon",
            "point",
            "equation",
            "combined",
            "offset",
            "smoothed",
        ] {
            let reason = curve_refusal(&json!({"definition":{"kind":family}}));
            assert!(reason.contains(family), "{reason}");
            assert!(reason.contains("not projected yet"), "{reason}");
        }
        for name in ["synthetic_composite", "synthetic_split_line"] {
            let reason = curve_refusal(&json!({"definition":{"kind":"native","value":name}}));
            assert!(reason.contains(name), "{reason}");
            assert!(reason.contains("body topology"), "{reason}");
        }
        assert!(curve_refusal(&json!({})).contains("unstated"));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod base_mesh_tests {
    use super::*;

    fn stored(value: Value) -> Projection {
        let design = json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]});
        project(
            &json!({"kind":"stored","value":value}),
            "mesh",
            &Plan::new(&design).unwrap(),
            &Sketches::new(&design),
            &Binder::new(&Value::Null),
        )
    }

    fn base() -> Value {
        json!({"bodies":[],"tessellations":["test:model:tessellation#2","test:model:tessellation#1"],"origin":{"kind":"base"}})
    }

    #[test]
    fn base_mesh_projects_every_id_in_source_order() {
        let (row, dependencies) = stored(base()).unwrap();
        assert_eq!(
            row,
            json!({"kind":"mesh_import","value":{"tessellations":{
            "kind":"tessellations","value":["test:model:tessellation#2","test:model:tessellation#1"]}}})
        );
        assert!(dependencies.is_empty());
    }

    #[test]
    fn mixed_bodies_and_meshes_are_refused() {
        let mut value = base();
        value["bodies"] = json!(["test:geometry:body#1"]);
        assert!(stored(value).unwrap_err().contains("stored tessellations"));
    }

    #[test]
    fn mesh_without_stated_bodies_is_refused() {
        let mut value = base();
        value.as_object_mut().unwrap().remove("bodies");
        assert!(stored(value).unwrap_err().contains("stored tessellations"));
    }

    #[test]
    fn other_mesh_origins_are_refused() {
        for origin in ["imported", "snapshot"] {
            let mut value = base();
            value["origin"] = json!({"kind":origin});
            assert!(stored(value).unwrap_err().contains("stored tessellations"));
        }
    }

    #[test]
    fn resolved_native_blend_picks_bind_without_names_or_witnesses() {
        // Synthetic design-layer selection, with no native file bytes or geometry.
        let pick = json!({"target":{"kind":"native","value":{}},
            "resolved":[{"kind":"edge","value":"synthetic:cube:edge#input"}]});
        let _: cadmpeg_ir::design::selection::Picked =
            serde_json::from_value(pick.clone()).unwrap();
        let selection = json!({"at":{"kind":"input"},
            "picks":{"kind":"named","value":[pick]}});
        let state = json!({"id":"before","input_of":"blend",
            "edges":["synthetic:cube:edge#input","synthetic:cube:edge#other"]});
        for kind in ["fillet", "chamfer"] {
            let dimension = if kind == "fillet" {
                json!({"radius":{"kind":"constant","radius":{"kind":"literal","value":0.5}}})
            } else {
                json!({"spec":{"kind":"distance","distance":{"kind":"literal","value":0.5}}})
            };
            let mut group = dimension;
            group["edges"] = selection.clone();
            let operation = json!({"groups":[group]});
            let (row, _) = blend(
                kind,
                &operation,
                "blend",
                std::slice::from_ref(&state),
                None,
                false,
                &Binder::new(&Value::Null),
            )
            .unwrap();
            assert_eq!(
                row["value"]["groups"][0]["edges"]["value"]["edges"],
                json!(["synthetic:cube:edge#input"])
            );
        }
        let mut missing = state.clone();
        missing["edges"] = json!(["synthetic:cube:edge#final"]);
        assert!(blend_edges(&selection, "blend", &[missing], None)
            .unwrap_err()
            .contains("no resolved input edge or witness"));
        assert!(blend_edges(&selection, "blend", &[], None).is_err());
    }
}

#[cfg(test)]
mod timeline_body_tests {
    use super::*;

    fn step(operation: Value) -> Value {
        json!({"suppressed":{"kind":"literal","value":false},"definition":{"operation":operation}})
    }

    fn extrude(boolean: Value) -> Value {
        step(json!({"kind":"extrude","value":{"profile":{},"output":{"boolean":boolean}}}))
    }

    /// A plan of `earlier` steps and a hole after them, in one component.
    fn plan(earlier: Vec<Value>) -> Plan {
        let mut plan = Plan::new(&json!({"scopes":[{"definition":"part","roots":["root"]}],
            "containers":[{"kind":"ordered","value":{"id":"root","kind":"timeline","members":[]}}]}))
        .unwrap();
        let hole = step(json!({"kind":"hole","value":{}}));
        let rows = earlier.into_iter().enumerate();
        for (at, (id, row)) in rows
            .map(|(at, row)| (format!("step{at}"), row))
            .chain([("hole".to_owned(), hole)])
            .enumerate()
        {
            plan.positions.insert(id.clone(), at);
            plan.owners.insert(id.clone(), None);
            plan.features.insert(id, row);
        }
        plan
    }

    fn block() -> Value {
        extrude(json!({"kind":"new_body"}))
    }

    #[test]
    fn a_stored_state_and_the_saved_bodies_decide_over_the_timeline() {
        let mut one = plan(vec![block()]);
        assert!(sole_body_without_state("hole", &one));
        one.final_body_count = Some(2);
        assert!(!sole_body_without_state("hole", &one));
        one.final_body_count = Some(1);
        assert!(sole_body_without_state("hole", &one));
        one.input_topologies = vec![json!({"input_of":"hole","bodies":["a","b"]})];
        assert!(!sole_body_without_state("hole", &one));
        assert!(!sole_body_without_state("hole", &plan(Vec::new())));
        assert!(!sole_body_without_state(
            "hole",
            &plan(vec![block(), block()])
        ));
    }

    #[test]
    fn a_cut_that_may_split_the_body_needs_the_saved_count() {
        let cut = extrude(json!({"kind":"apply","op":{"kind":"cut"}}));
        let mut design = plan(vec![block(), cut]);
        assert!(!sole_body_without_state("hole", &design));
        design.final_body_count = Some(1);
        assert!(sole_body_without_state("hole", &design));
        design.final_body_count = Some(2);
        assert!(!sole_body_without_state("hole", &design));
        let round = step(json!({"kind":"fillet"}));
        assert!(sole_body_without_state("hole", &plan(vec![block(), round])));
    }

    #[test]
    fn a_later_step_that_joins_or_removes_a_piece_leaves_the_split_open() {
        let apply = |op: &str| extrude(json!({"kind":"apply","op":{"kind":op}}));
        let behind = |earlier: Vec<Value>, later: Value| {
            let mut design = plan(earlier);
            design.final_body_count = Some(1);
            let at = design.positions.len();
            design.positions.insert("later".to_owned(), at);
            design.owners.insert("later".to_owned(), None);
            design.features.insert("later".to_owned(), later);
            sole_body_without_state("hole", &design)
        };
        // Two pieces before the hole can be one body again, or one of them can be gone.
        for op in ["join", "cut", "intersect"] {
            assert!(!behind(vec![block(), apply("cut")], apply(op)), "{op}");
            // One body before the hole stays one, whatever follows.
            assert!(behind(vec![block()], apply(op)), "{op}");
        }
        let unknown = step(json!({"kind":"native"}));
        assert!(!behind(vec![block(), apply("cut")], unknown));
        // These neither join pieces nor remove one.
        for kind in ["fillet", "chamfer", "sketch"] {
            let later = step(json!({ "kind": kind }));
            assert!(behind(vec![block(), apply("cut")], later), "{kind}");
        }
        // A later hole can remove a piece that a cut or join left. Holes alone are assumed
        // not to leave a piece that another hole removes.
        let hole = || step(json!({"kind":"hole","value":{}}));
        for op in ["join", "cut", "intersect"] {
            assert!(!behind(vec![block(), apply(op)], hole()), "{op}");
        }
        assert!(behind(vec![block(), hole()], hole()));
        assert!(!behind(vec![block(), apply("cut"), hole()], hole()));
        let mut skipped = hole();
        skipped["suppressed"]["value"] = json!(true);
        assert!(behind(vec![block(), apply("cut")], skipped));
        let mut inactive = apply("join");
        inactive["suppressed"]["value"] = json!(true);
        assert!(behind(vec![block(), apply("cut")], inactive));
    }

    #[test]
    fn an_unknown_step_or_a_part_cut_out_of_a_design_proves_nothing() {
        let unknown = step(json!({"kind":"native"}));
        assert!(!sole_body_without_state(
            "hole",
            &plan(vec![block(), unknown])
        ));
        let mut sheet = block();
        sheet["definition"]["operation"]["value"]["output"]["body"] = json!({"kind":"sheet"});
        // A surface is no body, before the hole or after it.
        assert!(!sole_body_without_state("hole", &plan(vec![sheet.clone()])));
        let cut = extrude(json!({"kind":"apply","op":{"kind":"cut"}}));
        for later in [sheet, block()] {
            let mut design = plan(vec![block(), cut.clone()]);
            let at = design.positions.len();
            design.positions.insert("later".to_owned(), at);
            design.owners.insert("later".to_owned(), None);
            design.features.insert("later".to_owned(), later);
            design.final_body_count = Some(2);
            design.saves_sheet = true;
            assert!(!sole_body_without_state("hole", &design));
        }
        // A general body can be a solid the steps do not explain, or a piece of a split one.
        let mut general = plan(vec![block()]);
        general.final_body_count = Some(0);
        general.saved_general_count = 1;
        assert!(sole_body_without_state("hole", &general));
        general.final_body_count = Some(1);
        assert!(!sole_body_without_state("hole", &general));
        let mut split = plan(vec![block(), cut.clone()]);
        split.final_body_count = Some(1);
        split.saved_general_count = 1;
        assert!(!sole_body_without_state("hole", &split));
        let mut part = plan(vec![block()]);
        part.split_out = true;
        assert!(!sole_body_without_state("hole", &part));
    }
}
