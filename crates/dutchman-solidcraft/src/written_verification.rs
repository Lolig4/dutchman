//! Deadline-limited checking of an immutable, already constructed archive.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dutchman_core::{Check, Report, Severity, StepKind};
use serde_json::{json, Value};

use crate::{SolidCraftEvaluator, SolidCraftWriter, Verification};

// One launch checks up to 64 source features, preserving completed batches if a
// later launch reaches a limit. This is the existing rollback batch bound.
const BATCH: usize = crate::verify::checkpoints::LIMIT;
const MAX_FEATURES: usize = 100_000;
// The most runs at once, and the memory to allow each: for every byte of the archive, at least.
const AT_ONCE: usize = 6;
const RUN_BYTES: u64 = 600;
const LEAST_RUN_BYTES: u64 = 512 << 20;

impl SolidCraftWriter {
    pub(crate) fn verify_written(
        &self,
        model: &dutchman_core::Model,
        bytes: &[u8],
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) {
        if crate::parameters_only(model) || crate::empty_assembly(model) {
            return;
        }
        if matches!(self.verification, Verification::Off) {
            return;
        }
        let mut verifier = self.clone();
        verifier.memory_skip = std::sync::Arc::new(std::sync::OnceLock::new());
        if let Some(initial) = self.memory_skip.get() {
            let _ = verifier.memory_skip.set(*initial);
        }
        let available = verifier.selected_evaluator(&verifier.verification);
        if matches!(&available, Err(crate::NoCli::NotFound(_)))
            && verifier.memory_refusal().is_none()
        {
            return;
        }
        let total_features = report.outcome().map_or(0, |outcome| {
            outcome
                .features
                .iter()
                .filter(|feature| !feature.output.ids.is_empty())
                .count()
        });
        let mut features: Vec<Value> = report
            .outcome()
            .into_iter()
            .flat_map(|outcome| &outcome.features)
            .filter(|feature| !feature.output.ids.is_empty())
            .take(MAX_FEATURES)
            .map(|feature| {
                json!({"source_id":feature.source_id,"name":feature.name,
                "output_ids":feature.output.ids,"status":"not_checked"})
            })
            .collect();
        let allowance = self.opening_timeout.unwrap_or(self.timeout);
        let started = dutchman_core::time::Instant::now();
        let _checking = progress.map(|p| {
            p.step(
                StepKind::Checking,
                Some("saved design"),
                Some(allowance),
                Some(crate::work::TRANSPORT_STOP),
            )
        });
        let mut step = "saved design".to_owned();
        let result = (|| -> Result<(), String> {
            if let Some(why) = verifier.memory_refusal() {
                return Err(format!("memory limit: {why}"));
            }
            let cli = available.map_err(|why| limit_reason(why.to_string()))?;
            let mut given = if cli.supports_measured_rollbacks() {
                in_one_run(cli.as_ref(), bytes, &features, allowance, started)
                    .unwrap_or_else(|| at_once(cli.as_ref(), bytes, &features, allowance, started))
            } else {
                Vec::new()
            }
            .into_iter();
            if cli.supports_measured_rollbacks() && !features.is_empty() {
                for chunk in features.chunks_mut(BATCH) {
                    step = format!(
                        "checkpoint batch starting at {}",
                        chunk
                            .first()
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("checkpoint")
                    );
                    if let Some(why) = verifier.memory_refusal() {
                        return Err(format!("memory limit: {why}"));
                    }
                    let script = checkpoints(chunk)?;
                    let results = given
                        .next()
                        .flatten()
                        .unwrap_or_else(|| {
                            let left = remaining(allowance, started)?;
                            cli.run(bytes, &script, left, "saved design checkpoints")
                        })
                        .map_err(limit_reason)?;
                    if results.len() != script.len() {
                        return Err("the evaluator did not return every checkpoint".to_owned());
                    }
                    for (feature, pair) in chunk.iter_mut().zip(results.as_chunks::<2>().0) {
                        for value in pair {
                            accepted(value)?;
                        }
                        if let Some(fields) = feature.as_object_mut() {
                            fields.insert("status".to_owned(), json!("checked"));
                        }
                    }
                }
            }
            if total_features > MAX_FEATURES {
                return Err(format!(
                    "feature work limit reached after {MAX_FEATURES} source features"
                ));
            }
            step = "saved design opening".to_owned();
            if let Some(why) = verifier.memory_refusal() {
                return Err(format!("memory limit: {why}"));
            }
            let result = match given.next().flatten() {
                Some(given) => given.map(|mut results| results.pop().unwrap_or_default()),
                None => cli.measure(
                    bytes,
                    remaining(allowance, started)?,
                    "saved design opening",
                ),
            }
            .map_err(limit_reason)?;
            accepted(&result)?;
            // Hosts without measured rollbacks can confirm the complete replay only.
            for feature in &mut features {
                if let Some(fields) = feature.as_object_mut() {
                    fields.insert("status".to_owned(), json!("checked"));
                }
            }
            Ok(())
        })();
        let incomplete = result.err().map(|why| format!("Incomplete verification at {step}: {why}; the design was written as built; remaining features were not checked"));
        if let Some(why) = &incomplete {
            report.push_coded(
                Severity::Info,
                "verification",
                "verification/incomplete",
                why,
            );
            if let Some(outcome) = report.outcome_mut() {
                outcome.check = match &outcome.check {
                    Check::Partial(previous) => Check::Partial(format!("{previous}; {why}")),
                    Check::Flattened(previous) => Check::Flattened(format!("{previous}; {why}")),
                    Check::Differs(previous) => Check::Differs(format!("{previous}; {why}")),
                    _ => Check::Unverified(why.clone()),
                };
            }
        }
        let checked = features
            .iter()
            .filter(|feature| feature.get("status").and_then(Value::as_str) == Some("checked"))
            .count();
        report.record_verification_checks(
            json!({"subject":"saved design", "kind":"saved_design_replay",
            "status":if incomplete.is_some() {"incomplete"} else {"complete"},
            "step":step,"reason":incomplete,"checked":checked,"not_checked":total_features.saturating_sub(checked),"features":features}),
        );
    }
}

/// The commands that measure the design after each of `features`.
fn checkpoints(features: &[Value]) -> Result<Vec<Value>, String> {
    let mut script = Vec::new();
    for feature in features {
        let id = feature
            .get("output_ids")
            .and_then(Value::as_array)
            .and_then(|ids| ids.last())
            .and_then(Value::as_u64)
            .ok_or_else(|| "the saved feature has no checkpoint id".to_owned())?;
        script.push(json!({"command":"timeline.roll_to","params":{"feature":id}}));
        script.push(json!({"command":"document.inspect","params":{"measure":true}}));
    }
    Ok(script)
}

/// What the evaluator gives for each batch of `features` and, last, for the opening of the
/// design, all from one run: every run works the whole design out before its first answer, which
/// takes far longer than the answers do. `None` where one batch holds all of `features`, where
/// something was refused or is missing, or where two thirds of the time left were not enough:
/// runs of their own then tell which batches hold.
fn in_one_run(
    cli: &dyn SolidCraftEvaluator,
    bytes: &[u8],
    features: &[Value],
    allowance: Duration,
    started: dutchman_core::time::Instant,
) -> Option<Vec<Option<Result<Vec<Value>, String>>>> {
    if features.len() <= BATCH {
        return None;
    }
    let mut script = vec![json!({"command":"document.inspect","params":{"measure":true}})];
    script.extend(checkpoints(features).ok()?);
    let most = remaining(allowance, started).ok()? * 2 / 3;
    let mut results = cli.run(bytes, &script, most, "saved design checkpoints").ok()?;
    if results.len() != script.len() || results.iter().any(|result| accepted(result).is_err()) {
        return None;
    }
    let rolled = results.split_off(1);
    let batches = rolled.chunks(2 * BATCH).map(|batch| Some(Ok(batch.to_vec())));
    // An opening without measures is asked for on its own.
    let measured = results.iter().all(crate::verify::measured_evaluation);
    Some(batches.chain([measured.then_some(Ok(results))]).collect())
}

/// What the evaluator gives for each batch of `features` and, last, for the opening of the
/// design. Each is a run of its own on the same bytes, so as many go at once as the free memory
/// allows. Nothing where that is one, and `None` for each not asked, after one that failed.
fn at_once(
    cli: &dyn SolidCraftEvaluator,
    bytes: &[u8],
    features: &[Value],
    allowance: Duration,
    started: dutchman_core::time::Instant,
) -> Vec<Option<Result<Vec<Value>, String>>> {
    let runs: Vec<Option<&[Value]>> = features.chunks(BATCH).map(Some).chain([None]).collect();
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let each = size.saturating_mul(RUN_BYTES).max(LEAST_RUN_BYTES);
    let workers = dutchman_core::parallel::workers(AT_ONCE, runs.len(), each);
    if workers < 2 {
        return Vec::new();
    }
    let failed = AtomicBool::new(false);
    dutchman_core::parallel::prepare_ordered(&runs, workers, |features| {
        if failed.load(Ordering::Relaxed) {
            return Err(());
        }
        let answer = remaining(allowance, started).and_then(|left| match features {
            Some(features) => {
                cli.run(bytes, &checkpoints(features)?, left, "saved design checkpoints")
            }
            None => cli
                .measure(bytes, left, "saved design opening")
                .map(|result| vec![result]),
        });
        failed.fetch_or(answer.is_err(), Ordering::Relaxed);
        Ok(answer)
    })
}

fn remaining(
    allowance: Duration,
    started: dutchman_core::time::Instant,
) -> Result<Duration, String> {
    allowance
        .checked_sub(started.elapsed())
        .filter(|time| !time.is_zero())
        .ok_or_else(|| "time limit reached".to_owned())
}

fn limit_reason(why: String) -> String {
    let lower = why.to_ascii_lowercase();
    if lower.contains("memory") {
        format!("memory limit: {why}")
    } else if lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("time limit")
    {
        format!("time limit: {why}")
    } else {
        why
    }
}

fn accepted(value: &Value) -> Result<(), String> {
    for key in ["error", "evaluation_failed"] {
        if let Some(why) = value.get(key).filter(|v| !v.is_null()) {
            return Err(format!("the evaluator could not complete the check: {why}"));
        }
    }
    if value.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err("the evaluator refused the checkpoint".to_owned());
    }
    for row in value
        .get("timeline")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if row.get("rolled_back").and_then(Value::as_bool) == Some(true)
            || row.get("suppressed").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        if let Some(error) = row
            .get("error")
            .and_then(Value::as_str)
            .filter(|why| !why.is_empty())
        {
            return Err(format!(
                "feature {} did not replay: {error}",
                row.get("name").and_then(Value::as_str).unwrap_or("unnamed")
            ));
        }
    }
    Ok(())
}
