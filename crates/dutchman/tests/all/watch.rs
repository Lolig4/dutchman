// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime};

/// How long a running service may take to write a file. The wait ends as soon as the file is
/// there, so a long cap only matters on a busy machine, where 15 s was not always enough.
const FILE_WAIT: Duration = Duration::from_secs(60);

fn cube(path: &Path) {
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../dutchman-core/tests/fixtures/generated_unit_cube.f3d"
        ),
        path,
    )
    .unwrap();
}

fn watch(input: &Path, output: &Path, settle: &str) -> Output {
    Drained::spawn(
        Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .arg("watch")
            .arg(input)
            .arg("--out-dir")
            .arg(output)
            .args([
                "--once",
                "--settle",
                settle,
                "--no-verify",
                "--json",
                "--jobs",
                "2",
            ]),
    )
    .output()
}

/// A running service whose stdout and stderr are read while it runs. Read only at the end,
/// a pipe can fill (8 KiB on a machine short of pipe buffers) and block the service on its
/// next progress line, so it never writes what the test waits for.
struct Drained {
    child: std::process::Child,
    stdout: Option<std::thread::JoinHandle<Vec<u8>>>,
    stderr: Option<std::thread::JoinHandle<Vec<u8>>>,
    /// Stdout so far, for waiting on an event line before stopping the service.
    seen: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}

impl Drained {
    fn spawn(command: &mut Command) -> Self {
        use std::io::Read;
        use std::process::Stdio;
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        fn read(
            mut pipe: impl Read + Send + 'static,
            seen: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        ) -> std::thread::JoinHandle<Vec<u8>> {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = pipe.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&chunk[..n]);
                    seen.lock().unwrap().extend_from_slice(&chunk[..n]);
                }
                bytes
            })
        }
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stdout = read(child.stdout.take().unwrap(), seen.clone());
        let stderr = read(child.stderr.take().unwrap(), Default::default());
        Drained {
            child,
            stdout: Some(stdout),
            stderr: Some(stderr),
            seen,
        }
    }

    /// How many stdout lines so far contain `text`.
    fn stdout_lines_with(&self, text: &str) -> usize {
        let seen = self.seen.lock().unwrap();
        String::from_utf8_lossy(&seen)
            .lines()
            .filter(|line| line.contains(text))
            .count()
    }

    /// Waits for the service to end and returns everything it wrote.
    fn output(mut self) -> Output {
        let exited = wait_until(FILE_WAIT, || self.child.try_wait().unwrap().is_some());
        if !exited {
            self.child.kill().unwrap();
        }
        let status = self.child.wait().unwrap();
        assert!(exited, "watch did not exit within {FILE_WAIT:?}");
        Output {
            status,
            stdout: self.stdout.take().unwrap().join().unwrap(),
            stderr: self.stderr.take().unwrap().join().unwrap(),
        }
    }
}

impl Drop for Drained {
    fn drop(&mut self) {
        // Also stop the service if an assertion or filesystem operation panics.
        if self.child.try_wait().unwrap().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn wait_until(timeout: Duration, mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while !ready() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

fn events(output: &Output) -> Vec<serde_json::Value> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn nested_conversion_hash_restart_and_changed_content() {
    let _integration_test = crate::exclusive_test();
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir_all(inbox.join("nested")).unwrap();
    let input = inbox.join("nested/cube.f3d");
    cube(&input);
    let first = watch(&inbox, &out, "0");
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert_eq!(events(&first)[0]["event"], "converted");
    assert_eq!(events(&first)[0]["schema"], "dutchman.watch-event/1");
    assert!(events(&first)
        .iter()
        .all(|event| event["schema"] == "dutchman.watch-event/1"));
    let progress: Vec<serde_json::Value> = std::str::from_utf8(&first.stderr)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(!progress.is_empty());
    assert!(progress
        .iter()
        .all(|event| event["schema"] == "dutchman.progress/1"));
    assert_eq!(progress.last().unwrap()["designs_read"], 1);
    assert_eq!(progress.last().unwrap()["stage"], "write");
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("nested/cube.report.json")).unwrap())
            .unwrap();
    assert_eq!(report["schema"], "dutchman.convert/1");
    assert_eq!(
        report["output"]["path"],
        std::fs::canonicalize(out.join("nested/cube.sc"))
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert!(out.join("nested/cube.sc").is_file());
    assert!(events(&watch(&inbox, &out, "0")).is_empty());
    std::fs::File::options()
        .write(true)
        .open(&input)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1)),
        )
        .unwrap();
    assert!(events(&watch(&inbox, &out, "0")).is_empty());
    // Trailing bytes change the content identity without changing the ZIP's design.
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&input)
        .unwrap()
        .write_all(b"changed")
        .unwrap();
    let changed = watch(&inbox, &out, "0");
    assert!(
        changed.status.success(),
        "{}",
        String::from_utf8_lossy(&changed.stderr)
    );
    assert_eq!(events(&changed)[0]["event"], "converted");
    assert!(events(&watch(&inbox, &out, "0")).is_empty());
}

#[test]
fn ignored_uploads_and_recent_or_future_modifications_are_not_ready() {
    let _integration_test = crate::exclusive_test();
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir_all(inbox.join(".hidden")).unwrap();
    for name in [
        "cube.f3d",
        ".secret.f3d",
        "~$cube.f3d",
        "cube.f3d.part",
        "cube.tmp",
        "cube.crdownload",
        "unknown.xyz",
        ".hidden/cube.f3d",
    ] {
        cube(&inbox.join(name));
    }
    let future = SystemTime::now() + Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(inbox.join("cube.f3d"))
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(future))
        .unwrap();
    assert!(events(&watch(&inbox, &out, "10")).is_empty());
    std::fs::File::options()
        .write(true)
        .open(inbox.join("cube.f3d"))
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(SystemTime::now()))
        .unwrap();
    assert!(events(&watch(&inbox, &out, "10")).is_empty());
    assert!(!out.join("cube.sc").exists());
}

#[test]
fn failure_is_recorded_once_and_unrelated_outputs_are_protected() {
    let _integration_test = crate::exclusive_test();
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(inbox.join("broken.f3d"), b"synthetic unreadable archive").unwrap();
    cube(&inbox.join("cube.f3d"));
    std::fs::write(out.join("cube.sc"), b"unrelated").unwrap();
    let first = watch(&inbox, &out, "0");
    assert_eq!(first.status.code(), Some(1));
    let lines = events(&first);
    assert!(lines
        .iter()
        .any(|e| e["event"] == "failed" && e["path"] == "broken.f3d"));
    assert!(lines
        .iter()
        .any(|e| e["event"] == "skipped" && e["path"] == "cube.f3d"));
    let failure: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("broken.failed.json")).unwrap()).unwrap();
    assert_eq!(failure["ok"], false);
    assert!(failure["error"]["message"].is_string());
    assert_eq!(std::fs::read(out.join("cube.sc")).unwrap(), b"unrelated");
    let again = watch(&inbox, &out, "0");
    assert!(again.status.success());
    assert!(events(&again).is_empty());
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn read_only_inbox_and_modified_owned_output_are_protected() {
    let _integration_test = crate::exclusive_test();
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    let input = inbox.join("cube.f3d");
    cube(&input);
    std::fs::set_permissions(&input, std::fs::Permissions::from_mode(0o444)).unwrap();
    std::fs::set_permissions(&inbox, std::fs::Permissions::from_mode(0o555)).unwrap();
    let result = watch(&inbox, &out, "0");
    std::fs::set_permissions(&inbox, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&input, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(result.status.success());
    assert_eq!(std::fs::read_dir(&inbox).unwrap().count(), 1);
    std::fs::write(out.join("cube.sc"), b"edited externally").unwrap();
    std::fs::write(&input, b"different synthetic input").unwrap();
    // Failure sidecars can still be written, but the existing design is retained.
    assert_eq!(watch(&inbox, &out, "0").status.code(), Some(1));
    assert_eq!(
        std::fs::read(out.join("cube.sc")).unwrap(),
        b"edited externally"
    );
}

#[test]
fn a_scan_larger_than_the_worker_pool_finishes() {
    let _integration_test = crate::exclusive_test();
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    for n in 0..5 {
        cube(&inbox.join(format!("cube{n}.f3d")));
    }
    let result = watch(&inbox, &out, "0");
    assert!(result.status.success());
    assert_eq!(events(&result).len(), 5);
}

#[cfg(unix)]
#[test]
fn output_symlinks_and_outputs_inside_the_inbox_never_write_to_it() {
    let _integration_test = crate::exclusive_test();
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir_all(inbox.join("nested")).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    cube(&inbox.join("nested/cube.f3d"));
    symlink(inbox.join("nested"), out.join("nested")).unwrap();
    let result = watch(&inbox, &out, "0");
    assert!(result.status.success());
    assert_eq!(events(&result)[0]["event"], "skipped");
    assert_eq!(std::fs::read_dir(inbox.join("nested")).unwrap().count(), 1);
    assert!(!watch(&inbox, &inbox.join("must-not-exist"), "0")
        .status
        .success());
    assert!(!inbox.join("must-not-exist").exists());
}

#[cfg(unix)]
#[test]
fn polling_settles_changes_and_sigterm_saves_state() {
    let _integration_test = crate::exclusive_test();
    use std::time::Instant;
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    let mut service = Drained::spawn(
        Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .arg("watch")
            .arg(&inbox)
            .arg("--out-dir")
            .arg(&out)
            .args(["--interval", "1", "--settle", "1", "--no-verify", "--json"]),
    );
    let input = inbox.join("cube.f3d");
    cube(&input);
    // A copy that keeps its source's old modification time still waits a settle period.
    std::fs::File::options()
        .write(true)
        .open(&input)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    // Keep changing both size and mtime while the service is polling.
    use std::io::Write;
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(200));
        std::fs::OpenOptions::new()
            .append(true)
            .open(&input)
            .unwrap()
            .write_all(b"x")
            .unwrap();
        assert!(!out.join("cube.sc").exists());
    }
    let deadline = Instant::now() + FILE_WAIT;
    while !out.join("cube.report.json").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let converted = out.join("cube.report.json").exists();
    Command::new("kill")
        .args(["-TERM", &service.child.id().to_string()])
        .status()
        .unwrap();
    let deadline = Instant::now() + FILE_WAIT;
    while service.child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let exited = service.child.try_wait().unwrap().is_some();
    if !exited {
        service.child.kill().unwrap();
    }
    let result = service.output();
    assert!(converted, "{}", String::from_utf8_lossy(&result.stderr));
    assert!(
        exited,
        "watch was still running {} s after SIGTERM\nstderr:\n{}",
        FILE_WAIT.as_secs(),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        result.status.success(),
        "watch exited with {} after SIGTERM\nstderr:\n{}",
        result.status,
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(events(&result).len(), 1);
    assert!(events(&watch(&inbox, &out, "0")).is_empty());
}

#[test]
fn alternate_format_and_unrelated_report_sidecars() {
    let _integration_test = crate::exclusive_test();
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    std::fs::create_dir(&out).unwrap();
    cube(&inbox.join("cube.f3d"));
    std::fs::write(out.join("cube.report.json"), b"unrelated report").unwrap();
    let skipped = watch(&inbox, &out, "0");
    assert!(skipped.status.success());
    assert_eq!(events(&skipped)[0]["event"], "skipped");
    assert!(!out.join("cube.sc").exists());
    assert_eq!(
        std::fs::read(out.join("cube.report.json")).unwrap(),
        b"unrelated report"
    );
    let macros = root.path().join("macros");
    let converted = Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .arg("watch")
        .arg(&inbox)
        .arg("--out-dir")
        .arg(&macros)
        .args(["--once", "--settle", "0", "--to", "freecad", "--json"])
        .output()
        .unwrap();
    assert!(converted.status.success());
    assert!(macros.join("cube.FCMacro").exists());
    assert_eq!(
        events(&converted)[0]["report"]["output"]["format"],
        "freecad-macro/1"
    );
}

#[test]
fn a_hard_restart_reuses_saved_hashes() {
    let _integration_test = crate::exclusive_test();
    use std::time::Instant;
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    cube(&inbox.join("cube.f3d"));
    let mut service = Drained::spawn(
        Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .arg("watch")
            .arg(&inbox)
            .arg("--out-dir")
            .arg(&out)
            .args(["--interval", "1", "--settle", "0", "--no-verify", "--json"]),
    );
    let deadline = Instant::now() + FILE_WAIT;
    while !out.join(".dutchman-watch.json").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let saved = out.join(".dutchman-watch.json").exists();
    service.child.kill().unwrap();
    let stopped = service.output();
    assert!(saved, "{}", String::from_utf8_lossy(&stopped.stderr));
    let restarted = watch(&inbox, &out, "0");
    assert!(
        restarted.status.success(),
        "{}",
        String::from_utf8_lossy(&restarted.stderr)
    );
    assert!(events(&restarted).is_empty());
}

#[test]
fn a_later_same_stem_input_cannot_replace_another_inputs_design() {
    let _integration_test = crate::exclusive_test();
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../dutchman-core/tests/fixtures/synthetic_cube.ipt"
        ),
        inbox.join("cube.ipt"),
    )
    .unwrap();
    assert!(watch(&inbox, &out, "0").status.success());
    let design = std::fs::read(out.join("cube.sc")).unwrap();
    let report = std::fs::read(out.join("cube.report.json")).unwrap();
    // This sorts before the existing input and would otherwise take its output name.
    cube(&inbox.join("cube.f3d"));
    let result = watch(&inbox, &out, "0");
    assert!(result.status.success());
    assert_eq!(events(&result).len(), 1);
    assert_eq!(events(&result)[0]["event"], "skipped");
    assert_eq!(std::fs::read(out.join("cube.sc")).unwrap(), design);
    assert_eq!(std::fs::read(out.join("cube.report.json")).unwrap(), report);
}

#[test]
fn a_published_design_gets_a_link_record_naming_its_inbox_file() {
    let _integration_test = crate::exclusive_test();
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir_all(inbox.join("nested")).unwrap();
    cube(&inbox.join("nested/cube.f3d"));
    let first = watch(&inbox, &out, "0");
    assert!(first.status.success());
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("nested/cube.link.json")).unwrap()).unwrap();
    assert_eq!(record["schema"], "dutchman.link/1");
    assert_eq!(record["source"]["path"], "../../in/nested/cube.f3d");
    assert_eq!(record["output"]["file"], "cube.sc");
    let state = std::fs::read_to_string(out.join(".dutchman-watch.json")).unwrap();
    // The watch state keeps native paths (backslashes on Windows, escaped in JSON).
    let owned = std::path::Path::new("nested").join("cube.link.json");
    let owned = serde_json::to_string(&owned.to_string_lossy()).unwrap();
    assert!(state.contains(owned.trim_matches('"')), "{state}");
    // Nothing from the staging folder is left behind.
    let names: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(names
        .iter()
        .all(|name| !name.to_string_lossy().starts_with(".tmp")));
}

// These inputs are built here; no external CAD files are needed for inbox lifecycle tests.
fn small_design(path: &Path) {
    std::fs::write(path, b"cube([2, 3, 4]);\n").unwrap();
}

#[test]
fn inbox_polling_waits_for_size_changes_and_handles_rename_and_deletion() {
    let _integration_test = crate::parallel_test();
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    let growing = inbox.join("growing.scad");
    let deleted = inbox.join("deleted.scad");
    small_design(&growing);
    small_design(&deleted);
    let mut service = Drained::spawn(
        Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .arg("watch")
            .arg(&inbox)
            .arg("--out-dir")
            .arg(&out)
            .args(["--interval", "1", "--settle", "3", "--no-verify", "--json"]),
    );
    // Output creation precedes the first scan. Keep writing for several polls and preserve
    // an old mtime so size changes, rather than file age, must restart the settle timer.
    assert!(wait_until(FILE_WAIT, || out.is_dir()));
    for n in 0..8 {
        std::fs::OpenOptions::new()
            .append(true)
            .open(&growing)
            .unwrap()
            .write_all(b"// still writing\n")
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&growing)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        if n == 1 {
            std::fs::remove_file(&deleted).unwrap();
        }
        std::thread::sleep(Duration::from_millis(500));
        assert!(!out.join("growing.sc").exists());
        assert!(!out.join("growing.failed.json").exists());
    }
    // A completed file enters through a rename; its name must survive in paths and events.
    let staged = root.path().join("upload.part");
    small_design(&staged);
    let name = "pièce 日本語 with spaces.scad";
    std::fs::rename(&staged, inbox.join(name)).unwrap();
    let finished = wait_until(FILE_WAIT, || {
        out.join("growing.report.json").exists()
            && out.join("pièce 日本語 with spaces.report.json").exists()
    });
    // The report file can appear before its event line reaches stdout; on Windows a kill
    // right then loses the line. Wait for both events before stopping the service.
    let announced = wait_until(FILE_WAIT, || {
        service.stdout_lines_with("\"event\":\"converted\"") >= 2
    });
    service.child.kill().unwrap();
    let result = service.output();
    assert!(finished, "{}", String::from_utf8_lossy(&result.stderr));
    assert!(announced, "{}", String::from_utf8_lossy(&result.stderr));
    let lines = events(&result);
    assert_eq!(lines.len(), 2, "{lines:?}");
    for path in ["growing.scad", name] {
        assert!(lines
            .iter()
            .any(|e| e["path"] == path && e["event"] == "converted"));
    }
    assert!(!out.join("deleted.sc").exists());
    assert!(!out.join("deleted.failed.json").exists());
    assert!(!out.join("deleted.report.json").exists());
    assert!(events(&watch(&inbox, &out, "0")).is_empty());
}

#[test]
fn inbox_same_stem_different_extensions_keep_separate_results() {
    let _integration_test = crate::parallel_test();
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    // One succeeds and one fails: neither result may overwrite the other's sidecars.
    small_design(&inbox.join("part.scad"));
    std::fs::write(inbox.join("part.f3d"), b"synthetic unreadable archive").unwrap();
    let result = watch(&inbox, &out, "0");
    assert_eq!(result.status.code(), Some(1));
    let lines = events(&result);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines
        .iter()
        .any(|e| e["path"] == "part.scad" && e["event"] == "converted"));
    assert!(lines
        .iter()
        .any(|e| e["path"] == "part.f3d" && e["event"] == "failed"));
    assert!(out.join("part.failed.json").exists());
    assert!(out.join("part-2.sc").exists());
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("part-2.report.json")).unwrap()).unwrap();
    assert_eq!(report["ok"], true);
    let again = watch(&inbox, &out, "0");
    assert!(again.status.success());
    assert!(events(&again).is_empty());
}

#[cfg(unix)]
#[test]
fn sigterm_after_a_failed_conversion_exits_successfully() {
    let _integration_test = crate::parallel_test();
    use std::time::Instant;
    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    std::fs::write(inbox.join("broken.f3d"), b"synthetic unreadable archive").unwrap();
    let mut service = Drained::spawn(
        Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .arg("watch")
            .arg(&inbox)
            .arg("--out-dir")
            .arg(&out)
            .args(["--interval", "1", "--settle", "0", "--json"]),
    );
    let deadline = Instant::now() + FILE_WAIT;
    while !out.join("broken.failed.json").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let failed = out.join("broken.failed.json").exists();
    assert!(Command::new("kill")
        .args(["-TERM", &service.child.id().to_string()])
        .status()
        .unwrap()
        .success());
    let deadline = Instant::now() + FILE_WAIT;
    while service.child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let exited = service.child.try_wait().unwrap().is_some();
    if !exited {
        service.child.kill().unwrap();
    }
    let result = service.output();
    assert!(failed, "{}", String::from_utf8_lossy(&result.stderr));
    assert!(
        exited,
        "watch was still running {} s after SIGTERM\nstderr:\n{}",
        FILE_WAIT.as_secs(),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        result.status.success(),
        "watch exited with {} after SIGTERM\nstderr:\n{}",
        result.status,
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(events(&watch(&inbox, &out, "0")).is_empty());
}

// Exercise real Linux filesystem renames after the service has completed its first scan.
#[cfg(target_os = "linux")]
#[test]
fn rename_into_watched_folder_converts_once() {
    let _integration_test = crate::parallel_test();
    rename_while_watching(false);
}

#[cfg(target_os = "linux")]
#[test]
fn temp_file_rename_over_watched_input_converts_once() {
    let _integration_test = crate::parallel_test();
    rename_while_watching(true);
}

#[cfg(target_os = "linux")]
fn rename_while_watching(replace: bool) {
    use std::io::Write;
    use std::time::Instant;

    let root = tempfile::tempdir().unwrap();
    let inbox = root.path().join("in");
    let out = root.path().join("out");
    std::fs::create_dir(&inbox).unwrap();
    cube(&inbox.join("cube.f3d"));
    let mut service = Drained::spawn(
        Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .arg("watch")
            .arg(&inbox)
            .arg("--out-dir")
            .arg(&out)
            .args(["--interval", "1", "--settle", "1", "--no-verify", "--json"]),
    );
    let state = out.join(".dutchman-watch.json");
    let wait_for_hashes = |name: &str, count: usize| {
        let deadline = Instant::now() + FILE_WAIT;
        loop {
            let saved = std::fs::read(&state)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
            if saved
                .as_ref()
                .and_then(|value| value["files"][name].as_object())
                .is_some_and(|hashes| hashes.len() == count)
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let started = wait_for_hashes("cube.f3d", 1);
    let name = if replace { "cube.f3d" } else { "incoming.f3d" };
    let temporary = if replace {
        inbox.join("cube.f3d.tmp")
    } else {
        root.path().join("incoming.f3d")
    };
    cube(&temporary);
    // Change the saved content without changing the synthetic ZIP's design.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&temporary)
        .unwrap()
        .write_all(b"saved again")
        .unwrap();
    std::fs::rename(&temporary, inbox.join(name)).unwrap();
    let converted = wait_for_hashes(name, if replace { 2 } else { 1 });
    // Allow more scans to expose duplicate conversions after the rename.
    std::thread::sleep(Duration::from_secs(3));
    Command::new("kill")
        .args(["-TERM", &service.child.id().to_string()])
        .status()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while service.child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let exited = service.child.try_wait().unwrap().is_some();
    if !exited {
        service.child.kill().unwrap();
    }
    let result = service.output();
    assert!(
        started && converted,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(exited && result.status.success());
    let recorded = events(&result);
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    assert!(recorded.iter().all(|event| event["event"] == "converted"));
    assert_eq!(recorded[1]["path"], name);
    assert!(out.join(Path::new(name).with_extension("sc")).is_file());
    assert!(events(&watch(&inbox, &out, "0")).is_empty());
}
