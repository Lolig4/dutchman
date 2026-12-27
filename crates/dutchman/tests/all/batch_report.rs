// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use dutchman::{batch_report, saved_report};
use serde_json::{json, Value};

fn report(name: &str, mode: &str) -> Value {
    json!({"schema": "dutchman.convert/1", "ok": true,
        "input": {"path": format!("sources/{name}.ipt")},
        "output": {"path": format!("converted/{name}.sc")},
        "mode": mode, "history": {"rebuilt": 2, "needing": 3}, "losses": []})
}

#[test]
fn each_outcome_has_a_row_with_the_first_cause() {
    let _integration_test = crate::parallel_test();
    let mut partial = report("partial", "partial_history");
    partial["history"]["features"] = json!([
        {"status": "not_needed", "reason": "tree node"},
        {"status": "left_out", "reason": "downstream of a blocker"},
        {"status": "blocked", "reason": "edge, \"round\" | <missing>\nNext line"}]);
    let failed = json!({"schema": "dutchman.convert/1", "ok": false,
        "input": {"path": "sources/failed.ipt"}, "error": {"message": "Cannot read geometry."}});
    let (md, csv) = batch_report::render(
        &[
            report("full", "history"),
            partial,
            report("geometry", "import"),
            failed,
        ],
        std::path::Path::new("converted"),
    );
    let header = dutchman::identity::header(&serde_json::Value::Null);
    assert_eq!(md.lines().next(), Some(header.as_str()));
    assert_eq!(csv.lines().next(), Some(header.as_str()));
    let md = md.strip_prefix(&format!("{header}\n")).unwrap();
    let csv = csv.strip_prefix(&format!("{header}\r\n")).unwrap();
    assert_eq!(md, "# Batch report\n\n4 files: 1 full history, 1 partial, 1 geometry only, 1 failed\n\n| Input path | Output path | Outcome | First reason |\n|---|---|---|---|\n| failed.ipt |  | Failed | Cannot read geometry. |\n| full.ipt | full.sc | Full history |  |\n| geometry.ipt | geometry.sc | Geometry only |  |\n| partial.ipt | partial.sc | Partial 2 of 3 | edge, \"round\" &#124; &lt;missing&gt; Next line |\n");
    assert_eq!(csv, "Input path,Output path,Outcome,First reason\r\n\"failed.ipt\",\"\",\"Failed\",\"Cannot read geometry.\"\r\n\"full.ipt\",\"full.sc\",\"Full history\",\"\"\r\n\"geometry.ipt\",\"geometry.sc\",\"Geometry only\",\"\"\r\n\"partial.ipt\",\"partial.sc\",\"Partial 2 of 3\",\"edge, \"\"round\"\" | <missing>\nNext line\"\r\n");
}

#[test]
fn earlier_run_reads_nested_reports_and_writes_both_files() {
    let _integration_test = crate::parallel_test();
    let folder = tempfile::tempdir().unwrap();
    for (name, mode) in [
        ("full", "history"),
        ("partial", "partial_history"),
        ("geometry", "import"),
    ] {
        saved_report::save(
            &folder.path().join(format!("nested/{name}.sc")),
            &report(name, mode),
        )
        .unwrap();
    }
    saved_report::save(
        &folder.path().join("failed.sc"),
        &json!({
            "schema": "dutchman.convert/1", "ok": false,
            "input": {"path": "sources/failed.ipt"}, "error": {"message": "No geometry."}
        }),
    )
    .unwrap();
    assert_eq!(batch_report::write_folder(folder.path()).unwrap(), 4);
    let md = std::fs::read_to_string(folder.path().join("dutchman-batch-report.md")).unwrap();
    for outcome in ["Full history", "Partial 2 of 3", "Geometry only", "Failed"] {
        assert!(md.contains(outcome));
    }
    assert!(folder.path().join("dutchman-batch-report.csv").is_file());
    assert_eq!(batch_report::write_folder(folder.path()).unwrap(), 4);
}

#[test]
fn csv_preserves_non_ascii_names_as_utf8_without_a_bom() {
    let _integration_test = crate::parallel_test();
    let folder = tempfile::tempdir().unwrap();
    let name = "café, 支架";
    saved_report::save(
        &folder.path().join("synthetic.sc"),
        &report(name, "history"),
    )
    .unwrap();
    assert_eq!(batch_report::write_folder(folder.path()).unwrap(), 1);
    let bytes = std::fs::read(folder.path().join("dutchman-batch-report.csv")).unwrap();
    assert!(!bytes.starts_with(b"\xef\xbb\xbf"));
    let csv = String::from_utf8(bytes).unwrap();
    let header = dutchman::identity::header(&Value::Null);
    assert_eq!(
        csv,
        format!(
            "{header}\r\nInput path,Output path,Outcome,First reason\r\n\"{name}.ipt\",\"converted/{name}.sc\",\"Full history\",\"\"\r\n"
        )
    );
}

#[test]
fn empty_or_unreadable_report_does_not_publish_a_summary() {
    let _integration_test = crate::parallel_test();
    let folder = tempfile::tempdir().unwrap();
    assert!(batch_report::write_folder(folder.path()).is_err());
    std::fs::write(folder.path().join("synthetic.report.json"), b"{}").unwrap();
    assert!(batch_report::write_folder(folder.path()).is_err());
    assert!(!folder.path().join("dutchman-batch-report.md").exists());
}

#[test]
fn flattened_history_uses_geometry_words_and_older_counts_still_read() {
    let _integration_test = crate::parallel_test();
    let mut old = report("older", "partial_history");
    old["history"] = json!({"mapped": 1, "total": 4});
    assert_eq!(dutchman::present::batch_outcome(&old), "Partial 1 of 4");
    old["mode"] = json!("history");
    old["verification"] = json!({"status": "flattened", "reason": "Replay differs."});
    assert_eq!(dutchman::present::batch_outcome(&old), "Geometry only");
    assert_eq!(batch_report::first_reason(&old), "Replay differs.");
}

#[test]
fn latest_report_wins_and_cli_can_summarize_saved_results() {
    let _integration_test = crate::parallel_test();
    for (incomplete, success_newer) in [(false, true), (false, false), (true, true), (true, false)]
    {
        let folder = tempfile::tempdir().unwrap();
        let output = folder.path().join("synthetic.sc");
        let mut failed = report("synthetic", "import");
        failed["ok"] = json!(false);
        let reason = if incomplete {
            failed["reason"] = json!({"kind": "incomplete", "code": "missing_geometry",
                "stage": "write", "message": "Some geometry is missing."});
            failed["missing_geometry"] = json!({"message": "Some geometry is missing."});
            "Some geometry is missing."
        } else {
            // No design was written; an output path would describe a written result.
            failed.as_object_mut().unwrap().remove("output");
            failed["error"] = json!({"message": "Could not read geometry."});
            "Could not read geometry."
        };
        saved_report::save(&output, &failed).unwrap();
        let failed_path = saved_report::path(&output, false);
        if incomplete {
            // Older versions saved written incomplete results under the failed name.
            std::fs::rename(saved_report::path(&output, true), &failed_path).unwrap();
        }
        assert_eq!(saved_report::read(&failed_path).unwrap()["ok"], false);
        if incomplete {
            assert_eq!(
                saved_report::read(&output).unwrap()["reason"],
                failed["reason"]
            );
        }
        saved_report::save(&output, &report("synthetic", "history")).unwrap();
        let older_path = if success_newer {
            failed_path
        } else {
            saved_report::path(&output, true)
        };
        let times = std::fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH);
        std::fs::File::options()
            .write(true)
            .open(older_path)
            .unwrap()
            .set_times(times)
            .unwrap();
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .arg("batch-report")
            .arg(folder.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let md = std::fs::read_to_string(folder.path().join("dutchman-batch-report.md")).unwrap();
        assert_eq!(md.contains("| Full history |"), success_newer, "{md}");
        assert_eq!(md.contains(reason), !success_newer, "{md}");
        let totals = if success_newer {
            "1 file: 1 full history, 0 partial, 0 geometry only, 0 failed"
        } else if incomplete {
            "1 file: 0 full history, 0 partial, 1 geometry only, 0 failed"
        } else {
            "1 file: 0 full history, 0 partial, 0 geometry only, 1 failed"
        };
        // The saved report starts with the build identity line, then the 7 summary lines.
        assert!(md.lines().next().unwrap().starts_with("Dutchman "), "{md}");
        assert_eq!(md.lines().count(), 8);
        assert!(md.contains(totals), "{md}");
    }
}

#[test]
fn input_paths_accept_both_platform_separators() {
    let _integration_test = crate::parallel_test();
    let reports = [
        json!({"ok": false, "input": {"path": "C:\\sources\\nested\\a.ipt"}}),
        json!({"ok": false, "input": {"path": "C:\\sources\\b.ipt"}}),
    ];
    let (md, _) = batch_report::render(&reports, std::path::Path::new("converted"));
    assert!(md.contains("| nested/a.ipt |"));
    assert!(md.contains("| b.ipt |"));
}

#[test]
fn fresh_cli_run_can_write_a_batch_report_with_failed_inputs() {
    let _integration_test = crate::parallel_test();
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("café-支架.ipt");
    std::fs::write(&input, b"synthetic undecodable input").unwrap();
    let output = folder.path().join("converted");
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .args([
            "convert-all",
            "--batch-report",
            "--yes",
            "--no-verify",
            "--out-dir",
        ])
        .arg(&output)
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let md = std::fs::read_to_string(output.join("dutchman-batch-report.md")).unwrap();
    assert!(md.contains("1 file: 0 full history, 0 partial, 0 geometry only, 1 failed"));
    assert!(md.contains("| café-支架.ipt |"));
    assert!(md.contains("| Failed |"));
    let bytes = std::fs::read(output.join("dutchman-batch-report.csv")).unwrap();
    assert!(!bytes.starts_with(b"\xef\xbb\xbf"));
    let csv = String::from_utf8(bytes).unwrap();
    assert!(csv.contains("\"café-支架.ipt\",\"\",\"Failed\","));
}

#[test]
fn absolute_outputs_are_relative_to_a_relative_output_folder() {
    let _integration_test = crate::parallel_test();
    let mut report = report("synthetic", "history");
    report["output"]["path"] = json!(std::env::current_dir()
        .unwrap()
        .join("converted/synthetic.sc"));
    let (md, _) = batch_report::render(&[report], std::path::Path::new("converted"));
    assert!(md.contains("| synthetic.ipt | synthetic.sc | Full history |"));
}

#[test]
fn markdown_markup_in_names_and_reasons_is_literal() {
    let _integration_test = crate::parallel_test();
    let mut report = report("[synthetic]", "import");
    report["verification"] = json!({"reason": "*edge* _blocked_ ~~later~~ [reason](target)"});
    let (md, csv) = batch_report::render(&[report], std::path::Path::new("converted"));
    assert!(md.contains("&#91;synthetic&#93;.ipt"));
    assert!(md.contains(
        "&#42;edge&#42; &#95;blocked&#95; &#126;&#126;later&#126;&#126; &#91;reason&#93;(target)"
    ));
    assert!(csv.contains("*edge* _blocked_ ~~later~~ [reason](target)"));
}

#[test]
fn totals_keep_zero_categories_and_count_retained_outcomes() {
    let _integration_test = crate::parallel_test();
    let mut flattened = report("flattened", "history");
    flattened["verification"] = json!({"status": "flattened"});
    for (reports, totals) in [
        (
            vec![],
            "0 files: 0 full history, 0 partial, 0 geometry only, 0 failed",
        ),
        (
            vec![report("full", "history")],
            "1 file: 1 full history, 0 partial, 0 geometry only, 0 failed",
        ),
        (
            vec![report("partial", "partial_history"), flattened],
            "2 files: 0 full history, 1 partial, 1 geometry only, 0 failed",
        ),
    ] {
        let (md, csv) = batch_report::render(&reports, std::path::Path::new("converted"));
        let header = dutchman::identity::header(&json!({"results": reports}));
        let md = md.strip_prefix(&format!("{header}\n")).unwrap();
        let csv = csv.strip_prefix(&format!("{header}\r\n")).unwrap();
        assert!(md.starts_with(&format!("# Batch report\n\n{totals}\n\n")));
        assert_eq!(csv.lines().count(), reports.len() + 1);
        assert!(csv.starts_with("Input path,Output path,Outcome,First reason\r\n"));
    }
}

/// The numbers in "N converted, N failed, N skipped" lines.
fn summary_counts(line: &str) -> Vec<(String, u64)> {
    line.split(", ")
        .map(|part| {
            let (n, word) = part.split_once(' ').unwrap();
            (
                word.split(' ').next().unwrap().to_owned(),
                n.parse().unwrap(),
            )
        })
        .collect()
}

#[test]
fn convert_all_summary_line_matches_the_json_totals_and_the_rows() {
    let _integration_test = crate::parallel_test();
    let fixtures = format!(
        "{}/../dutchman-core/tests/fixtures",
        env!("CARGO_MANIFEST_DIR")
    );
    let folder = tempfile::tempdir().unwrap();
    let project = folder.path().join("project");
    std::fs::create_dir_all(project.join("parts")).unwrap();
    std::fs::copy(
        format!("{fixtures}/generated_unit_cube.f3d"),
        project.join("cube.f3d"),
    )
    .unwrap();
    std::fs::copy(
        format!("{fixtures}/synthetic_cube.ipt"),
        project.join("parts/block.ipt"),
    )
    .unwrap();
    std::fs::write(project.join("parts/broken.f3d"), [0xffu8; 256]).unwrap();
    std::fs::write(project.join("notes.txt"), b"not a design").unwrap();
    std::fs::write(project.join("readme.md"), b"not a design").unwrap();
    let out_dir = folder.path().join("out");
    let missing = folder.path().join("missing.f3d");
    let run = |json: bool| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_dutchman"));
        command
            .env("DUTCHMAN_NO_TRASH", "1")
            .env("DUTCHMAN_SOLIDCRAFT_SEARCH", "none")
            .args(["convert-all", "--no-verify", "--replace", "--out-dir"])
            .arg(&out_dir)
            .arg(&project)
            .arg(&missing);
        if json {
            command.arg("--json");
        }
        command.output().unwrap()
    };
    let json: Value = serde_json::from_slice(&run(true).stdout).unwrap();
    let text = String::from_utf8(run(false).stdout).unwrap();

    let results = json["results"].as_array().unwrap();
    let ok = results.iter().filter(|r| r["ok"] == json!(true)).count() as u64;
    let bad = results.len() as u64 - ok;
    assert_eq!(
        (json["converted"].as_u64(), json["failed"].as_u64()),
        (Some(ok), Some(bad))
    );
    assert!(
        ok > 0 && bad > 0 && json["skipped"].as_u64() > Some(0),
        "{json}"
    );

    // The rows of the text report: one per result.
    let rows = |prefix: &str| text.lines().filter(|l| l.starts_with(prefix)).count() as u64;
    assert_eq!(rows("converted "), ok, "{text}");
    assert_eq!(rows("failed "), bad, "{text}");

    // The summary line, whatever its wording, carries the same numbers as the JSON.
    let line = text
        .lines()
        .find(|l| l.contains(" converted, "))
        .unwrap_or_else(|| panic!("{text}"));
    let counts = summary_counts(line);
    let get = |word: &str| counts.iter().find(|(w, _)| w == word).map(|(_, n)| *n);
    assert_eq!(get("converted"), Some(ok));
    assert_eq!(get("failed"), Some(bad));
    let skipped: u64 = counts
        .iter()
        .filter(|(w, _)| w == "skipped")
        .map(|(_, n)| n)
        .sum();
    assert_eq!(Some(skipped), json["skipped"].as_u64());
}

#[test]
fn a_partial_result_counts_as_converted_in_the_summary_line() {
    let _integration_test = crate::parallel_test();
    let results = vec![
        report("full", "history"),
        report("partial", "partial_history"),
        json!({"schema": "dutchman.convert/1", "ok": false,
            "input": {"path": "sources/failed.ipt"}, "error": {"message": "No geometry."}}),
    ];
    let batch = json!({"schema": "dutchman.convert-all/1", "ok": false, "converted": 2,
        "failed": 1, "skipped": 3, "skipped_revisions": [{"path": "a.prt.1", "newer": "a.prt.2"}],
        "results": results});
    let text = dutchman::batch::text(&batch, false);
    let rows = |prefix: &str| text.lines().filter(|l| l.starts_with(prefix)).count() as u64;
    assert_eq!(rows("converted "), 2, "{text}");
    assert_eq!(rows("failed "), 1, "{text}");
    let line = text.lines().find(|l| l.contains(" converted, ")).unwrap();
    assert_eq!(
        line,
        "2 converted, 1 failed, 2 skipped (not in a format Dutchman knows), 1 skipped (older revisions)"
    );
}

/// Exercise the same summary writer as convert-all --batch-report without tying
/// the Markdown contract to native decoding or an installed SolidCraft release.
#[test]
fn synthetic_folder_markdown_matches_golden() {
    let _integration_test = crate::parallel_test();
    let folder = tempfile::tempdir().unwrap();
    let sources = folder.path().join("sources");
    let converted = folder.path().join("converted");
    let mut full = report("converted", "history");
    let mut partial = report("partial", "partial_history");
    partial["history"]["features"] = json!([
        {"status": "blocked", "reason": "Synthetic fillet is not supported yet."}
    ]);
    let mut unsupported = json!({
        "schema": "dutchman.convert/1", "ok": false,
        "error": {"message": "Synthetic design is not supported yet."}
    });
    // Deliberately save in reverse display order to cover deterministic sorting.
    for (name, result) in [
        ("unsupported", &mut unsupported),
        ("partial", &mut partial),
        ("converted", &mut full),
    ] {
        result["input"] = json!({"path": sources.join(format!("{name}.ipt"))});
        if result["ok"] == true {
            result["output"] = json!({"path": converted.join(format!("{name}.sc"))});
        }
        // Real saved reports carry timings. They must not leak into the summary.
        result["timings"] = json!({"read_ms": 17, "write_ms": 29});
        saved_report::save(&converted.join(format!("{name}.sc")), result).unwrap();
    }
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .arg("batch-report")
        .arg(&converted)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let markdown = std::fs::read_to_string(converted.join("dutchman-batch-report.md")).unwrap();
    // Paths are normalized by the production writer to folder-relative names;
    // timings are omitted. Normalize only the build-dependent identity line.
    let identity = dutchman::identity::header(&json!({"results": [full, partial, unsupported]}));
    let normalized = markdown.strip_prefix(&format!("{identity}\n")).unwrap();
    assert_eq!(normalized, include_str!("../fixtures/batch-report.md"));
}

#[test]
fn saved_reports_preserve_csv_fields_and_markdown_rows() {
    let _integration_test = crate::parallel_test();
    let folder = tempfile::tempdir().unwrap();
    let names = [
        "z, \"plate\" | top\nsecond",
        "a, \"bracket\" | side\r\nnext",
    ];
    let reasons = [
        "Cannot rebuild, \"edge\" | round\nTry another target.",
        "Missing, \"face\" | support\r\nChoose geometry only.",
    ];
    for (index, (name, reason)) in names.iter().zip(reasons).enumerate() {
        let mut saved = report(name, "import");
        saved["verification"] = json!({"reason": reason});
        // Sidecar filenames are ordinary; all unusual text lives in synthetic JSON.
        saved_report::save(&folder.path().join(format!("{index}.sc")), &saved).unwrap();
    }
    let run = || {
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_dutchman"))
            .arg("batch-report")
            .arg(folder.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    run();
    let csv_path = folder.path().join("dutchman-batch-report.csv");
    // newline="" preserves embedded CRLF, as required by Python's csv module.
    let parsed = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
        .arg("-c")
        .arg(
            r#"import csv, json, sys
with open(sys.argv[1], encoding='utf-8', newline='') as stream:
    identity = stream.readline()
    assert identity.startswith('Dutchman ')
    print(json.dumps(list(csv.reader(stream, strict=True))))"#,
        )
        .arg(&csv_path)
        .output()
        .unwrap();
    assert!(
        parsed.status.success(),
        "{}",
        String::from_utf8_lossy(&parsed.stderr)
    );
    let rows: Value = serde_json::from_slice(&parsed.stdout).unwrap();
    let expected: Vec<_> = [1, 0]
        .into_iter()
        .map(|index| {
            json!([
                format!("{}.ipt", names[index]),
                // The command reads the saved reports, whose output paths name the output folder.
                format!("converted/{}.sc", names[index]),
                "Geometry only",
                reasons[index]
            ])
        })
        .collect();
    assert_eq!(
        rows,
        json!([
            ["Input path", "Output path", "Outcome", "First reason"],
            expected[0],
            expected[1]
        ])
    );
    let md_path = folder.path().join("dutchman-batch-report.md");
    let md = std::fs::read_to_string(&md_path).unwrap();
    let table: Vec<_> = md.lines().filter(|line| line.starts_with('|')).collect();
    assert_eq!(
        table.len(),
        4,
        "one header, one separator, and two file rows"
    );
    assert_eq!(
        table[0],
        "| Input path | Output path | Outcome | First reason |"
    );
    for (row, index) in table[2..].iter().zip([1, 0]) {
        assert_eq!(row.matches('|').count(), 5, "{row}");
        let escape = |text: &str| text.replace('|', "&#124;").replace(['\r', '\n'], " ");
        assert_eq!(
            *row,
            format!(
                "| {}.ipt | converted/{}.sc | Geometry only | {} |",
                escape(names[index]),
                escape(names[index]),
                escape(reasons[index])
            )
        );
    }
    let csv = std::fs::read(&csv_path).unwrap();
    run();
    assert_eq!(std::fs::read(&csv_path).unwrap(), csv);
    assert_eq!(std::fs::read_to_string(&md_path).unwrap(), md);
}
