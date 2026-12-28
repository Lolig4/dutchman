//! Synthetic histories and hosts: transport speed must never choose a prefix.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[derive(Debug)]
struct Host {
    delay: Duration,
    stop: AtomicBool,
    reason: &'static str,
}
impl SolidCraftEvaluator for Host {
    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        std::thread::sleep(self.delay);
        if self.stop.load(Ordering::Relaxed) && timeout != Duration::MAX {
            return Err(self.reason.to_owned());
        }
        historical_profiles::tests::Measurement {
            tie: false,
            unavailable: false,
        }
        .evaluate(design, timeout, label)
    }
    fn run(&self, _: &[u8], _: &[Value], timeout: Duration, _: &str) -> Result<Vec<Value>, String> {
        std::thread::sleep(self.delay);
        if self.stop.load(Ordering::Relaxed) && timeout != Duration::MAX {
            return Err(self.reason.to_owned());
        }
        Err("synthetic host has no script transport".to_owned())
    }
}

#[test]
fn complete_design_bytes_do_not_depend_on_evaluator_speed() {
    let model = historical_profiles::tests::model();
    let mut baseline = None;
    for delay in [Duration::ZERO, Duration::from_millis(2)] {
        let writer = SolidCraftWriter::new().evaluator(Arc::new(Host {
            delay,
            stop: AtomicBool::new(false),
            reason: "unused",
        }));
        for _ in 0..8 {
            let mut bytes = Vec::new();
            writer
                .write(&model, &mut bytes, &mut Report::default())
                .unwrap();
            if let Some(expected) = &baseline {
                assert_eq!(&bytes, expected);
            } else {
                baseline = Some(bytes);
            }
        }
    }
}

#[test]
fn verification_limits_keep_the_design_and_do_not_poison_the_next_conversion() {
    let model = historical_profiles::tests::model();
    for reason in [
        "SolidCraft timed out",
        "History check stopped: the computer was running low on memory",
    ] {
        let host = Arc::new(Host {
            delay: Duration::ZERO,
            stop: AtomicBool::new(true),
            reason,
        });
        let writer = SolidCraftWriter::new().evaluator(host.clone());
        for _ in 0..4 {
            let mut bytes = Vec::new();
            let mut report = Report::default();
            writer.write(&model, &mut bytes, &mut report).unwrap();
            assert!(!bytes.is_empty());
            assert!(report.verification_checks().last().unwrap()["reason"]
                .as_str()
                .unwrap()
                .contains(reason));
            let previous = bytes.clone();
            bytes.clear();
            host.stop.store(false, Ordering::Relaxed);
            writer
                .write(&model, &mut bytes, &mut Report::default())
                .unwrap();
            assert_eq!(bytes, previous);
            host.stop.store(true, Ordering::Relaxed);
        }
    }
}

#[test]
fn verification_timeout_settings_do_not_change_the_built_archive() {
    let model = historical_profiles::tests::model();
    let mut baseline = None;
    for timeout in [DEFAULT_TIMEOUT, Duration::ZERO] {
        let writer = SolidCraftWriter::new()
            .timeout(timeout)
            .evaluator(Arc::new(Host {
                delay: Duration::ZERO,
                stop: AtomicBool::new(false),
                reason: "unused",
            }));
        let mut bytes = Vec::new();
        writer
            .write(&model, &mut bytes, &mut Report::default())
            .unwrap();
        if let Some(expected) = &baseline {
            assert_eq!(&bytes, expected);
        } else {
            baseline = Some(bytes);
        }
    }
}

#[derive(Debug)]
struct DeadlineHost {
    slow: bool,
    asked: std::sync::Mutex<Vec<usize>>,
}
impl SolidCraftEvaluator for DeadlineHost {
    fn supports_measured_rollbacks(&self) -> bool {
        true
    }
    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        historical_profiles::tests::Measurement {
            tie: true,
            unavailable: false,
        }
        .evaluate(design, timeout, label)
    }
    fn run(
        &self,
        _: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        if timeout == Duration::MAX {
            return Err("no construction scripts expected".to_owned());
        }
        assert_eq!(label, "saved design checkpoints");
        self.asked.lock().unwrap().push(commands.len());
        // All in one run, and the second batch, which has fewer than the most features.
        if self.slow && commands.len() != 128 {
            std::thread::sleep(timeout + Duration::from_millis(1));
            return Err("SolidCraft timed out during a checkpoint".to_owned());
        }
        Ok(commands
            .iter()
            .map(|_| {
                serde_json::json!({"timeline":[],"bodies":[{"name":"Body","volume_mm3":1000.0,
                    "area_mm2":600.0,"bbox":{"min":[0.0,0.0,0.0],"max":[10.0,10.0,10.0]}}]})
            })
            .collect())
    }
}

#[test]
fn a_deadline_mid_verification_preserves_bytes_and_previously_checked_features() {
    let mut model = historical_profiles::tests::model();
    let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
    // Repeated joins of the same square leave one 10 mm cube throughout.
    // Remove the historical-profile fixture's unused concentric circles.
    wire["model"]["sketches"][0]["profiles"]
        .as_array_mut()
        .unwrap()
        .truncate(1);
    wire["model"]["sketch_entities"]
        .as_array_mut()
        .unwrap()
        .retain(|entity| entity["geometry"]["kind"] != "circle");
    let base = wire["model"]["features"][1].clone();
    wire["model"]["features"]
        .as_array_mut()
        .unwrap()
        .truncate(2);
    for i in 3..=70 {
        let mut feature = base.clone();
        feature["definition"]["value"]["value"]["op"] = serde_json::json!("join");
        feature["id"] = serde_json::json!(format!("synthetic:model:feature#{i}"));
        feature["ordinal"] = serde_json::json!(i - 1);
        feature["name"] = serde_json::json!(format!("Synthetic block {i}"));
        wire["model"]["features"]
            .as_array_mut()
            .unwrap()
            .push(feature);
    }
    model.ir = crate::testing::design::legacy::from_value(wire).unwrap();
    let mut baseline = None;
    for slow in [false, true] {
        let host = Arc::new(DeadlineHost {
            slow,
            asked: std::sync::Mutex::default(),
        });
        let writer = SolidCraftWriter::new()
            .evaluator(host.clone())
            .opening_timeout(Duration::from_millis(500));
        let mut bytes = Vec::new();
        let mut report = Report::default();
        writer.write(&model, &mut bytes, &mut report).unwrap();
        assert!(!bytes.is_empty());
        if let Some(expected) = &baseline {
            assert_eq!(&bytes, expected);
        } else {
            baseline = Some(bytes);
        }
        let evidence = report.verification_checks().last().unwrap();
        assert_eq!(evidence["kind"], "saved_design_replay");
        if slow {
            assert_eq!(evidence["status"], "incomplete");
            assert!(evidence["reason"].as_str().unwrap().contains("time limit"));
            let rows = evidence["features"].as_array().unwrap();
            assert!(rows.iter().take(64).all(|row| row["status"] == "checked"));
            assert!(rows
                .iter()
                .skip(64)
                .all(|row| row["status"] == "not_checked"));
            assert!(report
                .outcome()
                .unwrap()
                .features
                .iter()
                .all(|f| f.status == FeatureStatus::Mapped));
        } else {
            assert_eq!(evidence["status"], "complete");
            // The opening and all steps are asked of one run.
            let checked = evidence["features"].as_array().unwrap().len();
            assert_eq!(*host.asked.lock().unwrap(), [1 + 2 * checked]);
        }
    }
}

#[derive(Debug)]
struct UnavailableProof;
impl SolidCraftEvaluator for UnavailableProof {
    fn evaluate(&self, _: &[u8], _: Duration, _: &str) -> Result<Value, String> {
        Err("SolidCraft timed out while resolving a profile".to_owned())
    }
    fn run(&self, _: &[u8], _: &[Value], _: Duration, _: &str) -> Result<Vec<Value>, String> {
        Err("SolidCraft timed out while resolving a profile".to_owned())
    }
}

#[test]
fn unavailable_proofs_do_not_discard_a_completed_fallback_archive() {
    let writer = SolidCraftWriter::new().evaluator(Arc::new(UnavailableProof));
    let mut bytes = Vec::new();
    let mut report = Report::default();
    writer
        .write(
            &historical_profiles::tests::model(),
            &mut bytes,
            &mut report,
        )
        .unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let document: Value =
        serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
    assert!(document["features"].is_array());
    let evidence = report.verification_checks().last().unwrap();
    assert_eq!(evidence["status"], "incomplete");
    assert!(evidence["reason"].as_str().unwrap().contains("time limit"));
}
