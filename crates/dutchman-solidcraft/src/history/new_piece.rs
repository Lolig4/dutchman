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
fn centers(row: &Value) -> Option<Vec<(i64, &str)>> {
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

fn state(body: &Value) -> Option<i64> {
    body.pointer("/state/identifier")?.as_i64()
}

/// A recorded body's volume, its error bound and its face count.
fn measure(body: &Value) -> Option<(f64, f64, usize)> {
    let recorded = recovered_profile::volume(body)?;
    Some((
        recorded.volume,
        recorded.bound,
        body.pointer("/topology/faces")?.as_array()?.len(),
    ))
}

/// Whether two recorded measures differ by more than both readings can be wrong by.
fn unlike(old: (f64, f64, usize), new: (f64, f64, usize)) -> bool {
    old.2 != new.2 || (old.0 - new.0).abs() > old.1 + new.1 + 1e-9 * old.0.abs().max(1.0)
}

/// The new slots of a join that leaves every body it could have joined unchanged: `None` for
/// any other feature, and when the records do not show it. An error when the source records a
/// join that both adds a separate body and changes a target, which one extrude cannot write.
pub(super) fn separate(feature: &Value, ctx: &Context) -> Result<Option<Vec<i64>>, String> {
    if super::operation_kind(feature) != Some("extrude")
        || super::operation(feature).get("op").and_then(Value::as_str) != Some("join")
    {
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
                .map(|slot| slot.trim().parse::<i64>().ok())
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
    let had = |slot: i64| before.iter().any(|(at, _)| *at == slot);
    let (targets, new): (Vec<i64>, Vec<i64>) = affected.into_iter().partition(|slot| had(*slot));
    let produced = recovered_pool::bodies(ctx, id, false);
    let consumed = recovered_pool::bodies(ctx, id, true);
    let made = |slot: i64| {
        produced
            .iter()
            .find(|body| recovered_pool::slot(body) == Some(slot))
    };
    if new.is_empty() || new.iter().any(|slot| made(*slot).is_none()) {
        return Ok(None);
    }
    let Some(after) = new.first().and_then(|slot| made(*slot)).and_then(|body| state(body)) else {
        return Ok(None);
    };
    for target in targets {
        let center = |list: &[(i64, &str)]| {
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
        if unlike(old, new_body) {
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
pub(super) fn changed(feature: &Value, ctx: &Context) -> Option<i64> {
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
    let center = |list: &[(i64, &str)], slot: i64| {
        list.iter()
            .find(|(at, _)| *at == slot)
            .map(|(_, center)| (*center).to_owned())
    };
    let produced = recovered_pool::bodies(ctx, id, false);
    let consumed = recovered_pool::bodies(ctx, id, true);
    let of = |bodies: &[&Value], slot: i64| {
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
        let slot: i64 = slot.trim().parse().ok()?;
        // A new or vanished body is another kind of change.
        let (old, new) = (center(&before, slot)?, center(&now, slot)?);
        let differs = match (of(&consumed, slot), of(&produced, slot)) {
            (Some(old), Some(new)) => unlike(old, new),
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

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::{changed, separate, Context};
    use crate::history::recovered_profile::tests::block;

    /// A recorded cube of `size` in `slot` at `state`, consumed or produced by a feature.
    fn body(by: &str, feature: &str, slot: i64, state: i64, size: f64) -> Value {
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

    fn run(model: &Value) -> Result<Option<Vec<i64>>, String> {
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
}
