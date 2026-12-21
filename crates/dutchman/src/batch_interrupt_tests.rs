//! Synthetic fixture conversion followed by a deliberately blocked pending write.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use std::process::{Child, Stdio};

const HELPER: &str = "batch::interrupt_tests::interrupted_batch_child";
const FOLDER: &str = "DUTCHMAN_INTERRUPTED_BATCH_TEST";

#[test]
fn interrupted_batch_child() {
    let Some(folder) = std::env::var_os(FOLDER) else {
        return;
    };
    let folder = PathBuf::from(folder);
    crate::share_scratch::install_handler().unwrap();
    let journal = folder.join("journal.jsonl");
    let _resume = crate::share_scratch::BatchResume::new(Some(&journal));
    let inputs = folder.join("inputs");
    let output = folder.join("output");
    let options = ConvertOptions {
        preset: crate::choices::Preset::Fast,
        no_verify: true,
        no_memory_check: true,
        ..Default::default()
    };
    convert_all_with_progress(
        &[inputs],
        &output,
        &options,
        &Settings {
            jobs: NonZeroUsize::new(1),
            journal: Some(journal),
            ..Default::default()
        },
        &|input, _| {
            if input.file_stem().is_some_and(|name| name == "second") {
                // Block inside the same atomic writer used by conversions, after bytes
                // have reached disk but before publishing the final output name.
                dutchman_core::safe_output::write_with(&output.join("second.sc"), false, |file| {
                    std::io::Write::write_all(file, b"unfinished synthetic output")?;
                    std::fs::write(folder.join("ready"), [])?;
                    loop {
                        std::thread::park();
                    }
                })
                .unwrap();
            }
        },
    )
    .unwrap();
}

struct Reap(Child);
impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn sigint_keeps_finished_batch_outputs_and_explains_resume() {
    let folder = tempfile::tempdir().unwrap();
    let inputs = folder.path().join("inputs");
    std::fs::create_dir(&inputs).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
    for name in ["first.f3d", "second.f3d"] {
        std::fs::copy(&fixture, inputs.join(name)).unwrap();
    }
    let mut child = Reap(
        dutchman_core::background_command(std::env::current_exe().unwrap())
            .args(["--exact", HELPER, "--nocapture"])
            .env(FOLDER, folder.path())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while !folder.path().join("ready").exists() {
        assert!(child.0.try_wait().unwrap().is_none(), "batch exited early");
        assert!(
            Instant::now() < deadline,
            "batch never reached pending write"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let finished = folder.path().join("output/first.sc");
    let original = std::fs::read(&finished).unwrap();
    assert!(!original.is_empty());
    assert!(dutchman_core::background_command("kill")
        .args(["-INT", &child.0.id().to_string()])
        .status()
        .unwrap()
        .success());
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "SIGINT did not stop the batch");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(130));
    assert_eq!(std::fs::read(&finished).unwrap(), original);
    assert!(std::fs::read_dir(folder.path().join("output"))
        .unwrap()
        .all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")));
    assert!(!folder.path().join("output/second.sc").exists());
    assert_eq!(
        std::fs::read_dir(folder.path().join("output"))
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("second")
            })
            .count(),
        0,
        "pending output was left behind"
    );
    let journal = std::fs::read_to_string(folder.path().join("journal.jsonl")).unwrap();
    let entries: Vec<Value> = journal
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["report"]["ok"], true, "{journal}");
    assert!(entries[0]["report"]["input"]["path"]
        .as_str()
        .unwrap()
        .ends_with("first.f3d"));
    let mut message = String::new();
    std::io::Read::read_to_string(child.0.stderr.as_mut().unwrap(), &mut message).unwrap();
    assert!(message.contains("Conversion interrupted"), "{message}");
    assert!(message.contains("same convert-all command"), "{message}");
    assert!(
        message.contains("same --journal path to resume"),
        "{message}"
    );
}
