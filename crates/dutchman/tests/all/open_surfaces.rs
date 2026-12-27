//! Exercise both CLI report forms with geometry built here, without an installed kernel.
#![allow(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::indexing_slicing
)]

#[path = "../../../dutchman-core/tests/support/open_surfaces.rs"]
mod synthetic;

use std::process::Command;

#[test]
fn mixed_part_names_every_surface_in_text_and_json_without_changing_exit_status() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    for (label, solid, sheets) in [("mixed", true, 1), ("box", true, 0), ("sheet", false, 1)] {
        let input = dir.path().join(format!("{label}.step"));
        std::fs::write(&input, synthetic::step(solid, sheets)).unwrap();
        for json in [false, true] {
            let output = dir.path().join(format!("{label}-{json}.sc"));
            let mut command = Command::new(env!("CARGO_BIN_EXE_dutchman"));
            command
                .env("DUTCHMAN_SOLIDCRAFT_SEARCH", "none")
                .env_remove("SOLIDCRAFT_CLI")
                .args(["convert", "--no-verify"])
                .arg(&input)
                .arg(&output);
            if json {
                command.arg("--json");
            }
            let result = command.output().unwrap();
            assert_eq!(
                result.status.code(),
                Some(0),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(output.is_file());
            if json {
                let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
                assert_eq!(report["ok"], true);
                assert!(report.get("missing_geometry").is_none());
                if label == "mixed" {
                    let notes = report["open_surfaces"].as_array().unwrap();
                    assert_eq!(notes.len(), 1);
                    assert_eq!(notes[0]["code"], "geometry/source-open-surfaces");
                    assert!(notes[0]["part"].is_string());
                    assert_eq!(notes[0]["count"], 1);
                    assert_eq!(notes[0]["names"], serde_json::json!(["Sheet 1"]));
                    assert_eq!(notes[0]["classification"], "source_body_kind");
                    let loss = report["losses"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|loss| loss["code"] == "geometry/source-open-surfaces")
                        .unwrap();
                    assert_eq!(loss["level"], "Info");
                    assert_eq!(loss["shown_by_default"], true);
                } else {
                    assert!(report.get("open_surfaces").is_none());
                }
            } else {
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&result.stdout),
                    String::from_utf8_lossy(&result.stderr)
                );
                assert_eq!(
                    text.contains("1 open surface is written beside the solid geometry of part"),
                    label == "mixed",
                    "{text}"
                );
                if label == "mixed" {
                    assert!(text.contains("Sheet 1"), "{text}");
                }
            }
        }
    }
}
