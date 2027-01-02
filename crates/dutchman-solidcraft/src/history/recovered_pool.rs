//! Recorded bodies of an extrude that works on several bodies, read as one.
//!
//! A cut that runs through several bodies, or splits one into several, has one recorded body
//! per slot it touches in the state after it and in the state before it. The profile search of
//! [`super::recovered_profile`] looks at the faces a feature adds and at those it leaves
//! alone, and it does not care which body a face belongs to. The bodies of one state are
//! therefore joined into one set of rows. Whether the data determine one profile is still
//! decided by that search: one extrude axis, rims that close, and the replay check against
//! the recorded bodies, which keep their own volumes.

use serde_json::{Map, Value};

use super::Context;

/// The most bodies one state of a feature may have for its bodies to be read together.
const BODIES: usize = 16;

/// The row kinds of a recorded body, each a list of rows with an identity.
const ROWS: [&str; 11] = [
    "regions", "shells", "faces", "loops", "coedges", "edges", "vertices", "surfaces", "curves",
    "pcurves", "points",
];

/// The recorded bodies `feature` made, or with `consumed` those it worked on.
pub(super) fn bodies<'a>(ctx: &Context<'a>, feature: &str, consumed: bool) -> Vec<&'a Value> {
    let key = if consumed {
        "consumed_by"
    } else {
        "produced_by"
    };
    ctx.arena("history_bodies")
        .iter()
        .filter(|body| body.get(key).and_then(Value::as_str) == Some(feature))
        .collect()
}

/// The slot of a recorded body in its state: the number its identity ends in.
pub(super) fn slot(body: &Value) -> Option<u64> {
    super::recorded::slot(body.pointer("/topology/body/id")?.as_str()?)
}

/// One body holding the rows of all `bodies`, which must be the bodies of one state.
pub(super) fn merged(bodies: &[&Value], why: &str) -> Result<Value, String> {
    if bodies.len() > BODIES {
        return Err(format!(
            "{why}: the feature has {} recorded bodies in one state, more than {BODIES} that can be read together",
            bodies.len()
        ));
    }
    let mut topology = Map::new();
    let mut rows: Vec<Vec<Value>> = vec![Vec::new(); ROWS.len()];
    let mut first: Option<&Value> = None;
    for body in bodies {
        let one = body.get("topology").ok_or(why.to_owned())?;
        let placed = one.pointer("/body/transform");
        // Every body of the state is placed alike, or no joint reading means anything.
        // One that says it is not moved is placed as one that says nothing.
        if first.is_some_and(|first| {
            let other = first.pointer("/body/transform");
            other != placed
                && !(super::recovered_profile::unmoved(other)
                    && super::recovered_profile::unmoved(placed))
        }) {
            return Err(format!(
                "{why}: the recorded bodies of one state are not placed alike"
            ));
        }
        first.get_or_insert(one);
        for (kind, into) in ROWS.into_iter().zip(rows.iter_mut()) {
            into.extend(
                one.get(kind)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
    }
    topology.insert(
        "body".to_owned(),
        first
            .and_then(|first| first.get("body"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    for (kind, rows) in ROWS.into_iter().zip(rows) {
        topology.insert(kind.to_owned(), Value::Array(rows));
    }
    let mut body = Map::new();
    body.insert("topology".to_owned(), Value::Object(topology));
    Ok(Value::Object(body))
}

/// The body of `slot` in the recorded `state`, as the feature that made that state stores it:
/// its place, volume and face count.
pub(super) fn stored(
    ctx: &Context<'_>,
    state: &Value,
    slot: u64,
) -> Option<crate::verify::StoredBody> {
    let maker = ctx.arena("history_bodies").iter().find_map(|body| {
        (body.pointer("/state/identifier") == Some(state) && self::slot(body) == Some(slot))
            .then(|| body.get("produced_by")?.as_str())
            .flatten()
    })?;
    let row = ctx.row("features", maker)?;
    let mut centers = super::stored_body_centers(row)?;
    super::attach_recorded_result(row, ctx, &mut centers);
    let at = row
        .pointer("/source_properties/body_centers")?
        .as_str()?
        .split(';')
        .filter(|entry| !entry.is_empty())
        .position(|entry| {
            entry
                .rsplit_once(':')
                .is_some_and(|(key, _)| key.trim().parse() == Ok(slot))
        })?;
    centers.get(at).copied()
}

/// The body `id` as the last feature before `feature` that changed it left it.
pub(super) fn last_stored(
    ctx: &Context<'_>,
    feature: &Value,
    id: &str,
) -> Option<crate::verify::StoredBody> {
    let maker = last_maker(ctx, feature, id)?;
    stored(ctx, maker.pointer("/state/identifier")?, slot(maker)?)
}

/// The recorded body `id` of the last feature before `feature` that changed it.
pub(super) fn last_maker<'a>(ctx: &Context<'a>, feature: &Value, id: &str) -> Option<&'a Value> {
    ctx.arena("features")
        .iter()
        .take_while(|row| row.get("id") != feature.get("id"))
        .filter_map(|row| row.get("id")?.as_str())
        .flat_map(|row| bodies(ctx, row, false))
        .filter(|body| body.pointer("/topology/body/id").and_then(Value::as_str) == Some(id))
        .last()
}

/// The volume and face count of the recorded body of the slot `key` that `feature` made, for
/// the stored body of that slot: a state with several bodies pairs them by slot.
pub(super) fn measures(
    ctx: &Context<'_>,
    feature: &str,
    key: &str,
) -> Option<(
    Option<super::recovered_profile::Recorded>,
    Option<u64>,
    Option<u64>,
)> {
    let key: u64 = key.trim().parse().ok()?;
    let mut found = bodies(ctx, feature, false)
        .into_iter()
        .filter(|body| slot(body) == Some(key))
        .filter(|body| body.get(super::recorded::ANOTHER_SLOT).is_none());
    let (body, None) = (found.next()?, found.next()) else {
        return None;
    };
    Some((
        super::recovered_profile::volume(body),
        body.pointer("/topology/faces")
            .and_then(Value::as_array)
            .and_then(|faces| u64::try_from(faces.len()).ok()),
        super::recovered_profile::merged_faces(body),
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_body_at_the_identity_is_placed_as_one_with_no_transform() {
        let body = |transform: Value| json!({"topology": {"body": {"transform": transform}}});
        let identity = json!([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0]
        ]);
        let moved = json!([
            [1.0, 0.0, 0.0, 5.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0]
        ]);
        let (none, unmoved) = (body(Value::Null), body(identity));
        assert!(merged(&[&unmoved, &none], "why").is_ok());
        assert!(merged(&[&none, &unmoved], "why").is_ok());
        assert!(merged(&[&none, &body(moved)], "why").is_err());
    }
}
