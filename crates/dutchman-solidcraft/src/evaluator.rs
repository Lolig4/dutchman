//! Host boundary for evaluating designs. Parsing and proof policy stay in the writer.
use std::time::Duration;

use serde_json::Value;

/// Evaluates isolated SolidCraft design archives without changing the user's open design.
///
/// Results use SolidCraft's existing eval and engine-command JSON schemas, unchanged.
/// `Err` means no answer (for example a timeout); an evaluated refusal is returned as
/// `{"evaluation_failed": "reason"}`, and timeline and body errors remain in the result JSON.
/// Implementations must respect `timeout`, bound output sizes, and isolate concurrent calls.
/// `Duration::MAX` denotes counted construction work with no verification deadline.
/// Finite deadlines are used for report-only verification of the finished archive.
/// `label` identifies the request for diagnostics; it is not a path supplied by the user.
/// Hosts that serialize engine access may use a lock. On wasm calls run serially.
/// Keep the engine version and evaluation options fixed during a conversion: final
/// checks may reuse successful evaluation fields for byte-identical archives.
pub trait SolidCraftEvaluator: std::fmt::Debug + Send + Sync {
    /// Whether ordered timeline rollbacks support `document.inspect` with `measure: true`.
    /// Hosts opt in only when these results describe the bodies at each requested marker.
    fn supports_measured_rollbacks(&self) -> bool {
        false
    }

    /// Open and evaluate the archive, returning the complete eval JSON: bodies with
    /// volume, area and bounding box, and timeline errors and warnings. This combines
    /// inspect.measure with document.inspect, just as CLI eval does.
    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String>;

    /// Body measurements and timeline diagnostics for verification, without requiring
    /// rendering data or other full-evaluation fields. Hosts may provide a cheaper
    /// measured inspection; the default retains the complete evaluation path.
    fn measure(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.evaluate(design, timeout, label)
    }

    /// Open the archive and execute ordered engine commands, returning one raw result
    /// per command, including failures. The writer requests timeline.roll_to,
    /// document.inspect, model.edges and model.faces, plus inspect.measure for closed
    /// circular edge carriers. State persists within this call
    /// only; each call starts from the supplied archive.
    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String>;

    /// [`Self::run`] for commands SolidCraft may refuse: the results up to the first one it
    /// refuses, where the host has them. `Err` where it does not tell a refusal from no answer.
    fn run_to_refusal(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.run(design, commands, timeout, label)
    }
}

/// The native SolidCraft CLI transport, retaining launch retries, deadlines and memory watch.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Debug)]
pub struct CliEvaluator {
    path: std::path::PathBuf,
}

#[cfg(not(target_family = "wasm"))]
impl CliEvaluator {
    /// Use an already selected CLI. Discovery/version checks are owned by the writer.
    pub fn new(path: impl Into<std::path::PathBuf>) -> Self {
        Self { path: path.into() }
    }
    fn cached_version(&self) -> Option<crate::SolidCraftVersion> {
        crate::verify::cached_solidcraft_version(&crate::Verification::With(self.path.clone()))
            .and_then(|line| crate::verify::solidcraft_minor(&line))
            .and_then(|minor| {
                format!("{minor}.0")
                    .parse::<crate::SolidCraftVersion>()
                    .ok()
            })
    }
    /// The results of `commands`, also of those before a refused one where `to_refusal` is set.
    fn script(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
        to_refusal: bool,
    ) -> Result<Vec<Value>, String> {
        let deadline = dutchman_core::time::Instant::now().checked_add(timeout);
        let run = || {
            let dir = crate::verify::scratch_folder(&self.path)
                .map_err(|err| format!("no scratch folder: {err}"))?;
            let extension = crate::verify::evaluator_extension(design);
            let input = dir.path().join(format!("history.{extension}"));
            std::fs::write(&input, design)
                .map_err(|err| format!("cannot stage the design: {err}"))?;
            crate::verify::run_script_until(
                &self.path,
                deadline,
                dir.path(),
                label,
                &input,
                commands,
                to_refusal,
            )
        };
        let ask = || crate::session::answer(&self.path, design, commands, to_refusal, run);
        let Some(answers) = crate::answers::Answers::from_environment(&self.path) else {
            return ask();
        };
        let how = if to_refusal { "run to refusal" } else { "run" };
        let question = format!("{how} {}", Value::from(commands));
        match answers.answer(&question, design, || ask().map(Value::Array))? {
            Value::Array(results) => Ok(results),
            _ => Err("a kept answer is not a list of results".to_owned()),
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl SolidCraftEvaluator for CliEvaluator {
    fn supports_measured_rollbacks(&self) -> bool {
        self.cached_version()
            .is_some_and(|version| version >= crate::SolidCraftVersion::V0_52_0)
    }

    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        let ask = || {
            let dir = crate::verify::scratch_folder(&self.path)
                .map_err(|err| format!("no scratch folder: {err}"))?;
            crate::verify::evaluate_json(&self.path, timeout, dir.path(), label, design)
        };
        match crate::answers::Answers::from_environment(&self.path) {
            Some(answers) => answers.answer("evaluate", design, ask),
            None => ask(),
        }
    }

    fn measure(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        if !self
            .cached_version()
            .is_some_and(|version| version >= crate::SolidCraftVersion::V0_53_0)
        {
            return self.evaluate(design, timeout, label);
        }
        let command = serde_json::json!({"command":"document.inspect","params":{"measure":true}});
        let measured = match self.run(
            design,
            &[command],
            if timeout == Duration::MAX {
                timeout
            } else {
                timeout.min(Duration::from_secs(30))
            },
            label,
        ) {
            Err(why) if transport_stop(&why) => return Err(why),
            result => result.ok(),
        };
        let measured = measured
            .filter(|results| results.len() == 1)
            .and_then(|mut results| results.pop())
            .filter(crate::verify::measured_evaluation);
        if let Some(result) = measured {
            return Ok(result);
        }
        self.evaluate(design, timeout, label)
    }

    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.script(design, commands, timeout, label, false)
    }

    fn run_to_refusal(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.script(design, commands, timeout, label, true)
    }
}

// Keep the existing CLI-focused tests calling the shared proof functions.
#[cfg(all(test, not(target_family = "wasm")))]
impl SolidCraftEvaluator for std::path::Path {
    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        CliEvaluator::new(self).evaluate(design, timeout, label)
    }

    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        CliEvaluator::new(self).run(design, commands, timeout, label)
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
impl SolidCraftEvaluator for std::path::PathBuf {
    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.as_path().evaluate(design, timeout, label)
    }
    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.as_path().run(design, commands, timeout, label)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Debug)]
    struct Host;
    impl SolidCraftEvaluator for Host {
        fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
            Ok(json!({"evaluation_failed": "host refused the design"}))
        }
        fn run(
            &self,
            _: &[u8],
            commands: &[Value],
            _: Duration,
            _: &str,
        ) -> Result<Vec<Value>, String> {
            commands
                .iter()
                .map(|command| {
                    Ok(match command["command"].as_str().unwrap() {
                        "timeline.roll_to" => json!({}),
                        "document.inspect" => json!({"bodies": [{"name": "Cube"}], "timeline": []}),
                        "model.edges" => json!({"body": "Cube", "edges": [{"name": "a|b",
                    "start": [0, 0, 0], "end": [0, 0, 10], "mid": [0, 0, 5], "length": 10, "index": 0}]}),
                        "model.faces" => json!({"faces": [{"name": "a", "area": 100,
                    "plane_normal": [1, 0, 0], "point": [0, 5, 5]}]}),
                        _ => return Err("unknown command".to_owned()),
                    })
                })
                .collect()
        }
    }

    #[test]
    fn unavailable_circle_measurements_keep_existing_edge_and_face_results() {
        let steps =
            crate::verify::replay_edges(&Host, DEFAULT_TIMEOUT, b"design", &[2, 4], true, true)
                .unwrap();
        for step in steps {
            let step = step.unwrap();
            assert_eq!(step.bodies[0].1[0].length, 10.0);
            assert!(step.bodies[0].1[0].circle.is_none());
            assert_eq!(step.faces[0][0].area, 100.0);
        }
    }

    #[test]
    fn circular_carriers_attach_to_the_requested_replay_steps() {
        #[derive(Debug)]
        struct RoundHost;
        impl SolidCraftEvaluator for RoundHost {
            fn evaluate(
                &self,
                design: &[u8],
                timeout: Duration,
                label: &str,
            ) -> Result<Value, String> {
                Host.evaluate(design, timeout, label)
            }
            fn run(
                &self,
                design: &[u8],
                commands: &[Value],
                timeout: Duration,
                label: &str,
            ) -> Result<Vec<Value>, String> {
                commands.iter().map(|command| {
                    if command["command"] == "inspect.measure" {
                        let length = std::f64::consts::TAU * 5.0;
                        Ok(json!({"items": [{"type": "edge", "round": "circle", "center": [0,0,0],
                            "axis": [0,0,1], "radius": 5, "length_mm": length, "circumference": length}]}))
                    } else if command["command"] == "model.edges" {
                        // A whole circle; a straight edge is not measured at all.
                        Ok(json!({"body": "Cube", "edges": [{"name": "a|b", "start": [5, 0, 0],
                            "end": [5, 0, 0], "mid": [-5, 0, 0],
                            "length": std::f64::consts::TAU * 5.0, "index": 0}]}))
                    } else {
                        Host.run(design, std::slice::from_ref(command), timeout, label)?
                            .into_iter().next().ok_or_else(|| "missing reply".to_owned())
                    }
                }).collect()
            }
        }
        let steps = crate::verify::replay_edges(
            &RoundHost,
            DEFAULT_TIMEOUT,
            b"design",
            &[2, 4],
            false,
            true,
        )
        .unwrap();
        for step in steps {
            let step = step.unwrap();
            let carrier = step.bodies[0].1[0].circle.as_ref().unwrap();
            assert_eq!(carrier.center, [0.0; 3]);
            assert_eq!(carrier.axis, [0.0, 0.0, 1.0]);
            assert_eq!(carrier.radius, 5.0);
        }
    }

    #[test]
    fn host_command_results_use_the_shared_edge_and_face_parsers() {
        let host: &dyn SolidCraftEvaluator = &Host;
        let steps =
            crate::verify::replay_edges(host, DEFAULT_TIMEOUT, b"design", &[2, 4], true, false)
                .unwrap();
        assert_eq!(steps.len(), 2);
        for step in steps {
            let step = step.unwrap();
            assert_eq!(step.bodies[0].0, "Cube");
            assert_eq!(step.bodies[0].1[0].length, 10.0);
            assert_eq!(step.faces[0][0].normal, Some([1.0, 0.0, 0.0]));
            assert_eq!(step.faces[0][0].area, 100.0);
        }
        assert!(
            matches!(crate::verify::check_import(host, DEFAULT_TIMEOUT, b"design",
            crate::verify::Expected::default()).0, crate::verify::Shown::Unchecked(why) if why.contains("host refused"))
        );
    }

    use crate::DEFAULT_TIMEOUT;
}

/// One inference candidate's counted work, shared across its evaluator calls.
#[derive(Debug)]
pub(crate) struct Budgeted {
    evaluator: std::sync::Arc<dyn SolidCraftEvaluator>,
    work: crate::work::Budget,
    budget: Duration,
    exhausted: std::sync::OnceLock<String>,
}

impl Budgeted {
    pub(crate) fn new(
        evaluator: std::sync::Arc<dyn SolidCraftEvaluator>,
        budget: Duration,
    ) -> Self {
        Self {
            evaluator,
            work: crate::work::Budget::calls(budget, "inference measurement"),
            budget,
            exhausted: std::sync::OnceLock::new(),
        }
    }

    fn remaining(&self, timeout: Duration) -> Result<Duration, String> {
        self.work.charge().inspect_err(|why| {
            let _ = self.exhausted.set(why.clone());
        })?;
        Ok(timeout.min(self.budget))
    }

    pub(crate) fn refusal(&self) -> Option<String> {
        self.exhausted.get().cloned()
    }
}

impl SolidCraftEvaluator for Budgeted {
    fn supports_measured_rollbacks(&self) -> bool {
        self.evaluator.supports_measured_rollbacks()
    }

    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.evaluator
            .evaluate(design, self.remaining(timeout)?, label)
    }

    fn measure(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.evaluator
            .measure(design, self.remaining(timeout)?, label)
    }

    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.evaluator
            .run(design, commands, self.remaining(timeout)?, label)
    }

    fn run_to_refusal(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.evaluator
            .run_to_refusal(design, commands, self.remaining(timeout)?, label)
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Default)]
    struct Recording(Mutex<Vec<Duration>>, Duration);

    impl SolidCraftEvaluator for Recording {
        fn evaluate(&self, _: &[u8], timeout: Duration, _: &str) -> Result<Value, String> {
            std::thread::sleep(self.1);
            self.0.lock().unwrap().push(timeout);
            Ok(Value::Null)
        }

        fn run(
            &self,
            _: &[u8],
            _: &[Value],
            timeout: Duration,
            _: &str,
        ) -> Result<Vec<Value>, String> {
            std::thread::sleep(self.1);
            self.0.lock().unwrap().push(timeout);
            Ok(Vec::new())
        }
    }

    #[test]
    fn engine_calls_share_counted_work_independent_of_delay() {
        for delay in [Duration::ZERO, Duration::from_millis(2)] {
            for _ in 0..4 {
                let host = Arc::new(Recording(Mutex::default(), delay));
                // 1500 ms / fixed 500 ms call cost = exactly three calls.
                let budget = Duration::from_millis(1500);
                let limited = Budgeted::new(host.clone(), budget);
                limited.evaluate(&[], budget, "original").unwrap();
                limited.measure(&[], budget, "measurements").unwrap();
                limited.run(&[], &[], budget, "distance").unwrap();
                let why = "inference measurement exhausted its work budget of 3 proof steps";
                assert_eq!(
                    limited.evaluate(&[], budget, "one too many"),
                    Err(why.to_owned())
                );
                assert_eq!(limited.refusal().as_deref(), Some(why));
                assert_eq!(*host.0.lock().unwrap(), vec![budget; 3]);
            }
        }
    }
}

/// Whether SolidCraft gave no result. That may be a matter of time or memory, and is asked for
/// again.
pub(crate) fn failed(value: &Value) -> bool {
    value.get("ok") == Some(&Value::Bool(false))
        || ["error", "evaluation_failed"]
            .iter()
            .any(|key| value.get(key).is_some_and(|why| !why.is_null()))
}

/// The successful answers for the archives one part's history was measured with: mapping it
/// again, and checking it step by step, replays many of the same bytes. Bound to one evaluator
/// instance, and so to its binary, version and options; the archive states the target version.
#[derive(Debug)]
pub(crate) struct Remembering {
    evaluator: std::sync::Arc<dyn SolidCraftEvaluator>,
    answers: std::sync::Mutex<std::collections::BTreeMap<[u8; 32], Vec<Value>>>,
}

impl Remembering {
    /// The most answers kept; further ones are given without being kept.
    const LIMIT: usize = 512;

    pub(crate) fn new(evaluator: std::sync::Arc<dyn SolidCraftEvaluator>) -> Self {
        Self {
            evaluator,
            answers: Default::default(),
        }
    }

    fn answer(
        &self,
        kind: &str,
        design: &[u8],
        commands: &[Value],
        ask: impl FnOnce() -> Result<Vec<Value>, String>,
    ) -> Result<Vec<Value>, String> {
        use sha2::{Digest, Sha256};
        let commands = Value::from(commands).to_string();
        let key: [u8; 32] = Sha256::new()
            .chain_update(Sha256::digest(kind))
            .chain_update(Sha256::digest(commands))
            .chain_update(design)
            .finalize()
            .into();
        if let Some(known) = self
            .answers
            .lock()
            .ok()
            .and_then(|known| known.get(&key).cloned())
        {
            return Ok(known);
        }
        let found = ask()?;
        if let Ok(mut known) = self.answers.lock() {
            if known.len() < Self::LIMIT && !found.iter().any(failed) {
                known.insert(key, found.clone());
            }
        }
        Ok(found)
    }
}

impl SolidCraftEvaluator for Remembering {
    fn supports_measured_rollbacks(&self) -> bool {
        self.evaluator.supports_measured_rollbacks()
    }

    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        let ask = || Ok(vec![self.evaluator.evaluate(design, timeout, label)?]);
        let mut found = self.answer("evaluate", design, &[], ask)?;
        found
            .pop()
            .ok_or_else(|| "no evaluation was returned".to_owned())
    }

    fn measure(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        let ask = || Ok(vec![self.evaluator.measure(design, timeout, label)?]);
        let mut found = self.answer("measure", design, &[], ask)?;
        found
            .pop()
            .ok_or_else(|| "no evaluation was returned".to_owned())
    }

    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        // Each call starts from the archive, so the same commands give the same answers.
        self.answer("run", design, commands, || {
            self.evaluator.run(design, commands, timeout, label)
        })
    }
}

/// One successful plain evaluation, scoped to the final checks of one conversion.
/// Binding the entry to this evaluator instance fixes the binary/version/options;
/// labels and timeout budgets affect diagnostics and waiting, not evaluated geometry.
#[derive(Debug)]
pub(crate) struct Reusing {
    evaluator: std::sync::Arc<dyn SolidCraftEvaluator>,
    last: std::sync::Mutex<Option<([u8; 32], Value)>>,
}

impl Reusing {
    pub(crate) fn new(evaluator: std::sync::Arc<dyn SolidCraftEvaluator>) -> Self {
        Self {
            evaluator,
            last: std::sync::Mutex::new(None),
        }
    }
    fn answer(
        &self,
        design: &[u8],
        timeout: Duration,
        label: &str,
        measured: bool,
    ) -> Result<Value, String> {
        use sha2::{Digest, Sha256};
        let hash: [u8; 32] = Sha256::digest(design).into();
        if let Ok(mut last) = self.last.lock() {
            if let Some((previous, result)) = last.as_ref() {
                if previous == &hash {
                    return Ok(result.clone());
                }
            }
            // Do not keep stale success across a failed evaluation of different bytes.
            *last = None;
        }
        let result = if measured {
            self.evaluator.measure(design, timeout, label)
        } else {
            self.evaluator.evaluate(design, timeout, label)
        }?;
        let failed_feature = result
            .get("timeline")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|row| {
                row.get("error")
                    .and_then(Value::as_str)
                    .is_some_and(|why| !why.is_empty())
            });
        if result.get("evaluation_failed").is_none()
            && !failed_feature
            && crate::verify::reusable_evaluation(&result)
        {
            if let Ok(mut last) = self.last.lock() {
                // Only the body measurements and timeline diagnostics are shared.
                // Each consumer still derives its own check result and report lines.
                let fields = serde_json::json!({
                    "bodies": result.get("bodies"),
                    "timeline": result.get("timeline"),
                });
                *last = Some((hash, fields));
            }
        }
        Ok(result)
    }
}

impl SolidCraftEvaluator for Reusing {
    fn supports_measured_rollbacks(&self) -> bool {
        self.evaluator.supports_measured_rollbacks()
    }

    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.answer(design, timeout, label, false)
    }

    fn measure(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.answer(design, timeout, label, true)
    }

    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        // Engine scripts change state and are never interchangeable with evaluation.
        self.evaluator.run(design, commands, timeout, label)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod reuse_tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[derive(Debug)]
    struct Recording {
        calls: Mutex<Vec<String>>,
        answer: Mutex<Result<Value, String>>,
    }
    impl SolidCraftEvaluator for Recording {
        fn evaluate(&self, _: &[u8], _: Duration, label: &str) -> Result<Value, String> {
            self.calls.lock().unwrap().push(label.to_owned());
            self.answer.lock().unwrap().clone()
        }
        fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
            self.calls.lock().unwrap().push("run".to_owned());
            Ok(vec![])
        }
    }
    fn host(answer: Result<Value, String>) -> Arc<Recording> {
        Arc::new(Recording {
            calls: Mutex::default(),
            answer: Mutex::new(answer),
        })
    }

    #[test]
    fn a_part_asks_for_the_same_archive_and_commands_once() {
        let host = host(Ok(json!({"bodies":[]})));
        let memory = Remembering::new(host.clone());
        let limit = Duration::from_secs(1);
        let commands = [json!({"command":"document.inspect"})];
        for _ in 0..2 {
            memory.evaluate(b"one", limit, "a").unwrap();
            memory.run(b"one", &commands, limit, "b").unwrap();
        }
        assert_eq!(host.calls.lock().unwrap().len(), 2);
        // Another archive or other commands are asked for; a refusal is not kept.
        memory.evaluate(b"two", limit, "a").unwrap();
        memory.run(b"one", &[], limit, "b").unwrap();
        assert_eq!(host.calls.lock().unwrap().len(), 4);
        *host.answer.lock().unwrap() = Err("busy".to_owned());
        assert!(memory.evaluate(b"three", limit, "a").is_err());
        // Nor is an answer that says the evaluation failed.
        *host.answer.lock().unwrap() = Ok(json!({"evaluation_failed": "timed out"}));
        assert!(memory.evaluate(b"three", limit, "a").is_ok());
        *host.answer.lock().unwrap() = Ok(json!({"bodies": []}));
        let found = memory.evaluate(b"three", limit, "a").unwrap();
        assert_eq!(found, json!({"bodies": []}));
    }

    #[test]
    fn hashes_exact_archive_bytes_and_retains_all_measurements_and_warnings() {
        let answer = json!({"bodies":[{"volume_mm3":2.0,"area_mm2":3.0,"bbox":{"min":[0,0,0],"max":[1,1,2]}}],"timeline":[{"name":"Body","warning":"Synthetic warning"}]});
        let host = host(Ok(answer.clone()));
        let reuse = Reusing::new(host.clone());
        assert_eq!(
            reuse
                .evaluate(b"archive A", Duration::from_secs(1), "opening")
                .unwrap(),
            answer
        );
        assert_eq!(
            reuse
                .evaluate(b"archive A", Duration::from_secs(900), "import")
                .unwrap(),
            answer
        );
        assert_eq!(host.calls.lock().unwrap().len(), 1);
        reuse
            .evaluate(b"archive B", Duration::from_secs(1), "opening")
            .unwrap();
        assert_eq!(host.calls.lock().unwrap().len(), 2);
        reuse
            .evaluate(b"archive A", Duration::from_secs(1), "opening")
            .unwrap();
        assert_eq!(host.calls.lock().unwrap().len(), 3);
    }

    #[test]
    fn refusals_and_transport_errors_are_never_reused() {
        for answer in [
            Err("timed out".to_owned()),
            Ok(json!({"timeline": []})),
            Ok(json!({"bodies": [{"volume_mm3": "not a measurement"}], "timeline": []})),
            Ok(json!({"evaluation_failed":"Synthetic refusal"})),
            Ok(json!({"bodies":[],"timeline":[{"name":"Edit","error":"Synthetic failure"}]})),
            Ok(json!({"bodies":[],"timeline":[{"error":"Unnamed failure"}]})),
        ] {
            let host = host(answer);
            let reuse = Reusing::new(host.clone());
            for _ in 0..2 {
                let _ = reuse.evaluate(b"same bytes", Duration::from_secs(1), "opening");
            }
            assert_eq!(host.calls.lock().unwrap().len(), 2);
        }
    }

    #[test]
    fn evaluator_instances_and_conversion_scopes_do_not_share_answers_or_scripts() {
        let first = host(Ok(json!({"bodies":[],"timeline":[]})));
        let second = host(Ok(json!({"bodies":[{"volume_mm3":2}],"timeline":[]})));
        let one = Reusing::new(first.clone());
        let two = Reusing::new(second.clone());
        let timeout = Duration::from_secs(1);
        assert_ne!(
            one.evaluate(b"same", timeout, "opening").unwrap(),
            two.evaluate(b"same", timeout, "opening").unwrap()
        );
        let next_conversion = Reusing::new(first.clone());
        next_conversion
            .evaluate(b"same", timeout, "opening")
            .unwrap();
        assert_eq!(first.calls.lock().unwrap().len(), 2);
        for _ in 0..2 {
            one.run(
                b"same",
                &[json!({"command":"document.inspect"})],
                timeout,
                "script",
            )
            .unwrap();
        }
        assert_eq!(first.calls.lock().unwrap().len(), 4);
        assert_eq!(second.calls.lock().unwrap().len(), 1);
    }
}

/// Whether `why` says that no answer came for want of time or memory, not that there is none.
pub(crate) fn transport_stop(why: &str) -> bool {
    let text = why.to_ascii_lowercase();
    text.contains("timed out")
        || text.contains("timeout")
        || text.contains("time limit")
        || text.contains("time allowed")
        || text.contains("low on memory")
}

/// Geometry decisions are counted construction work, not deadline-limited verification.
/// Finishing these requests is necessary to choose the same profiles and repairs on
/// every machine. The separate saved-archive check owns time and memory limits.
#[derive(Debug)]
pub(crate) struct Proof {
    pub(crate) evaluator: std::sync::Arc<dyn SolidCraftEvaluator>,
    pub(crate) failed: std::sync::Arc<std::sync::OnceLock<String>>,
}
impl Proof {
    fn checked<T>(
        &self,
        label: &str,
        run: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        if let Some(why) = self.failed.get() {
            return Err(why.clone());
        }
        let result = crate::verify::construction(run);
        if let Err(why) = &result {
            if transport_stop(why) || why.contains("signal: 9") {
                let _ = self.failed.set(format!(
                    "Geometry construction proof stopped at {label}: {why}"
                ));
            }
        }
        result
    }
}
impl SolidCraftEvaluator for Proof {
    fn supports_measured_rollbacks(&self) -> bool {
        self.evaluator.supports_measured_rollbacks()
    }
    fn evaluate(&self, design: &[u8], _: Duration, label: &str) -> Result<Value, String> {
        self.checked(label, || {
            self.evaluator.evaluate(design, Duration::MAX, label)
        })
    }
    fn measure(&self, design: &[u8], _: Duration, label: &str) -> Result<Value, String> {
        self.checked(label, || {
            self.evaluator.measure(design, Duration::MAX, label)
        })
    }
    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        _: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.checked(label, || {
            self.evaluator.run(design, commands, Duration::MAX, label)
        })
    }
    fn run_to_refusal(
        &self,
        design: &[u8],
        commands: &[Value],
        _: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.checked(label, || {
            self.evaluator
                .run_to_refusal(design, commands, Duration::MAX, label)
        })
    }
}

/// Counts actual evaluator calls when a proof borrows its host.
#[derive(Debug)]
pub(crate) struct Counted<'a, E: ?Sized> {
    pub(crate) evaluator: &'a E,
    pub(crate) work: &'a crate::work::Budget,
}
impl<E: SolidCraftEvaluator + ?Sized> SolidCraftEvaluator for Counted<'_, E> {
    fn supports_measured_rollbacks(&self) -> bool {
        self.evaluator.supports_measured_rollbacks()
    }
    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.work.charge()?;
        self.evaluator.evaluate(design, timeout, label)
    }
    fn measure(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.work.charge()?;
        self.evaluator.measure(design, timeout, label)
    }
    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.work.charge()?;
        self.evaluator.run(design, commands, timeout, label)
    }
}
