//! Exercise ordinary Windows paths, without requiring a caller-supplied extended prefix.
#![cfg(windows)]

use std::path::Path;
use std::process::Command;

fn assert_long(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    assert!(path.as_os_str().encode_wide().count() > 260, "{path:?}");
    assert!(!path.to_string_lossy().starts_with(r"\\?\"), "{path:?}");
}

fn assert_design(path: &Path) {
    let file = std::fs::File::open(path).unwrap();
    let archive = zip::ZipArchive::new(file).unwrap();
    assert!(!archive.is_empty(), "empty design at {path:?}");
}

#[test]
fn windows_long_paths_convert_and_convert_all() {
    let _integration_test = crate::parallel_test();
    let root = tempfile::tempdir().unwrap();
    let deep = Path::new("deep folders with spaces")
        .join("a".repeat(90))
        .join("b".repeat(90))
        .join("c".repeat(90));
    let name = "synthetic-part-".to_owned() + &"x".repeat(160);
    let relative_input = Path::new("input").join(&deep).join(format!("{name}.f3d"));
    let input = root.path().join(&relative_input);
    std::fs::create_dir_all(input.parent().unwrap()).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d"),
        &input,
    )
    .unwrap();
    assert_long(&input);
    assert_long(&relative_input);

    // Test both forms: canonicalizing in the test would hide path handling failures.
    for absolute in [false, true] {
        let output_folder = if absolute {
            "absolute-output"
        } else {
            "relative-output"
        };
        let relative_output = Path::new(output_folder).join(&deep);
        std::fs::create_dir_all(root.path().join(&relative_output)).unwrap();
        let single_output = relative_output.join(format!("{name}.sc"));
        let batch_output = relative_output.join("batch");
        for batch in [false, true] {
            let input_arg = if batch {
                Path::new("input").to_path_buf()
            } else {
                relative_input.clone()
            };
            let output_arg = if batch {
                batch_output.clone()
            } else {
                single_output.clone()
            };
            let (input_arg, output_arg) = if absolute {
                (root.path().join(input_arg), root.path().join(output_arg))
            } else {
                (input_arg, output_arg)
            };
            assert_long(&output_arg);
            let mut command = Command::new(env!("CARGO_BIN_EXE_dutchman"));
            command
                .current_dir(root.path())
                .env("DUTCHMAN_NO_TRASH", "1")
                .env("DUTCHMAN_SOLIDCRAFT_SEARCH", "none")
                .arg(if batch { "convert-all" } else { "convert" })
                .args(["--json", "--no-verify"]);
            if batch {
                command.args(["--jobs", "1", "--out-dir"]).arg(&output_arg);
                command.arg(&input_arg);
            } else {
                command.arg(&input_arg).arg(&output_arg);
            }
            let result = command.output().unwrap();
            assert!(
                result.status.success(),
                "absolute={absolute}, batch={batch}: stdout={} stderr={}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(report["ok"], true, "{report}");
            let design = if batch {
                assert_eq!(report["converted"], 1, "{report}");
                batch_output.join(&deep).join(format!("{name}.sc"))
            } else {
                single_output.clone()
            };
            assert_long(&design);
            assert_design(&root.path().join(design));
        }
    }
}
