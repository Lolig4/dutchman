//! Body mirror, boolean, split and removal operations.
//!
//! They act on whole bodies named by earlier mapped features, never on faces of the final
//! body, which a later feature may already have removed or moved. A generated body selection
//! names a body by the feature that made it; a selection in the feature's own input state
//! names the one body that state holds. A generated result can also resolve through its
//! producer's single named output, or captured result identities with unique earlier mapped
//! names. A native selection resolves only for a move whose recorded body centers show it, and
//! ambiguous or unproven identities are refused.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::sketch::{cross, dot, unit, v3};
use super::{name, Context, Mapped};

/// Only resolved operands have identities in the model's arenas: plain body lists, resolved
/// bodies with one native expression, and resolved rows that each keep their native member.
fn members(selection: &Value) -> Result<Vec<&Value>, String> {
    let value = selection.get("value");
    let rows = match selection.get("kind").and_then(Value::as_str) {
        Some("bodies") => value
            .and_then(Value::as_array)
            .map(|rows| rows.iter().collect()),
        Some("resolved") => value
            .and_then(|v| v.get("bodies"))
            .and_then(Value::as_array)
            .map(|rows| rows.iter().collect()),
        Some("resolved_set") => value
            .and_then(|v| v.get("members"))
            .and_then(Value::as_array)
            .and_then(|rows| rows.iter().map(|row| row.get("body")).collect()),
        found => return Err(super::unsupported_selection("body", found)),
    };
    rows.ok_or_else(|| "its bodies are not resolved".to_owned())
}

pub(super) fn body_names(
    source: &Value,
    selection: &Value,
    ctx: &Context,
) -> Result<Vec<String>, String> {
    Ok(bodies(source, selection, ctx)?
        .into_iter()
        .map(|(_, name)| name)
        .collect())
}

/// The bodies a selection names, each as (CADIR body id when the final model keeps it, name).
fn bodies(
    source: &Value,
    selection: &Value,
    ctx: &Context,
) -> Result<Vec<(Option<String>, String)>, String> {
    match selection.get("kind").and_then(Value::as_str) {
        Some("generated") => return generated_names(source, selection, ctx),
        Some("historical") => return input_state_body(source, selection, ctx),
        _ => {}
    }
    let mut names = Vec::new();
    for value in members(selection)? {
        let id = value.as_str().ok_or("its body reference is malformed")?;
        let (_, name) = ctx
            .named_bodies
            .iter()
            .find(|(known, _)| known == id)
            .ok_or("it selects a body that an earlier feature has not named")?;
        if ctx.body_name_shared(id, name) {
            return Err("its body name is not unique".to_owned());
        }
        names.push((Some(id.to_owned()), name.clone()));
    }
    if names.is_empty() {
        return Err("it selects no bodies".to_owned());
    }
    Ok(names)
}

/// Captured identities resolve only through a stored result and a unique earlier name.
fn captured_names(
    selection: &Value,
    ctx: &Context,
) -> Result<Vec<(Option<String>, String)>, String> {
    let bodies = selection
        .pointer("/value/bodies")
        .and_then(Value::as_array)
        .ok_or("its generated bodies are missing")?;
    let mut names: Vec<(Option<String>, String)> = Vec::new();
    for body in bodies {
        let feature = body
            .get("feature")
            .and_then(Value::as_str)
            .filter(|id| ctx.feature_names.contains_key(*id))
            .ok_or("its body creator is missing")?;
        let local = body
            .get("local_id")
            .and_then(Value::as_str)
            .ok_or("its body result identity is missing")?;
        let owner = ctx
            .row("features", feature)
            .ok_or("its body creator is missing")?;
        let known = super::reference::body_bindings(owner)?
            .is_some_and(|bindings| bindings.iter().any(|(id, _)| id == local));
        // The Onshape reader states the bodies each feature's stored rollback transition made.
        let proven = ctx.arena("feature_result_topologies").iter().any(|state| {
            state.get("output_of").and_then(Value::as_str) == Some(feature)
                && state
                    .get("members")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(|member| {
                        member.get("kind").and_then(Value::as_str) == Some("body")
                            && member.get("id").and_then(Value::as_str) == Some(local)
                    })
        });
        if !known || !proven {
            return Err("its generated body is not a captured earlier feature result".into());
        }
        let matches: Vec<_> = ctx
            .named_bodies
            .iter()
            .filter(|(id, _)| id == local)
            .collect();
        let [(_, name)] = matches.as_slice() else {
            return Err("its generated body has no unique earlier name".into());
        };
        if ctx.body_name_shared(local, name) || names.iter().any(|(_, known)| known == name) {
            return Err("its generated body name is not unique".into());
        }
        names.push((Some(local.to_owned()), name.clone()));
    }
    if names.is_empty() {
        return Err("it selects no generated bodies".into());
    }
    Ok(names)
}

/// Bodies named by their producer, its sole output, or proven captured result identities.
/// Results absent from the final model can use producer names without a CADIR body id.
fn generated_names(
    source: &Value,
    selection: &Value,
    ctx: &Context,
) -> Result<Vec<(Option<String>, String)>, String> {
    let refs = selection
        .pointer("/value/bodies")
        .and_then(Value::as_array)
        .filter(|refs| !refs.is_empty())
        .ok_or("its generated body selection is malformed")?;
    let mut names: Vec<(Option<String>, String)> = Vec::new();
    let mut resolved_patterns = std::collections::BTreeSet::new();
    for body in refs {
        let (Some(feature), Some(local)) = (
            body.get("feature").and_then(Value::as_str),
            body.get("local_id").and_then(Value::as_str),
        ) else {
            return Err("its generated body reference is malformed".to_owned());
        };
        // The bodies a mapped pattern made are chosen together, since only the set of them
        // (or their placements) says which is which.
        if ctx.pattern_copies.contains_key(feature) {
            if !resolved_patterns.insert(feature) {
                continue;
            }
            let locals: Vec<&str> = refs
                .iter()
                .filter(|other| other.get("feature").and_then(Value::as_str) == Some(feature))
                .filter_map(|other| other.get("local_id").and_then(Value::as_str))
                .collect();
            for name in super::pattern::copy_selection(feature, &locals, ctx)? {
                if names.iter().any(|(_, known)| known == &name) {
                    return Err("it selects one body twice".to_owned());
                }
                names.push((None, name));
            }
            continue;
        }
        let resolved = if let Some((_, name)) = ctx
            .generated_bodies
            .iter()
            .find(|((known, id), _)| known == feature && id == local)
        {
            (None, name.clone())
        } else if ctx
            .row("features", feature)
            .map(super::reference::body_bindings)
            .transpose()?
            .flatten()
            .is_some()
        {
            let selected = json!({"kind": "generated", "value": {"bodies": [body]}});
            captured_names(&selected, ctx)?
                .into_iter()
                .next()
                .ok_or("it selects no generated bodies")?
        } else if let Some(name) = imported_generated(source, feature, local, ctx) {
            (None, name)
        } else if let Some(name) = changed_body(feature, local, ctx) {
            (None, name)
        } else if let Some(name) = recorded_body(local, ctx) {
            (Some(local.to_owned()), name)
        } else if crate::VersionGate::ScopedBodies.supported(ctx.target_version) {
            let selected = json!({"kind": "generated", "value": {"bodies": [body]}});
            generated_output_bodies(source, &selected, ctx)?
                .into_iter()
                .next()
                .ok_or("its generated body has no single named output")?
        } else {
            return Err(
                "it selects a body made by an earlier feature that did not name it".to_owned(),
            );
        };
        if names.iter().any(|(_, known)| known == &resolved.1) {
            return Err("it selects one body twice".to_owned());
        }
        names.push(resolved);
    }
    Ok(names)
}

/// The name found for the recorded body with the id `local`: one the source stores for a step and
/// that stands in the replay so far under exactly this name.
fn recorded_body(local: &str, ctx: &Context) -> Option<String> {
    let recorded = ctx
        .arena("history_bodies")
        .iter()
        .any(|body| body.pointer("/topology/body/id").and_then(Value::as_str) == Some(local));
    let mut named = ctx.named_bodies.iter().filter(|(id, _)| id == local);
    let ((_, name), None) = (named.next().filter(|_| recorded)?, named.next()) else {
        return None;
    };
    (!ctx.body_name_shared(local, name)).then(|| name.clone())
}

/// The slots of the bodies `feature` changed or made, as the source numbers them.
fn affected_slots(feature: &Value) -> Option<Vec<u64>> {
    feature
        .pointer("/source_properties/affected_bodies")?
        .as_str()?
        .split(',')
        .map(|slot| slot.trim().parse().ok())
        .collect()
}

/// The name of the body in slot `local` after `feature` changed it. A body keeps its slot from
/// the feature that makes it on, so it is the named body whose creator affected that slot
/// alone. The creator must be one the feature depends on: another history numbers its own
/// bodies. `None` unless exactly one named body fits.
fn changed_body(feature: &str, local: &str, ctx: &Context) -> Option<String> {
    let slot: u64 = local.parse().ok()?;
    let changer = ctx
        .feature_names
        .contains_key(feature)
        .then(|| ctx.row("features", feature))??;
    changed_by(changer, slot, ctx)
}

/// The body a native selection names: the one slot `source` records as affected, as the named
/// body that slot is, with the slot. A native selection carries no identity of its own, so
/// this holds only when the source affects exactly one slot and one earlier named body is it.
pub(super) fn native_body(source: &Value, ctx: &Context) -> Result<(u64, String), String> {
    let refused = |detail: &str| {
        format!(
            "{}, and {detail}",
            super::unsupported_selection("body", Some("native"))
        )
    };
    let slots = affected_slots(source)
        .ok_or_else(|| refused("the source records no affected body slot to take it from"))?;
    let [slot] = slots.as_slice() else {
        return Err(refused(
            "the source records several affected bodies, so no one body is meant",
        ));
    };
    changed_by(source, *slot, ctx)
        .or_else(|| named_slot(*slot, ctx))
        .or_else(|| {
            let mut imported = ctx.imported_slots.iter().filter(|(held, _)| held == slot);
            match (imported.next(), imported.next()) {
                (Some((_, name)), None) => Some(name.clone()),
                _ => None,
            }
        })
        .map(|name| (*slot, name))
        .ok_or_else(|| refused("its affected body slot is not one body an earlier feature named"))
}

/// The one name the body recorded in `slot` has, when an earlier step gave or found it.
fn named_slot(slot: u64, ctx: &Context) -> Option<String> {
    let mut held = ctx
        .named_bodies
        .iter()
        .filter(|(id, name)| {
            super::recorded::slot(id) == Some(slot) && !ctx.body_name_shared(id, name)
        })
        .map(|(_, name)| name);
    let name = held.next()?;
    held.all(|other| other == name).then(|| name.clone())
}

/// The copy of a body that a join onto a copy needs ([`super::new_piece::copied`]), with its
/// name. None for any other feature; an error when the copied body has no one name.
pub(super) fn copy_for_join(
    source: &Value,
    ctx: &mut Context,
) -> Result<Option<(Value, String)>, String> {
    let Some(copied) = super::new_piece::copied(source, ctx) else {
        return Ok(None);
    };
    // The bodies earlier features made that the record gives the copied slot.
    let mut names = std::collections::BTreeSet::new();
    for (id, name) in &ctx.named_bodies {
        if super::recorded::slot(id) == Some(copied.from) && !ctx.body_name_shared(id, name) {
            names.insert(name.clone());
        }
    }
    let mut names = names.into_iter();
    let (Some(body), None) = (names.next(), names.next()) else {
        return Err(
            "its result is a copy of a body with material added, and that body is not one body an \
             earlier feature named"
                .to_owned(),
        );
    };
    let (output, name) = super::move_body::copy_name(source, std::slice::from_ref(&body), ctx)?;
    let copy = feature(
        source,
        ctx,
        "move",
        json!({"bodies": [body], "translate": ["0 mm", "0 mm", "0 mm"], "copy": true,
            "body_names": [name.clone()]}),
    );
    ctx.named_bodies.push((output, name.clone()));
    Ok(Some((copy, name)))
}

/// The one body a native selection names when it is a body of another component's history that
/// no feature here made: imported from the source's recorded body, as `import_recorded_slot`
/// does. None when the selection is anything else.
pub(super) fn import_native_body(
    source: &Value,
    ctx: &mut Context,
) -> Result<Option<(u64, String)>, String> {
    let slots = affected_slots(source).unwrap_or_default();
    let [slot] = slots.as_slice() else {
        return Ok(None);
    };
    if slot_claimed(source, *slot, ctx) {
        return Ok(None);
    }
    Ok(super::base::import_recorded_slot(source, *slot, ctx)?.map(|name| (*slot, name)))
}

/// Whether `producer` is a feature of another component's history than `source`'s: one whose
/// bodies this history does not make.
fn is_other_history(source: &Value, producer: &str, ctx: &Context) -> bool {
    let own = source.get("product_definition").and_then(Value::as_str);
    own.is_some()
        && ctx
            .row("features", producer)
            .is_none_or(|row| row.get("product_definition").and_then(Value::as_str) != own)
        && !ctx.feature_names.contains_key(producer)
}

/// The slot a generated body's `local_id` states: a number, or the body's own id, as for a
/// body a step pasted as a copy.
fn local_slot(local: &str) -> Option<u64> {
    let local = local.trim();
    local.parse().ok().or_else(|| final_body_slot(local))
}

/// The import standing for the generated body `local` of `producer`, a feature of another
/// component's history, once it was brought in.
fn imported_generated(
    source: &Value,
    producer: &str,
    local: &str,
    ctx: &Context,
) -> Option<String> {
    let slot = local_slot(local)?;
    if !is_other_history(source, producer, ctx) {
        return None;
    }
    let mut found = ctx.imported_slots.iter().filter(|(held, _)| *held == slot);
    match (found.next(), found.next()) {
        (Some((_, name)), None) => Some(name.clone()),
        _ => None,
    }
}

/// Brings in the bodies of another component's history that a historical selection of the
/// feature's input state picks, when no feature here made them: each is imported once from the
/// body the source records as consumed by this feature, before the feature.
pub(super) fn bring_in_other_history_bodies(
    source: &Value,
    selection: &Value,
    ctx: &mut Context,
) -> Result<(), String> {
    if selection.get("kind").and_then(Value::as_str) == Some("generated") {
        for body in selection
            .pointer("/value/bodies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let (Some(producer), Some(slot)) = (
                body.get("feature").and_then(Value::as_str),
                body.get("local_id")
                    .and_then(Value::as_str)
                    .and_then(local_slot),
            ) else {
                continue;
            };
            if is_other_history(source, producer, ctx) && !slot_claimed(source, slot, ctx) {
                super::base::import_recorded_slot(source, slot, ctx)?;
            }
        }
        return Ok(());
    }
    if matches!(
        selection.get("kind").and_then(Value::as_str),
        Some("bodies" | "resolved" | "resolved_set")
    ) {
        for id in members(selection)?.into_iter().filter_map(|id| id.as_str()) {
            bring_in_plain_body(source, id, ctx)?;
        }
        return Ok(());
    }
    if selection.get("kind").and_then(Value::as_str) != Some("historical") {
        return Ok(());
    }
    let Some(held) = selection
        .pointer("/value/state")
        .and_then(Value::as_str)
        .and_then(|id| ctx.row("feature_input_topologies", id))
        .and_then(|state| state.get("bodies"))
        .and_then(Value::as_array)
        .cloned()
    else {
        return Ok(());
    };
    for slot in unmade_slots(source, &held, selection, ctx) {
        super::base::import_recorded_slot(source, slot, ctx)?;
    }
    Ok(())
}

/// Brings in a body picked by its plain id that no feature of the source's own component made,
/// and names it by that id: the import its slot already has, else one of the recorded shape.
fn bring_in_plain_body(source: &Value, id: &str, ctx: &mut Context) -> Result<(), String> {
    let own = source.get("product_definition").and_then(Value::as_str);
    let Some(slot) = super::recorded::slot(id) else {
        return Ok(());
    };
    let made_here = ctx.arena("features").iter().any(|row| {
        row.get("product_definition").and_then(Value::as_str) == own
            && row
                .get("outputs")
                .and_then(Value::as_array)
                .is_some_and(|outputs| outputs.iter().any(|out| out.as_str() == Some(id)))
    });
    if own.is_none() || made_here || ctx.named_bodies.iter().any(|(known, _)| known == id) {
        return Ok(());
    }
    let mut imported = ctx.imported_slots.iter().filter(|(held, _)| *held == slot);
    let name = match (imported.next(), imported.next()) {
        (Some((_, name)), None) => Some(name.clone()),
        (None, _) if !slot_claimed(source, slot, ctx) => {
            super::base::import_recorded_slot(source, slot, ctx)?
        }
        _ => None,
    };
    if let Some(name) = name {
        ctx.named_bodies.push((id.to_owned(), name));
    }
    Ok(())
}

/// The slots of the selected bodies of the input state that this history does not hold: not
/// under the body's own id, not by its slot, and claimed by no earlier feature.
fn unmade_slots(source: &Value, held: &[Value], selection: &Value, ctx: &Context) -> Vec<u64> {
    let bodies = selection
        .pointer("/value/bodies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten();
    bodies
        .filter(|body| {
            // A body an earlier feature named by this very id is here already, whatever the
            // slots it affected say: importing its recorded shape would hold it twice.
            !ctx.named_bodies
                .iter()
                .any(|(known, _)| body.as_str() == Some(known))
        })
        .filter_map(|body| {
            let slot = body.as_str().and_then(super::recorded::slot)?;
            let one = json!({"value": {"bodies": [body]}});
            (held.contains(body)
                && slot_bodies(source, held, &one, ctx).is_none()
                && !slot_claimed(source, slot, ctx))
            .then_some(slot)
        })
        .collect()
}

/// The recorded body centers of a feature, by slot: the centers the source stores after it,
/// with the slots it gives exactly.
fn recorded_centers(row: &Value) -> Option<BTreeMap<u64, [f64; 3]>> {
    let properties = row.get("source_properties")?;
    let exact: std::collections::BTreeSet<u64> = properties
        .get("body_centers_exact")?
        .as_str()?
        .split(',')
        .filter_map(|slot| slot.trim().parse().ok())
        .collect();
    let mut centers = BTreeMap::new();
    for entry in properties.get("body_centers")?.as_str()?.split(';') {
        let (slot, point) = entry.split_once(':')?;
        let slot: u64 = slot.trim().parse().ok()?;
        let mut axes = point.split(',').map(|v| v.trim().parse::<f64>().ok());
        let center = [axes.next()??, axes.next()??, axes.next()??];
        if axes.next().is_some() || !center.iter().all(|v| v.is_finite()) {
            return None;
        }
        if exact.contains(&slot) {
            centers.insert(slot, center);
        }
    }
    Some(centers)
}

/// Whether the source's recorded body centers show `slot` translated by `translation` across
/// `source` and every other recorded body left where it was. The centers before come from the
/// latest feature `source` depends on that affected the slot.
pub(super) fn proves_translation(
    source: &Value,
    slot: u64,
    translation: [f64; 3],
    ctx: &Context,
) -> Result<(), String> {
    const TOLERANCE: f64 = 1e-6;
    const NOT_SHOWN: &str =
        "the source's recorded body centers do not show its body moving by its translation";
    let after = recorded_centers(source).ok_or(NOT_SHOWN)?;
    // The state right before this move: the recorded centers of the closest earlier feature of
    // the same product definition that records any (the result of an earlier move of the same
    // body included), else of the latest feature this one depends on that affected the slot.
    let own = source.get("ordinal").and_then(Value::as_u64);
    let scope = source.get("product_definition");
    let previous = own.and_then(|own| {
        ctx.arena("features")
            .iter()
            .filter(|row| row.get("product_definition") == scope)
            .filter(|row| {
                row.get("ordinal")
                    .and_then(Value::as_u64)
                    .is_some_and(|ordinal| ordinal < own)
            })
            .filter(|row| recorded_centers(row).is_some())
            .max_by_key(|row| row.get("ordinal").and_then(Value::as_u64))
            .and_then(recorded_centers)
    });
    let before = previous
        .or_else(|| {
            source
                .get("dependencies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|id| ctx.row("features", id))
                .filter(|row| affected_slots(row).is_some_and(|slots| slots.contains(&slot)))
                .max_by_key(|row| row.get("ordinal").and_then(Value::as_u64))
                .and_then(recorded_centers)
        })
        .ok_or(NOT_SHOWN)?;
    let (Some(from), Some(to)) = (before.get(&slot), after.get(&slot)) else {
        return Err(NOT_SHOWN.to_owned());
    };
    let moved = (0..3).all(|axis| {
        (to.get(axis).copied().unwrap_or(f64::NAN)
            - from.get(axis).copied().unwrap_or(f64::NAN)
            - translation.get(axis).copied().unwrap_or(f64::NAN))
        .abs()
            <= TOLERANCE
    });
    let others_stay = after.iter().all(|(other, center)| {
        *other == slot
            || before.get(other).is_none_or(|was| {
                (0..3).all(|axis| {
                    (center.get(axis).copied().unwrap_or(f64::NAN)
                        - was.get(axis).copied().unwrap_or(f64::NAN))
                    .abs()
                        <= TOLERANCE
                })
            })
    });
    if moved && others_stay {
        Ok(())
    } else {
        Err(NOT_SHOWN.to_owned())
    }
}

/// The name of the body in `slot` after `changer` changed it, as [`changed_body`] finds it.
fn changed_by(changer: &Value, slot: u64, ctx: &Context) -> Option<String> {
    if !affected_slots(changer)?.contains(&slot) {
        return None;
    }
    let mut earlier = std::collections::BTreeSet::new();
    let mut open = vec![changer];
    while let Some(row) = open.pop() {
        for id in row.get("dependencies").and_then(Value::as_array)? {
            let id = id.as_str()?;
            if earlier.insert(id) {
                open.push(ctx.row("features", id)?);
            }
        }
    }
    let makes = |row: &Value| affected_slots(row) == Some(vec![slot]);
    let mut found = std::collections::BTreeSet::new();
    for (id, name) in &ctx.named_bodies {
        let creator = ctx
            .arena("features")
            .iter()
            .filter(|row| {
                row.get("outputs")
                    .and_then(Value::as_array)
                    .is_some_and(|outputs| outputs.iter().any(|out| out.as_str() == Some(id)))
            })
            .min_by_key(|row| row.get("ordinal").and_then(Value::as_u64));
        if creator.is_some_and(|row| {
            row.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| earlier.contains(id))
                && makes(row)
        }) {
            if ctx.body_name_shared(id, name) {
                return None;
            }
            found.insert(name);
        }
    }
    for ((creator, _), name) in &ctx.generated_bodies {
        if earlier.contains(creator.as_str()) && ctx.row("features", creator).is_some_and(makes) {
            found.insert(name);
        }
    }
    let mut found = found.into_iter();
    match (found.next(), found.next()) {
        (Some(name), None) => Some(name.clone()),
        _ => None,
    }
}

/// The body of a selection in the feature's own input state, when that state holds exactly
/// one body and the history so far has named exactly one: the two are then the same body.
/// A captured import can register final and historical ids under the same body name;
/// these aliases describe one live SolidCraft body, not two input candidates.
/// A state with several bodies says nothing about which named body each one is.
fn input_state_body(
    source: &Value,
    selection: &Value,
    ctx: &Context,
) -> Result<Vec<(Option<String>, String)>, String> {
    const UNSUPPORTED: &str = "a body from an earlier history state is not supported yet \
        when that state holds several bodies";
    let state = selection
        .pointer("/value/state")
        .and_then(Value::as_str)
        .and_then(|id| ctx.row("feature_input_topologies", id))
        .ok_or("its input body state is missing")?;
    let own = source.get("id").and_then(Value::as_str);
    if own.is_none() || state.get("input_of").and_then(Value::as_str) != own {
        return Err("its input body state belongs to another feature".to_owned());
    }
    let held_bodies = state
        .get("bodies")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if held_bodies.len() > 1 {
        if let Some(found) = same_bodies(held_bodies, selection, ctx) {
            return Ok(found);
        }
        return slot_bodies(source, held_bodies, selection, ctx)
            .ok_or_else(|| UNSUPPORTED.to_owned());
    }
    let [held] = held_bodies else {
        return Err(UNSUPPORTED.to_owned());
    };
    let [selected] = selection
        .pointer("/value/bodies")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    else {
        return Err(UNSUPPORTED.to_owned());
    };
    if selected != held {
        return Err("it selects a body its input state does not hold".to_owned());
    }
    if ctx.unnamed_bodies {
        return Err(
            "its one input body cannot be matched to a named body: an earlier feature made a body the history could not name"
                .to_owned(),
        );
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut live = ctx
        .named_bodies
        .iter()
        .map(|(id, name)| (Some(id.clone()), name.clone()))
        .chain(
            ctx.generated_bodies
                .iter()
                .map(|(_, name)| (None, name.clone())),
        )
        .filter(|(_, name)| seen.insert(name.clone()));
    match (live.next(), live.next()) {
        (Some(body), None) => Ok(vec![body]),
        // Bodies an earlier step joined to another one keep their names here.
        _ => same_bodies(held_bodies, selection, ctx)
            .or_else(|| slot_bodies(source, held_bodies, selection, ctx))
            .ok_or_else(|| {
                "its one input body is not the one body an earlier feature named".to_owned()
            }),
    }
}

/// The selected bodies of a state by their own identities, when an earlier feature named each.
fn same_bodies(
    held: &[Value],
    selection: &Value,
    ctx: &Context,
) -> Option<Vec<(Option<String>, String)>> {
    let mut found: Vec<(Option<String>, String)> = Vec::new();
    for body in selection.pointer("/value/bodies")?.as_array()? {
        let id = body.as_str().filter(|_| held.contains(body))?;
        let mut named = ctx.named_bodies.iter().filter(|(known, _)| known == id);
        let ((_, name), None) = (named.next()?, named.next()) else {
            return None;
        };
        if ctx.body_name_shared(id, name) || found.iter().any(|(_, other)| other == name) {
            return None;
        }
        found.push((Some(id.to_owned()), name.clone()));
    }
    (!found.is_empty()).then_some(found)
}

/// The earlier-named bodies that the selected bodies of a several-body input state are.
/// A state body's id ends in its history slot, and the feature that first output a body
/// stores the slots it affected: a slot names the one body whose creating feature affected
/// exactly that slot, or, when a feature made several bodies at once, the one whose final-model
/// id numbers that slot. Any slot that is not held, repeated, or matched by other than one named
/// body leaves the whole selection unresolved.
pub(super) fn slot_bodies(
    source: &Value,
    held: &[Value],
    selection: &Value,
    ctx: &Context,
) -> Option<Vec<(Option<String>, String)>> {
    let own_ordinal = source.get("ordinal").and_then(Value::as_u64)?;
    let numbered = final_numbering_proven(ctx);
    let slot_of = |id: &str| super::recorded::slot(id);
    let selected = selection.pointer("/value/bodies")?.as_array()?;
    let mut found: Vec<(Option<String>, String)> = Vec::new();
    for body in selected {
        if !held.contains(body) {
            return None;
        }
        let slot = slot_of(body.as_str()?)?;
        let mut matches = Vec::new();
        for (id, name) in &ctx.named_bodies {
            let creator = ctx
                .arena("features")
                .iter()
                .filter(|row| {
                    row.get("ordinal")
                        .and_then(Value::as_u64)
                        .is_some_and(|ordinal| ordinal < own_ordinal)
                        && row
                            .get("outputs")
                            .and_then(Value::as_array)
                            .is_some_and(|outputs| {
                                outputs.iter().any(|out| out.as_str() == Some(id))
                            })
                })
                .min_by_key(|row| row.get("ordinal").and_then(Value::as_u64));
            let affected = creator.and_then(affected_slots);
            if affected == Some(vec![slot])
                || (numbered
                    && final_body_slot(id) == Some(slot)
                    && affected.is_some_and(|slots| slots.contains(&slot)))
            {
                matches.push((Some(id.clone()), name.clone()));
            }
        }
        matches.extend(
            ctx.imported_slots
                .iter()
                .filter(|(held, _)| *held == slot)
                .map(|(_, name)| (None, name.clone())),
        );
        matches.dedup_by(|a, b| a.1 == b.1);
        let [one] = matches.as_slice() else {
            return None;
        };
        if found.iter().any(|(_, name)| name == &one.1) {
            return None;
        }
        found.push(one.clone());
    }
    (!found.is_empty()).then_some(found)
}

/// Whether any body this history names, or generates, was made by a feature before `source` that
/// affects `slot`: then the slot is this history's own, and a recorded body is not imported for it.
pub(super) fn slot_claimed(source: &Value, slot: u64, ctx: &Context) -> bool {
    let Some(own_ordinal) = source.get("ordinal").and_then(Value::as_u64) else {
        return true;
    };
    let affects = |row: &Value| {
        row.get("ordinal")
            .and_then(Value::as_u64)
            .is_some_and(|ordinal| ordinal < own_ordinal)
            && affected_slots(row).is_none_or(|slots| slots.contains(&slot))
    };
    ctx.imported_slots.iter().any(|(held, _)| *held == slot)
        || ctx.named_bodies.iter().any(|(id, _)| {
            ctx.arena("features").iter().any(|row| {
                affects(row)
                    && row
                        .get("outputs")
                        .and_then(Value::as_array)
                        .is_some_and(|outputs| outputs.iter().any(|out| out.as_str() == Some(id)))
            })
        })
        || ctx
            .generated_bodies
            .iter()
            .any(|((creator, _), _)| ctx.row("features", creator).is_some_and(affects))
}

/// The history slot a final-model body id carries: its entity number in the body's own file.
/// An id of another form says nothing about a slot.
fn final_body_slot(id: &str) -> Option<u64> {
    let (file, number) = id.rsplit_once("brep:entity#")?;
    file.contains("f3d:brep/")
        .then(|| number.parse().ok())
        .flatten()
}

/// Whether this file numbers its final-model bodies by history slot: at least one feature
/// affects exactly one slot and has exactly one final-model body as output, and every such
/// feature's output is numbered with that slot. One disagreeing feature disproves it.
fn final_numbering_proven(ctx: &Context) -> bool {
    let mut seen = false;
    for row in ctx.arena("features") {
        let slot = match affected_slots(row).as_deref() {
            Some([slot]) => *slot,
            _ => continue,
        };
        let finals: Vec<u64> = row
            .get("outputs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(final_body_slot)
            .collect();
        if let [number] = finals.as_slice() {
            if *number != slot {
                return false;
            }
            seen = true;
        }
    }
    seen
}

/// A removal of selected bodies from the model.
pub(super) fn remove(
    source: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Value, String> {
    match definition.get("mode").and_then(Value::as_str) {
        Some("delete_selected") => {}
        Some("keep_selected") => {
            return Err(
                "removing every body except the selected ones is not supported yet".to_owned(),
            )
        }
        _ => return Err("its removal mode is not resolved".to_owned()),
    }
    if !crate::VersionGate::RemoveBody.supported(ctx.target_version) {
        return Err(format!(
            "removing a body is written for SolidCraft 0.40 or newer (target {})",
            ctx.target_version.minor()
        ));
    }
    let bodies = body_names(
        source,
        definition.get("bodies").unwrap_or(&Value::Null),
        ctx,
    )?;
    let out = feature(source, ctx, "remove", json!({"bodies": bodies}));
    ctx.named_bodies.retain(|(_, name)| !bodies.contains(name));
    ctx.generated_bodies
        .retain(|(_, name)| !bodies.contains(name));
    Ok(out)
}

/// A single generated body can be identified with its producer's single named output.
/// Multi-body result order alone cannot establish that correspondence. The declared result
/// state must contain exactly that local body and belong to the mapped producer.
fn generated_output_bodies(
    source: &Value,
    selection: &Value,
    ctx: &Context,
) -> Result<Vec<(Option<String>, String)>, String> {
    let refs = selection
        .pointer("/value/bodies")
        .and_then(Value::as_array)
        .ok_or("its generated bodies are not resolved")?;
    let mut names = Vec::new();
    for body in refs {
        let producer = body
            .get("feature")
            .and_then(Value::as_str)
            .filter(|id| ctx.feature_names.contains_key(*id))
            .ok_or("its generated body has no earlier mapped producer")?;
        let local = body
            .get("local_id")
            .and_then(Value::as_str)
            .ok_or("its generated body identity is missing")?;
        let mut result = ctx
            .arena("feature_result_topologies")
            .iter()
            .filter(|row| row.get("output_of").and_then(Value::as_str) == Some(producer))
            .flat_map(|row| {
                row.get("members")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
            .filter(|member| member.get("kind").and_then(Value::as_str) == Some("body"));
        if !result
            .next()
            .is_some_and(|member| member.get("id").and_then(Value::as_str) == Some(local))
            || result.next().is_some()
        {
            return Err("its generated body is not the producer's sole result body".to_owned());
        }
        let outputs = ctx
            .row("features", producer)
            .and_then(|row| row.get("outputs"))
            .and_then(Value::as_array)
            .filter(|outputs| outputs.len() == 1)
            .ok_or("its generated body has no single named output")?;
        let selected = json!({"kind": "bodies", "value": outputs});
        let resolved = bodies(source, &selected, ctx)?;
        names.extend(resolved);
    }
    if names.is_empty() {
        return Err("it selects no bodies".to_owned());
    }
    if names
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        != names.len()
    {
        return Err("its generated selections repeat a body".to_owned());
    }
    Ok(names)
}

fn feature(source: &Value, ctx: &mut Context, kind: &str, fields: Value) -> Value {
    let id = ctx.id();
    let mut out = serde_json::Map::new();
    out.insert("id".to_owned(), json!(id));
    out.insert(
        "name".to_owned(),
        json!(name(source)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{kind}{id}"))),
    );
    out.insert("type".to_owned(), json!(kind));
    out.insert("suppressed".to_owned(), json!(false));
    if let Value::Object(fields) = fields {
        out.extend(fields);
    }
    Value::Object(out)
}

/// Writes the removal of the body a cut or intersect left nothing of.
pub(super) fn remove_emptied(source: &Value, ctx: &mut Context) -> Result<Value, String> {
    if !crate::VersionGate::RemoveBody.supported(ctx.target_version) {
        return Err(format!(
            "removing a body is written for SolidCraft 0.40 or newer (target {})",
            ctx.target_version.minor()
        ));
    }
    let (_, gone) = super::new_piece::emptied(source, ctx)
        .ok_or("the source does not show this cut removing a body")?;
    let (_, name) = match native_body(source, ctx) {
        Ok(found) => found,
        Err(why) => import_native_body(source, ctx)?.ok_or(why)?,
    };
    let out = feature(source, ctx, "remove", json!({"bodies": [name.clone()]}));
    ctx.named_bodies.retain(|(_, held)| *held != name);
    ctx.generated_bodies.retain(|(_, held)| *held != name);
    ctx.imported_slots.retain(|(_, held)| *held != name);
    ctx.measured = Some(super::REMOVAL_KIND);
    ctx.emptied = Some(gone);
    Ok(out)
}

/// Builds the stored custom plane, whose in-plane axes do not affect a reflection.
fn plane(origin: [f64; 3], normal: [f64; 3]) -> Result<Value, String> {
    let normal = unit(normal).ok_or("its plane normal is not resolved")?;
    let away = if normal[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let along = dot(away, normal);
    let x = unit([
        away[0] - along * normal[0],
        away[1] - along * normal[1],
        away[2] - along * normal[2],
    ])
    .ok_or("its plane axes are not resolved")?;
    Ok(
        json!({"type": "custom", "plane": {"origin": origin, "x_dir": x, "y_dir": cross(normal, x)}}),
    )
}

pub(super) fn combine(
    source: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Value, String> {
    let operands = definition
        .get("operands")
        .ok_or("its boolean operands are missing")?;
    let held = ctx.imported_slots.len();
    for operand in ["target", "tools"] {
        bring_in_other_history_bodies(source, operands.get(operand).unwrap_or(&Value::Null), ctx)?;
    }
    let brought = ctx.imported_slots.get(held..).unwrap_or_default().to_vec();
    let target = body_names(source, operands.get("target").unwrap_or(&Value::Null), ctx)?;
    let target = match target.as_slice() {
        [target] => target.clone(),
        _ => return Err("combining several target bodies is not supported yet".to_owned()),
    };
    let tools = body_names(source, operands.get("tools").unwrap_or(&Value::Null), ctx)?;
    if tools.contains(&target) {
        return Err("its target is also a tool body".to_owned());
    }
    let operation = definition
        .get("op")
        .and_then(Value::as_str)
        .filter(|op| matches!(*op, "join" | "cut" | "intersect"))
        .ok_or("its boolean operation is not supported yet")?;
    let keep_tools = definition
        .get("keep_tools")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        && !tools_end_here(source, operands.get("tools"), ctx)
        && !tools_only_lent(source, &tools, &brought, ctx);
    let out = feature(
        source,
        ctx,
        "combine",
        json!({"target": target, "tools": tools, "operation": operation, "keep_tools": keep_tools}),
    );
    if !keep_tools {
        ctx.named_bodies.retain(|(_, name)| !tools.contains(name));
        ctx.generated_bodies
            .retain(|(_, name)| !tools.contains(name));
        // One lent by another design is brought in again by the next step that picks it.
        ctx.imported_slots
            .retain(|held| !brought.contains(held) || !tools.contains(&held.1));
    }
    Ok(out)
}

/// Whether every one of `tools` was brought in for the combine `source` alone, and the stored
/// state after it holds none of them: the design they belong to keeps them, this one never had
/// them.
fn tools_only_lent(
    source: &Value,
    tools: &[String],
    brought: &[(u64, String)],
    ctx: &Context,
) -> bool {
    let by = source.get("id").and_then(Value::as_str);
    let Some(after) = by.and_then(|by| ctx.states()?.bodies_after(by)) else {
        return false;
    };
    let after: Vec<&str> = after.iter().map(|body| body.id.as_str()).collect();
    !tools.is_empty()
        && tools
            .iter()
            .all(|tool| lent(tool, brought, &ctx.named_bodies, &after))
}

/// Whether `tool` is one of the bodies `brought` in and none of `after`, by its id where it has
/// one in `named`, else by its slot.
fn lent(tool: &str, brought: &[(u64, String)], named: &[(String, String)], after: &[&str]) -> bool {
    let Some((slot, _)) = brought.iter().find(|(_, name)| name == tool) else {
        return false;
    };
    let mut ids = named
        .iter()
        .filter(|(_, name)| name == tool)
        .map(|(id, _)| id.as_str())
        .peekable();
    if after.is_empty() {
        return false;
    }
    if ids.peek().is_some() {
        return ids.all(|id| !after.contains(&id));
    }
    after
        .iter()
        .all(|id| super::recorded::slot(id).is_some_and(|held| held != *slot))
}

/// Whether the stored states hold no tool of the combine `source` after it. One it keeps then
/// lives on only in another design, which this one inserts: nothing here has it any more.
fn tools_end_here(source: &Value, tools: Option<&Value>, ctx: &Context) -> bool {
    let ids: Vec<&str> = tools
        .filter(|tools| tools.get("kind").and_then(Value::as_str) == Some("bodies"))
        .and_then(|tools| tools.get("value")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let by = source.get("id").and_then(Value::as_str);
    let Some(gone) = by.and_then(|by| Some(ctx.states()?.consumed_by(by))) else {
        return false;
    };
    !ids.is_empty() && ids.iter().all(|id| gone.iter().any(|body| body.id == *id))
}

/// The combine `source`, which the stored states show to change no body, suppressed and marked by
/// name. None when its bodies are not known here.
pub(super) fn combine_without_effect(source: &Value, ctx: &mut Context) -> Option<Value> {
    let definition = super::operation(source);
    let operands = definition.get("operands")?;
    let target = body_names(source, operands.get("target")?, ctx).ok()?;
    let [target] = target.as_slice() else {
        return None;
    };
    let tools = body_names(source, operands.get("tools")?, ctx).ok()?;
    let op = definition.get("op").and_then(Value::as_str)?;
    if tools.is_empty() || tools.contains(target) || !matches!(op, "join" | "cut" | "intersect") {
        return None;
    }
    let mut out = feature(
        source,
        ctx,
        "combine",
        json!({"suppressed": true, "target": target, "tools": tools, "operation": op,
            "keep_tools": definition.get("keep_tools").and_then(Value::as_bool) == Some(true)}),
    );
    let name = format!("{} (no change)", out.get("name").and_then(Value::as_str)?);
    out.as_object_mut()?.insert("name".to_owned(), json!(name));
    Some(out)
}

/// Body seeds of a mirror pattern; feature seeds keep the existing pattern mapping.
pub(super) fn mirror(
    source: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Value, String> {
    let seeds = definition
        .get("seeds")
        .and_then(Value::as_array)
        .ok_or("its mirror seeds are missing")?;
    let mut seeds_found = Vec::new();
    let mut features = Vec::new();
    for seed in seeds {
        match seed.get("kind").and_then(Value::as_str) {
            Some("bodies") => {
                seeds_found.extend(bodies(
                    source,
                    seed.get("value").unwrap_or(&Value::Null),
                    ctx,
                )?);
            }
            Some("feature") => {
                let mapped = seed
                    .get("value")
                    .and_then(Value::as_str)
                    .and_then(|id| ctx.feature_names.get(id))
                    .ok_or("it mirrors a feature that did not map")?;
                features.push(mapped.clone());
            }
            _ => {
                return Err("mirrors of faces or unresolved seeds are not supported yet".to_owned());
            }
        }
    }
    if seeds_found.is_empty() || !features.is_empty() {
        return Err("mixing body and feature mirror seeds is not supported yet".to_owned());
    }
    let pattern = definition
        .get("pattern")
        .ok_or("its mirror plane is missing")?;
    let origin =
        v3(pattern.get("plane_origin")).ok_or("its mirror plane origin is not resolved")?;
    let normal =
        v3(pattern.get("plane_normal")).ok_or("its mirror plane normal is not resolved")?;
    let plane = plane(origin, normal)?;
    let combine = joins_its_seeds(source, &seeds_found);
    let bodies: Vec<String> = seeds_found.into_iter().map(|(_, name)| name).collect();
    // One copied body and one new output have an unambiguous correspondence. A result
    // already named before this mirror is not a new copy, and duplicate display names
    // cannot identify the copy in SolidCraft.
    let names = if crate::VersionGate::ScopedBodies.supported(ctx.target_version)
        && !combine
        && bodies.len() == 1
        && source
            .get("outputs")
            .and_then(Value::as_array)
            .is_some_and(|outputs| {
                outputs.len() == 1
                    && outputs.iter().all(|output| {
                        output.as_str().is_some_and(|id| {
                            !ctx.named_bodies.iter().any(|(known, _)| known == id)
                                && ctx
                                    .row("bodies", id)
                                    .and_then(|row| row.get("name"))
                                    .and_then(Value::as_str)
                                    .is_none_or(|name| {
                                        !ctx.named_bodies.iter().any(|(_, known)| known == name)
                                    })
                        })
                    })
            }) {
        super::extrude::body_names(source, ctx, "new_body")
    } else {
        None
    };
    let mut mapped = feature(
        source,
        ctx,
        "mirror",
        json!({"features": [], "bodies": bodies, "plane": plane, "combine": combine}),
    );
    match (names, mapped.as_object_mut()) {
        (Some(names), Some(fields)) => {
            fields.insert("body_names".to_owned(), json!(names));
        }
        // A copy kept beside its seed is a body the history did not name.
        (None, _) if !combine => ctx.unnamed_bodies = true,
        _ => {}
    }
    Ok(mapped)
}

/// Whether a body mirror joins its copies to the bodies it mirrors: the bodies it outputs
/// are exactly its seed bodies, so it changed them instead of making new ones.
fn joins_its_seeds(source: &Value, seeds: &[(Option<String>, String)]) -> bool {
    let outputs: Vec<&str> = source
        .get("outputs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let Some(seeds) = seeds
        .iter()
        .map(|(id, _)| id.as_deref())
        .collect::<Option<Vec<&str>>>()
    else {
        return false;
    };
    !outputs.is_empty()
        && outputs.len() == seeds.len()
        && seeds.iter().all(|id| outputs.contains(id))
}

/// The topology arenas a body's vertices are reached through.
const TOPOLOGY: [&str; 8] = [
    "regions", "shells", "faces", "loops", "coedges", "edges", "vertices", "points",
];

/// Most vertices looked at to place a body on one side of a plane.
const VERTEX_LIMIT: usize = 100_000;

/// The positions of a body's vertices, placed by the body's own transform when it has one;
/// `None` when that transform is not a 3x4 matrix, or the body's topology does not reach its
/// vertices.
fn vertices(ctx: &Context, body: &str) -> Option<Vec<[f64; 3]>> {
    let body_row = ctx.row("bodies", body)?;
    if let Some(transform) = body_row.get("transform").filter(|t| !t.is_null()) {
        let rows = transform.as_array()?;
        if rows.len() != 3
            || rows
                .iter()
                .any(|r| r.as_array().is_none_or(|r| r.len() != 4))
        {
            return None;
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut queue = vec![body_row];
    let mut points = Vec::new();
    while let Some(row) = queue.pop() {
        if let Some(position) = super::sketch::v3(row.get("position")) {
            points.push(super::faces::placed(body_row, position)?);
        }
        let mut refs = Vec::new();
        strings(row, &mut refs);
        if let Some(id) = row.get("id").and_then(Value::as_str) {
            for (arena, parent) in [("regions", "body"), ("faces", "shell")] {
                refs.extend(
                    ctx.children(arena, parent, id)
                        .iter()
                        .filter_map(|row| row.get("id").and_then(Value::as_str)),
                );
            }
        }
        for id in refs {
            if seen.len() >= VERTEX_LIMIT || !seen.insert(id) {
                continue;
            }
            if let Some(next) = TOPOLOGY.iter().find_map(|arena| ctx.row(arena, id)) {
                queue.push(next);
            }
        }
    }
    (!points.is_empty()).then_some(points)
}

/// Every string inside `value`.
fn strings<'v>(value: &'v Value, out: &mut Vec<&'v str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(values) => values.iter().for_each(|v| strings(v, out)),
        Value::Object(fields) => fields.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

/// Which side of the plane through `origin` with `normal` a body lies on: `Some(true)` on the
/// side the normal points to, `Some(false)` on the other, `None` when it is on both or unknown.
fn side(ctx: &Context, body: &str, origin: [f64; 3], normal: [f64; 3]) -> Option<bool> {
    const TOLERANCE: f64 = 1e-6;
    let distances: Vec<f64> = vertices(ctx, body)?
        .into_iter()
        .map(|p| {
            dot(
                [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]],
                normal,
            )
        })
        .collect();
    if distances.iter().all(|d| *d >= -TOLERANCE) && distances.iter().any(|d| *d > TOLERANCE) {
        Some(true)
    } else if distances.iter().all(|d| *d <= TOLERANCE) && distances.iter().any(|d| *d < -TOLERANCE)
    {
        Some(false)
    } else {
        None
    }
}

/// The body a split works on when it exists only earlier in the timeline (a historical
/// selection of one body, or a body no earlier feature has named): imported from the history
/// body the source keeps for it. None when the selection is any other.
fn consumed_target(
    source: &Value,
    selection: &Value,
    ctx: &mut Context,
) -> Result<Option<String>, String> {
    let historical = selection.get("kind").and_then(Value::as_str) == Some("historical");
    let refs = if historical {
        selection
            .pointer("/value/bodies")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(Value::as_str).collect::<Vec<_>>())
    } else {
        members(selection)
            .ok()
            .map(|ids| ids.into_iter().filter_map(Value::as_str).collect())
    };
    let [target] = refs.as_deref().unwrap_or_default() else {
        // A native target the source does not resolve: the body this split consumed, kept by
        // the source as its history body, is still the body it works on.
        if selection.get("kind").and_then(Value::as_str) == Some("native") {
            return super::base::import_consumed(source, "", ctx);
        }
        return Ok(None);
    };
    if !historical && ctx.named_bodies.iter().any(|(known, _)| known == target) {
        return Ok(None);
    }
    // The history already built the body its input state holds.
    if historical && input_state_body(source, selection, ctx).is_ok() {
        return Ok(None);
    }
    super::base::import_consumed(source, target, ctx)
}

/// Partition historical input faces by an earlier datum plane, by the plane of flat input
/// faces, or by the curves of an earlier sketch swept along its normal, with the tool surface
/// extended, without removing material.
/// A single named body scopes the picks; final-body selections cannot stand in for input faces.
pub(super) fn split_face(
    source: &Value,
    definition: &Value,
    ctx: &mut Context,
    preceding: &[Value],
) -> Result<Value, String> {
    if !crate::VersionGate::SplitFaceHistory.supported(ctx.target_version) {
        return Err("splitting input faces needs SolidCraft 0.52 or newer; not supported yet on this target".to_owned());
    }
    const METHOD: &str = "splitting input faces requires a resolved surface intersection with an extended tool; other projection methods are not supported yet";
    if definition.pointer("/method/kind").and_then(Value::as_str) != Some("surface_intersection") {
        return Err(METHOD.to_owned());
    }
    let extend = definition
        .pointer("/method/extend")
        .and_then(Value::as_bool)
        .ok_or(METHOD)?;
    let tool = definition.get("tool").unwrap_or(&Value::Null);
    // An unextended tool cuts only where it is; that is the extended cut only for a tool of
    // closed sketch loops, which has no ends to extend.
    if !extend && tool.get("kind").and_then(Value::as_str) != Some("path") {
        return Err(METHOD.to_owned());
    }
    let selection = definition.get("targets").unwrap_or(&Value::Null);
    let points = match selection.get("kind").and_then(Value::as_str) {
        Some("historical") => super::face_profile::interior_points(
            source,
            selection.get("value").unwrap_or(&Value::Null),
            ctx,
        )?,
        Some("historical_partial") => {
            return Err("some split input faces are not resolved yet".to_owned())
        }
        found => return Err(super::unsupported_selection("split input face", found)),
    };
    let names: std::collections::BTreeSet<_> =
        ctx.named_bodies.iter().map(|(_, name)| name).collect();
    let body = match names.into_iter().collect::<Vec<_>>().as_slice() {
        [name] if !ctx.unnamed_bodies => (*name).clone(),
        _ => return Err("its split faces are not on a unique earlier named body".to_owned()),
    };
    let mut by_sketch = None;
    let (origin, normal) = match tool.get("kind").and_then(Value::as_str) {
        Some("plane") => {
            let datum = tool
                .pointer("/value/plane")
                .and_then(Value::as_str)
                .and_then(|id| ctx.planes.get(id))
                .ok_or("its face splitting plane is not an earlier resolved datum plane")?;
            let frame = super::datum::value(datum);
            let origin =
                v3(frame.get("origin")).ok_or("its face splitting plane is not placed")?;
            let normal =
                v3(frame.get("normal")).ok_or("its face splitting plane is not placed")?;
            (origin, normal)
        }
        // The tool surface, extended, is the plane its flat faces lie on.
        Some("faces") => face_tool(
            source,
            tool.get("value").unwrap_or(&Value::Null),
            ctx,
            "input faces",
        )?,
        // SolidCraft sweeps the sketch's curves along its normal; its plane is written too.
        Some("path") => {
            let found = sketch_tool(tool.get("value"), extend, ctx, preceding)?;
            let at = (found.origin, found.normal);
            by_sketch = Some(found);
            at
        }
        _ => return Err("splitting input faces by tools other than one datum plane, flat faces, or sketch curves is not supported yet".to_owned()),
    };
    let plane = plane(origin, normal)?;
    let sketch = by_sketch.map(|found| match found.copy {
        Some(mut copy) => {
            let id = ctx.id();
            if let Some(fields) = copy.as_object_mut() {
                fields.insert("id".to_owned(), json!(id));
                fields.insert(
                    "name".to_owned(),
                    json!(format!("{} tool", name(source).unwrap_or("Split Face"))),
                );
            }
            ctx.extra.push(copy);
            id
        }
        None => found.feature,
    });
    let id = ctx.id();
    let mut out = json!({"id": id, "name": name(source).map(str::to_owned).unwrap_or_else(|| format!("SplitFace{id}")),
        "type": "split_face", "suppressed": false, "body": body, "faces": points, "plane": plane});
    if let (Some(sketch), Some(fields)) = (sketch, out.as_object_mut()) {
        fields.insert("sketch".to_owned(), json!(sketch));
        // Joined end to end, a closed loop cuts along itself only and an open chain is
        // extended past its ends only, as the source's extended tool surface is.
        fields.insert("loops".to_owned(), json!(true));
    }
    Ok(out)
}

/// A Split Face tool of sketch curves, as SolidCraft writes it: the sketch whose solid curves
/// are exactly the tool's, the mapped sketch itself or a copy (`copy`, without its id) with
/// every other curve construction, and the sketch plane.
struct SketchTool {
    feature: u64,
    copy: Option<Value>,
    origin: [f64; 3],
    normal: [f64; 3],
}

/// The most curves a sketch tool may have; SolidCraft joins at most as many.
const MAX_TOOL_CURVES: usize = 1000;

/// Distance (mm) within which two curve ends of a sketch tool meet.
const TOOL_ENDS_MEET: f64 = 1e-6;

/// One curve of a splitting tool, as the mapped sketch names it.
struct ToolCurve {
    id: String,
    line: bool,
    /// Its two ends in the sketch plane; a closed curve has none.
    ends: Option<[[f64; 2]; 2]>,
}

impl ToolCurve {
    fn ends_at(&self, point: [f64; 2]) -> bool {
        self.ends.into_iter().flatten().any(|[x, y]| {
            let [u, v] = point;
            (x - u).hypot(y - v) <= TOOL_ENDS_MEET
        })
    }

    fn meets(&self, other: &Self) -> bool {
        self.ends
            .into_iter()
            .flatten()
            .any(|end| other.ends_at(end))
    }
}

/// The mapped sketch and the curves of it that `path` names as a splitting tool.
fn tool_curves<'c>(
    path: Option<&Value>,
    ctx: &'c Context,
    what: &str,
) -> Result<(&'c super::sketch::Mapped, Vec<ToolCurve>), String> {
    let path = path.unwrap_or(&Value::Null);
    let (sketch, picked) = match path.get("kind").and_then(Value::as_str) {
        Some("sketch") => (
            path.get("value")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("its {what} sketch is not resolved"))?,
            None,
        ),
        Some("sketch_curves") => {
            let value = path.get("value").unwrap_or(&Value::Null);
            let sketch = value
                .get("sketch")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("its {what} is malformed"))?;
            let curves = value
                .get("curves")
                .and_then(Value::as_array)
                .filter(|curves| !curves.is_empty())
                .ok_or_else(|| format!("its {what} is malformed"))?
                .iter()
                .map(|curve| curve.as_str().map(str::to_owned))
                .collect::<Option<std::collections::BTreeSet<String>>>()
                .ok_or_else(|| format!("its {what} is malformed"))?;
            (sketch, Some(curves))
        }
        Some("spatial_sketch_curves" | "spatial_sketch_selection") => {
            return Err(format!("a {what} in a 3D sketch is not mapped yet"))
        }
        Some("unresolved") => return Err(format!("its {what} is not resolved")),
        Some("native") => {
            return Err(format!(
                "a {what} given by a native reference is not mapped yet"
            ))
        }
        Some("edges" | "historical_edges") => {
            return Err(format!("a {what} of topological edges is not mapped yet"))
        }
        _ => {
            return Err(format!(
                "a {what} that is not a set of sketch curves is not mapped yet"
            ))
        }
    };
    let mapped = ctx
        .sketches
        .get(sketch)
        .ok_or_else(|| format!("its {what} sketch is not an earlier mapped sketch"))?;
    let entities: Vec<&Value> = ctx
        .arena("sketch_entities")
        .iter()
        .filter(|entity| entity.get("sketch").and_then(Value::as_str) == Some(sketch))
        .filter(|entity| {
            !matches!(
                entity.pointer("/geometry/kind").and_then(Value::as_str),
                None | Some("point")
            )
        })
        .collect();
    let picked: Vec<&str> = match &picked {
        // The whole sketch: its solid curves, as SolidCraft takes a sketch.
        None => entities
            .iter()
            .filter(|entity| entity.get("construction").and_then(Value::as_bool) != Some(true))
            .filter_map(|entity| entity.get("id").and_then(Value::as_str))
            .collect(),
        Some(curves) => {
            let known = |id: &str| {
                entities
                    .iter()
                    .any(|entity| entity.get("id").and_then(Value::as_str) == Some(id))
            };
            if let Some(stray) = curves.iter().find(|id| !known(id)) {
                return Err(format!(
                    "its {what} names \"{stray}\", which is not a curve of its sketch"
                ));
            }
            curves.iter().map(String::as_str).collect()
        }
    };
    if picked.is_empty() {
        return Err(format!("its {what} sketch has no curves"));
    }
    if picked.len() > MAX_TOOL_CURVES {
        return Err(format!(
            "a {what} of more than {MAX_TOOL_CURVES} curves is not supported yet"
        ));
    }
    let at = |index: Option<usize>| {
        index
            .and_then(|index| mapped.points.get(index))
            .map(|(_, at)| *at)
    };
    let mut out = Vec::new();
    for entity in &picked {
        let curve = mapped.curve(entity).ok_or_else(|| {
            mapped
                .cannot_pick(entity)
                .unwrap_or_else(|| format!("its {what} uses a curve the sketch does not carry"))
        })?;
        if !curve.pieces.is_empty() {
            return Err(format!(
                "a {what} of a curve written in pieces is not supported yet"
            ));
        }
        let ends = match curve.kind {
            "circle" | "ellipse" => None,
            "line" | "arc" => {
                let (Some(start), Some(end)) = (at(curve.start), at(curve.end)) else {
                    return Err(format!("its {what} has a curve whose ends are not placed"));
                };
                Some([start, end])
            }
            other => {
                return Err(format!(
                    "a {what} of {} curves is not supported yet",
                    if other.is_empty() { "these" } else { other }
                ))
            }
        };
        out.push(ToolCurve {
            id: curve.id.clone(),
            line: curve.kind == "line",
            ends,
        });
    }
    Ok((mapped, out))
}

/// The sketch tool a Split Face path names. SolidCraft sweeps every solid curve of the sketch
/// along its normal, joined end to end: a closed chain cuts along itself, and an open chain
/// continues straight past its ends along their tangents. So the tool is mapped when its
/// curves are lines, arcs and circles of one earlier planar sketch, no three of them meet at
/// a point, and every open end is on a line, whose extension is the source's extended tool.
/// A tool the source does not extend (`extend` false) is mapped only when it has no open end.
fn sketch_tool(
    path: Option<&Value>,
    extend: bool,
    ctx: &Context,
    preceding: &[Value],
) -> Result<SketchTool, String> {
    let what = "split face tool";
    let (mapped, found) = tool_curves(path, ctx, what)?;
    // Each open curve's two ends, and whether the curve there is a line.
    let ends: Vec<([f64; 2], bool)> = found
        .iter()
        .flat_map(|curve| {
            curve
                .ends
                .into_iter()
                .flatten()
                .map(|end| (end, curve.line))
        })
        .collect();
    let ids: std::collections::BTreeSet<String> =
        found.iter().map(|curve| curve.id.clone()).collect();
    for (point, line) in &ends {
        let meeting = ends
            .iter()
            .filter(|(other, _)| (other[0] - point[0]).hypot(other[1] - point[1]) <= TOOL_ENDS_MEET)
            .count();
        if meeting > 2 {
            return Err(format!(
                "a {what} whose curves branch, three or more meeting at a point, is not supported yet"
            ));
        }
        if meeting == 1 && !extend {
            return Err(format!(
                "a {what} that is not extended and has an open end is not supported yet: SolidCraft extends open ends"
            ));
        }
        if meeting == 1 && !*line {
            return Err(format!(
                "a {what} whose open end is on an arc is not supported yet: SolidCraft extends it along its tangent"
            ));
        }
    }
    let original = preceding
        .iter()
        .find(|row| row.get("id").and_then(Value::as_u64) == Some(mapped.feature))
        .filter(|row| row.get("type").and_then(Value::as_str) == Some("sketch"))
        .ok_or_else(|| format!("its {what} sketch is not an earlier mapped sketch"))?;
    if original
        .pointer("/sketch/wires")
        .and_then(Value::as_array)
        .is_some_and(|wires| !wires.is_empty())
    {
        return Err(format!(
            "a {what} sketch with 3D curves is not supported yet"
        ));
    }
    let curves = original
        .pointer("/sketch/curves")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("its {what} sketch has no curves"))?;
    let solid: std::collections::BTreeSet<String> = curves
        .iter()
        .filter(|curve| curve.get("construction").and_then(Value::as_bool) != Some(true))
        .filter_map(|curve| curve.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect();
    // The sketch splits with all its solid curves: when they are not the tool's, a copy
    // keeps only the tool's solid.
    let copy = if solid == ids {
        None
    } else {
        let mut copy = original.clone();
        let rows = copy
            .pointer_mut("/sketch/curves")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| format!("its {what} sketch has no curves"))?;
        for row in rows {
            let tool = row
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| ids.contains(id));
            if let Some(fields) = row.as_object_mut() {
                fields.insert("construction".to_owned(), json!(!tool));
            }
        }
        Some(copy)
    };
    Ok(SketchTool {
        feature: mapped.feature,
        copy,
        origin: mapped.origin,
        normal: mapped.normal,
    })
}

/// Splits one body by a plane, coplanar input faces or sketch curves. By a plane, SolidCraft keeps the body's name for the piece
/// on the side the plane's normal points to and names the piece on the other side; the
/// source's two result bodies are matched to them by the side their vertices lie on. When they
/// cannot be, neither piece keeps a source identity, so a later feature selecting one is
/// refused rather than given the wrong piece. SolidCraft's Split takes one body, so several
/// targets become one feature after the other; a target the tool does not meet stays whole.
pub(super) fn split(
    source: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Mapped, String> {
    let names = ctx.named_bodies.clone();
    let generated = ctx.generated_bodies.clone();
    let extras = ctx.extra.len();
    let mapped = split_every_body(source, definition, ctx);
    if mapped.is_err() {
        ctx.named_bodies = names;
        ctx.generated_bodies = generated;
        ctx.extra.truncate(extras);
    }
    mapped
}

/// Every body the split works on, each by its identity in the selection where it has one.
fn split_every_body(
    source: &Value,
    definition: &Value,
    ctx: &mut Context,
) -> Result<Mapped, String> {
    let selection = definition.get("targets").unwrap_or(&Value::Null);
    let targets = match consumed_target(source, selection, ctx)? {
        Some(name) => vec![(None, name)],
        None => bodies(source, selection, ctx)?,
    };
    let sole = targets.len() == 1;
    let start = ctx.extra.len();
    for (id, target) in &targets {
        if let Some(feature) = split_body(source, definition, id.as_deref(), target, sole, ctx)? {
            ctx.extra.push(feature);
        }
    }
    if ctx.extra.len() == start {
        // The tool meets none of its targets: every one stays whole, and no feature is
        // written for them. SolidCraft refuses a split that cuts nothing off its body.
        return Ok(Mapped::Nothing);
    }
    let last = ctx
        .extra
        .pop()
        .ok_or("its splitting features are missing")?;
    Ok(Mapped::Feature(last))
}

/// The plane of a splitting tool given as faces, as a point on it and its unit normal. SolidCraft
/// splits by a plane, or by a face of a body it names; the source says which faces split the
/// body but not which body holds them, so only a planar face, whose surface extended is the
/// plane, is mapped. Faces that are not coplanar and selections the source does not resolve
/// to input faces are refused.
/// `split` names what the tool splits, for the messages.
fn face_tool(
    source: &Value,
    value: &Value,
    ctx: &Context,
    split: &str,
) -> Result<([f64; 3], [f64; 3]), String> {
    let found = value.get("kind").and_then(Value::as_str);
    let selection = match found {
        Some("historical") => value.get("value").unwrap_or(&Value::Null),
        Some("historical_partial") => {
            return Err(
                "some of its splitting faces are not resolved in its input topology".to_owned(),
            )
        }
        _ => return Err(super::unsupported_selection("splitting face", found)),
    };
    if !crate::VersionGate::SplitFaces.supported(ctx.target_version) {
        return Err(format!(
            "splitting by input faces needs SolidCraft 0.40 or newer (target {})",
            ctx.target_version.minor()
        ));
    }
    let several = selection
        .get("faces")
        .and_then(Value::as_array)
        .is_some_and(|faces| faces.len() > 1);
    // Several faces split as one plane when they all lie on it (the source often gives the
    // tool as the faces where the results meet).
    if several {
        let (origin, normal) = super::face_profile::coplanar_faces(source, selection, ctx)
            .map_err(|why| {
                if why.contains("not planar") {
                    format!("splitting {split} by faces that do not lie on one plane is not supported yet")
                } else {
                    why
                }
            })?;
        let normal = unit(normal).ok_or("its splitting faces are not placed")?;
        return Ok((origin, normal));
    }
    let (origin, normal) = super::face_profile::planar_face(source, selection, ctx).map_err(|why| {
        if why.contains("not planar") {
            format!("splitting {split} by a face that is not flat is not supported yet: the source does not say which body holds the face")
        } else {
            why
        }
    })?;
    let normal = unit(normal).ok_or("its splitting face is not placed")?;
    Ok((origin, normal))
}

/// One target body of the split. `None` when the whole body lies on one side of the tool's
/// plane: it stays whole, and SolidCraft would refuse the split that cuts nothing off it.
fn split_body(
    source: &Value,
    definition: &Value,
    id: Option<&str>,
    target: &str,
    sole: bool,
    ctx: &mut Context,
) -> Result<Option<Value>, String> {
    let tool = definition.get("tool").unwrap_or(&Value::Null);
    if tool.get("kind").and_then(Value::as_str) == Some("path") {
        return split_by_curves(source, definition, id, target, ctx).map(Some);
    }
    // The record of this step holds the bodies it changes alone; one it leaves as it was stands
    // as the last step that made it left it.
    let before = id.and_then(|body| {
        recorded(source, body, true, ctx)
            .or_else(|| super::recovered_pool::last_maker(ctx, source, body))
    });
    let mut picked = None;
    let (origin, normal) = match tool.get("kind").and_then(Value::as_str) {
        Some("plane") => match tool.pointer("/value/plane") {
            Some(Value::String(id)) => {
                let datum = ctx
                    .planes
                    .get(id)
                    .ok_or("its splitting plane is not an earlier resolved datum plane")?;
                let frame = super::datum::value(datum);
                let origin = v3(frame.get("origin")).ok_or("its splitting plane is not placed")?;
                let normal = v3(frame.get("normal"))
                    .and_then(unit)
                    .ok_or("its splitting plane is not placed")?;
                (origin, normal)
            }
            // A plane the source recorded as a witness, at the place it stood.
            Some(plane) => {
                let origin = v3(plane.get("origin")).ok_or("its splitting plane is not placed")?;
                let normal = v3(plane.get("normal"))
                    .and_then(unit)
                    .ok_or("its splitting plane is not placed")?;
                (origin, normal)
            }
            None => return Err("its splitting plane is not placed".to_owned()),
        },
        Some("faces") => {
            let faces = crossing_faces(
                source,
                tool.get("value").unwrap_or(&Value::Null),
                before,
                ctx,
            );
            let (origin, normal) = face_tool(source, &faces, ctx, "a body")?;
            picked = picked_face(source, &faces, ctx);
            (origin, normal)
        }
        _ => return Err("its splitting tool is not resolved".to_owned()),
    };
    if before.is_some_and(|before| super::recovered_profile::beside(before, origin, normal)) {
        return Ok(None);
    }
    let plane = plane(origin, normal)?;
    let mut outputs: Vec<String> = source
        .get("outputs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    // A piece that keeps the identity of the split body need not be listed as an output.
    if let ([made], Some(kept)) = (
        outputs.as_slice(),
        id.filter(|body| ctx.row("bodies", body).is_some()),
    ) {
        if made != kept {
            outputs.push(kept.to_owned());
        }
    }
    let sides: Vec<Option<bool>> = outputs
        .iter()
        .map(|body| side(ctx, body, origin, normal))
        .collect();
    let kept = outputs
        .iter()
        .zip(&sides)
        .find(|(_, side)| **side == Some(true));
    let cut = outputs
        .iter()
        .zip(&sides)
        .find(|(_, side)| **side == Some(false));
    let mut fields = json!({"body": target, "plane": plane});
    if let (Some(face), Some(fields)) = (picked, fields.as_object_mut()) {
        fields.insert("tool".to_owned(), face);
        fields.insert("tool_plane".to_owned(), json!(true));
    }
    // Another number of pieces, or pieces that do not show their sides, get SolidCraft's names;
    // which is which is told by where they stand. With several targets, the source's pieces
    // cannot be told apart by their side alone either.
    let (2, Some((kept, _)), Some((cut, _))) = (outputs.len(), kept, cut) else {
        unname(target, ctx);
        return Ok(Some(feature(source, ctx, "split", fields)));
    };
    if !sole {
        unname(target, ctx);
        return Ok(Some(feature(source, ctx, "split", fields)));
    }
    let base = ctx
        .row("bodies", cut)
        .and_then(|row| row.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty() && *name != target)
        .map_or_else(|| format!("{target} (split)"), str::to_owned);
    let mut piece = base.clone();
    let mut n = 2;
    while ctx.body_name_taken(&piece) {
        piece = format!("{base} ({n})");
        n += 1;
    }
    ctx.named_bodies.retain(|(_, name)| *name != target);
    ctx.generated_bodies.retain(|(_, name)| *name != target);
    ctx.named_bodies.push((kept.clone(), target.to_owned()));
    ctx.named_bodies.push((cut.clone(), piece.clone()));
    if let Some(fields) = fields.as_object_mut() {
        fields.insert("body_names".to_owned(), json!([piece]));
    }
    Ok(Some(feature(source, ctx, "split", fields)))
}

/// Takes the source identity off the body `name`, which a split leaves on one of its pieces.
fn unname(name: &str, ctx: &mut Context) {
    ctx.generated_bodies.retain(|(_, held)| held != name);
    for (known, held) in &mut ctx.named_bodies {
        if held == name {
            known.clear();
        }
    }
}

/// The body `id` as the source recorded it before the feature (`consumed`) or after it.
fn recorded<'c>(source: &Value, id: &str, consumed: bool, ctx: &Context<'c>) -> Option<&'c Value> {
    let feature = source.get("id").and_then(Value::as_str)?;
    super::recovered_pool::bodies(ctx, feature, consumed)
        .into_iter()
        .find(|body| body.pointer("/topology/body/id").and_then(Value::as_str) == Some(id))
}

/// The tool faces whose planes cut the body `before` the split. The source names a face with
/// every other face that has its name, as the copies of a pattern do; a plane the whole body
/// lies on one side of cuts nothing, whichever face it is of, and one that a piece of the
/// result still goes through did not cut either. Where two pieces have a face each on one of
/// the planes, it is the one they were cut apart by. Faces that are not flat otherwise stay,
/// and all of them do when the body is not recorded.
fn crossing_faces(source: &Value, value: &Value, before: Option<&Value>, ctx: &Context) -> Value {
    let mut out = value.clone();
    let faces = out
        .pointer_mut("/value/faces")
        .and_then(Value::as_array_mut)
        .filter(|faces| faces.len() > 1);
    if let (Some(faces), Some(before)) = (faces, before) {
        let state = value.pointer("/value/state");
        let pieces = source
            .get("id")
            .and_then(Value::as_str)
            .map(|id| super::recovered_pool::bodies(ctx, id, false))
            .unwrap_or_default();
        let plane = |face: &Value| -> Option<([f64; 3], [f64; 3])> {
            let one = json!({"state": state, "faces": [face]});
            let (origin, normal) = super::face_profile::planar_face(source, &one, ctx).ok()?;
            Some((origin, unit(normal)?))
        };
        let cuts = |face: &Value| {
            plane(face).is_none_or(|(origin, normal)| {
                !super::recovered_profile::beside(before, origin, normal)
            })
        };
        let gone_through = |face: &Value| {
            plane(face).is_none_or(|(origin, normal)| {
                !pieces.iter().any(|piece| crossed(piece, origin, normal))
            })
        };
        let parts = |face: &Value| {
            plane(face).is_some_and(|(origin, normal)| {
                let beside = pieces.iter().filter(|piece| ends_on(piece, origin, normal));
                beside.count() > 1
            })
        };
        let rules: [&dyn Fn(&Value) -> bool; 3] = [&cuts, &gone_through, &parts];
        for rule in rules {
            let mut left = faces.clone();
            left.retain(rule);
            if !left.is_empty() {
                *faces = left;
            }
        }
    }
    out
}

/// Whether the recorded `body` has a flat face in the plane through `origin` square to the unit
/// `normal`.
fn ends_on(body: &Value, origin: [f64; 3], normal: [f64; 3]) -> bool {
    const NEAR: f64 = 1e-6;
    let rows = |arena: &str| {
        body.pointer(&format!("/topology/{arena}"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    let used: std::collections::BTreeSet<&str> = rows("faces")
        .filter_map(|face| face.get("surface")?.as_str())
        .collect();
    super::recovered_profile::unmoved(body.pointer("/topology/body/transform"))
        && rows("surfaces")
            .filter(|row| {
                row.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| used.contains(id))
            })
            .filter_map(|row| row.pointer("/geometry/value"))
            .filter(|surface| surface.get("kind").and_then(Value::as_str) == Some("plane"))
            .any(|surface| {
                let (Some([x, y, z]), Some(square)) = (
                    v3(surface.get("origin")),
                    v3(surface.get("normal")).and_then(unit),
                ) else {
                    return false;
                };
                let off = dot([x - origin[0], y - origin[1], z - origin[2]], normal);
                let [a, b, c] = cross(square, normal);
                off.abs() <= NEAR && a.hypot(b).hypot(c) <= NEAR
            })
}

/// Whether the recorded `body` has corners on both sides of the plane through `origin` square to
/// the unit `normal`.
fn crossed(body: &Value, origin: [f64; 3], normal: [f64; 3]) -> bool {
    const NEAR: f64 = 1e-6;
    let placed = super::recovered_profile::unmoved(body.pointer("/topology/body/transform"));
    let points = body.pointer("/topology/points").and_then(Value::as_array);
    let heights: Vec<f64> = points
        .into_iter()
        .flatten()
        .filter_map(|point| v3(point.get("position")))
        .map(|[x, y, z]| dot([x - origin[0], y - origin[1], z - origin[2]], normal))
        .collect();
    placed && heights.iter().any(|h| *h > NEAR) && heights.iter().any(|h| *h < -NEAR)
}

/// The first of the tool faces as SolidCraft picks it, by its body and a point on it, so the
/// split follows the face. `None` where its body has no name, and the plane alone is written.
fn picked_face(source: &Value, value: &Value, ctx: &Context) -> Option<Value> {
    if !crate::VersionGate::SplitByPick.supported(ctx.target_version) {
        return None;
    }
    let state = value.pointer("/value/state")?;
    let face = value.pointer("/value/faces/0")?;
    let one = json!({"state": state, "faces": [face]});
    let (point, _) = super::face_profile::planar_face(source, &one, ctx).ok()?;
    let owner = ctx
        .row("feature_input_topologies", state.as_str()?)?
        .get("face_owners")?
        .as_array()?
        .iter()
        .find(|row| row.get("face") == Some(face))?
        .get("body")?;
    let selection = json!({"kind": "historical", "value": {"state": state, "bodies": [owner]}});
    let found = input_state_body(source, &selection, ctx).ok()?;
    let [(_, body)] = found.as_slice() else {
        return None;
    };
    Some(json!({"body": body, "point": point}))
}

/// Splits one body by curves of an earlier sketch, swept along its normal. SolidCraft takes one
/// chain of curves joined end to end, so each chain is a split of its own: the first ones are
/// written before the last, all of the piece that keeps the body's name, which has to be the
/// piece every chain cuts from.
///
/// The source runs a curve on past its ends, a line straight and an arc around its circle.
/// SolidCraft runs both on along their tangents, so a chain with an open end on an arc is
/// written as drawn: SolidCraft refuses it where the drawn curve does not cut the body through.
fn split_by_curves(
    source: &Value,
    definition: &Value,
    id: Option<&str>,
    target: &str,
    ctx: &mut Context,
) -> Result<Value, String> {
    if !crate::VersionGate::SplitByPick.supported(ctx.target_version) {
        return Err(format!(
            "splitting a body by sketch curves needs SolidCraft 0.68 or newer (target {})",
            ctx.target_version.minor()
        ));
    }
    let extend = definition
        .get("extend")
        .and_then(Value::as_bool)
        .ok_or("whether its splitting curves are extended is not given")?;
    let (mapped, curves) = tool_curves(
        definition.pointer("/tool/value"),
        ctx,
        "body splitting tool",
    )?;
    let (sketch, origin, normal) = (mapped.feature, mapped.origin, mapped.normal);
    let chains = joined(curves);
    let mut keep = None;
    if chains.len() > 1 {
        let kept = id
            .and_then(|body| recorded(source, body, false, ctx))
            .and_then(|body| super::recovered_profile::point_square_to(body, normal))
            .ok_or("its splitting curves do not join, and which piece they all cut from is not recorded")?;
        keep = Some(kept);
    }
    let plane = plane(origin, normal)?;
    unname(target, ctx);
    let mut steps = Vec::new();
    for chain in chains {
        let open_arc = open_ends(&chain).any(|curve| !curve.line);
        let ids: Vec<&str> = chain.iter().map(|curve| curve.id.as_str()).collect();
        let (first, more) = ids
            .split_first()
            .ok_or("its splitting curves are malformed")?;
        let mut fields = json!({"body": target, "plane": plane, "sketch": sketch, "line": first,
            "whole_curves": true});
        if let Some(fields) = fields.as_object_mut() {
            if !more.is_empty() {
                fields.insert("curves".to_owned(), json!(more));
            }
            if !extend || open_arc {
                fields.insert("extend".to_owned(), json!(false));
            }
            if let Some(point) = keep {
                fields.insert("keep_name_at".to_owned(), json!(point));
            }
        }
        steps.push(feature(source, ctx, "split", fields));
    }
    let last = steps.pop().ok_or("its splitting curves are missing")?;
    ctx.extra.extend(steps);
    Ok(last)
}

/// `curves` in chains whose curves meet end to end.
fn joined(curves: Vec<ToolCurve>) -> Vec<Vec<ToolCurve>> {
    let mut chains: Vec<Vec<ToolCurve>> = Vec::new();
    for curve in curves {
        let (meeting, apart): (Vec<_>, Vec<_>) = std::mem::take(&mut chains)
            .into_iter()
            .partition(|chain| chain.iter().any(|other| curve.meets(other)));
        chains = apart;
        let mut chain: Vec<ToolCurve> = meeting.into_iter().flatten().collect();
        chain.push(curve);
        chains.push(chain);
    }
    chains
}

/// The curves of `chain` that have an end no other curve of it meets.
fn open_ends(chain: &[ToolCurve]) -> impl Iterator<Item = &ToolCurve> {
    chain.iter().enumerate().filter_map(|(at, curve)| {
        let free = |end: &[f64; 2]| {
            chain
                .iter()
                .enumerate()
                .all(|(other, curve)| other == at || !curve.ends_at(*end))
        };
        curve.ends?.iter().any(free).then_some(curve)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_tool_of_another_design_is_only_lent() {
        let pair = |id: &str, name: &str| (id.to_owned(), name.to_owned());
        let brought = [(1, "Tool".to_owned())];
        let named = [
            pair("f3d:brep/a.smbh/brep:entity#1", "Body"),
            pair("f3d:brep/b.smbh/brep:entity#1", "Tool"),
        ];
        // The same number in another file is another body.
        let after = ["f3d:brep/a.smbh/brep:entity#1"];
        assert!(lent("Tool", &brought, &named, &after));
        // One the state still holds, one this history had before, and a state without bodies.
        let both = [after[0], "f3d:brep/b.smbh/brep:entity#1"];
        assert!(!lent("Tool", &brought, &named, &both));
        assert!(!lent("Body", &brought, &named, &after));
        assert!(!lent("Tool", &brought, &named, &[]));
        // Without an id of its own only its number tells.
        assert!(!lent("Tool", &brought, &named[..1], &after));
        assert!(lent(
            "Tool",
            &brought,
            &named[..1],
            &["f3d:brep/a.smbh/brep:entity#2"]
        ));
    }

    #[test]
    fn sketch_curves_that_do_not_join_split_the_body_one_after_the_other() {
        let line = |id: &str, a: [f64; 2], b: [f64; 2]| {
            json!({"id": id, "sketch": "s", "construction": false, "geometry": {"kind": "line",
                "start": {"u": a[0], "v": a[1]}, "end": {"u": b[0], "v": b[1]}}})
        };
        let entities = [
            line("a", [2.0, 1.0], [2.0, 3.0]),
            line("b", [2.0, 3.0], [1.0, 3.0]),
            line("c", [7.0, 1.0], [7.0, 5.0]),
        ];
        let mut kept = super::super::recovered_profile::tests::block("split", 10.0, 6.0, 4.0);
        let body = "kept";
        kept["topology"]["body"]["id"] = json!(body);
        let model = json!({"sketch_entities": entities, "history_bodies": [kept]});
        let mut ctx = Context::testing(&model);
        ctx.target_version = crate::SolidCraftVersion::V0_68_0;
        let mapped = super::super::sketch::synthesized(
            7,
            "S",
            ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            &entities,
        )
        .unwrap()
        .1;
        ctx.sketches.insert("s".to_owned(), mapped);
        let definition = json!({"extend": true,
            "targets": {"kind": "historical", "value": {"bodies": [body]}},
            "tool": {"kind": "path", "value": {"kind": "sketch_curves", "value":
                {"sketch": "s", "curves": ["a", "b", "c"]}}}});
        let source = json!({"id": "split", "name": "Split"});
        let last = split_by_curves(&source, &definition, Some(body), "Body", &mut ctx).unwrap();
        let [first] = ctx.extra.as_slice() else {
            panic!("{:?}", ctx.extra);
        };
        // The two lines that meet are one chain, and both chains cut the piece named "Body".
        assert_eq!(first["curves"].as_array().map(Vec::len), Some(1));
        assert!(last.get("curves").is_none());
        for split in [first, &last] {
            assert_eq!(
                (&split["body"], &split["sketch"]),
                (&json!("Body"), &json!(7))
            );
            let x = split["keep_name_at"][0].as_f64().unwrap();
            assert!((2.0..7.0).contains(&x), "{split}");
        }
        // Without the record of that piece it is not known which one the second chain cuts.
        let model = json!({"sketch_entities": entities});
        ctx.model = &model;
        ctx.geometry = &model;
        assert!(
            split_by_curves(&source, &definition, Some(body), "Body", &mut ctx)
                .unwrap_err()
                .contains("which piece they all cut from")
        );
    }

    /// A body recorded before the split `feature` cuts it, `size` big, its low corner at `at`.
    fn recorded_block(feature: &str, id: &str, at: [f64; 3], size: [f64; 3]) -> Value {
        let mut body =
            super::super::recovered_profile::tests::block(feature, size[0], size[1], size[2]);
        if let Some(fields) = body.as_object_mut() {
            fields.insert("id".to_owned(), json!(format!("body-{id}")));
            fields.remove("produced_by");
            fields.insert("consumed_by".to_owned(), json!(feature));
        }
        body["topology"]["body"]["id"] = json!(id);
        for point in body["topology"]["points"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            for (axis, by) in ["x", "y", "z"].into_iter().zip(at) {
                let moved = point["position"][axis].as_f64().unwrap_or(0.0) + by;
                point["position"][axis] = json!(moved);
            }
        }
        body
    }

    /// A split of the input `bodies` by the plane at `x`, the bodies recorded before it, and
    /// `names` as the earlier features named them. Returns what the split mapped to and the
    /// context it left.
    fn split_both(
        recorded: Vec<Value>,
        bodies: &[&str],
        names: &[(&str, &str)],
        x: f64,
    ) -> (Result<Mapped, String>, Vec<Value>) {
        let state = json!({"id": "s", "input_of": "split", "bodies": bodies,
            "faces": [], "edges": [], "vertices": [], "edge_geometry": []});
        let model = json!({"history_bodies": recorded, "feature_input_topologies": [state]});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies = names
            .iter()
            .map(|(id, name)| ((*id).to_owned(), (*name).to_owned()))
            .collect();
        let definition = json!({
            "targets": {"kind": "historical", "value": {"state": "s", "bodies": bodies}},
            "tool": {"kind": "plane", "value": {"plane": {
                "origin": {"x": x, "y": 0.0, "z": 0.0},
                "normal": {"x": 1.0, "y": 0.0, "z": 0.0}}}}});
        let source = json!({"id": "split", "name": "Split", "outputs": []});
        let mapped = split(&source, &definition, &mut ctx);
        (mapped, ctx.extra)
    }

    #[test]
    fn several_split_targets_become_one_feature_each() {
        let recorded = vec![
            recorded_block("split", "plate", [0.0, 0.0, 0.0], [10.0, 6.0, 4.0]),
            recorded_block("split", "bar", [6.0, 0.0, 0.0], [10.0, 6.0, 4.0]),
        ];
        let both = [("plate", "Plate"), ("bar", "Bar")];
        let (mapped, extras) = split_both(recorded, &["plate", "bar"], &both, 8.0);
        let Mapped::Feature(last) = mapped.expect("not mapped") else {
            panic!("no feature");
        };
        assert_eq!(last["body"], json!("Bar"));
        let [first] = extras.as_slice() else {
            panic!("{extras:?}");
        };
        assert_eq!(first["body"], json!("Plate"));
        // The source's pieces are not told apart per target: SolidCraft names them.
        for feature in [first, &last] {
            assert!(feature.get("body_names").is_none(), "{feature}");
        }
    }

    #[test]
    fn a_split_target_the_plane_does_not_meet_stays_whole() {
        let recorded = vec![
            recorded_block("split", "plate", [0.0, 0.0, 0.0], [10.0, 6.0, 4.0]),
            recorded_block("split", "bar", [6.0, 0.0, 0.0], [10.0, 6.0, 4.0]),
        ];
        // The plane lies past both bodies: each stays whole, and no feature is written.
        let both = [("plate", "Plate"), ("bar", "Bar")];
        let (mapped, extras) = split_both(recorded.clone(), &["plate", "bar"], &both, 40.0);
        assert!(matches!(mapped, Ok(Mapped::Nothing)));
        assert!(extras.is_empty(), "{extras:?}");
        // It meets the second body only: the first is left whole, without a feature.
        let (mapped, extras) = split_both(recorded, &["plate", "bar"], &both, 12.0);
        let Mapped::Feature(last) = mapped.expect("not mapped") else {
            panic!("no feature");
        };
        assert_eq!(last["body"], json!("Bar"));
        assert!(extras.is_empty(), "{extras:?}");
        assert!(last.get("body_names").is_none(), "{last}");
    }

    #[test]
    fn a_split_target_an_earlier_feature_did_not_name_is_refused() {
        let recorded = vec![
            recorded_block("split", "plate", [0.0, 0.0, 0.0], [10.0, 6.0, 4.0]),
            recorded_block("split", "bar", [6.0, 0.0, 0.0], [10.0, 6.0, 4.0]),
        ];
        let (mapped, extras) = split_both(recorded, &["plate", "bar"], &[("plate", "Plate")], 8.0);
        assert!(mapped.err().is_some(), "it must not split an unnamed body");
        assert!(extras.is_empty(), "{extras:?}");
    }

    #[test]
    fn a_split_leaves_a_target_out_that_its_plane_does_not_cut() {
        let body = |id: &str, x: f64| {
            let mut made = super::super::recovered_profile::tests::block("made", x, 6.0, 4.0);
            made["topology"]["body"]["id"] = json!(id);
            made
        };
        // The split changes neither record: both bodies are known from the step that made them.
        let model = json!({
            "features": [{"id": "made"}, {"id": "split"}],
            "history_bodies": [body("long", 10.0), body("short", 3.0)],
        });
        let source = json!({"id": "split", "name": "Split"});
        let definition = json!({"tool": {"kind": "plane", "value": {"plane": {
            "origin": {"x": 5.0, "y": 0.0, "z": 0.0}, "normal": {"x": 1.0, "y": 0.0, "z": 0.0}}}}});
        let mut ctx = Context::testing(&model);
        let mut cut =
            |id: &str| split_body(&source, &definition, Some(id), id, false, &mut ctx).unwrap();
        assert_eq!(cut("long").unwrap()["body"], "long");
        assert!(cut("short").is_none());
        // A body without any record is not decided, and SolidCraft judges the split.
        assert!(cut("unknown").is_some());
    }

    #[test]
    fn a_tool_face_a_piece_still_goes_through_did_not_cut() {
        // A box 10 long cut at x = 3, where the source names three more faces with the tool: one
        // at x = 8, which the longer piece goes through, one at the far end of the box, and one
        // that is not flat.
        let block = |x: f64, by: f64| {
            let mut body = super::super::recovered_profile::tests::block("split", x, 6.0, 4.0);
            let moved = |at: &mut Value| *at = json!(at.as_f64().unwrap() + by);
            for point in body["topology"]["points"].as_array_mut().unwrap() {
                moved(&mut point["position"]["x"]);
            }
            for surface in body["topology"]["surfaces"].as_array_mut().unwrap() {
                moved(&mut surface["geometry"]["value"]["origin"]["x"]);
            }
            body
        };
        let before = block(10.0, 0.0);
        let at = |x: f64, y: f64, z: f64| json!({"x": x, "y": y, "z": z});
        let ring = [[0.0, 0.0], [6.0, 0.0], [6.0, 4.0], [0.0, 4.0]];
        let mut rims = Vec::new();
        for x in [3.0, 8.0, 10.0] {
            for (k, ([y, z], [v, w])) in ring.iter().zip(ring.iter().cycle().skip(1)).enumerate() {
                rims.push(
                    json!({"edge": format!("{x}-{k}"), "faces": [format!("at {x}")],
                    "start": at(x, *y, *z), "end": at(x, *v, *w),
                    "interior": at(x, (y + v) / 2.0, (z + w) / 2.0),
                    "tangent": at(0.0, (v - y).signum() * f64::from(v != y),
                        (w - z).signum() * f64::from(w != z))}),
                );
            }
        }
        for (k, (a, b)) in [([0.0, 0.0], [6.0, 0.0]), ([6.0, 0.0], [0.0, 0.0])]
            .into_iter()
            .enumerate()
        {
            rims.push(json!({"edge": format!("bent-{k}"), "faces": ["bent"],
                "start": at(5.0, a[0], a[1]), "end": at(5.0, b[0], b[1]),
                "interior": at(4.0 + 2.0 * k as f64, 3.0, 1.0),
                "tangent": at(0.0, 1.0, 0.0)}));
        }
        let all = json!(["at 3", "at 8", "at 10", "bent"]);
        let tools = |pieces: Vec<Value>| {
            let model = json!({"history_bodies": pieces, "feature_input_topologies": [{"id": "s",
                "input_of": "split", "faces": all, "edge_geometry": rims}]});
            let ctx = Context::testing(&model);
            let value = json!({"kind": "historical", "value": {"state": "s", "faces": all}});
            crossing_faces(&json!({"id": "split"}), &value, Some(&before), &ctx)["value"]["faces"]
                .clone()
        };
        assert_eq!(
            tools(vec![block(3.0, 0.0), block(7.0, 3.0)]),
            json!(["at 3"])
        );
        // Three pieces were cut by both, and without the pieces either may have cut.
        let both = json!(["at 3", "at 8"]);
        let open = json!(["at 3", "at 8", "bent"]);
        let three = vec![block(3.0, 0.0), block(5.0, 3.0), block(2.0, 8.0)];
        assert_eq!(tools(three), both);
        assert_eq!(tools(Vec::new()), open);
    }

    #[test]
    fn a_several_body_state_resolves_a_body_by_its_history_slot() {
        let feature = |id: &str, ordinal: u64, out: &str, affected: &str| json!({"id": id, "ordinal": ordinal, "outputs": [out], "source_properties": {"affected_bodies": affected}});
        let state = json!({"id": "s", "input_of": "f:move",
            "bodies": ["s:1", "s:2"], "faces": [], "edges": [], "vertices": [], "edge_geometry": []});
        let model = json!({"features": [
            feature("f:a", 2, "a", "2"), feature("f:b", 1, "b", "1"),
            json!({"id": "f:move", "ordinal": 3, "outputs": ["a"], "source_properties": {"affected_bodies": "2"}})],
            "feature_input_topologies": [state]});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies
            .extend([("a".into(), "Body A".into()), ("b".into(), "Body B".into())]);
        let pick = |slot: &str| {
            json!({"kind": "historical",
            "value": {"state": "s", "bodies": [slot], "native": "n"}})
        };
        let source = json!({"id": "f:move", "ordinal": 3});
        let got = input_state_body(&source, &pick("s:2"), &ctx).unwrap();
        assert_eq!(got, vec![(Some("a".to_owned()), "Body A".to_owned())]);
        let got = input_state_body(&source, &pick("s:1"), &ctx).unwrap();
        assert_eq!(got[0].1, "Body B");
        // A slot no earlier feature affected alone stays refused.
        let mut other = ctx.named_bodies.clone();
        other.push(("c".into(), "Body C".into()));
        ctx.named_bodies = other;
        assert!(input_state_body(&source, &pick("s:3"), &ctx).is_err());
        assert!(input_state_body(&source, &pick("s:1"), &ctx).is_ok());
    }

    #[test]
    fn final_body_ids_carry_their_history_slot() {
        assert_eq!(final_body_slot("f3d:brep/g.smbh/brep:entity#12"), Some(12));
        for other in [
            "f3d:history-body:entity#h0001-3",
            "f3d:brep/g.smbh/brep:face#3",
            "brep:entity#3",
            "f3d:brep/g.smbh/brep:entity#x",
        ] {
            assert_eq!(final_body_slot(other), None, "{other}");
        }
    }

    #[test]
    fn bodies_made_together_are_told_apart_by_their_final_model_slot() {
        let id = |slot: u64| format!("f3d:brep/g.smbh/brep:entity#{slot}");
        // One feature makes the bodies of slots 2 and 3 at once, so neither slot is the only
        // one it affected; a later feature changes the body of slot 2 alone.
        let model = json!({"features": [
            {"id": "f:make", "ordinal": 1, "outputs": [id(2), id(3)],
             "source_properties": {"affected_bodies": "2,3"}},
            {"id": "f:use", "ordinal": 5, "outputs": [id(2)],
             "source_properties": {"affected_bodies": "2"}}],
            "feature_input_topologies": []});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies
            .extend([(id(2), "Body 2".into()), (id(3), "Body 3".into())]);
        let held = [json!("s:2"), json!("s:3")];
        let pick = |slot: &str| json!({"value": {"bodies": [slot]}});
        let source = json!({"id": "f:later", "ordinal": 6});
        let got = slot_bodies(&source, &held, &pick("s:3"), &ctx).unwrap();
        assert_eq!(got, vec![(Some(id(3)), "Body 3".to_owned())]);
        let got = slot_bodies(&source, &held, &pick("s:2"), &ctx).unwrap();
        assert_eq!(got[0].1, "Body 2");
        // One feature that affects a single slot but outputs another number disproves the
        // numbering for the whole file, and so does having no such feature at all.
        let disagreeing = json!({"features": [
            {"id": "f:make", "ordinal": 1, "outputs": [id(2), id(3)],
             "source_properties": {"affected_bodies": "2,3"}},
            {"id": "f:use", "ordinal": 5, "outputs": [id(2)],
             "source_properties": {"affected_bodies": "2"}},
            {"id": "f:odd", "ordinal": 6, "outputs": [id(7)],
             "source_properties": {"affected_bodies": "3"}}]});
        let mut ctx = Context::testing(&disagreeing);
        ctx.named_bodies
            .extend([(id(2), "Body 2".into()), (id(3), "Body 3".into())]);
        assert!(!final_numbering_proven(&ctx));
        assert!(slot_bodies(&source, &held, &pick("s:3"), &ctx).is_none());
        let unproven = json!({"features": [
            {"id": "f:make", "ordinal": 1, "outputs": [id(2), id(3)],
             "source_properties": {"affected_bodies": "2,3"}}]});
        assert!(!final_numbering_proven(&Context::testing(&unproven)));
        // A body whose id is not a final-model one is not told apart this way.
        let mut ctx = Context::testing(&model);
        ctx.named_bodies.extend([
            ("f3d:history-body:entity#h1-2".into(), "Body 2".into()),
            ("f3d:history-body:entity#h1-3".into(), "Body 3".into()),
        ]);
        assert!(slot_bodies(&source, &held, &pick("s:3"), &ctx).is_none());
    }

    #[test]
    fn a_plain_pick_of_another_components_body_is_the_import_of_its_slot() {
        let body = "f3d:brep/x.smbh/brep:entity#17";
        let model = json!({"features": [
            {"id": "there", "ordinal": 1, "product_definition": "other", "outputs": [body]},
        ]});
        let selection = json!({"kind": "bodies", "value": [body]});
        let source = json!({"ordinal": 2, "product_definition": "own"});
        let mut ctx = Context::testing(&model);
        ctx.imported_slots.push((17, "Tool".to_owned()));
        bring_in_other_history_bodies(&source, &selection, &mut ctx).unwrap();
        assert_eq!(body_names(&source, &selection, &ctx).unwrap(), ["Tool"]);
    }

    #[test]
    fn a_plain_pick_of_an_own_body_that_was_not_built_is_not_imported() {
        let body = "f3d:brep/x.smbh/brep:entity#17";
        let model = json!({"features": [
            {"id": "here", "ordinal": 1, "product_definition": "own", "outputs": [body]},
        ]});
        let selection = json!({"kind": "bodies", "value": [body]});
        let source = json!({"ordinal": 2, "product_definition": "own"});
        let mut ctx = Context::testing(&model);
        ctx.imported_slots.push((17, "Tool".to_owned()));
        bring_in_other_history_bodies(&source, &selection, &mut ctx).unwrap();
        assert!(body_names(&source, &selection, &ctx).is_err());
    }

    #[test]
    fn a_pasted_body_picked_by_its_own_id_is_the_import_of_its_slot() {
        let model = json!({"features": [
            {"id": "f:paste", "ordinal": 1},
            {"id": "f:join", "ordinal": 2, "product_definition": "part"}]});
        let mut ctx = Context::testing(&model);
        ctx.imported_slots.push((16, "Body".into()));
        let source = json!({"id": "f:join", "ordinal": 2, "product_definition": "part"});
        for local in ["16", "f3d:brep/g.smbh/brep:entity#16"] {
            let found = imported_generated(&source, "f:paste", local, &ctx);
            assert_eq!(found.as_deref(), Some("Body"), "{local}");
        }
        assert_eq!(
            imported_generated(&source, "f:paste", "f3d:brep/g.smbh/brep:face#16", &ctx),
            None
        );
    }

    #[test]
    fn a_body_already_named_by_its_own_id_is_not_imported_again() {
        // The body's creator states no matching slot, so only the id says it is here.
        let model = json!({"features": [
            {"id": "f:base", "ordinal": 1, "outputs": ["x:entity#1"],
                "source_properties": {"affected_bodies": "7"}},
            {"id": "f:move", "ordinal": 2}]});
        let mut ctx = Context::testing(&model);
        let held = [json!("x:entity#1"), json!("y:entity#2")];
        let selection = json!({"value": {"bodies": ["x:entity#1", "y:entity#2"]}});
        let source = json!({"id": "f:move", "ordinal": 2});
        ctx.named_bodies.push(("x:entity#1".into(), "Body".into()));
        assert_eq!(unmade_slots(&source, &held, &selection, &ctx), vec![2]);
    }

    #[test]
    fn a_combine_without_effect_stays_suppressed_and_takes_no_tool_away() {
        let source = json!({"id": "f:join", "name": "Join", "definition": {"kind": "operation",
            "value": {"kind": "combine", "value": {"op": "join", "keep_tools": false,
            "operands": {"target": {"kind": "bodies", "value": ["b#1"]},
                "tools": {"kind": "bodies", "value": ["b#2"]}}}}}});
        let model = json!({"features": [source.clone()]});
        let mut ctx = Context::testing(&model);
        // A tool the history does not hold cannot be named.
        ctx.named_bodies.push(("b#1".into(), "Body 1".into()));
        assert!(combine_without_effect(&source, &mut ctx).is_none());
        ctx.named_bodies.push(("b#2".into(), "Body 2".into()));
        let kept = combine_without_effect(&source, &mut ctx).unwrap();
        assert_eq!(kept["name"], "Join (no change)");
        assert_eq!(kept["suppressed"], true);
        assert_eq!(kept["tools"], json!(["Body 2"]));
        assert_eq!(ctx.named_bodies.len(), 2);
    }

    #[test]
    fn a_native_body_is_the_one_body_the_source_records_as_moved() {
        let centers = |x: f64| format!("1:0,0,0;2:{x},5,0;3:9,9,9");
        let model = json!({"features": [
            {"id": "f:make", "ordinal": 1, "outputs": [], "dependencies": [],
             "source_properties": {"affected_bodies": "2", "body_centers": centers(10.0),
                "body_centers_exact": "1,2,3"}},
            {"id": "f:move", "ordinal": 2, "outputs": [], "dependencies": ["f:make"],
             "source_properties": {"affected_bodies": "2", "body_centers": centers(12.0),
                "body_centers_exact": "1,2,3"}}],
            "feature_input_topologies": []});
        let mut ctx = Context::testing(&model);
        ctx.feature_names.insert("f:make".into(), "Make".into());
        ctx.generated_bodies
            .push((("f:make".into(), "2".into()), "Body 2".into()));
        let source = ctx.row("features", "f:move").unwrap();
        assert_eq!(native_body(source, &ctx), Ok((2, "Body 2".to_owned())));
        assert_eq!(proves_translation(source, 2, [2.0, 0.0, 0.0], &ctx), Ok(()));
        // The centers show a move of 2, not of 3, and not of another body.
        assert!(proves_translation(source, 2, [3.0, 0.0, 0.0], &ctx).is_err());
        assert!(proves_translation(source, 3, [2.0, 0.0, 0.0], &ctx).is_err());
        // No named body for the slot, or several affected slots, refuse the selection.
        ctx.generated_bodies.clear();
        assert!(native_body(source, &ctx).is_err());
        let several = json!({"id": "f:move", "ordinal": 2, "dependencies": ["f:make"],
            "source_properties": {"affected_bodies": "2,3"}});
        assert!(native_body(&several, &ctx)
            .unwrap_err()
            .contains("several affected bodies"));
    }

    #[test]
    fn a_second_move_is_proven_against_the_state_right_before_it() {
        // The second move does not list the first among its dependencies: its recorded
        // centers are compared with the first move's result, not with the slot's first state.
        let model = json!({"features": [
            {"id": "f:make", "ordinal": 1, "dependencies": [],
             "source_properties": {"affected_bodies": "2", "body_centers": "1:0,0,0;2:10,5,0",
                "body_centers_exact": "1,2"}},
            {"id": "f:first", "ordinal": 2, "dependencies": ["f:make"],
             "source_properties": {"affected_bodies": "2", "body_centers": "1:0,0,0;2:12,5,0",
                "body_centers_exact": "1,2"}},
            {"id": "f:second", "ordinal": 3, "dependencies": ["f:make"],
             "source_properties": {"affected_bodies": "2", "body_centers": "1:0,0,0;2:15,5,0",
                "body_centers_exact": "1,2"}}]});
        let ctx = Context::testing(&model);
        let source = ctx.row("features", "f:second").unwrap();
        assert_eq!(proves_translation(source, 2, [3.0, 0.0, 0.0], &ctx), Ok(()));
        assert!(proves_translation(source, 2, [5.0, 0.0, 0.0], &ctx).is_err());
    }

    #[test]
    fn a_moved_body_that_left_another_one_off_its_place_is_not_proven() {
        let model = json!({"features": [
            {"id": "f:make", "ordinal": 1, "dependencies": [],
             "source_properties": {"affected_bodies": "2", "body_centers": "2:0,0,0;3:1,1,1",
                "body_centers_exact": "2,3"}},
            {"id": "f:move", "ordinal": 2, "dependencies": ["f:make"],
             "source_properties": {"affected_bodies": "2", "body_centers": "2:2,0,0;3:1,1,2",
                "body_centers_exact": "2,3"}}],
            "feature_input_topologies": []});
        let ctx = Context::testing(&model);
        let source = ctx.row("features", "f:move").unwrap();
        assert!(proves_translation(source, 2, [2.0, 0.0, 0.0], &ctx).is_err());
        // Centers the source does not give exactly prove nothing.
        let inexact = json!({"features": [
            {"id": "f:make", "ordinal": 1, "dependencies": [],
             "source_properties": {"affected_bodies": "2", "body_centers": "2:0,0,0",
                "body_centers_exact": ""}},
            {"id": "f:move", "ordinal": 2, "dependencies": ["f:make"],
             "source_properties": {"affected_bodies": "2", "body_centers": "2:2,0,0",
                "body_centers_exact": ""}}]});
        let ctx = Context::testing(&inexact);
        let source = ctx.row("features", "f:move").unwrap();
        assert!(proves_translation(source, 2, [2.0, 0.0, 0.0], &ctx).is_err());
    }

    #[test]
    fn a_single_historical_input_accepts_aliases_of_one_imported_body() {
        let model = json!({"feature_input_topologies": [{
            "id": "input", "input_of": "move", "bodies": ["input-body"]
        }]});
        let mut ctx = Context::testing(&model);
        // A captured base import names its final output and its historical topology
        // with the same SolidCraft body name, as import_history_body does.
        ctx.named_bodies.extend([
            ("final-body".into(), "Imported body".into()),
            ("captured-body".into(), "Imported body".into()),
        ]);
        let source = json!({"id": "move"});
        let selection = json!({"kind": "historical", "value": {
            "state": "input", "bodies": ["input-body"], "native": "retained"
        }});
        assert_eq!(
            body_names(&source, &selection, &ctx).unwrap(),
            ["Imported body"]
        );
        ctx.named_bodies
            .push(("other-body".into(), "Other body".into()));
        assert!(body_names(&source, &selection, &ctx)
            .unwrap_err()
            .contains("one body an earlier feature named"));
    }

    #[test]
    fn a_single_historical_input_is_not_the_named_body_beside_an_unnamed_one() {
        let model = json!({"feature_input_topologies": [{
            "id": "input", "input_of": "mirror", "bodies": ["input-body"]
        }]});
        let mut ctx = Context::testing(&model);
        ctx.named_bodies
            .push(("imported".into(), "Imported body".into()));
        let source = json!({"id": "mirror"});
        let selection = json!({"kind": "historical", "value": {
            "state": "input", "bodies": ["input-body"], "native": "seed"
        }});
        assert!(body_names(&source, &selection, &ctx).is_ok());
        // An earlier new body the history could not name may be the one the state holds.
        ctx.unnamed_bodies = true;
        assert!(body_names(&source, &selection, &ctx)
            .unwrap_err()
            .contains("could not name"));
        // A new body with no outputs and no stated result is such a body.
        let mut ctx = Context::testing(&model);
        let unnamed = json!({"id": "extrude", "outputs": []});
        assert!(super::super::extrude::body_names(&unnamed, &mut ctx, "new_body").is_none());
        assert!(ctx.unnamed_bodies);
        let mut ctx = Context::testing(&model);
        assert!(super::super::extrude::body_names(&unnamed, &mut ctx, "join").is_none());
        assert!(!ctx.unnamed_bodies);
    }

    #[test]
    fn a_body_an_earlier_feature_changed_keeps_the_name_of_its_creator() {
        let row = |id: &str, ordinal: u64, slots: &str, outputs: &[&str], after: &[&str]| {
            json!({"id": id, "ordinal": ordinal, "outputs": outputs, "dependencies": after,
                "source_properties": {"affected_bodies": slots}})
        };
        let select = |feature: &str, local: &str| {
            json!({"kind": "generated", "value": {"native": "n",
                "bodies": [{"feature": feature, "local_id": local}]}})
        };
        let model = json!({"features": [
            row("make", 0, "1", &["a"], &[]),
            row("cut", 1, "1", &[], &["make"]),
            row("move", 2, "1", &[], &["cut"]),
            // Another history, whose first body has the same number.
            row("foreign", 3, "1", &["b"], &[]),
            row("foreign cut", 4, "1", &[], &["foreign"]),
            row("several", 5, "2,3", &["c"], &["move"]),
            row("later cut", 6, "2", &[], &["several"])]});
        let mut ctx = Context::testing(&model);
        for id in [
            "make",
            "cut",
            "move",
            "foreign",
            "foreign cut",
            "several",
            "later cut",
        ] {
            ctx.feature_names.insert(id.into(), id.into());
        }
        ctx.named_bodies = vec![
            ("a".into(), "Body 1".into()),
            ("b".into(), "Body 2".into()),
            ("c".into(), "Body 3".into()),
        ];
        let named = |feature: &str, local: &str, ctx: &Context| {
            body_names(&json!({}), &select(feature, local), ctx)
        };
        assert_eq!(named("cut", "1", &ctx).unwrap(), ["Body 1"]);
        assert_eq!(named("move", "1", &ctx).unwrap(), ["Body 1"]);
        assert_eq!(named("foreign cut", "1", &ctx).unwrap(), ["Body 2"]);
        // A slot the feature did not change, and one of several bodies made together.
        assert!(named("cut", "2", &ctx).is_err());
        assert!(named("later cut", "2", &ctx).is_err());
        // A feature that has not been mapped changed nothing in the replay.
        ctx.feature_names.remove("cut");
        assert!(named("cut", "1", &ctx).is_err());
    }

    #[test]
    fn a_recorded_body_found_in_the_replay_answers_for_one_of_several_results() {
        let model = json!({
            "features": [{"id": "producer", "outputs": []}],
            "history_bodies": [
                {"id": "r1", "produced_by": "producer", "topology": {"body": {"id": "b1"}}},
                {"id": "r2", "produced_by": "producer", "topology": {"body": {"id": "b2"}}}],
            "feature_result_topologies": [{"id": "result", "output_of": "producer",
                "members": [{"kind": "body", "id": "b1"}, {"kind": "body", "id": "b2"}]}]
        });
        let mut ctx = Context::testing(&model);
        ctx.feature_names.insert("producer".into(), "Copies".into());
        let select = |local: &str| {
            json!({"kind": "generated", "value": {"bodies": [
                {"feature": "producer", "local_id": local}]}})
        };
        // Nothing says which of the two bodies has which name.
        ctx.named_bodies = vec![(String::new(), "One".into()), (String::new(), "Two".into())];
        assert!(body_names(&json!({}), &select("b2"), &ctx).is_err());
        ctx.named_bodies = vec![("b2".into(), "One".into()), (String::new(), "Two".into())];
        assert_eq!(
            body_names(&json!({}), &select("b2"), &ctx).unwrap(),
            ["One"]
        );
        assert!(body_names(&json!({}), &select("b1"), &ctx).is_err());
        // An id no step's stored body has says nothing.
        ctx.named_bodies = vec![("b3".into(), "One".into())];
        assert!(body_names(&json!({}), &select("b3"), &ctx).is_err());
    }

    #[test]
    fn removal_resolves_generated_bodies_from_both_identity_sources() {
        let model = json!({
            "features": [{"id": "producer", "outputs": ["body"]}],
            "feature_result_topologies": [{"id": "result", "output_of": "producer",
                "members": [{"kind": "body", "id": "local"}]}]
        });
        let mut ctx = Context::testing(&model);
        ctx.feature_names
            .insert("producer".into(), "Extrude".into());
        ctx.named_bodies.push(("body".into(), "Kept".into()));
        ctx.generated_bodies
            .push((("omitted".into(), "local".into()), "Omitted".into()));
        let selected = json!({"kind": "generated", "value": {"bodies": [
            {"feature": "producer", "local_id": "local"},
            {"feature": "omitted", "local_id": "local"}
        ]}});
        let removed = remove(
            &json!({"id": "remove"}),
            &json!({"mode": "delete_selected", "bodies": selected}),
            &mut ctx,
        )
        .unwrap();
        assert_eq!(removed["bodies"], json!(["Kept", "Omitted"]));
        assert!(ctx.named_bodies.is_empty());
        assert!(ctx.generated_bodies.is_empty());
    }
}

#[cfg(test)]
mod named_slot_tests {
    use super::*;

    #[test]
    fn a_recorded_body_is_found_by_the_name_it_was_given() {
        let model = json!({});
        let mut ctx = Context::testing(&model);
        let mut name =
            |id: &str, name: &str| ctx.named_bodies.push((id.to_owned(), name.to_owned()));
        name("test:brep:entity#4", "Piece");
        name("test:brep:entity#5", "Shared");
        name("test:brep:entity#6", "Shared");
        name("", "Open");
        assert_eq!(named_slot(4, &ctx).as_deref(), Some("Piece"));
        // Two bodies under one name are not told apart by it, and an open name is no body's.
        assert_eq!(named_slot(5, &ctx), None);
        assert_eq!(named_slot(7, &ctx), None);
    }
}
