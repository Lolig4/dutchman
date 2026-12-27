//! Missing linked files keep their per-file reports and have a separate batch count.
#![cfg(feature = "freecad")]
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::disallowed_methods
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures")
        .join(name)
}

fn library(root: &Path) -> (PathBuf, PathBuf) {
    let inputs = root.join("inputs");
    let parts = root.join("parts");
    std::fs::create_dir(&inputs).unwrap();
    std::fs::create_dir(&parts).unwrap();
    std::fs::copy(
        fixture("freecad-1.1.4-A01/A01a.FCStd"),
        inputs.join("assembly.FCStd"),
    )
    .unwrap();
    std::fs::copy(
        fixture("freecad-1.1.4-A01/P01a.FCStd"),
        parts.join("P01a.FCStd"),
    )
    .unwrap();
    for name in ["first.f3d", "second.f3d"] {
        std::fs::copy(fixture("generated_unit_cube.f3d"), inputs.join(name)).unwrap();
    }
    (inputs, parts)
}

fn run(root: &Path, input: &Path, parts: &Path, json: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dutchman"));
    command
        .env("DUTCHMAN_SOLIDCRAFT_SEARCH", "none")
        .args([
            "convert-all",
            "--no-verify",
            "--import-only",
            "--jobs",
            "1",
            "--out-dir",
        ])
        .arg(root.join("out"))
        .arg("--search")
        .arg(parts)
        .arg("--journal")
        .arg(root.join("journal.jsonl"))
        .arg(input);
    if json {
        command.arg("--json");
    }
    command.output().unwrap()
}

fn report(output: &Output, code: i32) -> Value {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn journal_lines(root: &Path) -> usize {
    std::fs::read_to_string(root.join("journal.jsonl"))
        .unwrap()
        .lines()
        .count()
}

#[test]
fn batch_incomplete_counts_missing_parts_and_preserves_reports_on_resume() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let (inputs, parts) = library(dir.path());
    let first = report(&run(dir.path(), &inputs, &parts, true), 3);
    assert_eq!(first["ok"], true);
    assert_eq!(first["converted"], 2);
    assert_eq!(first["incomplete"], 1);
    assert_eq!(first["failed"], 0);
    assert_eq!(first["resumed"], 0);
    let assembly = first["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| {
            r["input"]["path"]
                .as_str()
                .unwrap()
                .ends_with("assembly.FCStd")
        })
        .unwrap();
    assert_eq!(assembly["ok"], true);
    assert_eq!(
        assembly["completeness"]["left_out"][0]["file"],
        "P02a.FCStd"
    );
    assert_eq!(journal_lines(dir.path()), 3);

    let second = report(&run(dir.path(), &inputs, &parts, true), 3);
    assert_eq!(second["results"], first["results"]);
    assert_eq!(second["converted"], 2);
    assert_eq!(second["incomplete"], 1);
    assert_eq!(second["resumed"], 3);
    assert_eq!(
        journal_lines(dir.path()),
        3,
        "unchanged files must not be converted again"
    );

    let text = run(dir.path(), &inputs, &parts, false);
    assert_eq!(text.status.code(), Some(3), "{text:?}");
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("incomplete "), "{text}");
    assert!(text.contains("missing 1 part: P02a.FCStd"), "{text}");
    assert!(
        text.contains("2 converted, 1 incomplete, 0 failed"),
        "{text}"
    );
    let log = std::fs::read_to_string(dir.path().join("out/dutchman.log")).unwrap();
    assert!(log.contains("2 converted, 1 incomplete, 0 failed"), "{log}");

    // The assembly itself stays unchanged; only the previously missing linked part appears.
    std::fs::copy(
        fixture("freecad-1.1.4-A01/P02a.FCStd"),
        parts.join("P02a.FCStd"),
    )
    .unwrap();
    let complete = report(&run(dir.path(), &inputs, &parts, true), 0);
    assert_eq!(complete["converted"], 3);
    assert_eq!(complete["incomplete"], 0);
    assert_eq!(complete["resumed"], 2);
    assert_eq!(journal_lines(dir.path()), 4);
    assert_eq!(
        report(&run(dir.path(), &inputs, &parts, true), 0)["resumed"],
        3
    );

    // A linked file's modification time also invalidates a complete assembly's record.
    let part = std::fs::OpenOptions::new()
        .write(true)
        .open(parts.join("P01a.FCStd"))
        .unwrap();
    let modified = part.metadata().unwrap().modified().unwrap() + std::time::Duration::from_secs(1);
    part.set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    let changed = report(&run(dir.path(), &inputs, &parts, true), 0);
    assert_eq!(changed["resumed"], 2);
    assert_eq!(changed["converted"], 3);
    assert_eq!(journal_lines(dir.path()), 5);
}

#[test]
fn batch_incomplete_keeps_failure_exit_when_an_unreadable_file_is_added() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let (inputs, parts) = library(dir.path());
    std::fs::write(inputs.join("unreadable.f3d"), b"synthetic unreadable input").unwrap();
    let result = report(&run(dir.path(), &inputs, &parts, true), 1);
    assert_eq!(result["ok"], false);
    assert_eq!(result["converted"], 2);
    assert_eq!(result["incomplete"], 1);
    assert_eq!(result["failed"], 1);
}

#[test]
fn batch_incomplete_zip_member_resumes_and_retries_when_a_linked_part_appears() {
    use std::io::Write;
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let (_, parts) = library(dir.path());
    let input = dir.path().join("project.zip");
    let mut archive = zip::ZipWriter::new(std::fs::File::create(&input).unwrap());
    archive
        .start_file("A01a.FCStd", zip::write::SimpleFileOptions::default())
        .unwrap();
    archive
        .write_all(&std::fs::read(fixture("freecad-1.1.4-A01/A01a.FCStd")).unwrap())
        .unwrap();
    archive.finish().unwrap();
    let first = report(&run(dir.path(), &input, &parts, true), 3);
    assert_eq!(first["converted"], 0);
    assert_eq!(first["incomplete"], 1);
    assert_eq!(first["failed"], 0);
    let second = report(&run(dir.path(), &input, &parts, true), 3);
    assert_eq!(second["resumed"], 1);
    assert_eq!(second["results"], first["results"]);
    assert_eq!(journal_lines(dir.path()), 1);

    std::fs::copy(
        fixture("freecad-1.1.4-A01/P02a.FCStd"),
        parts.join("P02a.FCStd"),
    )
    .unwrap();
    let complete = report(&run(dir.path(), &input, &parts, true), 0);
    assert_eq!(complete["converted"], 1);
    assert_eq!(complete["incomplete"], 0);
    assert_eq!(complete["resumed"], 0);
    assert_eq!(journal_lines(dir.path()), 2);
}
