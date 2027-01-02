//! Synthetic checkpoint states over the public generated-cube fixture. The evaluator
//! returns the same measurements through isolated prefixes and measured rollbacks.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use serde_json::json;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug)]
enum Fault {
    None,
    Difference,
    MissingBox,
    RefusedBatch,
    MissingResult,
    RollError,
    TimelineError,
    BodyError,
    PersistentBodyError,
    Timeout,
}

#[derive(Debug)]
struct Host {
    batch: bool,
    fault: Fault,
    calls: Mutex<(usize, usize)>,
}

impl Host {
    fn measured(&self, id: u64) -> Value {
        let z = if id == 4 && matches!(self.fault, Fault::Difference) {
            12.0
        } else {
            5.0
        };
        let mut body = json!({"volume_mm3":1000.0,"center_of_mass":[5,5,z],"bbox":{"min":[0,0,z-5.0],"max":[10,10,z+5.0]}});
        if id == 3 && matches!(self.fault, Fault::MissingBox) {
            body.as_object_mut().unwrap().remove("bbox");
        }
        let mut bodies = vec![body];
        if (id == 2 && matches!(self.fault, Fault::BodyError))
            || matches!(self.fault, Fault::PersistentBodyError)
        {
            bodies.push(json!({"name":"Stored shell","error":"nonpositive mass or volume"}));
        }
        json!({"bodies":bodies,"timeline":[]})
    }
}

impl SolidCraftEvaluator for Host {
    fn supports_measured_rollbacks(&self) -> bool {
        self.batch
    }
    fn evaluate(&self, design: &[u8], timeout: Duration, _: &str) -> Result<Value, String> {
        assert!(!timeout.is_zero());
        self.calls.lock().unwrap().0 += 1;
        if matches!(self.fault, Fault::Timeout) {
            std::thread::sleep(timeout);
            return Err("Synthetic timeout".into());
        }
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(design)).unwrap();
        let doc: Value =
            serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
        let id = doc["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["type"] == "extrude" || f["name"] == "Stored base")
            .filter_map(|f| f["id"].as_u64())
            .next_back()
            .unwrap();
        Ok(self.measured(id))
    }
    fn run(
        &self,
        _: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        assert!(self.batch);
        assert_eq!(label, "checkpoints");
        assert!(!timeout.is_zero());
        self.calls.lock().unwrap().1 += 1;
        if matches!(self.fault, Fault::RefusedBatch | Fault::Timeout) {
            return Err("Synthetic unsupported host".into());
        }
        let mut results = Vec::new();
        let mut ids = Vec::new();
        for pair in commands.as_chunks::<2>().0 {
            assert_eq!(pair[0]["command"], "timeline.roll_to");
            assert_eq!(
                pair[1],
                json!({"command":"document.inspect","params":{"measure":true}})
            );
            let id = pair[0]["params"]["feature"].as_u64().unwrap();
            ids.push(id);
            results.push(if matches!(self.fault, Fault::RollError) {
                json!({"error":"Synthetic rollback refusal"})
            } else {
                json!({"marker":id})
            });
            let mut measured = self.measured(id);
            if matches!(self.fault, Fault::TimelineError) {
                measured["timeline"] =
                    json!([{"name":"Synthetic feature","error":"Synthetic refusal"}]);
            }
            results.push(measured);
        }
        // The import helper at 1 is not a source checkpoint, and 3 is left out where it
        // records a volume.
        assert!(ids == [2, 3, 4] || ids == [2, 4]);
        if matches!(self.fault, Fault::MissingResult) {
            results.pop();
        }
        Ok(results)
    }
}

fn fixture() -> (Model, String, history::History) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
    let model = dutchman_core::read(
        dutchman_core::Format::FusionArchive,
        &path,
        &mut Report::default(),
    )
    .unwrap();
    let step = step::restate(&model, &mut Report::default()).unwrap();
    let mut history = history::History {
        next_id: 5,
        ..Default::default()
    };
    for id in 1..=4 {
        history
            .features
            .push(json!({"id":id,"type":"extrude","name":format!("Synthetic edit {id}")}));
        history
            .sources
            .insert(id, if id <= 2 { 0 } else { id as usize - 2 });
        if id != 1 {
            history.stored_bodies.insert(
                id,
                vec![verify::StoredBody {
                    lengths: None,
                    center: [5.0; 3],
                    exact: true,
                    volume: None,
                    volume_bound: 0.0,
                    faces: None,
                    merged: None,
                    complete: false,
                }],
            );
        }
    }
    (model, step, history)
}

#[test]
fn checkpoint_batches_preserve_fixture_stops_and_skip_helper_states() {
    let (model, step, history) = fixture();
    let writer = SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
    for fault in [
        Fault::None,
        Fault::Difference,
        Fault::MissingBox,
        Fault::RefusedBatch,
        Fault::MissingResult,
        Fault::RollError,
        Fault::TimelineError,
    ] {
        let mut outcomes = Vec::new();
        for batch in [false, true] {
            let host = Host {
                batch,
                fault,
                calls: Mutex::new((0, 0)),
            };
            outcomes.push(writer.checkpoint_stop(
                &model,
                &history,
                &step,
                &host,
                Duration::from_secs(120),
                &mut Report::default(),
            ));
            let (evals, runs) = *host.calls.lock().unwrap();
            if batch && matches!(fault, Fault::None | Fault::Difference) {
                assert_eq!((evals, runs), (0, 1));
            } else if batch {
                assert_eq!(runs, 1);
                assert!(evals > 0);
            } else {
                assert_eq!(runs, 0);
            }
        }
        assert_eq!(outcomes[0], outcomes[1], "{fault:?}");
        match fault {
            Fault::None => assert_eq!(outcomes[0], Some(None)),
            Fault::Difference => assert_eq!(outcomes[0].as_ref().unwrap().as_ref().unwrap().0, 2),
            Fault::MissingBox => assert_unverified(&outcomes[0], 1),
            _ => {}
        }
    }
}

#[test]
fn a_recorded_volume_is_not_passed_by_a_batch_that_measures_only_boxes() {
    let (model, step, mut history) = fixture();
    for body in history.stored_bodies.get_mut(&3).unwrap() {
        body.volume = Some(900.0);
    }
    for batch in [false, true] {
        let host = Host {
            batch,
            fault: Fault::None,
            calls: Mutex::new((0, 0)),
        };
        let stop = SolidCraftWriter::default()
            .target_version(Some(SolidCraftVersion::default()))
            .checkpoint_stop(
                &model,
                &history,
                &step,
                &host,
                Duration::from_secs(120),
                &mut Report::default(),
            );
        // The batch may still take the checkpoints that record only centers.
        assert_eq!(stop.unwrap().unwrap().0, 1, "batch {batch}");
    }
}

#[test]
fn checkpoint_batches_do_not_jump_over_missing_source_measurements() {
    let (model, step, mut history) = fixture();
    history.stored_bodies.remove(&3);
    let host = Host {
        batch: true,
        fault: Fault::None,
        calls: Mutex::new((0, 0)),
    };
    assert_unverified(
        &SolidCraftWriter::default()
            .target_version(Some(SolidCraftVersion::default()))
            .checkpoint_stop(
                &model,
                &history,
                &step,
                &host,
                Duration::from_secs(120),
                &mut Report::default(),
            ),
        1,
    );
    assert_eq!(*host.calls.lock().unwrap(), (1, 0));
}

#[cfg(all(unix, not(target_family = "wasm")))]
#[test]
fn checkpoint_cli_capability_uses_the_discovered_version_line() {
    use std::os::unix::fs::PermissionsExt;
    for (version, supported) in [("0.18.2", false), ("0.52.0", true), ("0.53.0", true)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("solidcraft-cli");
        std::fs::write(
            &path,
            format!("#!/bin/sh\nprintf 'solidcraft-cli {version}\\n'\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let cli = CliEvaluator::new(&path);
        assert!(!cli.supports_measured_rollbacks()); // No discovery is performed here.
        assert_eq!(
            verify::solidcraft_version(&Verification::With(path)),
            Some(format!("solidcraft-cli {version}"))
        );
        assert_eq!(cli.supports_measured_rollbacks(), supported);
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
fn measurement_cli(version: &str, measured: &Value) -> (tempfile::TempDir, CliEvaluator, Value) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("solidcraft-cli");
    let full = json!({"bodies":[{"name":"Synthetic cube","volume_mm3":1000.0,
        "area_mm2":600.0,"bbox":{"min":[0,0,0],"max":[10,10,10]}}],
        "timeline":[],"full_eval":true});
    let program = r#"#!/bin/sh
kind=$1
if [ "$kind" = --version ]; then printf 'solidcraft-cli @VERSION@\n'; exit 0; fi
if [ "$kind" = run ]; then
    case "$(cat "$2")" in
        *'"command":"document.inspect"'*'"measure":true'*) ;;
        *) exit 78 ;;
    esac
fi
while [ "$#" -gt 0 ]; do
    if [ "$1" = --json-out ]; then shift; out=$1; break; fi
    shift
done
if [ "$kind" = run ]; then printf '%s\n' '[@MEASURED@]' > "$out";
elif [ "$kind" = eval ]; then printf '%s\n' '@FULL@' > "$out";
else exit 79; fi
"#
    .replace("@VERSION@", version)
    .replace("@MEASURED@", &measured.to_string())
    .replace("@FULL@", &full.to_string());
    std::fs::write(&path, program).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    verify::solidcraft_version(&Verification::With(path.clone())).unwrap();
    (dir, CliEvaluator::new(path), full)
}

#[cfg(all(unix, not(target_family = "wasm")))]
#[test]
fn checkpoint_measurements_keep_full_evaluation_api_and_older_cli_checks() {
    let measured = json!({"bodies":[{"name":"Synthetic cube","volume_mm3":1000.0,
        "area_mm2":600.0,"bbox":{"min":[0,0,0],"max":[10,10,10]}}],"timeline":[]});
    for version in ["0.18.2", "0.52.0", "0.53.0"] {
        let (_dir, cli, full) = measurement_cli(version, &measured);
        assert_eq!(
            cli.evaluate(b"synthetic", Duration::from_secs(5), "original")
                .unwrap(),
            full
        );
        assert_eq!(
            cli.measure(b"synthetic", Duration::from_secs(5), "original")
                .unwrap(),
            if version == "0.53.0" {
                measured.clone()
            } else {
                full
            }
        );
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
#[test]
fn checkpoint_measurements_fall_back_for_incomplete_answers_and_body_free_designs() {
    let complete = json!({"bodies":[{"name":"Synthetic cube","volume_mm3":1000.0,
        "area_mm2":600.0,"bbox":{"min":[0,0,0],"max":[10,10,10]}}],"timeline":[]});
    let mut no_area = complete.clone();
    no_area["bodies"][0]
        .as_object_mut()
        .unwrap()
        .remove("area_mm2");
    let mut no_box = complete.clone();
    no_box["bodies"][0].as_object_mut().unwrap().remove("bbox");
    for measured in [
        no_area,
        no_box,
        json!({"bodies":[],"timeline":[]}),
        json!({"bodies":[],"timeline":[{"error":{"message":"Synthetic unknown error shape"}}]}),
    ] {
        let (_dir, cli, full) = measurement_cli("0.53.0", &measured);
        assert_eq!(
            cli.measure(b"synthetic", Duration::from_secs(5), "original")
                .unwrap(),
            full
        );
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
#[test]
fn checkpoint_measurements_preserve_named_timeline_refusals() {
    let measured = json!({"bodies":[],"timeline":[{"name":"Synthetic refused feature","error":"Synthetic refusal"}]});
    let (_dir, cli, _) = measurement_cli("0.53.0", &measured);
    assert_eq!(
        cli.measure(b"synthetic", Duration::from_secs(5), "prefix")
            .unwrap(),
        measured
    );
}

#[test]
fn checkpoint_measurement_reuse_forwards_the_verification_request() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[derive(Debug, Default)]
    struct Measured(AtomicUsize);
    impl SolidCraftEvaluator for Measured {
        fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
            Err("Synthetic full evaluation was not requested".into())
        }
        fn measure(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(
                json!({"bodies":[{"name":"Synthetic cube","volume_mm3":1000.0,
                "area_mm2":600.0,"bbox":{"min":[0,0,0],"max":[10,10,10]}}],"timeline":[]}),
            )
        }
        fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
            Err("Synthetic commands were not requested".into())
        }
    }
    let host = std::sync::Arc::new(Measured::default());
    let reuse = evaluator::Reusing::new(host.clone());
    let first = reuse
        .measure(b"same synthetic design", Duration::from_secs(1), "import")
        .unwrap();
    assert_eq!(
        reuse
            .measure(b"same synthetic design", Duration::from_secs(1), "opening")
            .unwrap(),
        first
    );
    assert_eq!(host.0.load(Ordering::SeqCst), 1);
}

#[test]
fn source_import_body_error_keeps_checkpoint_but_rebuilt_body_error_stops_it() {
    let (model, step, mut history) = fixture();
    history
        .stored_bodies
        .get_mut(&2)
        .unwrap()
        .push(verify::StoredBody {
            lengths: None,
            center: [25.0; 3],
            exact: true,
            volume: None,
            volume_bound: 0.0,
            faces: None,
            merged: None,
            complete: false,
        });
    let host = Host {
        batch: false,
        fault: Fault::BodyError,
        calls: Mutex::default(),
    };
    let writer = SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
    let mut report = Report::default();
    // A body created by a replayed feature still stops the checkpoint.
    assert_unverified(
        &writer.checkpoint_stop(
            &model,
            &history,
            &step,
            &host,
            Duration::from_secs(120),
            &mut report,
        ),
        0,
    );
    assert!(report.losses().is_empty());
    history.features[1] = json!({"id":2,"type":"import","name":"Stored base",
        "body_names":["Stored shell"]});
    assert_eq!(
        writer.checkpoint_stop(
            &model,
            &history,
            &step,
            &host,
            Duration::from_secs(120),
            &mut report
        ),
        Some(None)
    );
    let notes = format!("{:?}", report.losses());
    assert!(notes.contains("Stored shell"), "{notes}");
    assert!(notes.contains("nonpositive mass or volume"), "{notes}");
    // The exception does not hide a mismatch in a measured source body.
    history.stored_bodies.get_mut(&2).unwrap()[0].center = [50.0; 3];
    assert!(writer
        .checkpoint_stop(
            &model,
            &history,
            &step,
            &host,
            Duration::from_secs(120),
            &mut report
        )
        .unwrap()
        .is_some());
}

#[test]
fn earlier_source_import_body_error_is_unchecked_at_later_checkpoints() {
    for batch in [false, true] {
        let (model, step, mut history) = fixture();
        // The base import survives into checkpoints after replayed edits.
        history.features[1] = json!({"id":2,"type":"import","name":"Stored base",
            "body_names":["Stored shell"]});
        for stored in history.stored_bodies.values_mut() {
            stored.push(verify::StoredBody {
                lengths: None,
                center: [25.0; 3],
                exact: true,
                volume: None,
                volume_bound: 0.0,
                faces: None,
                merged: None,
                complete: false,
            });
        }
        let host = Host {
            batch,
            fault: Fault::PersistentBodyError,
            calls: Mutex::default(),
        };
        let writer = SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        let mut report = Report::default();
        assert_eq!(
            writer.checkpoint_stop(
                &model,
                &history,
                &step,
                &host,
                Duration::from_secs(120),
                &mut report
            ),
            Some(None)
        );
        assert!(format!("{:?}", report.losses()).contains("Stored shell"));
        // Naming a different imported body cannot excuse a replay-side error.
        history.features[1]["body_names"] = json!(["Other stored body"]);
        assert_unverified(
            &writer.checkpoint_stop(
                &model,
                &history,
                &step,
                &host,
                Duration::from_secs(120),
                &mut Report::default(),
            ),
            0,
        );
        history.features[1]["body_names"] = json!(["Stored shell"]);
        history.stored_bodies.get_mut(&2).unwrap()[0].center = [50.0; 3];
        assert!(writer
            .checkpoint_stop(
                &model,
                &history,
                &step,
                &host,
                Duration::from_secs(120),
                &mut Report::default()
            )
            .unwrap()
            .is_some());
    }
}

#[derive(Debug)]
struct DelayedHost {
    host: Host,
    delay: Duration,
}
impl SolidCraftEvaluator for DelayedHost {
    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        std::thread::sleep(self.delay);
        self.host.evaluate(design, timeout, label)
    }
    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        std::thread::sleep(self.delay);
        self.host.run(design, commands, timeout, label)
    }
}

#[test]
fn checkpoint_and_prefix_work_stops_do_not_depend_on_host_speed() {
    let (model, step, history) = fixture();
    let mut baseline = None;
    for delay in [Duration::ZERO, Duration::from_millis(2)] {
        for _ in 0..4 {
            let host = std::sync::Arc::new(DelayedHost {
                host: Host {
                    batch: false,
                    fault: Fault::None,
                    calls: Mutex::default(),
                },
                delay,
            });
            let writer = SolidCraftWriter::new().evaluator(host.clone());
            let checkpoint = writer.checkpoint_stop(
                &model,
                &history,
                &step,
                host.as_ref(),
                Duration::from_secs(120),
                &mut Report::default(),
            );
            if let Some(expected) = &baseline {
                assert_eq!(&checkpoint, expected);
            } else {
                baseline = Some(checkpoint);
            }
            let stopped = work::with_limit("checkpoint localization", 1, || {
                writer.checkpoint_stop(
                    &model,
                    &history,
                    &step,
                    host.as_ref(),
                    Duration::from_secs(120),
                    &mut Report::default(),
                )
            })
            .unwrap()
            .unwrap();
            assert!(
                stopped
                    .1
                    .contains("checkpoint localization exhausted its work budget of 1 proof steps"),
                "{stopped:?}"
            );
            let mut mapping =
                history::map(&model, &mut Report::default(), writer.resolved_version());
            mapping.result = Ok(history.clone());
            let calls_check = work::with_limit("partial-prefix evaluator calls", 0, || {
                writer.partial(
                    &model,
                    &mut mapping,
                    &step,
                    None,
                    &mut Report::default(),
                    None,
                )
            })
            .unwrap();
            assert!(
                matches!(calls_check, Check::Flattened(ref why) if why.contains("partial-prefix evaluator calls exhausted its work budget of 0 proof steps")),
                "{calls_check:?}"
            );
            mapping.result = Ok(history.clone());
            let check = work::with_limit("partial-prefix verification", 0, || {
                writer.partial(
                    &model,
                    &mut mapping,
                    &step,
                    None,
                    &mut Report::default(),
                    None,
                )
            })
            .unwrap();
            assert!(
                matches!(check, Check::Flattened(ref why) if why.contains("partial-prefix verification exhausted its work budget of 0 proof steps")),
                "{check:?}"
            );
        }
    }
}

/// The fixture with the source's own cube stored after each source row, volume included.
fn stated_fixture() -> (Model, String, history::History) {
    use dutchman_core::design_history::states::measures::{MeasuredBody, StoredBox, StoredStep};
    let (model, step, mut history) = fixture();
    history.stored_bodies.clear();
    let cube = ([0.0; 3], [10.0; 3]);
    for row in 0..3 {
        history.stored_states.insert(
            row,
            StoredStep {
                bodies: vec![MeasuredBody {
                    id: "synthetic:body#1".into(),
                    bounds: Some(StoredBox {
                        outer: cube,
                        inner: Some(cube),
                    }),
                    faces: None,
                    shown: None,
                    volume: Some((1000.0, 0.0)),
                    centroid: Some(([5.0; 3], 0.0)),
                    pieces: 1,
                    as_it_ends: false,
                }],
                counted: true,
                complete: true,
                may_be_short: false,
            },
        );
    }
    (model, step, history)
}

fn set_volume(history: &mut history::History, row: usize, volume: Option<f64>) {
    let step = history.stored_states.get_mut(&row).unwrap();
    step.bodies[0].volume = volume.map(|volume| (volume, 0.0));
}

fn walk(
    model: &Model,
    history: &history::History,
    step: &str,
    batch: bool,
    fault: Fault,
) -> (StateWalk, (usize, usize)) {
    let host = std::sync::Arc::new(Host {
        batch,
        fault,
        calls: Mutex::default(),
    });
    let writer = SolidCraftWriter::new()
        .evaluator(host.clone())
        .target_version(Some(SolidCraftVersion::default()));
    let walk = writer.state_walk(model, history, step);
    let calls = *host.calls.lock().unwrap();
    (walk, calls)
}

fn confirmed(walk: &StateWalk) -> Vec<usize> {
    walk.confirmed.iter().copied().collect()
}

#[test]
fn a_replay_is_compared_with_the_states_the_source_stores() {
    let (model, step, history) = stated_fixture();
    for batch in [false, true] {
        let (same, calls) = walk(&model, &history, &step, batch, Fault::None);
        assert_eq!(same.stop, None);
        assert_eq!(confirmed(&same), [0, 1, 2]);
        // One launch for all the steps where the host can roll its timeline.
        assert_eq!(calls, if batch { (0, 1) } else { (3, 0) });

        let (moved, calls) = walk(&model, &history, &step, batch, Fault::Difference);
        // Single launches stop at the last step that agrees before the one that differs.
        assert_eq!(confirmed(&moved), if batch { vec![0, 1] } else { vec![1] });
        assert_eq!(calls, if batch { (0, 1) } else { (2, 0) });
        let (source, reason) = moved.stop.unwrap();
        assert_eq!(source, 2);
        assert!(
            reason.contains("Synthetic edit 4: body differs from the source after this feature")
                && reason.contains("box is 7.0 mm off")
                && !reason.contains("could not be checked"),
            "{reason}"
        );
    }
}

#[test]
fn one_step_that_cannot_be_measured_costs_the_others_nothing() {
    let (model, step, history) = stated_fixture();
    for batch in [false, true] {
        let (found, calls) = walk(&model, &history, &step, batch, Fault::MissingBox);
        assert_eq!(found.stop, None);
        assert_eq!(confirmed(&found), [0, 2]);
        assert_eq!(calls, if batch { (0, 1) } else { (3, 0) });
    }
    // A launch without a usable answer is replaced by single ones.
    for fault in [Fault::RefusedBatch, Fault::MissingResult] {
        let (found, calls) = walk(&model, &history, &step, true, fault);
        assert_eq!(confirmed(&found), [0, 1, 2], "{fault:?}");
        assert_eq!(calls, (3, 1));
    }
    // One that runs out of time ends them: the others would take as long.
    for (batch, calls) in [(false, (1, 0)), (true, (1, 1))] {
        let host = std::sync::Arc::new(Host {
            batch,
            fault: Fault::Timeout,
            calls: Mutex::default(),
        });
        let writer = SolidCraftWriter::new()
            .evaluator(host.clone())
            .timeout(Duration::from_millis(5))
            .target_version(Some(SolidCraftVersion::default()));
        // So short a timeout would allow no launch at all.
        let found = work::with_limit("stored state checks", 8, || {
            writer.state_walk(&model, &history, &step)
        });
        assert!(found.stop.is_none() && found.confirmed.is_empty());
        assert_eq!(*host.calls.lock().unwrap(), calls);
    }
    // After a failed roll the measurement is of another step.
    let (found, _) = walk(&model, &history, &step, true, Fault::RollError);
    assert!(found.stop.is_none() && found.confirmed.is_empty());
}

#[test]
fn a_difference_after_unknown_steps_stops_after_the_last_step_compared() {
    let (model, step, mut history) = stated_fixture();
    history.stored_states.remove(&1);
    let (found, _) = walk(&model, &history, &step, false, Fault::Difference);
    let (source, reason) = found.stop.unwrap();
    // The difference shows after the fourth edit, and may have come in with the third.
    assert_eq!(source, 1);
    assert!(
        reason.contains("the steps from Synthetic edit 3 on could not be checked"),
        "{reason}"
    );
    history.stored_states.clear();
    let (nothing, calls) = walk(&model, &history, &step, false, Fault::Difference);
    assert_eq!((nothing.stop, calls), (None, (0, 0)));
}

#[test]
fn a_whole_replay_that_differs_keeps_the_steps_that_were_confirmed() {
    let (model, _, history) = stated_fixture();
    let stopped = |rows: &[usize]| {
        let version = SolidCraftVersion::default();
        let mut mapping = history::map(&model, &mut Report::default(), version);
        mapping.result = Ok(history.clone());
        let walk = StateWalk {
            confirmed: rows.iter().copied().collect(),
            ..StateWalk::default()
        };
        let stopped = SolidCraftWriter::stop_after_confirmed(&mut mapping, Some(&walk), "Whole");
        let history = mapping.result.unwrap();
        let left: Vec<usize> = history::stored_states::steps(&history)
            .iter()
            .map(|(_, row)| *row)
            .collect();
        (stopped, left, history.stop)
    };
    let (stops, left, why) = stopped(&[0, 1]);
    assert!(stops);
    assert_eq!(left, [0, 1]);
    assert!(
        why.as_deref()
            .is_some_and(|why| why
                .contains("Whole; Synthetic edit 3 is the last step that matches the bodies")),
        "{why:?}"
    );
    // A step between that nothing confirmed stays before a later one that was.
    assert_eq!(stopped(&[1]).1, [0, 1]);
    // Nothing to go by, or nothing after the last confirmed step: the caller decides.
    for rows in [&[][..], &[2], &[0, 1, 2]] {
        let (stops, left, _) = stopped(rows);
        assert!(!stops);
        assert_eq!(left, [0, 1, 2]);
    }
}

#[test]
fn a_whole_replay_that_differs_gives_up_its_confirmed_last_step_only() {
    let (model, _, history) = stated_fixture();
    let stopped = |rows: &[usize]| {
        let version = SolidCraftVersion::default();
        let mut mapping = history::map(&model, &mut Report::default(), version);
        mapping.result = Ok(history.clone());
        let walk = StateWalk {
            confirmed: rows.iter().copied().collect(),
            ..StateWalk::default()
        };
        let stops = SolidCraftWriter::stop_before_last(&mut mapping, Some(&walk), "Whole");
        let history = mapping.result.unwrap();
        let left: Vec<usize> = history::stored_states::steps(&history)
            .iter()
            .map(|(_, row)| *row)
            .collect();
        (stops, left, history.stop)
    };
    let (stops, left, why) = stopped(&[0, 1, 2]);
    assert!(stops);
    assert_eq!(left, [0, 1]);
    let why = why.unwrap();
    assert!(
        why.contains("Synthetic edit 4 matches the bodies the source stores")
            && why.contains("stops after Synthetic edit 3"),
        "{why}"
    );
    // What nothing confirmed just before the last step goes with it.
    assert_eq!(stopped(&[0, 2]).1, [0]);
    // Nothing confirmed before it, or the last step isn't confirmed: the caller decides.
    for rows in [&[][..], &[2], &[0, 1]] {
        let (stops, left, _) = stopped(rows);
        assert!(!stops);
        assert_eq!(left, [0, 1, 2]);
    }
}

/// A replay whose one body has the box of the stored cube and these measures.
#[derive(Debug)]
struct Rebuilt(Option<(f64, u64)>);

impl SolidCraftEvaluator for Rebuilt {
    fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
        let (volume, faces) = self.0.ok_or("Synthetic missing SolidCraft")?;
        Ok(
            json!({"bodies":[{"name":"Synthetic cube","volume_mm3":volume,"faces":faces,
            "bbox":{"min":[0,0,0],"max":[10,10,10]}}],"timeline":[]}),
        )
    }
    fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
        Err("Synthetic commands were not requested".into())
    }
}

#[test]
fn a_recovered_profile_stays_only_when_it_rebuilds_the_recorded_body() {
    let (model, step, mut history) = fixture();
    let check = |history: &history::History, replay| {
        let mut writer =
            SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        writer.evaluator = Some(std::sync::Arc::new(Rebuilt(replay)));
        writer.unrebuilt_recovery(&model, history, &step, None)
    };
    // Nothing was recovered, so there is nothing to confirm.
    assert_eq!(check(&history, None), None);
    history.measured.insert(3, history::recovered_profile::KIND);
    // The source recorded no volume to compare with: not taken on trust.
    let (source, why) = check(&history, Some((1000.0, 6))).unwrap();
    assert_eq!(source, 1);
    assert!(why.contains("could not be checked"), "{why}");
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = Some(1000.0);
    stored.faces = Some(6);
    assert_eq!(check(&history, Some((1000.0, 6))), None);
    // The same box around another shape is refused, by volume or by face count.
    for (replay, part) in [((990.0, 6), "volume"), ((1000.0, 7), "face count")] {
        let (source, why) = check(&history, Some(replay)).unwrap();
        assert_eq!(source, 1);
        assert!(
            why.contains("does not rebuild it") && why.contains(part),
            "{why}"
        );
    }
    // Without an answer from SolidCraft it is refused too.
    assert!(check(&history, None).is_some());
}

#[test]
fn recovered_profiles_measured_together_name_the_same_first_failure() {
    let (model, step, mut history) = fixture();
    let mut stored = history.stored_bodies.get(&3).unwrap().clone();
    for body in &mut stored {
        body.volume = Some(1000.0);
        body.faces = Some(6);
    }
    let ids: Vec<u64> = history.sources.keys().copied().collect();
    assert!(ids.len() > 2);
    for id in ids {
        history
            .measured
            .insert(id, history::recovered_profile::KIND);
        history.stored_bodies.insert(id, stored.clone());
    }
    assert!(history.recovered().len() > 2);
    let check = |threads: usize, replay| {
        let mut writer = SolidCraftWriter::default()
            .target_version(Some(SolidCraftVersion::default()))
            .threads(threads);
        writer.evaluator = Some(std::sync::Arc::new(Rebuilt(replay)));
        writer.unrebuilt_recovery(&model, &history, &step, None)
    };
    for replay in [None, Some((1000.0, 6)), Some((990.0, 6))] {
        assert_eq!(check(4, replay), check(1, replay));
    }
    let (source, why) = check(4, Some((990.0, 6))).unwrap();
    assert_eq!(source, 0);
    assert!(why.contains("volume"), "{why}");
}

#[test]
fn an_extrude_whose_selection_lost_curves_stays_only_when_every_body_it_made_is_rebuilt() {
    let (model, step, mut history) = fixture();
    let check = |history: &history::History, replay| {
        let mut writer =
            SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        writer.evaluator = Some(std::sync::Arc::new(Rebuilt(replay)));
        writer.unrebuilt_recovery(&model, history, &step, None)
    };
    history.stale.insert(3, 1);
    // No volume recorded: the body's place alone is no proof.
    let (_, why) = check(&history, Some((1000.0, 6))).unwrap();
    assert!(why.contains("could not be checked"), "{why}");
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = Some(1000.0);
    stored.faces = Some(6);
    assert_eq!(check(&history, Some((1000.0, 6))), None);
    // One body at the right place with another volume is refused.
    let (source, why) = check(&history, Some((990.0, 6))).unwrap();
    assert_eq!(source, 1);
    assert!(
        why.contains("no longer has") && why.contains("volume"),
        "{why}"
    );
    // Of two bodies it made, one measured is not enough; none recorded is never enough.
    for made in [2, 0] {
        history.stale.insert(3, made);
        let (_, why) = check(&history, Some((1000.0, 6))).unwrap();
        assert!(why.contains("could not be checked"), "{why}");
    }
}

#[test]
fn material_lost_in_the_middle_of_a_history_stops_it_there() {
    let (model, step, mut history) = stated_fixture();
    // The replay keeps the box and loses material in the third edit, as a fillet that deletes
    // part of its body does. The last step agrees in place.
    set_volume(&mut history, 1, Some(1200.0));
    set_volume(&mut history, 2, None);
    for batch in [false, true] {
        let (found, _) = walk(&model, &history, &step, batch, Fault::None);
        let (source, reason) = found.stop.unwrap();
        assert_eq!(source, 1);
        assert!(reason.contains("volume is 1000.000000 mm³"), "{reason}");
    }
    // Agreeing again at the last step doesn't excuse it.
    set_volume(&mut history, 2, Some(1000.0));
    for batch in [false, true] {
        let (found, _) = walk(&model, &history, &step, batch, Fault::None);
        assert_eq!(found.stop.unwrap().0, 1);
    }
    // Unless the state in between may be short of the step's last changes.
    history.stored_states.get_mut(&1).unwrap().may_be_short = true;
    for batch in [false, true] {
        let (short, _) = walk(&model, &history, &step, batch, Fault::None);
        assert_eq!(short.stop, None);
        assert_eq!(confirmed(&short), [0, 2]);
    }
}

/// Answers every step with the same bodies, so no step after the first changes anything.
#[derive(Debug)]
struct Unchanging {
    bodies: Value,
    batch: bool,
}
impl SolidCraftEvaluator for Unchanging {
    fn supports_measured_rollbacks(&self) -> bool {
        self.batch
    }
    fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
        Ok(json!({"bodies": self.bodies, "timeline": []}))
    }
    fn run(
        &self,
        _: &[u8],
        commands: &[Value],
        _: Duration,
        _: &str,
    ) -> Result<Vec<Value>, String> {
        assert!(self.batch);
        Ok(commands
            .iter()
            .map(|_| json!({"bodies": self.bodies, "timeline": []}))
            .collect())
    }
}

/// Two 10 mm cubes, 50 mm apart, of which the replay changes neither: its third edit, a
/// Boolean of the kind `operation`, was given the wrong one. `volumes`: the first cube's in the
/// source after each step.
fn wrong_body_walk(operation: &str, volumes: [f64; 3], batch: bool) -> StateWalk {
    use dutchman_core::design_history::states::measures::StoredBox;
    let (model, step, mut history) = stated_fixture();
    history.features[2]["operation"] = json!(operation);
    for (row, volume) in volumes.into_iter().enumerate() {
        set_volume(&mut history, row, Some(volume));
        let state = history.stored_states.get_mut(&row).unwrap();
        let mut second = state.bodies[0].clone();
        let bounds = ([50.0, 0.0, 0.0], [60.0, 10.0, 10.0]);
        second.id = "synthetic:body#2".into();
        second.bounds = Some(StoredBox {
            outer: bounds,
            inner: Some(bounds),
        });
        second.volume = Some((1000.0, 0.0));
        second.centroid = Some(([55.0, 5.0, 5.0], 0.0));
        state.bodies.push(second);
    }
    let cube = |x: f64| {
        json!({"volume_mm3": 1000.0, "center_of_mass": [x + 5.0, 5.0, 5.0],
            "bbox": {"min": [x, 0.0, 0.0], "max": [x + 10.0, 10.0, 10.0]}})
    };
    SolidCraftWriter::new()
        .evaluator(std::sync::Arc::new(Unchanging {
            bodies: json!([cube(0.0), cube(50.0)]),
            batch,
        }))
        .target_version(Some(SolidCraftVersion::default()))
        .state_walk(&model, &history, &step)
}

#[test]
fn a_cut_on_the_wrong_body_stops_the_history_at_the_cut() {
    for batch in [false, true] {
        for (operation, what, after) in [
            // Too small a change for the state after the cut alone to show it: without the state
            // before it, the history stopped only at the next step.
            ("cut", "cut", 999.95),
            ("cut", "cut", 800.0),
            ("join", "join", 1000.05),
            ("intersect", "intersection", 800.0),
        ] {
            let found = wrong_body_walk(operation, [1000.0, after, 700.0], batch);
            let (source, reason) = found.stop.unwrap();
            assert_eq!(source, 1, "{operation} {after}, batch {batch}: {reason}");
            assert!(
                reason.contains(&format!(
                    "Synthetic edit 3: this {what} changes nothing in the rebuilt design, but in \
                     the source it changes a body's volume from 1000.000000 mm³ to {after:.6} mm³"
                )),
                "{reason}"
            );
        }
        // Nothing after the cut differs enough to be noticed either.
        let found = wrong_body_walk("cut", [1000.0, 999.95, 999.95], batch);
        assert_eq!(found.stop.unwrap().0, 1);
    }
}

#[test]
fn an_ordinary_extrude_is_held_to_the_volume_and_faces_recorded_after_it() {
    let (model, step, mut history) = fixture();
    let check = |history: &history::History, replay| {
        let mut writer =
            SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        writer.evaluator = Some(std::sync::Arc::new(Rebuilt(replay)));
        writer.unmatched_measures(&model, history, &step).differs
    };
    // Nothing recorded but the place: kept.
    assert_eq!(check(&history, Some((990.0, 7))), None);
    // The right place with another volume is refused; so is another face count alone.
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = Some(1000.0);
    assert_eq!(check(&history, Some((1000.0, 7))), None);
    let (source, why) = check(&history, Some((990.0, 6))).unwrap();
    assert_eq!(source, 1);
    assert!(why.contains("volume"), "{why}");
    // A record with a face count and no readable volume is compared on the faces.
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = None;
    stored.faces = Some(6);
    assert_eq!(check(&history, Some((990.0, 6))), None);
    assert!(check(&history, Some((990.0, 7)))
        .unwrap()
        .1
        .contains("face count"));
    // Without an answer from SolidCraft nothing is shown to differ.
    assert_eq!(check(&history, None), None);
}

/// Holds a cube of the volume `rolled` gives after each feature, and of `alone` in any replay
/// of its own; counts both kinds of call.
#[derive(Debug)]
struct Rolling {
    rolled: fn(u64) -> f64,
    alone: f64,
    calls: Mutex<(usize, usize)>,
}
impl Rolling {
    fn bodies(volume: f64) -> Value {
        json!({"bodies":[{"name":"Synthetic cube","volume_mm3":volume,"faces":6,
            "bbox":{"min":[0,0,0],"max":[10,10,10]}}],"timeline":[]})
    }
}
impl SolidCraftEvaluator for Rolling {
    fn supports_measured_rollbacks(&self) -> bool {
        true
    }
    fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
        self.calls.lock().unwrap().0 += 1;
        Ok(Self::bodies(self.alone))
    }
    fn run(&self, _: &[u8], script: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
        self.calls.lock().unwrap().1 += 1;
        let mut at = 0;
        let answer = |command: &Value| {
            if let Some(id) = command.pointer("/params/feature").and_then(Value::as_u64) {
                at = id;
                return json!({});
            }
            Self::bodies((self.rolled)(at))
        };
        Ok(script.iter().map(answer).collect())
    }
}

#[test]
fn the_recorded_volumes_are_compared_in_one_replay_and_a_difference_in_one_of_its_own() {
    let (model, step, mut history) = fixture();
    for stored in history.stored_bodies.values_mut() {
        stored[0].volume = Some(1000.0);
        stored[0].faces = Some(6);
    }
    let walk = |rolled, alone| {
        let host = std::sync::Arc::new(Rolling {
            rolled,
            alone,
            calls: Mutex::default(),
        });
        let mut writer =
            SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        writer.evaluator = Some(host.clone());
        let measured = writer.unmatched_measures(&model, &history, &step);
        let calls = *host.calls.lock().unwrap();
        (measured, calls)
    };
    let every: Vec<u64> = history.stored_bodies.keys().copied().collect();
    let (measured, calls) = walk(|_| 1000.0, 0.0);
    assert_eq!((measured.differs, calls), (None, (0, 1)));
    assert!(measured.compared.keys().eq(&every));
    // A step that differs while rolled is judged by a replay of its own.
    let third = |id| if id == 3 { 990.0 } else { 1000.0 };
    let (measured, calls) = walk(third, 1000.0);
    assert_eq!((measured.differs, calls), (None, (1, 1)));
    assert!(measured.compared.keys().eq(&every));
    let (measured, _) = walk(third, 990.0);
    let (source, why) = measured.differs.unwrap();
    assert_eq!(source, 1);
    assert!(why.contains("volume"), "{why}");
}

#[test]
fn a_replay_that_cannot_be_measured_keeps_the_history_and_counts_nothing_as_compared() {
    let (model, step, mut history) = fixture();
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = Some(1000.0);
    stored.faces = Some(6);
    let walk = |replay, budget: Option<Duration>| {
        let mut writer =
            SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        writer.evaluator = Some(std::sync::Arc::new(Rebuilt(replay)));
        if let Some(budget) = budget {
            writer.timeout = budget;
        }
        writer.unmatched_measures(&model, &history, &step)
    };
    let measured = walk(Some((1000.0, 6)), None);
    assert_eq!(measured.differs, None);
    assert!(measured.compared.contains_key(&3));
    // No answer, and no budget to ask: neither ends the history, neither counts.
    for measured in [
        walk(None, None),
        walk(Some((990.0, 7)), Some(Duration::ZERO)),
    ] {
        assert_eq!(measured.differs, None);
        assert!(!measured.compared.contains_key(&3));
        let mut kept = history.clone();
        kept.compared = measured.compared;
        assert!(kept.uncompared() > 0);
    }
}

#[test]
fn a_cut_that_removes_nothing_in_the_source_either_stays() {
    for batch in [false, true] {
        let found = wrong_body_walk("cut", [1000.0; 3], batch);
        assert_eq!(found.stop, None);
        assert_eq!(confirmed(&found), [0, 1, 2]);
        // A later difference is the later step's.
        let found = wrong_body_walk("cut", [1000.0, 1000.0, 700.0], batch);
        let (source, reason) = found.stop.unwrap();
        assert_eq!(source, 2);
        assert!(
            reason.contains("Synthetic edit 4: body differs"),
            "{reason}"
        );
        // An edit that is no Boolean is judged by the state after it alone.
        let found = wrong_body_walk("new_body", [1000.0, 999.95, 999.95], batch);
        assert_eq!(found.stop, None);
    }
}

#[test]
fn an_outside_cut_whose_stored_state_disagrees_is_proved_without_it() {
    use history::infer::{Fit, Measure};
    let inside = || {
        Ok(Fit::Matches(Measure {
            against: dutchman_core::InferredAgainst::OriginalShape,
            deviation: None,
        }))
    };
    let unused = || -> Result<Fit, String> { panic!("the state decided") };
    let refused = || Err("material lies outside".to_owned());
    let differs = || Some(Err("the box differs".to_owned()));
    // A state that agrees settles it.
    assert!(matches!(
        result_proof(Some(Ok(())), true, unused),
        Ok(Fit::Matches(Measure {
            against: dutchman_core::InferredAgainst::StoredBodies,
            ..
        }))
    ));
    // One that disagrees, or none, leaves the proof the cut had before.
    for agrees in [differs(), None] {
        assert!(matches!(
            result_proof(agrees.clone(), true, inside),
            Ok(Fit::Matches(_))
        ));
        assert_eq!(
            result_proof(agrees, true, refused).unwrap_err(),
            "material lies outside"
        );
    }
    // Other proofs have only the state.
    assert_eq!(
        result_proof(differs(), false, unused).unwrap_err(),
        "the box differs"
    );
    assert!(result_proof(None, false, unused).is_err());
}

#[test]
fn a_result_agrees_with_a_stored_state_in_box_volume_and_number() {
    let (model, step, history) = fixture();
    let host = std::sync::Arc::new(Host {
        batch: false,
        fault: Fault::None,
        calls: Mutex::default(),
    });
    let writer = SolidCraftWriter::new()
        .evaluator(host.clone())
        .target_version(Some(SolidCraftVersion::default()));
    let cube = verify::StoredBody {
        complete: false,
        merged: None,
        volume_bound: 0.0,
        lengths: Some([10.0; 3]),
        center: [5.0; 3],
        exact: true,
        volume: Some(1000.0),
        faces: None,
    };
    let agrees = |stored: &[verify::StoredBody]| {
        writer
            .agrees_with_result(&model, &history, &step, host.as_ref(), stored)
            .is_ok()
    };
    assert!(agrees(&[cube]));
    let mut taller = cube;
    taller.lengths = Some([10.0, 10.0, 20.0]);
    assert!(!agrees(&[taller]));
    let mut lighter = cube;
    lighter.volume = Some(900.0);
    assert!(!agrees(&[lighter]));
    assert!(!agrees(&[cube, cube]));
}

#[test]
fn a_step_that_differs_from_a_state_that_may_be_short_stays_unchecked() {
    let history = history::History {
        features: [1, 2, 3].map(|id| json!({"id": id})).into(),
        // The fourth feature was cut off.
        sources: [(1, 10), (2, 11), (3, 12), (4, 13)].into(),
        ..Default::default()
    };
    let walk = StateWalk {
        stop: None,
        confirmed: [10, 13].into(),
        unsure: vec![(12, "Mirror".to_owned()), (13, "Cut off".to_owned())],
    };
    for (walk, end, confirmed) in [
        (Some(&walk), false, vec![10]),
        // The bodies at the end agree: only the step that differs from its own state is left.
        (Some(&walk), true, vec![10, 11]),
        (None, true, vec![10, 11, 12]),
        (None, false, vec![]),
    ] {
        let compared = Compared::of(&history, walk, end);
        assert_eq!(compared.confirmed, confirmed.into_iter().collect());
        let unsure: &[&str] = if walk.is_some() { &["Mirror"] } else { &[] };
        assert_eq!(compared.unsure, unsure);
    }
}

/// Answers every design with this one body.
#[derive(Debug)]
struct OneBody(Value);
impl SolidCraftEvaluator for OneBody {
    fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
        Ok(json!({"bodies": [self.0], "timeline": []}))
    }
    fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
        Err("no commands are needed".into())
    }
}

/// A 10 mm square face with round holes of 1 mm radius, extruded by 10 mm or turned once about
/// an axis 5 mm beside it. The holes lie symmetrically, so a filled one moves no center and
/// changes no box: only the volume and the face count tell.
#[test]
fn a_partial_history_with_a_filled_hole_never_says_that_its_bodies_match() {
    use std::f64::consts::PI;
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Known {
        Shape,
        VolumeAtTheSteps,
        VolumeAtTheEnd,
        PlaceAtTheSteps,
        PlaceAtTheEnd,
    }
    let said = |revolve: bool, holes: u32, filled: bool, known: Known| {
        let (model, step, mut history) = stated_fixture();
        // The volume one square millimeter of the face makes, and the faces of a full body.
        let (kind, high, sweep, sides, area) = if revolve {
            ("revolve", [10.0, 15.0, 15.0], 20.0 * PI, 4, 800.0 * PI)
        } else {
            ("extrude", [10.0; 3], 10.0, 6, 600.0)
        };
        let low = if revolve {
            [0.0, -15.0, -15.0]
        } else {
            [0.0; 3]
        };
        let center = [0, 1, 2].map(|k: usize| f64::midpoint(low[k], high[k]));
        let volume = |holes: u32| (100.0 - PI * f64::from(holes)) * sweep;
        let made = if filled { 0 } else { holes };
        let body = json!({"volume_mm3": volume(made), "center_of_mass": center,
            "faces": sides + made, "area_mm2": area, "bbox": {"min": low, "max": high}});
        for feature in &mut history.features {
            feature["type"] = json!(kind);
        }
        let shape = known == Known::Shape;
        for state in history.stored_states.values_mut() {
            let stored = &mut state.bodies[0];
            let bounds = stored.bounds.as_mut().unwrap();
            (bounds.outer, bounds.inner) = ((low, high), Some((low, high)));
            let measured = shape || known == Known::VolumeAtTheSteps;
            stored.volume = measured.then_some((volume(holes), 0.0));
            stored.centroid = measured.then_some((center, 0.0));
            let sides = u64::from(sides + holes);
            stored.faces = shape.then_some((sides, sides));
        }
        if matches!(known, Known::VolumeAtTheEnd | Known::PlaceAtTheEnd) {
            history.stored_states.clear();
        }
        let measured = shape || known == Known::VolumeAtTheEnd;
        history.stored_bodies.insert(
            4,
            vec![verify::StoredBody {
                complete: false,
                merged: None,
                volume_bound: 0.0,
                lengths: Some([0, 1, 2].map(|k: usize| high[k] - low[k])),
                center,
                exact: true,
                volume: measured.then(|| volume(holes)),
                faces: measured.then(|| u64::from(sides + holes)),
            }],
        );
        let writer = SolidCraftWriter::new()
            .evaluator(std::sync::Arc::new(OneBody(body)))
            .target_version(Some(SolidCraftVersion::default()));
        let mut mapping = history::map(&model, &mut Report::default(), writer.resolved_version());
        mapping.result = Ok(history);
        let check = writer
            .partial(
                &model,
                &mut mapping,
                &step,
                None,
                &mut Report::default(),
                None,
            )
            .unwrap();
        format!("{check:?}")
    };
    let says_match = |said: &str| said.contains("the bodies they make match the ones");
    for revolve in [false, true] {
        for holes in [1, 2] {
            for known in [
                Known::Shape,
                Known::VolumeAtTheSteps,
                Known::VolumeAtTheEnd,
                Known::PlaceAtTheSteps,
                Known::PlaceAtTheEnd,
            ] {
                let filled = said(revolve, holes, true, known);
                assert!(
                    !says_match(&filled),
                    "revolve {revolve}, {holes} holes, {known:?}: {filled}"
                );
                // The right body is said to match where its shape is known, and only there.
                let right = said(revolve, holes, false, known);
                assert_eq!(
                    says_match(&right),
                    !matches!(known, Known::PlaceAtTheSteps | Known::PlaceAtTheEnd),
                    "revolve {revolve}, {holes} holes, {known:?}: {right}"
                );
            }
        }
    }
}

#[test]
fn an_edit_stays_only_when_it_rebuilds_the_body_recorded_after_it() {
    let (model, step, mut history) = fixture();
    let check = |history: &history::History, replay| {
        let mut writer =
            SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        writer.evaluator = Some(std::sync::Arc::new(Rebuilt(replay)));
        writer.unrebuilt_recovery(&model, history, &step, None)
    };
    history.measured.insert(3, history::EDIT_KIND);
    // An edit the source recorded no body around has nothing to be checked against.
    assert_eq!(check(&history, Some((990.0, 7))), None);
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = Some(1000.0);
    stored.faces = Some(6);
    assert_eq!(check(&history, Some((1000.0, 6))), None);
    // An edit that rebuilds another body is refused, whatever else it does right.
    for (replay, part) in [((990.0, 6), "volume"), ((1000.0, 7), "face count")] {
        let (source, why) = check(&history, Some(replay)).unwrap();
        assert_eq!(source, 1);
        assert!(
            why.contains("not the body the source recorded after it") && why.contains(part),
            "{why}"
        );
    }
    // A replay that SolidCraft cannot give is no match either.
    let (_, why) = check(&history, None).unwrap();
    assert!(why.contains("could not be checked"), "{why}");
}

/// Asserts a checkpoint stop at source feature `at` that is unverified, whatever its cause.
fn assert_unverified(outcome: &Option<Option<(usize, String)>>, at: usize) {
    match outcome {
        Some(Some((source, reason))) => {
            assert_eq!(*source, at);
            assert!(reason.starts_with(CHECKPOINT_UNVERIFIED), "{reason}");
        }
        other => panic!("not an unverified stop: {other:?}"),
    }
}

#[test]
fn a_fillet_with_the_wrong_edge_set_is_refused_against_the_body_recorded_after_it() {
    let (model, step, mut history) = fixture();
    // The third feature is a fillet whose replay, on a wrong edge set, rounds fewer edges than
    // the source's recorded body shows.
    history.features[2]["type"] = json!("fillet");
    history.measured.insert(3, history::EDIT_KIND);
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = Some(1000.0);
    stored.faces = Some(14);
    let check = |replay| {
        let mut writer =
            SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        writer.evaluator = Some(std::sync::Arc::new(Rebuilt(replay)));
        writer.unrebuilt_recovery(&model, &history, &step, None)
    };
    assert_eq!(check(Some((1000.0, 14))), None);
    let (source, why) = check(Some((1000.0, 10))).unwrap();
    assert_eq!(source, 1);
    assert!(
        why.contains("not the body the source recorded after it"),
        "{why}"
    );
    assert!(why.contains("face count"), "{why}");
    // A fillet SolidCraft refuses is refused too, never accepted unchecked.
    assert!(check(None).unwrap().1.contains("could not be checked"));
}

/// Rounds more than the recorded body shows while a fillet's tangent chain is on.
#[derive(Debug)]
struct Chained;

impl SolidCraftEvaluator for Chained {
    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(design)).unwrap();
        let doc: Value =
            serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
        let mut fillets = doc["features"].as_array().unwrap().iter();
        let chained = fillets.any(|f| f["type"] == "fillet" && f["tangent_chain"] != false);
        Rebuilt(Some((1000.0, if chained { 15 } else { 14 }))).evaluate(design, timeout, label)
    }
    fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
        Err("Synthetic commands were not requested".into())
    }
}

#[test]
fn a_fillet_whose_chain_gives_another_body_is_tried_without_it() {
    use history::bridge::{next_for, stop, Cause, Next, Retries};
    let (model, step, mut history) = fixture();
    history.features[2]["type"] = json!("fillet");
    history.measured.insert(3, history::EDIT_KIND);
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = Some(1000.0);
    stored.faces = Some(14);
    let confirmed = |history: &history::History, evaluator: Arc<dyn SolidCraftEvaluator>| {
        let writer = SolidCraftWriter::default()
            .evaluator(evaluator)
            .target_version(Some(SolidCraftVersion::default()));
        let mut mapping =
            history::map(&model, &mut Report::default(), SolidCraftVersion::default());
        mapping.features = history::bridge::tests::mapping("mmm").features;
        mapping.features[1].kind = "fillet".to_owned();
        mapping.result = Ok(history.clone());
        writer.confirm_recovered(&model, &mut mapping, &step, &mut Report::default(), None);
        mapping
    };
    let refused = confirmed(&history, Arc::new(Chained));
    assert_eq!(stop(&refused), Some(1));
    let cause = refused.causes.get(&1).copied();
    assert_eq!(cause, Some(Cause::Differs));
    let next = next_for(
        &refused.features[1],
        1,
        cause,
        &Retries::default(),
        || false,
        || 0,
    );
    assert!(matches!(next, Some(Next::Unchain(id, _)) if id == "f1"));
    // Written so, the recorded body confirms it.
    let mut unchained = history.clone();
    assert!(history::unchain_recorded(&mut unchained, 3, 2));
    assert_eq!(stop(&confirmed(&unchained, Arc::new(Chained))), None);
    // No answer, or a profile Dutchman read itself: nothing says that the step differs.
    let unanswered = confirmed(&history, Arc::new(Rebuilt(None)));
    assert_eq!((stop(&unanswered), unanswered.causes.len()), (Some(1), 0));
    history.measured.insert(3, history::recovered_profile::KIND);
    let read = confirmed(&history, Arc::new(Chained));
    assert_eq!((stop(&read), read.causes.len()), (Some(1), 0));
}

#[test]
fn a_cylinder_wall_extrude_stays_only_when_it_rebuilds_the_body_recorded_after_it() {
    let (model, step, mut history) = fixture();
    let check = |history: &history::History, replay| {
        let mut writer =
            SolidCraftWriter::default().target_version(Some(SolidCraftVersion::default()));
        writer.evaluator = Some(std::sync::Arc::new(Rebuilt(replay)));
        writer.unrebuilt_recovery(&model, history, &step, None)
    };
    history.measured.insert(3, history::WALL_KIND);
    // The region is no face of the body: with no recorded body after it, nothing confirms it,
    // and unlike an edit it is refused rather than left unchecked.
    let (source, why) = check(&history, Some((990.0, 7))).unwrap();
    assert_eq!(source, 1);
    assert!(
        why.contains("cylinder wall") && why.contains("could not be checked"),
        "{why}"
    );
    let stored = &mut history.stored_bodies.get_mut(&3).unwrap()[0];
    stored.volume = Some(1000.0);
    stored.faces = Some(6);
    assert_eq!(check(&history, Some((1000.0, 6))), None);
    // A wall extrude that rebuilds another body is refused, whatever else it does right.
    for (replay, part) in [((990.0, 6), "volume"), ((1000.0, 7), "face count")] {
        let (_, why) = check(&history, Some(replay)).unwrap();
        assert!(
            why.contains("cylinder wall")
                && why.contains("not the body the source recorded after it")
                && why.contains(part),
            "{why}"
        );
    }
    // A replay SolidCraft cannot give is no match either.
    assert!(check(&history, None)
        .unwrap()
        .1
        .contains("could not be checked"));
}

/// Replays extrudes, each of which makes the 10 mm cube placed for its id along X, and removes.
/// A design without extrudes is one body the source stores, measured as its STEP places it.
#[derive(Debug)]
struct Cubes(BTreeMap<u64, (&'static str, f64)>);

/// Where the cube of the STEP `text` ends along X, less its 10 mm.
fn cube_in(text: &str) -> f64 {
    let points = text.split("CARTESIAN_POINT").skip(1);
    let x = points.filter_map(|point| {
        let inner = point.split("(").nth(2)?;
        inner.split(',').next()?.trim().parse::<f64>().ok()
    });
    x.fold(f64::NEG_INFINITY, f64::max) - 10.0
}

impl SolidCraftEvaluator for Cubes {
    fn evaluate(&self, design: &[u8], _: Duration, _: &str) -> Result<Value, String> {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(design)).unwrap();
        let doc: Value =
            serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
        let cube = |name: &str, x: f64| {
            json!({"name": name, "volume_mm3": 1000.0, "faces": 6, "area_mm2": 600.0,
                "center_of_mass": [x + 5.0, 5, 5], "bbox": {"min": [x, 0, 0],
                "max": [x + 10.0, 10, 10]}})
        };
        let mut bodies = Vec::new();
        let features = doc["features"].as_array().unwrap();
        for step in features.iter().filter(|step| step["suppressed"] != true) {
            if step["type"] == "extrude" {
                let (name, x) = self.0[&step["id"].as_u64().unwrap()];
                bodies.push(cube(name, x));
            } else if step["type"] == "remove" {
                let gone = step["bodies"].as_array().unwrap();
                bodies.retain(|body: &Value| !gone.contains(&body["name"]));
            } else if step["type"] == "import" {
                let blob = step["step_blob"].as_str().unwrap();
                let mut text = String::new();
                let mut file = archive.by_name(blob).unwrap();
                std::io::Read::read_to_string(&mut file, &mut text).unwrap();
                bodies.push(cube("Stored", cube_in(&text)));
            }
        }
        Ok(json!({"bodies": bodies, "timeline": []}))
    }
    fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
        Err("no commands are needed".into())
    }
}

/// A design that ends with one cube, where its second step still had two others, 7 and 47 mm
/// along X. The slice is marked with the bodies `moved` into another component and with those
/// `held` by another one.
fn moving_design(moved: &[&str], held: &[&str]) -> Model {
    let mut model = history::stored_states::tests::design();
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    let states = wire["design"]["evaluations"].to_string();
    let states = states.replace("synthetic:cube:", "synthetic:one:");
    wire["design"]["evaluations"] = serde_json::from_str(&states).unwrap();
    for state in wire["design"]["evaluations"].as_array_mut().unwrap() {
        for rows in state["content"]["delta"]["records"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            let Some(rows) = rows.as_array_mut() else {
                continue;
            };
            let other = Value::Array(rows.clone()).to_string();
            let other = other.replace("synthetic:one:", "synthetic:two:");
            let mut other: Vec<Value> = serde_json::from_str(&other).unwrap();
            for row in &mut other {
                for key in [
                    "/position/x",
                    "/geometry/origin/x",
                    "/geometry/value/origin/x",
                ] {
                    if let Some(x) = row.pointer_mut(key) {
                        *x = json!(x.as_f64().unwrap() + 40.0);
                    }
                }
            }
            rows.extend(other);
        }
    }
    let mark = |name: &str, bodies: &[&str]| {
        let values = bodies
            .iter()
            .map(|body| json!({"kind": "string", "value": body}));
        json!({"id": format!("test:slice:attribute#{name}"),
            "target": {"entity": {"kind": "document"}}, "name": format!("dutchman:{name}"),
            "values": values.collect::<Vec<_>>()})
    };
    wire["model"]["attributes"] = json!([
        mark("moved_bodies", moved),
        mark("bodies_held_elsewhere", held),
    ]);
    let source = model.ir.source.clone();
    model.ir = dutchman_core::ir_wire::from_value(wire).unwrap();
    model.ir.source = source;
    model
}

#[test]
fn only_bodies_recorded_in_another_component_are_taken_out_at_the_end() {
    type Cube = (u64, &'static str, f64);
    let says = |moved: &[&str], held: &[&str], cubes: &[Cube]| {
        let model = moving_design(moved, held);
        let step = step::restate(&model, &mut Report::default()).unwrap();
        let mut history = history::History {
            next_id: 9,
            ..Default::default()
        };
        for (row, (id, ..)) in cubes.iter().enumerate() {
            let written = json!({"id": id, "type": "extrude", "name": format!("Step {id}")});
            history.features.push(written);
            history.sources.insert(*id, row);
        }
        let cubes = cubes.iter().map(|(id, name, x)| (*id, (*name, *x)));
        let writer = SolidCraftWriter::new()
            .evaluator(std::sync::Arc::new(Cubes(cubes.collect())))
            .target_version(Some(SolidCraftVersion::default()));
        let fit = writer.profile_check(&model, &history, &step, None, true, false, None);
        let whole = matches!(fit, history::infer::Fit::Matches(_));
        // The history proved is the one written: it ends with the step that takes them away.
        let mut mapping = history::map(&model, &mut Report::default(), writer.resolved_version());
        mapping.result = Ok(history);
        writer
            .prove_blends(&model, &mut mapping, &step, None)
            .unwrap();
        let removed = mapping.result.unwrap().features.pop().unwrap()["bodies"].take();
        (whole, removed, mapping.notes.losses().len())
    };
    let (one, two) = ("synthetic:one:body#0", "synthetic:two:body#0");
    let (kept, first, second) = ((1, "Kept", 0.0), (2, "First", 7.0), (3, "Second", 47.0));
    // One moved there by a step, one made there: both go, however they are recorded.
    let all = [kept, first, second];
    let both = json!(["First", "Second"]);
    assert_eq!(says(&[one], &[two], &all), (true, both.clone(), 0));
    assert_eq!(says(&[], &[one, two], &all), (true, both.clone(), 0));
    // The same body, not recorded in another component, is one too many and stays.
    assert_eq!(says(&[one], &[], &all), (false, json!(["First"]), 0));
    assert_eq!(says(&[], &[], &all), (false, Value::Null, 0));
    // So is one more than the source has in other components.
    let extra = (4, "Extra", 30.0);
    let found = says(&[one], &[two], &[kept, first, second, extra]);
    assert_eq!((found.0, found.1), (false, both));
    // No rebuilt body has the place of the second: only the first goes, and it is told.
    let found = says(&[one], &[two], &[kept, first, extra]);
    assert_eq!((found.0, found.2), (false, 1));
    // A history that takes them away itself has nothing to add.
    assert_eq!(says(&[one], &[two], &[kept]), (true, Value::Null, 0));
}
