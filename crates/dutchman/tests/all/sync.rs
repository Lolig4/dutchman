//! `dutchman sync`: converting again only the sources that changed, and keeping the previous
//! design when that fails.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;
use sha2::{Digest, Sha256};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures")
        .join(name)
}

fn dutchman(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn sha256(path: &Path) -> String {
    Sha256::digest(std::fs::read(path).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn read_record(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// `in/part.f3d` (the unit cube) converted to `out/part.sc` with its link record, in a new
/// scratch folder.
fn converted() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in/part.f3d");
    std::fs::create_dir_all(input.parent().unwrap()).unwrap();
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    std::fs::copy(fixture("generated_unit_cube.f3d"), &input).unwrap();
    let output = dir.path().join("out/part.sc");
    let result = dutchman(&[
        "convert",
        "--json",
        "--no-verify",
        "--solidcraft-version",
        "0.44.1",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(output.with_file_name("part.link.json").is_file());
    (dir, input, output)
}

fn sync(dir: &tempfile::TempDir, extra: &[&str]) -> Output {
    let mut args = vec!["sync", "--no-verify"];
    args.extend_from_slice(extra);
    let out = dir.path().join("out");
    args.push(out.to_str().unwrap());
    dutchman(&args)
}

/// The same design in a different file: every entry copied, and one more that nothing reads, so
/// the source's bytes change and what is converted from it does not.
fn resave(from: &Path, to: &Path) {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(from).unwrap()).unwrap();
    let mut writer = zip::ZipWriter::new(std::fs::File::create(to).unwrap());
    for index in 0..archive.len() {
        writer
            .raw_copy_file(archive.by_index_raw(index).unwrap())
            .unwrap();
    }
    writer
        .start_file(
            "zz-saved-again.txt",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    writer.write_all(b"saved again").unwrap();
    writer.finish().unwrap();
}

/// Compare design entries while allowing timestamps and the resaved source's fingerprint
/// to change. Geometry, names, IDs and the rest of the embedded mark must stay the same.
fn design_without_times(path: &Path) -> Vec<(String, Value)> {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.retain(|key, _| {
                    let key = key.to_ascii_lowercase();
                    !["time", "date", "created", "modified", "saved"]
                        .iter()
                        .any(|word| key.contains(word))
                });
                fields.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut entries = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        let name = entry.name().unwrap().to_string();
        let value = match serde_json::from_slice::<Value>(&bytes) {
            Ok(mut value) => {
                // A resave changes provenance, not geometry or stable IDs.
                if name == "dutchman.json" {
                    value["source"].as_object_mut().unwrap().remove("sha256");
                }
                strip(&mut value);
                value
            }
            Err(_) => Value::String(format!("{} bytes", bytes.len())),
        };
        entries.push((name, value));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn assert_source_mark(output: &Path, input: &Path) {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(output).unwrap()).unwrap();
    let entry = archive.by_name("dutchman.json").unwrap();
    let mark: Value = serde_json::from_reader(entry).unwrap();
    assert_eq!(mark["source"]["sha256"], sha256(input));
}

fn folder_listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn an_unchanged_source_converts_nothing() {
    let _integration_test = crate::parallel_test();
    let (dir, _input, output) = converted();
    let record_path = output.with_file_name("part.link.json");
    let (design, record) = (
        std::fs::read(&output).unwrap(),
        std::fs::read(&record_path).unwrap(),
    );
    let result = sync(&dir, &[]);
    assert!(result.status.success(), "{}", text(&result));
    assert_eq!(text(&result).lines().count(), 1, "{}", text(&result));
    assert!(
        text(&result).starts_with("unchanged part.sc"),
        "{}",
        text(&result)
    );
    // Not even rewritten: a conversion would have changed the record's time.
    assert_eq!(std::fs::read(&output).unwrap(), design);
    assert_eq!(std::fs::read(&record_path).unwrap(), record);
}

#[test]
fn a_changed_source_replaces_the_design_and_keeps_every_name_and_id() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let record_path = output.with_file_name("part.link.json");
    let before = design_without_times(&output);
    let old_record = read_record(&record_path);
    let saved = dir.path().join("saved.f3d");
    resave(&input, &saved);
    std::fs::rename(&saved, &input).unwrap();

    let result = sync(&dir, &[]);
    assert!(result.status.success(), "{}", text(&result));
    assert!(
        text(&result).starts_with("updated part.sc"),
        "{}",
        text(&result)
    );
    assert_source_mark(&output, &input);
    assert_eq!(design_without_times(&output), before);

    let record = read_record(&record_path);
    assert_eq!(record["source"]["sha256"], sha256(&input));
    assert_ne!(record["source"]["sha256"], old_record["source"]["sha256"]);
    assert_eq!(record["output"]["sha256"], sha256(&output));
    assert_eq!(record["source"]["path"], "../in/part.f3d");
    assert_eq!(record["options"], old_record["options"]);
    // No staging folder is left behind.
    assert_eq!(
        folder_listing(&dir.path().join("out")),
        ["part.link.json", "part.sc"]
    );

    let again = sync(&dir, &[]);
    assert!(
        text(&again).starts_with("unchanged part.sc"),
        "{}",
        text(&again)
    );
}

#[test]
fn changes_to_both_copies_name_the_design_and_explain_the_choice() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let saved = dir.path().join("saved.f3d");
    resave(&input, &saved);
    std::fs::rename(&saved, &input).unwrap();

    // Edit the synthetic destination's document while retaining its Dutchman mark.
    let edited = dir.path().join("edited.sc");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&output).unwrap()).unwrap();
    let mut writer = zip::ZipWriter::new(std::fs::File::create(&edited).unwrap());
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        if entry.name().unwrap() == "document.json" {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            bytes.push(b' ');
            writer
                .start_file("document.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&bytes).unwrap();
        } else {
            writer.raw_copy_file(entry).unwrap();
        }
    }
    writer.finish().unwrap();
    drop(archive);
    std::fs::rename(&edited, &output).unwrap();
    let record_path = output.with_file_name("part.link.json");
    let source_before = std::fs::read(&input).unwrap();
    let destination_before = std::fs::read(&output).unwrap();
    let record_before = std::fs::read(&record_path).unwrap();

    for extra in [vec![], vec!["--json"]] {
        let result = sync(&dir, &extra);
        assert!(!result.status.success());
        let message = if extra.is_empty() {
            text(&result)
        } else {
            let event: Value = serde_json::from_str(text(&result).trim()).unwrap();
            assert_eq!(event["event"], "failed");
            event["message"].as_str().unwrap().to_owned()
        };
        // Windows may show the temporary folder under its short (8.3) name.
        let tail = format!("out{}part.sc", std::path::MAIN_SEPARATOR);
        assert!(
            message.contains(output.to_str().unwrap()) || message.contains(&tail),
            "{message}"
        );
        assert!(
            message.contains("Neither copy was overwritten"),
            "{message}"
        );
        assert!(message.contains("To keep the destination"), "{message}");
        assert!(message.contains("different output path"), "{message}");
        assert!(message.contains("To use the source instead"), "{message}");
        assert!(message.contains("back up the destination"), "{message}");
        assert!(message.contains("--replace"), "{message}");
        assert_eq!(std::fs::read(&input).unwrap(), source_before);
        assert_eq!(std::fs::read(&output).unwrap(), destination_before);
        assert_eq!(std::fs::read(&record_path).unwrap(), record_before);
    }
}

#[test]
fn a_failing_conversion_keeps_the_previous_design_and_record() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let record_path = output.with_file_name("part.link.json");
    let (design, record) = (
        std::fs::read(&output).unwrap(),
        std::fs::read(&record_path).unwrap(),
    );
    std::fs::write(&input, [0xffu8; 512]).unwrap();

    let result = sync(&dir, &[]);
    assert!(!result.status.success());
    assert!(
        text(&result).starts_with("failed part.sc"),
        "{}",
        text(&result)
    );
    assert_eq!(std::fs::read(&output).unwrap(), design);
    assert_eq!(std::fs::read(&record_path).unwrap(), record);
    assert_eq!(
        folder_listing(&dir.path().join("out")),
        ["part.link.json", "part.sc"]
    );
}

#[test]
fn a_missing_source_is_reported_and_nothing_changes() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let record_path = output.with_file_name("part.link.json");
    let (design, record) = (
        std::fs::read(&output).unwrap(),
        std::fs::read(&record_path).unwrap(),
    );
    std::fs::remove_file(&input).unwrap();

    let result = sync(&dir, &[]);
    assert!(result.status.success(), "{}", text(&result));
    assert!(
        text(&result).starts_with("source missing part.sc"),
        "{}",
        text(&result)
    );
    assert_eq!(std::fs::read(&output).unwrap(), design);
    assert_eq!(std::fs::read(&record_path).unwrap(), record);
}

/// A second design, `in/other.f3d` converted to `out/other.sc`, beside the one `converted` made.
fn convert_second(dir: &tempfile::TempDir) -> (PathBuf, PathBuf) {
    let input = dir.path().join("in/other.f3d");
    std::fs::copy(fixture("generated_unit_cube.f3d"), &input).unwrap();
    let output = dir.path().join("out/other.sc");
    let result = dutchman(&[
        "convert",
        "--json",
        "--no-verify",
        "--solidcraft-version",
        "0.44.1",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    (input, output)
}

#[test]
fn a_deleted_or_moved_source_is_named_and_the_other_sources_keep_syncing() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let (other_input, other_output) = convert_second(&dir);
    let record_path = output.with_file_name("part.link.json");
    let (design, record) = (
        std::fs::read(&output).unwrap(),
        std::fs::read(&record_path).unwrap(),
    );
    let before = design_without_times(&other_output);
    // One source moves, so it is gone from where the record looks; the other is saved again.
    std::fs::create_dir_all(dir.path().join("moved")).unwrap();
    std::fs::rename(&input, dir.path().join("moved/part.f3d")).unwrap();
    let saved = dir.path().join("saved.f3d");
    resave(&other_input, &saved);
    std::fs::rename(&saved, &other_input).unwrap();

    for round in 0..2 {
        let result = sync(&dir, &[]);
        assert!(result.status.success(), "{}", text(&result));
        let out = text(&result);
        let missing = out
            .lines()
            .find(|line| line.starts_with("source missing part.sc"))
            .unwrap_or_else(|| panic!("{out}"));
        // The line says which source is gone.
        assert!(missing.contains("part.f3d"), "{missing}");
        if round == 0 {
            assert!(out.contains("updated other.sc"), "{out}");
            assert_source_mark(&other_output, &other_input);
            assert_eq!(design_without_times(&other_output), before);
        } else {
            assert!(out.contains("unchanged other.sc"), "{out}");
        }
        // The last converted output and its record are never removed or rewritten.
        assert_eq!(std::fs::read(&output).unwrap(), design);
        assert_eq!(std::fs::read(&record_path).unwrap(), record);
    }
}

#[test]
fn records_are_found_in_subfolders() {
    let _integration_test = crate::parallel_test();
    let (dir, _input, _output) = converted();
    let nested = dir.path().join("out/more/deeper");
    std::fs::create_dir_all(&nested).unwrap();
    for name in ["part.sc", "part.link.json"] {
        std::fs::copy(dir.path().join("out").join(name), nested.join(name)).unwrap();
    }
    // The copy resolves its missing relative source through the stored original path.
    let result = sync(&dir, &["--json"]);
    let events: Vec<Value> = text(&result)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 2, "{}", text(&result));
    let mut seen: Vec<_> = events
        .iter()
        .map(|event| {
            (
                event["path"].as_str().unwrap().replace('\\', "/"),
                event["event"].as_str().unwrap(),
            )
        })
        .collect();
    seen.sort();
    assert_eq!(
        seen,
        [
            ("more/deeper/part.sc".to_owned(), "unchanged"),
            ("part.sc".to_owned(), "unchanged"),
        ]
    );
}

#[test]
fn sync_json_events_match_golden() {
    let _integration_test = crate::parallel_test();
    let (dir, _input, _output) = converted();
    for name in ["changed", "missing"] {
        let input = dir.path().join(format!("in/{name}.f3d"));
        let output = dir.path().join(format!("out/{name}.sc"));
        std::fs::copy(fixture("generated_unit_cube.f3d"), &input).unwrap();
        let result = dutchman(&[
            "convert",
            "--json",
            "--no-verify",
            "--solidcraft-version",
            "0.44.1",
            input.to_str().unwrap(),
            output.to_str().unwrap(),
        ]);
        assert!(result.status.success(), "{}", text(&result));
    }
    // A changed source whose design was edited must be reported without replacing it.
    // This also exercises a failed event without depending on decoder error wording.
    std::fs::write(
        dir.path().join("in/changed.f3d"),
        b"changed synthetic source",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("out/changed.sc"),
        b"edited synthetic design",
    )
    .unwrap();
    std::fs::rename(
        dir.path().join("in/missing.f3d"),
        dir.path().join("missing-away.f3d"),
    )
    .unwrap();
    let out = dir.path().join("out");
    let before: Vec<_> = folder_listing(&out)
        .iter()
        .map(|name| (name.clone(), std::fs::read(out.join(name)).unwrap()))
        .collect();

    let result = sync(&dir, &["--json"]);
    assert_eq!(result.status.code(), Some(1), "{}", text(&result));
    let mut events: Vec<Value> = text(&result)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let root = dir.path().to_string_lossy().replace('\\', "/");
    for event in &mut events {
        assert!(event["elapsed_ms"].is_u64(), "{event}");
        event["elapsed_ms"] = 0.into();
        for field in ["path", "message"] {
            let value = event[field].as_str().unwrap().replace('\\', "/");
            event[field] = value.replace(&root, "<ROOT>").into();
        }
    }
    let expected: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/sync-events.golden.json")).unwrap();
    assert_eq!(events, expected);
    assert_eq!(folder_listing(&out).len(), before.len());
    for (name, bytes) in before {
        assert_eq!(std::fs::read(out.join(name)).unwrap(), bytes);
    }
}

#[test]
fn json_events_carry_the_schema_and_the_conversion_report() {
    let _integration_test = crate::parallel_test();
    let (dir, input, _output) = converted();
    let result = sync(&dir, &["--json"]);
    let lines: Vec<Value> = text(&result)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["schema"], "dutchman.sync-event/1");
    assert_eq!(lines[0]["event"], "unchanged");
    assert_eq!(lines[0]["path"], "part.sc");
    assert!(lines[0]["elapsed_ms"].is_u64());

    let saved = dir.path().join("saved.f3d");
    resave(&input, &saved);
    std::fs::rename(&saved, &input).unwrap();
    let result = sync(&dir, &["--json"]);
    let event: Value = serde_json::from_str(text(&result).lines().next().unwrap()).unwrap();
    assert_eq!(event["schema"], "dutchman.sync-event/1");
    assert_eq!(event["event"], "updated");
    assert_eq!(event["report"]["ok"], true);

    std::fs::write(&input, [0xffu8; 512]).unwrap();
    let result = sync(&dir, &["--json"]);
    let event: Value = serde_json::from_str(text(&result).lines().next().unwrap()).unwrap();
    assert_eq!(event["event"], "failed");
    assert_eq!(event["report"]["ok"], false);
    assert!(!event["message"].as_str().unwrap().is_empty());
}

#[test]
fn the_record_names_the_search_folders_and_options_a_sync_converts_with() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    // Start fresh so the conversion with replay options owns part.sc.
    std::fs::remove_file(&output).unwrap();
    std::fs::remove_file(output.with_file_name("part.link.json")).unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(projects.join("extra")).unwrap();
    let result = dutchman(&[
        "convert",
        "--json",
        "--no-verify",
        "--solidcraft-version",
        "0.44.1",
        "--preset",
        "full",
        "--project",
        projects.to_str().unwrap(),
        "--search",
        projects.join("extra").to_str().unwrap(),
        input.to_str().unwrap(),
        output.to_str().unwrap(),
    ]);
    assert!(result.status.success(), "{}", text(&result));
    let record_path = output.with_file_name("part.link.json");
    let record = read_record(&record_path);
    assert_eq!(record["options"]["project"], "../projects");
    assert_eq!(record["options"]["search"][0], "../projects/extra");

    // A sync converts with them, and the record keeps them.
    let saved = dir.path().join("saved.f3d");
    resave(&input, &saved);
    std::fs::rename(&saved, &input).unwrap();
    let result = sync(&dir, &[]);
    assert!(
        text(&result).starts_with("updated part.sc"),
        "{}",
        text(&result)
    );
    let after = read_record(&record_path);
    assert_eq!(after["options"], record["options"]);
    assert_eq!(after["options"]["preset"], "full");
}

// Budget the whole watch interaction once. A busy runner can pause all file-based
// tests for a minute; requiring its first event within 60s spends the budget before
// the watcher can run. This retains the manual test's original 60s + 120s budget.
const WATCH_TIMEOUT: Duration = Duration::from_secs(180);

// Stop the watcher even when an assertion fails, so it cannot outlive its test.
struct WatchChild(std::process::Child);

impl Drop for WatchChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Lines of `child`'s output, as they come.
fn lines_of(child: &mut std::process::Child) -> mpsc::Receiver<String> {
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    receiver
}

#[test]
fn watching_converts_a_saved_source_once_it_settles() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let before = design_without_times(&output);
    let out = dir.path().join("out");
    let child = Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .args([
            "sync",
            "--watch",
            "--no-verify",
            "--json",
            "--interval",
            "1",
            "--settle",
            "1",
            out.to_str().unwrap(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut child = WatchChild(child);
    let lines = lines_of(&mut child.0);
    let deadline = Instant::now() + WATCH_TIMEOUT;
    let next = || -> Value {
        let line = lines
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("the watch printed no event in time");
        serde_json::from_str(&line).unwrap()
    };

    // At start it reports what it found.
    let first = next();
    assert_eq!(first["schema"], "dutchman.sync-event/1");
    assert_eq!(first["event"], "unchanged");

    let saved = dir.path().join("saved.f3d");
    resave(&input, &saved);
    std::fs::rename(&saved, &input).unwrap();
    let second = next();
    assert_eq!(second["event"], "updated", "{second}");
    assert_eq!(second["path"], "part.sc");
    assert_source_mark(&output, &input);
    assert_eq!(design_without_times(&output), before);
    assert_eq!(
        read_record(&output.with_file_name("part.link.json"))["source"]["sha256"],
        sha256(&input)
    );

    // A save that cannot be converted is reported once, and the design stays.
    let restored = std::fs::read(&input).unwrap();
    let design = std::fs::read(&output).unwrap();
    std::fs::write(&input, [0xffu8; 512]).unwrap();
    let third = next();
    assert_eq!(third["event"], "failed", "{third}");
    assert_eq!(std::fs::read(&output).unwrap(), design);
    assert!(lines.recv_timeout(Duration::from_secs(4)).is_err());

    std::fs::write(&input, &restored).unwrap();
    let recovered = next();
    assert_eq!(recovered["event"], "unchanged", "{recovered}");

    child.0.kill().unwrap();
    child.0.wait().unwrap();
}

#[test]
fn manual_request_updates_a_changed_design_with_auto_update_off() {
    let _integration_test = crate::parallel_test();
    use dutchman::sync::{Observed, Observer, Status, WatchSettings};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    struct Manual {
        requested: bool,
        design: std::path::PathBuf,
        events: mpsc::Sender<Status>,
        progress: mpsc::Sender<u8>,
    }
    impl Observer for Manual {
        fn updating(&mut self, _design: &Path, percent: u8) {
            let _ = self.progress.send(percent);
        }
        fn auto_update(&self) -> bool {
            false
        }
        fn requested(&self, design: &Path) -> bool {
            self.requested && design == self.design
        }
        fn event(&mut self, event: Observed) {
            if event.status == Status::Changed {
                self.requested = true;
            }
            let _ = self.events.send(event.status);
        }
    }
    let (dir, input, output) = converted();
    let saved = dir.path().join("saved.f3d");
    resave(&input, &saved);
    std::fs::rename(&saved, &input).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let (tx, rx) = mpsc::channel();
    let folder = dir.path().join("out");
    let design = output.clone();
    let (progress_tx, progress_rx) = mpsc::channel();
    let deadline = Instant::now() + WATCH_TIMEOUT;
    let thread = std::thread::spawn(move || {
        let mut settings = WatchSettings::new(env!("CARGO_BIN_EXE_dutchman").into());
        settings.interval = Duration::from_millis(20);
        settings.settle = Duration::ZERO;
        settings.no_verify = true;
        dutchman::sync::watch(
            &folder,
            &settings,
            &flag,
            &mut Manual {
                requested: false,
                design,
                events: tx,
                progress: progress_tx,
            },
        )
    });
    let changed = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    let updated = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    stop.store(true, Ordering::Relaxed);
    thread.join().unwrap().unwrap();
    assert_eq!(changed.unwrap(), Status::Changed);
    assert_eq!(updated.unwrap(), Status::Updated);
    assert!(progress_rx
        .try_iter()
        .any(|percent| percent > 0 && percent < 100));
    assert_source_mark(&output, &input);
}

#[test]
fn scan_reports_source_changes_without_updating_design() {
    let _integration_test = crate::parallel_test();
    use dutchman::sync::{scan, ScanStatus};

    let (dir, input, output) = converted();
    let folder = dir.path().join("out");
    let original = std::fs::read(&output).unwrap();
    assert_eq!(scan(&folder)[0].status, ScanStatus::Current);
    std::fs::write(&input, b"changed synthetic source").unwrap();
    assert_eq!(scan(&folder)[0].status, ScanStatus::Changed);
    assert_eq!(std::fs::read(&output).unwrap(), original);
    std::fs::remove_file(&input).unwrap();
    assert_eq!(scan(&folder)[0].status, ScanStatus::Missing);
    std::fs::write(
        output.with_file_name("part.link.json"),
        b"unreadable record",
    )
    .unwrap();
    assert!(matches!(scan(&folder)[0].status, ScanStatus::Unreadable(_)));
}

#[test]
fn an_oversized_record_returns_an_actionable_message() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("synthetic.link.json");
    std::fs::write(&record, vec![b' '; (1 << 20) + 1]).unwrap();
    let entries = dutchman::sync::scan(dir.path());
    assert_eq!(entries.len(), 1);
    assert!(
        matches!(&entries[0].status, dutchman::sync::ScanStatus::Unreadable(why) if why.contains("Convert the source again"))
    );
}

#[test]
fn onshape_is_skipped_even_when_the_snapshot_is_missing() {
    let _integration_test = crate::parallel_test();
    let (dir, _, output) = converted();
    let record = dutchman::link::path_for(&output);
    let mut value = read_record(&record);
    value["source"]["path"] = serde_json::json!("missing.onshape-bundle");
    value["source"]["url"] = serde_json::json!("https://cad.onshape.com/documents/aaaaaaaaaaaaaaaaaaaaaaaa/w/bbbbbbbbbbbbbbbbbbbbbbbb/e/cccccccccccccccccccccccc");
    std::fs::write(&record, serde_json::to_vec(&value).unwrap()).unwrap();
    let before = std::fs::read(&output).unwrap();
    let entries = dutchman::sync::scan(&dir.path().join("out"));
    assert_eq!(entries[0].status, dutchman::sync::ScanStatus::Onshape);
    let once = sync(&dir, &["--json"]);
    assert!(once.status.success());
    assert_eq!(
        serde_json::from_str::<Value>(text(&once).trim()).unwrap()["event"],
        "onshape"
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .args([
            "sync",
            "--watch",
            "--json",
            "--interval",
            "1",
            "--settle",
            "0",
        ])
        .arg(dir.path().join("out"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lines = lines_of(&mut child);
    let first: Value =
        serde_json::from_str(&lines.recv_timeout(Duration::from_secs(30)).unwrap()).unwrap();
    assert_eq!(first["event"], "onshape");
    assert!(lines.recv_timeout(Duration::from_secs(2)).is_err());
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(std::fs::read(&output).unwrap(), before);
    assert_eq!(read_record(&record), value);
}

#[test]
fn default_and_explicit_targets_survive_sync() {
    let _integration_test = crate::parallel_test();
    for version in [None, Some("0.44.1")] {
        let (dir, input, output) = converted();
        let mut args = vec!["convert", "--no-verify"];
        if let Some(version) = version {
            args.extend(["--solidcraft-version", version]);
        }
        args.extend([input.to_str().unwrap(), output.to_str().unwrap()]);
        // Keep the automatic target independent of the installed CLI's probe timing.
        let cli = dir.path().join("solidcraft-cli");
        std::fs::write(&cli, "#!/bin/sh\necho 'solidcraft-cli 0.46.0'\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let converted = Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .args(&args)
            .env("SOLIDCRAFT_CLI", &cli)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(converted.status.success(), "{}", text(&converted));
        let record_path = dutchman::link::path_for(&output);
        let target = read_record(&record_path)["options"]["solidcraft_version"].clone();
        // Older records saved the display minor for the default target.
        if version.is_none() {
            let mut record = read_record(&record_path);
            let full = target.as_str().unwrap();
            record["options"]["solidcraft_version"] = full.rsplit_once('.').unwrap().0.into();
            std::fs::write(&record_path, serde_json::to_vec(&record).unwrap()).unwrap();
        }
        resave(&fixture("generated_unit_cube.f3d"), &input);
        let result = sync(&dir, &[]);
        assert!(result.status.success(), "{}", text(&result));
        assert!(text(&result).contains("updated"), "{}", text(&result));
        assert_eq!(
            read_record(&record_path)["options"]["solidcraft_version"],
            target
        );
    }
}

/// Explicit stress run: no failed round is retried.
#[test]
#[ignore = "runs the watcher regressions 50 times serially and 50 times concurrently"]
fn watcher_stress_50_serial_and_parallel() {
    let _integration_test = crate::parallel_test();
    // Each delegated test holds its own phase guard, including on scoped threads.
    for round in 1..=50 {
        watching_converts_a_saved_source_once_it_settles();
        manual_request_updates_a_changed_design_with_auto_update_off();
        eprintln!("Sync serial round {round}/50 passed");
    }
    for round in 1..=50 {
        std::thread::scope(|scope| {
            scope.spawn(watching_converts_a_saved_source_once_it_settles);
            scope.spawn(manual_request_updates_a_changed_design_with_auto_update_off);
            scope.spawn(an_unchanged_source_converts_nothing);
        });
        eprintln!("Sync parallel round {round}/50 passed");
    }
}

#[test]
fn link_record_moved_source_explains_how_to_recover() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let record = dutchman::link::path_for(&output);
    let before = (
        std::fs::read(&output).unwrap(),
        std::fs::read(&record).unwrap(),
    );
    std::fs::rename(&input, input.with_file_name("moved.f3d")).unwrap();
    let result = sync(&dir, &["--json"]);
    assert!(result.status.success());
    let event: Value = serde_json::from_str(text(&result).trim()).unwrap();
    assert_eq!(event["event"], "source_missing");
    let message = event["message"].as_str().unwrap();
    assert!(message.contains("part.f3d"), "{message}");
    assert!(message.contains("Restore the source there or convert it again"));
    assert_eq!(std::fs::read(&output).unwrap(), before.0);
    assert_eq!(std::fs::read(&record).unwrap(), before.1);
}

#[test]
fn link_record_older_schema_can_update_a_design() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let record = dutchman::link::path_for(&output);
    // Synthetic predecessor: only the path and digest are needed for comparison.
    let mut value = read_record(&record);
    value["schema"] = "dutchman.link/0".into();
    for field in ["size", "modified", "read_at", "original_path"] {
        value["source"].as_object_mut().unwrap().remove(field);
    }
    std::fs::write(&record, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(text(&sync(&dir, &[])).starts_with("unchanged part.sc"));
    let saved = dir.path().join("saved.f3d");
    resave(&input, &saved);
    std::fs::rename(saved, &input).unwrap();
    let result = sync(&dir, &[]);
    assert!(result.status.success(), "{}", text(&result));
    assert!(text(&result).starts_with("updated part.sc"));
    assert_source_mark(&output, &input);
    assert_eq!(read_record(&record)["schema"], dutchman::link::SCHEMA);
}

#[cfg(unix)]
#[test]
fn link_record_unreadable_source_preserves_design_and_explains_permissions() {
    let _integration_test = crate::parallel_test();
    use std::os::unix::fs::PermissionsExt;

    let (dir, input, output) = converted();
    let record = dutchman::link::path_for(&output);
    let before = (
        std::fs::read(&output).unwrap(),
        std::fs::read(&record).unwrap(),
    );
    let permissions = std::fs::metadata(&input).unwrap().permissions();
    std::fs::set_permissions(&input, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Privileged runners bypass mode bits; do not claim to exercise a denial there.
    let denied = std::fs::File::open(&input).is_err();
    let result = sync(&dir, &["--json"]);
    std::fs::set_permissions(&input, permissions).unwrap();
    if !denied {
        eprintln!("Permission-denial case requires a runner without read bypass privileges");
        return;
    }
    assert!(!result.status.success());
    let event: Value = serde_json::from_str(text(&result).trim()).unwrap();
    assert_eq!(event["event"], "failed");
    let message = event["message"].as_str().unwrap();
    assert!(message.contains("Cannot read source"), "{message}");
    assert!(message.contains("Check its permissions and try sync again"));
    assert_eq!(std::fs::read(&output).unwrap(), before.0);
    assert_eq!(std::fs::read(&record).unwrap(), before.1);
    assert!(text(&sync(&dir, &[])).starts_with("unchanged part.sc"));
}

#[test]
fn link_records_sharing_a_source_both_update() {
    let _integration_test = crate::parallel_test();
    let (dir, input, output) = converted();
    let second = output.with_file_name("second.sc");
    let result = dutchman(&[
        "convert",
        "--no-verify",
        "--solidcraft-version",
        "0.44.1",
        input.to_str().unwrap(),
        second.to_str().unwrap(),
    ]);
    assert!(result.status.success(), "{}", text(&result));
    let saved = dir.path().join("saved.f3d");
    resave(&input, &saved);
    std::fs::rename(saved, &input).unwrap();
    let result = sync(&dir, &["--json"]);
    assert!(result.status.success(), "{}", text(&result));
    let events: Vec<Value> = text(&result)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 2);
    let mut paths = Vec::new();
    for event in events {
        assert_eq!(event["event"], "updated");
        paths.push(event["path"].as_str().unwrap().to_owned());
    }
    paths.sort();
    assert_eq!(paths, ["part.sc", "second.sc"]);
    for design in [&output, &second] {
        assert_source_mark(design, &input);
        assert_eq!(
            read_record(&dutchman::link::path_for(design))["source"]["sha256"],
            sha256(&input)
        );
    }
}
