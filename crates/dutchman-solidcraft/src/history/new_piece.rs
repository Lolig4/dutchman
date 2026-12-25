//! Joins that leave a piece of their own.
//!
//! A join extrude whose added solid touches none of its targets does not merge: the source
//! records it as a body in a new slot beside the unchanged target. SolidCraft's join would put
//! both into one body, so such a feature is written as a new body instead. Only the recorded
//! slots and bodies decide this.

use serde_json::Value;

use super::{recovered_pool, recovered_profile, Context};

/// The key of a candidate whose profile is recovered from the recorded body of the slot it
/// names, for a feature whose sketch selection does not rebuild that body.
pub(super) const RECOVER: &str = "recovered_piece";

/// The slots of a recorded body center list, `slot:x,y,z;…`, with their centers.
fn centers(row: &Value) -> Option<Vec<(u64, &str)>> {
    row.pointer("/source_properties/body_centers")?
        .as_str()?
        .split(';')
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (slot, center) = entry.split_once(':')?;
            Some((slot.trim().parse().ok()?, center))
        })
        .collect()
}

fn state(body: &Value) -> Option<u64> {
    body.pointer("/state/identifier")?.as_u64()
}

fn measure(body: &Value) -> Option<(f64, usize)> {
    Some((
        recovered_profile::volume(body)?.volume,
        body.pointer("/topology/faces")?.as_array()?.len(),
    ))
}

/// A join whose result is a new slot holding another, unchanged body with material added: the
/// source copied that body into the slot and joined onto the copy.
pub(super) struct Copied<'a> {
    /// The slot the join names, empty before it.
    pub slot: u64,
    /// The slot of the body that was copied.
    pub from: u64,
    /// That body as the record last states it.
    pub body: &'a Value,
}

/// The [`Copied`] a join is, when the records show it and exactly one body fits: the one slot
/// the join affects had no body before it, and its body after it is grown from one body of
/// another slot that the feature leaves where it was ([`recovered_profile::grown_from`]).
pub(super) fn copied<'a>(feature: &Value, ctx: &Context<'a>) -> Option<Copied<'a>> {
    if super::operation_kind(feature) != Some("extrude")
        || super::operation(feature).get("op").and_then(Value::as_str) != Some("join")
    {
        return None;
    }
    let id = feature.get("id")?.as_str()?;
    let slot: u64 = feature
        .pointer("/source_properties/affected_bodies")?
        .as_str()?
        .trim()
        .parse()
        .ok()?;
    let now = centers(feature)?;
    let before = previous_centers(feature, ctx)?;
    if before.iter().any(|(at, _)| *at == slot) {
        return None;
    }
    let faces = |body: &Value| body.pointer("/topology/faces")?.as_array().map(Vec::len);
    let of_slot = |body: &&Value| recovered_pool::slot(body) == Some(slot);
    let had = recovered_pool::bodies(ctx, id, true)
        .into_iter()
        .filter(of_slot)
        .any(|body| faces(body) != Some(0));
    let mut made = recovered_pool::bodies(ctx, id, false)
        .into_iter()
        .filter(of_slot);
    let after = made.next().filter(|_| made.next().is_none())?;
    if had || faces(after).is_none_or(|count| count == 0) {
        return None;
    }
    let until = state(after)?;
    let scope = feature.get("product_definition");
    let same_scope = |body: &Value| {
        ["produced_by", "consumed_by"].iter().any(|key| {
            body.get(*key)
                .and_then(Value::as_str)
                .and_then(|by| ctx.row("features", by))
                .is_some_and(|row| row.get("product_definition") == scope)
        })
    };
    let mut found = now.iter().filter_map(|(from, center)| {
        if *from == slot || !before.contains(&(*from, *center)) {
            return None;
        }
        let body = ctx
            .arena("history_bodies")
            .iter()
            .filter(|body| recovered_pool::slot(body) == Some(*from) && same_scope(body))
            .filter(|body| faces(body).is_some_and(|count| count > 0))
            .filter_map(|body| Some((state(body).filter(|at| *at <= until)?, body)))
            .max_by_key(|(at, _)| *at)?
            .1;
        recovered_profile::grown_from(body, after).then_some(Copied {
            slot,
            from: *from,
            body,
        })
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// A join whose result is in a slot that was empty before it, while the one body it took in is
/// gone from its own slot: the source names the result after another of the bodies the join
/// selects, one an earlier step had emptied. The body itself is the one the join adds to.
pub(super) fn handed_on<'a>(feature: &Value, ctx: &Context<'a>) -> Option<Copied<'a>> {
    if super::operation_kind(feature) != Some("extrude")
        || super::operation(feature).get("op").and_then(Value::as_str) != Some("join")
    {
        return None;
    }
    let id = feature.get("id")?.as_str()?;
    let solid = |consumed: bool| {
        let mut bodies = recovered_pool::bodies(ctx, id, consumed);
        let faces = |body: &Value| body.pointer("/topology/faces")?.as_array().map(Vec::len);
        bodies.retain(|body| faces(body) != Some(0));
        bodies
    };
    let (had, made) = (solid(true), solid(false));
    let ([body], [after]) = (had.as_slice(), made.as_slice()) else {
        return None;
    };
    let (from, slot) = (recovered_pool::slot(body)?, recovered_pool::slot(after)?);
    let left = |list: &[(u64, &str)], slot: u64| list.iter().any(|(at, _)| *at == slot);
    let consumed = super::infer::consumed_slots(feature);
    let handed = from != slot
        && consumed.iter().any(|gone| gone.parse() == Ok(from))
        && !left(&centers(feature)?, from)
        && !left(&previous_centers(feature, ctx)?, slot);
    handed.then_some(Copied { slot, from, body })
}

/// The id the source gives the result of a join that [`handed_on`] a body, when that body is
/// the only one of `targets`: the result goes by the target's name in SolidCraft.
pub(super) fn handed_name(feature: &Value, ctx: &Context, targets: &[String]) -> Option<String> {
    let handed = handed_on(feature, ctx)?;
    let [target] = targets else { return None };
    let known = |body: &Value| {
        body.pointer("/topology/body/id")?
            .as_str()
            .map(str::to_owned)
    };
    let from = known(handed.body)?;
    if !ctx
        .named_bodies
        .iter()
        .any(|(id, name)| *id == from && name == target)
    {
        return None;
    }
    let made = recovered_pool::bodies(ctx, feature.get("id")?.as_str()?, false);
    made.into_iter()
        .find(|body| recovered_pool::slot(body) == Some(handed.slot))
        .and_then(known)
}

/// The new slots of a join that leaves every body it could have joined unchanged: `None` for
/// any other feature, and when the records do not show it. An error when the source records a
/// join that both adds a separate body and changes a target, which one extrude cannot write.
pub(super) fn separate(feature: &Value, ctx: &Context) -> Result<Option<Vec<u64>>, String> {
    if super::operation_kind(feature) != Some("extrude")
        || super::operation(feature).get("op").and_then(Value::as_str) != Some("join")
    {
        return Ok(None);
    }
    // A grown copy of a body is a join, not a piece of its own.
    if copied(feature, ctx).is_some() || handed_on(feature, ctx).is_some() {
        return Ok(None);
    }
    let (Some(id), Some(ordinal), Some(now)) = (
        feature.get("id").and_then(Value::as_str),
        feature.get("ordinal").and_then(Value::as_u64),
        centers(feature),
    ) else {
        return Ok(None);
    };
    let Some(affected) = feature
        .pointer("/source_properties/affected_bodies")
        .and_then(Value::as_str)
        .and_then(|list| {
            list.split(',')
                .map(|slot| slot.trim().parse::<u64>().ok())
                .collect::<Option<Vec<_>>>()
        })
    else {
        return Ok(None);
    };
    let scope = feature.get("product_definition");
    let Some(before) = ctx
        .arena("features")
        .iter()
        .filter(|row| row.get("product_definition") == scope)
        .filter_map(|row| Some((row.get("ordinal")?.as_u64()?, centers(row)?)))
        .filter(|(earlier, _)| *earlier < ordinal)
        .max_by_key(|(earlier, _)| *earlier)
        .map(|(_, centers)| centers)
    else {
        return Ok(None);
    };
    let had = |slot: u64| before.iter().any(|(at, _)| *at == slot);
    let (targets, new): (Vec<u64>, Vec<u64>) = affected.into_iter().partition(|slot| had(*slot));
    let produced = recovered_pool::bodies(ctx, id, false);
    let consumed = recovered_pool::bodies(ctx, id, true);
    let made = |slot: u64| {
        produced
            .iter()
            .find(|body| recovered_pool::slot(body) == Some(slot))
    };
    if new.is_empty() || new.iter().any(|slot| made(*slot).is_none()) {
        return Ok(None);
    }
    let Some(after) = new
        .first()
        .and_then(|slot| made(*slot))
        .and_then(|body| state(body))
    else {
        return Ok(None);
    };
    for target in targets {
        let center = |list: &[(u64, &str)]| {
            list.iter()
                .find(|(at, _)| *at == target)
                .map(|(_, center)| (*center).to_owned())
        };
        // A target that is gone was merged into another body: an ordinary join.
        let Some(here) = center(&now) else {
            return Ok(None);
        };
        let old = consumed
            .iter()
            .find(|body| recovered_pool::slot(body) == Some(target))
            .copied();
        // The target as it is after the feature: the body of its slot in the state the new
        // piece is in, whichever feature records it.
        let new_body = ctx
            .arena("history_bodies")
            .iter()
            .find(|body| recovered_pool::slot(body) == Some(target) && state(body) == Some(after));
        let (Some(old), Some(new_body)) = (old.and_then(measure), new_body.and_then(measure))
        else {
            // Not consumed and not moved: the feature did not touch the target.
            if old.is_none() && center(&before) == Some(here) {
                continue;
            }
            return Ok(None);
        };
        if old.1 != new_body.1 || (old.0 - new_body.0).abs() > 1e-9 * old.0.abs().max(1.0) {
            return Err(
                "the source records this join both adding a separate body and changing the body \
                 it joins, which one SolidCraft extrude cannot do"
                    .to_owned(),
            );
        }
    }
    Ok(Some(new))
}

/// The one slot a cut or join changed, when its recorded bodies before and after differ there
/// and every other body it names kept its recorded center. A sketch selection that rebuilds
/// nothing can then be read from that body alone.
pub(super) fn changed(feature: &Value, ctx: &Context) -> Option<u64> {
    let op = super::operation(feature).get("op").and_then(Value::as_str);
    if super::operation_kind(feature) != Some("extrude") || !matches!(op, Some("join" | "cut")) {
        return None;
    }
    let id = feature.get("id")?.as_str()?;
    let ordinal = feature.get("ordinal")?.as_u64()?;
    let now = centers(feature)?;
    let scope = feature.get("product_definition");
    let before = ctx
        .arena("features")
        .iter()
        .filter(|row| row.get("product_definition") == scope)
        .filter_map(|row| Some((row.get("ordinal")?.as_u64()?, centers(row)?)))
        .filter(|(earlier, _)| *earlier < ordinal)
        .max_by_key(|(earlier, _)| *earlier)?
        .1;
    let center = |list: &[(u64, &str)], slot: u64| {
        list.iter()
            .find(|(at, _)| *at == slot)
            .map(|(_, center)| (*center).to_owned())
    };
    let produced = recovered_pool::bodies(ctx, id, false);
    let consumed = recovered_pool::bodies(ctx, id, true);
    let of = |bodies: &[&Value], slot: u64| {
        bodies
            .iter()
            .find(|body| recovered_pool::slot(body) == Some(slot))
            .and_then(|body| measure(body))
    };
    let mut changed = None;
    for slot in feature
        .pointer("/source_properties/affected_bodies")?
        .as_str()?
        .split(',')
    {
        let slot: u64 = slot.trim().parse().ok()?;
        // A new or vanished body is another kind of change.
        let (old, new) = (center(&before, slot)?, center(&now, slot)?);
        let differs = match (of(&consumed, slot), of(&produced, slot)) {
            (Some(old), Some(new)) => {
                old.1 != new.1 || (old.0 - new.0).abs() > 1e-9 * old.0.abs().max(1.0)
            }
            _ => false,
        };
        if differs {
            if changed.replace(slot).is_some() {
                return None;
            }
        } else if old != new {
            return None;
        }
    }
    changed
}

/// The one body a cut or intersect left nothing of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Emptied {
    /// The body's recorded volume before the feature, with its error bound, in mm³.
    pub volume: f64,
    pub bound: f64,
    pub faces: u64,
    /// The faces left when those sharing an edge and a plane are one.
    pub merged: Option<u64>,
}

/// The slots that held a body at some step before `feature` and hold none just before it.
/// `None` when the source does not record that, or lacks a body there.
pub(super) fn emptied_before(feature: &Value, ctx: &Context) -> Option<Vec<u64>> {
    if super::lost_bodies::incomplete(feature).is_some() {
        return None;
    }
    let left = previous_centers(feature, ctx)?;
    let ordinal = feature.get("ordinal")?.as_u64()?;
    let scope = feature.get("product_definition");
    let earlier = ctx.arena("features").iter().filter(|row| {
        row.get("product_definition") == scope
            && row
                .get("ordinal")
                .and_then(Value::as_u64)
                .is_some_and(|other| other < ordinal)
    });
    let held = earlier.filter_map(centers).flatten();
    let gone = held.filter(|(slot, _)| left.iter().all(|(other, _)| other != slot));
    Some(gone.map(|(slot, _)| slot).collect())
}

/// The body centers of the closest earlier feature of the same component that lists any.
fn previous_centers<'a>(feature: &Value, ctx: &'a Context) -> Option<Vec<(u64, &'a str)>> {
    let ordinal = feature.get("ordinal")?.as_u64()?;
    let scope = feature.get("product_definition");
    ctx.arena("features")
        .iter()
        .filter(|row| row.get("product_definition") == scope)
        .filter_map(|row| Some((row.get("ordinal")?.as_u64()?, centers(row)?)))
        .filter(|(earlier, _)| *earlier < ordinal)
        .max_by_key(|(earlier, _)| *earlier)
        .map(|(_, centers)| centers)
}

/// Whether the source records bodies of `feature` as gone: results without faces whose slots
/// its body centers after the feature no longer list. `None` when the records contradict each
/// other, a result without faces whose slot is still listed or cannot be placed. A slot can stay
/// on record as a body without faces after it was emptied, so a result whose body was already
/// empty before the feature says nothing about it.
pub(super) fn gone(feature: &Value, ctx: &Context) -> Option<bool> {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return Some(false);
    };
    let listed = centers(feature);
    let faces = |body: &Value| body.pointer("/topology/faces")?.as_array().map(Vec::len);
    let consumed = recovered_pool::bodies(ctx, id, true);
    let mut any = false;
    for body in recovered_pool::bodies(ctx, id, false) {
        if faces(body) != Some(0) {
            continue;
        }
        let slot = recovered_pool::slot(body)?;
        let before = consumed
            .iter()
            .find(|body| recovered_pool::slot(body) == Some(slot));
        let carried = match before {
            Some(body) => faces(body) == Some(0),
            // Not listed by the closest earlier feature either: there was no body to remove.
            None => previous_centers(feature, ctx)
                .is_some_and(|before| before.iter().all(|(at, _)| *at != slot)),
        };
        if carried {
            continue;
        }
        if listed.as_ref()?.iter().any(|(at, _)| *at == slot) {
            return None;
        }
        any = true;
    }
    Some(any)
}

/// The slot of the body a cut or intersect removed entirely, and what that body was. A result
/// without faces alone may as well be a failed read, so three records have to agree: the
/// feature's body before it has faces, the feature only takes material away, and the body
/// centers the source stores after it list no such slot.
pub(super) fn emptied(feature: &Value, ctx: &Context) -> Option<(u64, Emptied)> {
    let op = super::operation(feature).get("op").and_then(Value::as_str);
    if super::operation_kind(feature) != Some("extrude") || !matches!(op, Some("cut" | "intersect"))
    {
        return None;
    }
    let id = feature.get("id")?.as_str()?;
    let slot: u64 = feature
        .pointer("/source_properties/affected_bodies")?
        .as_str()?
        .trim()
        .parse()
        .ok()?;
    if centers(feature)?.iter().any(|(at, _)| *at == slot) {
        return None;
    }
    let only = |consumed: bool| {
        let mut found = recovered_pool::bodies(ctx, id, consumed)
            .into_iter()
            .filter(|body| recovered_pool::slot(body) == Some(slot));
        found.next().filter(|_| found.next().is_none())
    };
    let faces = |body: &Value| body.pointer("/topology/faces")?.as_array().map(Vec::len);
    if faces(only(false)?)? != 0 {
        return None;
    }
    let before = only(true)?;
    let count = faces(before).filter(|count| *count > 0)?;
    let recorded = recovered_profile::volume(before)?;
    Some((
        slot,
        Emptied {
            volume: recorded.volume,
            bound: recorded.bound,
            faces: u64::try_from(count).ok()?,
            merged: recovered_profile::merged_faces(before),
        },
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::{changed, copied, emptied, gone, handed_name, handed_on, separate, Context};
    use crate::history::recovered_profile::tests::block;

    /// A recorded cube of `size` in `slot` at `state`, consumed or produced by a feature.
    fn body(by: &str, feature: &str, slot: u64, state: u64, size: f64) -> Value {
        let mut body = block(feature, size, size, size);
        if let Some(fields) = body.as_object_mut() {
            fields.remove("produced_by");
            fields.insert(by.to_owned(), json!(feature));
            fields.insert("id".to_owned(), json!(format!("nest-{slot}-{state}-{by}")));
            fields.insert("state".to_owned(), json!({"identifier": state}));
        }
        body["topology"]["body"]["id"] = json!(format!("h#s-{slot}"));
        body
    }

    fn model(target_after: f64, new_slot: bool) -> Value {
        let row = |id: &str, ordinal: u64, affected: &str, centers: &str| {
            json!({"id": id, "ordinal": ordinal, "product_definition": "part",
                "definition": {"kind": "operation", "value": {"kind": "extrude",
                    "value": {"op": "join"}}},
                "source_properties": {"affected_bodies": affected, "body_centers": centers}})
        };
        let (affected, centers) = if new_slot {
            ("1,2", "1:5,5,5;2:40,0,0")
        } else {
            ("1", "1:5,5,5")
        };
        let mut bodies = vec![
            body("consumed_by", "f:join", 1, 7, 10.0),
            // The next feature records the target as the join left it.
            body("consumed_by", "f:next", 1, 8, target_after),
        ];
        if new_slot {
            bodies.push(body("produced_by", "f:join", 2, 8, 2.0));
        }
        json!({"features": [
            row("f:first", 1, "1", "1:5,5,5"),
            row("f:join", 2, affected, centers),
        ], "history_bodies": bodies})
    }

    fn run(model: &Value) -> Result<Option<Vec<u64>>, String> {
        let ctx = Context::testing(model);
        separate(&model["features"][1], &ctx)
    }

    #[test]
    fn a_join_that_leaves_its_target_unchanged_makes_a_body_of_its_own() {
        assert_eq!(run(&model(10.0, true)), Ok(Some(vec![2])));
    }

    #[test]
    fn a_join_that_touches_its_target_stays_a_join() {
        assert_eq!(run(&model(12.0, false)), Ok(None));
    }

    #[test]
    fn a_join_with_a_separate_piece_that_also_changes_its_target_is_refused() {
        assert!(run(&model(12.0, true)).is_err_and(|why| why.contains("separate body")));
    }

    #[test]
    fn the_one_body_a_cut_changed_is_named_by_its_slot() {
        let row = |id: &str, ordinal: u64, centers: &str| {
            json!({"id": id, "ordinal": ordinal, "product_definition": "part",
                "definition": {"kind": "operation", "value": {"kind": "extrude",
                    "value": {"op": "cut"}}},
                "source_properties": {"affected_bodies": "1,2", "body_centers": centers}})
        };
        let model = |after: f64, other: &str| {
            json!({"features": [
                row("f:first", 1, "1:5,5,5;2:40,0,0"),
                row("f:cut", 2, &format!("{other};2:40,0,1")),
            ], "history_bodies": [
                body("consumed_by", "f:cut", 1, 7, 10.0),
                body("consumed_by", "f:cut", 2, 7, 4.0),
                body("produced_by", "f:cut", 2, 8, after),
            ]})
        };
        let run = |model: &Value| {
            let ctx = Context::testing(model);
            changed(&model["features"][1], &ctx)
        };
        assert_eq!(run(&model(3.0, "1:5,5,5")), Some(2));
        // Nothing recorded changed, or another body moved: no single body to read it from.
        assert_eq!(run(&model(4.0, "1:5,5,5")), None);
        assert_eq!(run(&model(3.0, "1:6,5,5")), None);
    }

    #[test]
    fn a_join_whose_target_is_not_recorded_afterwards_is_left_alone() {
        let mut model = model(10.0, true);
        if let Some(bodies) = model["history_bodies"].as_array_mut() {
            bodies.remove(1);
        }
        assert_eq!(run(&model), Ok(None));
    }

    /// A cut of the cube in slot 2, recorded as `op` with `centers` after it, the body before it
    /// and its faceless result present or not.
    fn removal(op: &str, centers: &str, with_before: bool) -> Value {
        let mut bodies = Vec::new();
        if with_before {
            bodies.push(body("consumed_by", "f:cut", 2, 7, 2.0));
        }
        let mut result = body("produced_by", "f:cut", 2, 8, 2.0);
        result["topology"]["faces"] = json!([]);
        bodies.push(result);
        json!({"features": [{"id": "f:cut", "ordinal": 2, "product_definition": "part",
            "definition": {"kind": "operation", "value": {"kind": "extrude",
                "value": {"op": op}}},
            "source_properties": {"affected_bodies": "2", "body_centers": centers}}],
            "history_bodies": bodies})
    }

    fn removed_by(model: &Value) -> Option<(u64, u64)> {
        let ctx = Context::new(model);
        emptied(&model["features"][0], &ctx).map(|(slot, gone)| (slot, gone.faces))
    }

    #[test]
    fn a_cut_that_leaves_nothing_of_a_body_removes_it() {
        assert_eq!(removed_by(&removal("cut", "1:5,5,5", true)), Some((2, 6)));
        assert_eq!(
            removed_by(&removal("intersect", "1:5,5,5", true)),
            Some((2, 6))
        );
    }

    #[test]
    fn a_faceless_result_alone_removes_nothing() {
        // No body before it, a feature that adds material, and a slot still listed after it.
        assert_eq!(removed_by(&removal("cut", "1:5,5,5", false)), None);
        assert_eq!(removed_by(&removal("join", "1:5,5,5", true)), None);
        assert_eq!(removed_by(&removal("cut", "1:5,5,5;2:1,1,1", true)), None);
    }

    #[test]
    fn a_carried_empty_slot_is_neither_a_removal_nor_a_contradiction() {
        let gone_of = |model: &Value| gone(&model["features"][0], &Context::new(model));
        // Empty before the feature and after it, whether or not the slot is still listed.
        for centers in ["1:5,5,5", "1:5,5,5;2:1,1,1"] {
            let mut model = removal("cut", centers, true);
            model["history_bodies"][0]["topology"]["faces"] = json!([]);
            assert_eq!(gone_of(&model), Some(false));
        }
        // No body before it, and the feature before did not list the slot either.
        let mut model = removal("cut", "1:5,5,5", false);
        let earlier = json!({"id": "f:before", "ordinal": 1, "product_definition": "part",
            "source_properties": {"body_centers": "1:5,5,5"}});
        model["features"].as_array_mut().unwrap().push(earlier);
        assert_eq!(gone_of(&model), Some(false));
    }

    #[test]
    fn a_faceless_result_is_a_gone_body_unless_the_slot_is_still_listed() {
        let gone_of = |model: &Value| gone(&model["features"][0], &Context::new(model));
        // Gone without a body before it, and beside other changes.
        assert_eq!(gone_of(&removal("cut", "1:5,5,5", false)), Some(true));
        assert_eq!(gone_of(&removal("join", "1:5,5,5", true)), Some(true));
        assert_eq!(gone_of(&removal("cut", "1:5,5,5;2:1,1,1", true)), None);
    }

    /// The block's rows with their own identities, shifted along x.
    fn shifted(value: &mut Value, by: f64) {
        match value {
            Value::String(text) => {
                if text
                    .rsplit_once('-')
                    .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                {
                    text.push('9');
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| shifted(item, by)),
            Value::Object(fields) => {
                for (key, item) in fields.iter_mut() {
                    if matches!(key.as_str(), "position" | "origin") {
                        if let Some(x) = item.get("x").and_then(Value::as_f64) {
                            item["x"] = json!(x + by);
                        }
                    }
                    shifted(item, by);
                }
            }
            _ => {}
        }
    }

    /// Slot 3 is empty before the join and then holds the cube of slot 1 with a small block
    /// added to it.
    fn copy_model(others: &[u64], center: &str) -> Value {
        let row = |id: &str, ordinal: u64, affected: &str, centers: String| {
            json!({"id": id, "ordinal": ordinal, "product_definition": "part",
                "definition": {"kind": "operation", "value": {"kind": "extrude",
                    "value": {"op": "join"}}},
                "source_properties": {"affected_bodies": affected, "body_centers": centers}})
        };
        let mut before = "1:5,5,5".to_owned();
        let mut bodies = Vec::new();
        for slot in std::iter::once(&1).chain(others) {
            bodies.push(body("produced_by", "f:first", *slot, 7, 10.0));
        }
        for slot in others {
            before.push_str(&format!(";{slot}:5,5,5"));
        }
        let after = format!("{};3:11,5,5", before.replace("1:5,5,5", center));
        let mut added = block("tab", 2.0, 2.0, 2.0);
        shifted(&mut added, 20.0);
        let mut made = body("produced_by", "f:join", 3, 9, 10.0);
        for kind in [
            "faces", "loops", "coedges", "edges", "curves", "vertices", "points", "surfaces",
        ] {
            let rows = added["topology"][kind]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if let Some(into) = made["topology"][kind].as_array_mut() {
                into.extend(rows);
            }
        }
        bodies.push(made);
        json!({"features": [
            row("f:first", 1, "1", before),
            row("f:join", 2, "3", after),
        ], "history_bodies": bodies})
    }

    fn copy_of(model: &Value) -> Option<u64> {
        let ctx = Context::testing(model);
        copied(&model["features"][1], &ctx).map(|found| found.from)
    }

    #[test]
    fn a_grown_copy_of_the_one_unchanged_body_that_fits_is_found() {
        let model = copy_model(&[], "1:5,5,5");
        assert_eq!(copy_of(&model), Some(1));
        // It is a join onto the copy, not a piece of its own.
        let ctx = Context::testing(&model);
        assert_eq!(separate(&model["features"][1], &ctx), Ok(None));
    }

    #[test]
    fn no_copy_is_read_where_two_bodies_fit_or_the_body_moved() {
        assert_eq!(copy_of(&copy_model(&[2], "1:5,5,5")), None);
        assert_eq!(copy_of(&copy_model(&[], "1:6,5,5")), None);
    }

    #[test]
    fn a_join_that_hands_its_body_to_an_emptied_slot_adds_to_that_body() {
        // The join takes in the cube of slot 1 and leaves the grown cube in slot 3.
        let mut model = copy_model(&[], "1:5,5,5");
        model["features"][1]["source_properties"]["affected_bodies"] = json!("1,3");
        model["features"][1]["source_properties"]["body_centers"] = json!("3:11,5,5");
        model["features"][1]["source_properties"]["consumed_bodies"] = json!("1");
        model["history_bodies"][0]["consumed_by"] = json!("f:join");
        let found = |model: &Value| {
            let ctx = Context::testing(model);
            let feature = &model["features"][1];
            assert_eq!(copied(feature, &ctx).map(|found| found.from), None);
            handed_on(feature, &ctx).map(|found| (found.from, found.slot))
        };
        assert_eq!(found(&model), Some((1, 3)));
        let ctx = Context::testing(&model);
        assert_eq!(separate(&model["features"][1], &ctx), Ok(None));
        // The result is the body the join adds to, under another id.
        let id = |at: usize| {
            let id = model["history_bodies"][at].pointer("/topology/body/id");
            id.unwrap().as_str().unwrap().to_owned()
        };
        let mut ctx = Context::testing(&model);
        ctx.named_bodies = vec![(id(0), "Cube".into()), ("other".into(), "Other".into())];
        let name = |targets: &[&str]| {
            let targets: Vec<String> = targets.iter().map(|name| (*name).to_owned()).collect();
            handed_name(&model["features"][1], &ctx, &targets)
        };
        assert_eq!(name(&["Cube"]), Some(id(1)));
        assert_eq!(name(&["Other"]), None);
        assert_eq!(name(&["Cube", "Other"]), None);
        // A slot that held a body before is no emptied one, and one still listed is not gone.
        let mut held = model.clone();
        held["features"][0]["source_properties"]["body_centers"] = json!("1:5,5,5;3:9,5,5");
        assert_eq!(found(&held), None);
        model["features"][1]["source_properties"]["body_centers"] = json!("1:5,5,5;3:11,5,5");
        assert_eq!(found(&model), None);
    }

    #[test]
    fn a_piece_that_holds_none_of_the_other_body_is_no_copy() {
        let mut model = copy_model(&[], "1:5,5,5");
        model["history_bodies"][1] = body("produced_by", "f:join", 3, 9, 2.0);
        assert_eq!(copy_of(&model), None);
    }
}
