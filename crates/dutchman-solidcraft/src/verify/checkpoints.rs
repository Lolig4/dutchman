//! Measured checkpoint rollbacks share one evaluator launch. An incomplete answer asks
//! the caller to use its existing isolated prefix evaluations instead.
use super::*;

pub(crate) const LIMIT: usize = 64;

pub(crate) fn replay(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    design: &[u8],
    ids: &[u64],
) -> Option<std::collections::BTreeMap<u64, Vec<Placed>>> {
    if !cli.supports_measured_rollbacks() || !(2..=LIMIT).contains(&ids.len()) || timeout.is_zero()
    {
        return None;
    }
    let steps = named(cli, timeout, design, ids);
    if steps.len() != ids.len() {
        return None;
    }
    let mut checkpoints = std::collections::BTreeMap::new();
    for (id, bodies) in steps {
        let bodies = bodies
            .into_iter()
            .map(|(_, body)| {
                Some(Placed {
                    lengths: box_lengths(body.bounds),
                    center: Some(body.center?),
                    size: Some(body.size?),
                    volume: None,
                    faces: None,
                    kernel_faces: None,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        checkpoints.insert(id, bodies);
    }
    Some(checkpoints)
}

/// The replay's bodies after each of `ids`, with the boxes, face counts and volumes a stored
/// state is compared by. A step SolidCraft can't roll to or measure is left out and costs the
/// others nothing. `None` when the launch gives no usable answer at all.
pub(crate) fn states(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    design: &[u8],
    ids: &[u64],
) -> Option<std::collections::BTreeMap<u64, Vec<states::Replayed>>> {
    if !cli.supports_measured_rollbacks() || !(1..=LIMIT).contains(&ids.len()) || timeout.is_zero()
    {
        return None;
    }
    let commands: Vec<Value> = ids
        .iter()
        .flat_map(|id| {
            [
                serde_json::json!({"command":"timeline.roll_to", "params":{"feature":id}}),
                serde_json::json!({"command":"document.inspect", "params":{"measure":true}}),
            ]
        })
        .collect();
    let results = cli.run(design, &commands, timeout, "checkpoints").ok()?;
    if results.len() != commands.len() {
        return None;
    }
    let failed = |result: &Value| {
        !result.is_object()
            || result.get("error").is_some_and(|error| !error.is_null())
            || result.get("ok") == Some(&Value::Bool(false))
            || result.get("evaluation_failed").is_some()
    };
    let mut found = std::collections::BTreeMap::new();
    for (id, pair) in ids.iter().zip(results.as_chunks::<2>().0) {
        let [rolled, measured] = pair;
        // After a failed roll the measurement is of some other step.
        if failed(rolled) || failed(measured) {
            continue;
        }
        if let Some(bodies) = parse(measured).ok().and_then(|eval| states::read(&eval)) {
            found.insert(*id, bodies);
        }
    }
    Some(found)
}

/// The bodies after each of the features `ids`, with their names, up to the first feature at
/// which the design did not rebuild or could not be measured.
pub(crate) fn named(
    cli: &(impl SolidCraftEvaluator + ?Sized),
    timeout: Duration,
    design: &[u8],
    ids: &[u64],
) -> crate::history::as_written::Steps {
    let mut steps = crate::history::as_written::Steps::new();
    for ids in ids.chunks(LIMIT) {
        let commands: Vec<Value> = ids
            .iter()
            .flat_map(|id| {
                [
                    serde_json::json!({"command":"timeline.roll_to", "params":{"feature":id}}),
                    serde_json::json!({"command":"document.inspect", "params":{"measure":true}}),
                ]
            })
            .collect();
        let Some(results) = cli
            .run(design, &commands, timeout, "checkpoints")
            .ok()
            .filter(|results| results.len() == commands.len())
        else {
            return steps;
        };
        for (id, pair) in ids.iter().zip(results.as_chunks::<2>().0) {
            let Some(bodies) = checkpoint(pair) else {
                return steps;
            };
            steps.insert(*id, bodies);
        }
    }
    steps
}

/// The bodies of one rollback and its measurement; `None` when either failed.
fn checkpoint([rolled, measured]: &[Value; 2]) -> Option<Vec<(String, Placed)>> {
    if !rolled.is_object()
        || rolled.get("error").is_some_and(|error| !error.is_null())
        || rolled.get("ok") == Some(&Value::Bool(false))
        || measured.get("evaluation_failed").is_some()
        || measured.get("error").is_some_and(|error| !error.is_null())
    {
        return None;
    }
    if measured
        .get("bodies")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|body| {
            body.get("error")
                .and_then(Value::as_str)
                .is_some_and(|why| !why.is_empty())
        })
    {
        return None;
    }
    let eval = parse(measured).ok()?;
    if timeline_outcome(&eval).is_some() {
        return None;
    }
    let (placed, names) = placed_bodies(&eval);
    let names = names.unwrap_or_else(|| vec![String::new(); placed.len()]);
    Some(names.into_iter().zip(placed).collect())
}
