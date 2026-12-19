//! Synthetic provenance and command-line tests for Send to App.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used)]
use dutchman::{from_solidcraft::lookup, link, ConvertOptions};
use std::path::Path;

#[test]
fn beside_digest_and_missing_records() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("source.f3d");
    let output = dir.path().join("part.sc");
    std::fs::write(&input, b"synthetic source").unwrap();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("document.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    use std::io::Write;
    zip.write_all(b"{}").unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    let made = dutchman::mark::Made::of(&input, serde_json::json!({}), "0.49.1".into()).unwrap();
    std::fs::write(&output, dutchman::mark::stamp(&bytes, &made).unwrap()).unwrap();
    let record = link::record(
        &input,
        &output,
        &ConvertOptions::default(),
        &serde_json::json!({}),
        &link::Source::read(&input),
    )
    .unwrap();
    link::write_file(&link::path_for(&output), &record).unwrap();
    assert!(lookup(&output, &[]).is_some());
    assert!(dutchman::from_solidcraft::remembered_folders().contains(&dir.path().to_path_buf()));
    let temp = tempfile::tempdir().unwrap();
    let copy = temp.path().join("sent.sc");
    std::fs::copy(&output, &copy).unwrap();
    assert!(lookup(&copy, &[dir.path().to_path_buf()]).is_some());
    assert!(lookup(&copy, &[dir.path().to_path_buf(), dir.path().to_path_buf()]).is_some());
    assert!(lookup(&copy, &[]).is_none());
    assert!(lookup(Path::new("missing.sc"), &[]).is_none());
}
#[test]
fn cli_requires_one_file() {
    let _integration_test = crate::parallel_test();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .arg("from-solidcraft")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
}
