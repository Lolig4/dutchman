//! The link record written beside a converted design, and the names a repeated conversion keeps.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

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

/// `in/part.f3d` (the unit cube) and an empty `out` folder, in a new scratch folder.
fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in/part.f3d");
    std::fs::create_dir_all(input.parent().unwrap()).unwrap();
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    std::fs::copy(fixture("generated_unit_cube.f3d"), &input).unwrap();
    let output = dir.path().join("out/part.sc");
    (dir, input, output)
}

fn convert(input: &Path, output: &Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "convert",
        "--json",
        "--no-verify",
        "--solidcraft-version",
        "0.44.1",
    ];
    args.extend_from_slice(extra);
    args.extend([input.to_str().unwrap(), output.to_str().unwrap()]);
    dutchman(&args)
}

#[test]
fn a_conversion_writes_a_record_with_the_digests_and_a_relative_source() {
    let _integration_test = crate::parallel_test();
    let (_dir, input, output) = setup();
    let result = convert(&input, &output, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["link_record"], "part.link.json");

    let record = read_record(&output.with_file_name("part.link.json"));
    assert_eq!(record["schema"], "dutchman.link/1");
    assert_eq!(record["source"]["path"], "../in/part.f3d");
    assert_eq!(record["source"]["sha256"], sha256(&input));
    assert_eq!(
        record["source"]["size"],
        std::fs::metadata(&input).unwrap().len()
    );
    assert!(record["source"]["modified"]
        .as_str()
        .unwrap()
        .ends_with('Z'));
    assert_eq!(record["output"]["file"], "part.sc");
    assert_eq!(record["output"]["sha256"], sha256(&output));
    assert_eq!(record["dutchman"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(record["cadmpeg"]["version"].is_string());
    assert_eq!(record["options"]["to"], "solidcraft");
    assert_eq!(record["options"]["preset"], "standard");
    assert_eq!(record["options"]["solidcraft_version"], "0.44.1");
    assert!(record["converted_at"].as_str().unwrap().ends_with('Z'));
}

#[test]
fn convert_all_writes_a_record_per_design() {
    let _integration_test = crate::parallel_test();
    let (dir, _input, _output) = setup();
    let out = dir.path().join("batch");
    let result = dutchman(&[
        "convert-all",
        "--json",
        "--no-verify",
        "--out-dir",
        out.to_str().unwrap(),
        dir.path().join("in").to_str().unwrap(),
    ]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let design = std::fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension()
                .is_some_and(|ext| ext == "sc" || ext == "solidcraft")
        })
        .unwrap();
    let record = read_record(&design.with_extension("link.json"));
    assert_eq!(record["source"]["path"], "../in/part.f3d");
    assert_eq!(record["output"]["sha256"], sha256(&design));
}

#[test]
fn converting_again_rewrites_its_own_record_without_numbering() {
    let _integration_test = crate::parallel_test();
    let (_dir, input, output) = setup();
    let record_path = output.with_file_name("part.link.json");
    assert!(convert(&input, &output, &[]).status.success());
    let mut first = read_record(&record_path);
    assert!(convert(&input, &output, &[]).status.success());
    let mut second = read_record(&record_path);
    for record in [&mut first, &mut second] {
        record.as_object_mut().unwrap().remove("converted_at");
        record["source"].as_object_mut().unwrap().remove("read_at");
    }
    assert_eq!(second["output"]["sha256"], sha256(&output));
    // Archive timestamps may change even though names and geometry do not.
    first["output"]["sha256"] = second["output"]["sha256"].clone();
    assert_eq!(first, second);
    let files: Vec<_> = std::fs::read_dir(output.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    // Headless systems may keep the replaced design beside the output when no trash
    // service is available. That safety copy is not a numbered conversion output.
    let outputs: Vec<_> = files
        .iter()
        .filter(|name| !name.to_string_lossy().starts_with("part.replaced-"))
        .collect();
    assert_eq!(outputs.len(), 2, "unexpected output files: {files:?}");
}

#[test]
fn no_record_with_the_opt_out() {
    let _integration_test = crate::parallel_test();
    let (_dir, input, output) = setup();
    let result = convert(&input, &output, &["--no-link-record"]);
    assert!(result.status.success());
    assert!(output.exists());
    assert!(!output.with_file_name("part.link.json").exists());
}

#[test]
fn a_failed_conversion_leaves_an_existing_record_alone() {
    let _integration_test = crate::parallel_test();
    let (_dir, input, output) = setup();
    let record_path = output.with_file_name("part.link.json");
    assert!(convert(&input, &output, &[]).status.success());
    let before = std::fs::read(&record_path).unwrap();
    std::fs::write(&input, [0xffu8; 512]).unwrap();
    let result = convert(&input, &output, &[]);
    assert!(!result.status.success());
    assert_eq!(std::fs::read(&record_path).unwrap(), before);

    let (_dir, input, output) = setup();
    std::fs::write(&input, [0xffu8; 512]).unwrap();
    assert!(!convert(&input, &output, &[]).status.success());
    assert!(!output.with_file_name("part.link.json").exists());
}

#[test]
fn the_legacy_no_clobber_flag_still_writes_a_numbered_output() {
    let _integration_test = crate::parallel_test();
    let (_dir, input, output) = setup();
    std::fs::write(&output, b"mine").unwrap();
    let result = convert(&input, &output, &["--no-clobber"]);
    assert!(result.status.success());
    assert_eq!(std::fs::read(&output).unwrap(), b"mine");
    assert!(!output.with_file_name("part.link.json").exists());
    let record = read_record(&output.with_file_name("part (2).link.json"));
    assert_eq!(record["output"]["file"], "part (2).sc");
    assert_eq!(
        record["output"]["sha256"],
        sha256(&output.with_file_name("part (2).sc"))
    );
}

/// A design's entries, with the keys that hold times removed: what must not change between two
/// conversions of the same source for SolidCraft's Update Links to keep placements and joints.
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

#[test]
fn converting_the_same_source_twice_keeps_every_name_and_id() {
    let _integration_test = crate::parallel_test();
    // Fixtures that convert to geometry; the FreeCAD product holds several components.
    #[allow(unused_mut)]
    let mut cases = vec![
        ("generated_unit_cube.f3d", "standard"),
        ("generated_unit_cube.f3d", "full"),
    ];
    #[cfg(feature = "freecad")]
    cases.push(("core_design_product.FCStd", "standard"));
    for (fixture_name, preset) in cases {
        let dir = tempfile::tempdir().unwrap();
        let extension = Path::new(fixture_name).extension().unwrap();
        let input = dir.path().join("design").with_extension(extension);
        std::fs::copy(fixture(fixture_name), &input).unwrap();
        let mut designs = Vec::new();
        for round in 0..2 {
            let output = dir.path().join(format!("round{round}.sc"));
            let result = convert(&input, &output, &["--preset", preset, "--no-link-record"]);
            // A conversion can write its design and still exit 1 (for example parts that
            // couldn't be placed); determinism is about the design written, so require that.
            assert!(
                output.exists(),
                "{fixture_name} ({preset}) wrote no design, exit {:?}: {}",
                result.status.code(),
                String::from_utf8_lossy(&result.stdout)
            );
            designs.push(design_without_times(&output));
        }
        assert!(!designs[0].is_empty(), "{fixture_name}");
        assert_eq!(designs[0], designs[1], "{fixture_name} ({preset})");
    }
}

#[test]
fn onshape_conversion_preserves_the_saved_fetch_url() {
    let _integration_test = crate::parallel_test();
    let (dir, _, output) = setup();
    let input = dir.path().join("in/snapshot.onshape-bundle");
    std::fs::copy(fixture("onshape-revolve.onshape-bundle"), &input).unwrap();
    let url = "https://cad.onshape.com/documents/aaaaaaaaaaaaaaaaaaaaaaaa/w/bbbbbbbbbbbbbbbbbbbbbbbb/e/cccccccccccccccccccccccc";
    std::fs::write(input.with_extension("onshape-source-url"), url).unwrap();
    let result = convert(&input, &output, &[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert_eq!(
        read_record(&dutchman::link::path_for(&output))["source"]["url"],
        url
    );
}

#[test]
fn replacing_a_design_replaces_its_record_without_numbering() {
    let _integration_test = crate::parallel_test();
    let (_dir, input, output) = setup();
    assert!(convert(&input, &output, &[]).status.success());
    let path = output.with_extension("link.json");
    let old_design = std::fs::read(&output).unwrap();
    std::fs::write(&path, b"old record").unwrap();
    // Exercise the documented fallback deterministically, without depending on a desktop's trash.
    let result = Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .env("DUTCHMAN_NO_TRASH", "1")
        .args([
            "convert",
            "--json",
            "--no-verify",
            "--solidcraft-version",
            "0.44.1",
            "--replace",
        ])
        .arg(&input)
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(read_record(&path)["output"]["sha256"], sha256(&output));
    let entries: Vec<_> = std::fs::read_dir(output.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let retired: Vec<_> = entries
        .iter()
        .filter(|entry| {
            entry
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("part.replaced-")
                && entry.extension().is_some_and(|ext| ext == "sc")
        })
        .collect();
    assert_eq!(retired.len(), 1, "{entries:?}");
    assert_eq!(std::fs::read(retired[0]).unwrap(), old_design);
    assert_eq!(entries.len(), 3, "{entries:?}");
}

#[test]
fn record_write_failure_keeps_the_successful_design() {
    let _integration_test = crate::parallel_test();
    let (_dir, input, output) = setup();
    std::fs::create_dir(output.with_extension("link.json")).unwrap();
    let result = convert(&input, &output, &[]);
    assert!(result.status.success());
    assert!(output.is_file());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(report["link_record_error"].is_string());
    assert!(report.get("link_record").is_none());
}
