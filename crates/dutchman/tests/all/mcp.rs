//! The `dutchman-mcp` binary spoken to over stdio, as an MCP client would: the handshake, the
//! tool list, and each tool called on a synthetic fixture.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test allowances.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dutchman-core/tests/fixtures")
        .join(name)
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Client {
    fn start() -> Self {
        Self::start_command(Command::new(env!("CARGO_BIN_EXE_dutchman-mcp")))
    }

    fn start_command(mut command: Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Client {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    /// Sends a request and returns the response to it.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["id"], id, "{response}");
        response
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let response = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        response["result"].clone()
    }

    /// Closes stdin, as a client does when it is done, and waits for the server to exit.
    fn finish(mut self) {
        drop(self.stdin.take());
        assert!(self.child.wait().unwrap().success());
    }
}

// The stall hook is absent from release builds. Use a real configured minute rather than
// shortening the supervisor's clock: the error must name the limit the user actually set.
#[cfg(debug_assertions)]
#[test]
fn convert_timeout_names_the_limit_and_leaves_no_output() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let input = fixture("generated_unit_cube.f3d");
    let output = dir.path().join("timed-out.sc");
    let mut command = Command::new(env!("CARGO_BIN_EXE_dutchman-mcp"));
    command
        .env("DUTCHMAN_DESIGN_TIME_LIMIT", "1")
        .env_remove("DUTCHMAN_TEST_DESIGN_LIMIT_MS")
        .env("DUTCHMAN_TEST_STALL_INPUT", &input);
    let mut client = Client::start_command(command);
    let result = client.call(
        "convert",
        json!({"input": input, "output": output, "verify": false,
               "no_memory_check": true}),
    );
    assert_eq!(result["isError"], true, "{result}");
    let report = &result["structuredContent"];
    assert_eq!(report["ok"], false, "{result}");
    assert_eq!(report["error"]["code"], "design_limit", "{result}");
    let message = report["error"]["message"].as_str().unwrap();
    assert!(message.contains("1 minute"), "{message}");
    assert!(message.contains("DUTCHMAN_DESIGN_TIME_LIMIT"), "{message}");
    assert!(message.contains("more minutes"), "{message}");
    assert!(message.contains("convert again"), "{message}");
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(&text, report);
    assert!(!output.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    // The supervisor must stop only its child, leaving the MCP server usable.
    assert_eq!(client.request("ping", json!({}))["result"], json!({}));
    client.finish();
}

#[test]
fn inspect_matches_cli_json_for_a_generated_step() {
    let _integration_test = crate::parallel_test();
    use cadmpeg_ir::codec::write::{target::TargetRequest, EncodeInput};
    use cadmpeg_registry::{build_encoder, Format};

    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("cube.step");
    let ir = cadmpeg_ir::examples::unit_cube().unwrap();
    let encoder = build_encoder(Format::Step);
    let (_, target) = encoder.targets().default().unwrap();
    let plan = encoder
        .plan(EncodeInput::new(&ir, None).with_target(TargetRequest::Explicit(target.id.as_str())))
        .unwrap();
    let mut bytes = Vec::new();
    plan.write_to(&mut bytes).unwrap();
    std::fs::write(&input, bytes).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .args(["inspect", "--json"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli["schema"], "dutchman.inspect/1");
    assert_eq!(cli["ok"], true);
    assert_eq!(cli["geometry"]["bodies"], 1);
    assert_eq!(cli["geometry"]["faces"], 6);
    assert_eq!(cli["conversion"]["possible"], true);

    let mut client = Client::start();
    let init = client.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    assert!(init.get("error").is_none(), "{init}");
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let reply = client.call("inspect", json!({"input": input}));
    assert_eq!(reply["isError"], false, "{reply}");
    // Only the documented MCP envelope differs; compare every report field and value.
    assert_eq!(reply["structuredContent"], cli);
    let content = reply["content"].as_array().unwrap();
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "text");
    let text: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, cli);
    client.finish();
}

#[test]
fn an_mcp_client_converts_through_dutchman() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start();

    let init = client.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "dutchman");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let tools = client.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "read_report",
            "doctor",
            "compare_step",
            "onshape_fetch",
            "convert",
            "inspect",
            "contents",
            "formats",
            "convert_all",
            "report_preview",
            "report_submit",
            "repro",
            "extract_repro",
            "verify_repro",
            "diagnose",
            "diagnose_narrow",
            "convert_part",
            "stop_at_feature",
            "same_failure",
            "make_report"
        ]
    );

    let formats = client.call("formats", json!({}));
    assert_eq!(formats["isError"], false);
    assert_eq!(formats["structuredContent"]["schema"], "dutchman.formats/1");
    let rows = formats["structuredContent"]["formats"].as_array().unwrap();
    for (id, level) in [
        ("fusion_archive", json!("L5")),
        ("unclassified_part", Value::Null),
    ] {
        assert_eq!(
            rows.iter()
                .find(|row| row["id"] == id)
                .unwrap()
                .get("level"),
            Some(&level)
        );
    }

    let cube = fixture("generated_unit_cube.f3d");
    let inspected = client.call("inspect", json!({"input": cube}));
    assert_eq!(inspected["isError"], false, "{inspected}");
    let report = &inspected["structuredContent"];
    assert_eq!(report["schema"], "dutchman.inspect/1");
    assert_eq!(report["geometry"]["bodies"], 1);
    assert_eq!(report["conversion"]["possible"], true);
    // The text content is the same report, for clients that read only text.
    let text: Value =
        serde_json::from_str(inspected["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(&text, report);

    let output = dir.path().join("cube.solidcraft");
    let converted = client.call(
        "convert",
        json!({"input": cube, "output": output, "verify": false}),
    );
    assert_eq!(converted["isError"], false, "{converted}");
    assert_eq!(
        converted["structuredContent"]["schema"],
        "dutchman.convert/1"
    );
    assert!(output.is_file());
    // Nothing but the design and its link record was written.
    let mut written: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    written.sort();
    assert_eq!(written, ["cube.link.json", "cube.solidcraft"]);

    let failed = client.call(
        "convert",
        json!({"input": cube, "output": dir.path().join("cube.step")}),
    );
    assert_eq!(failed["isError"], true);
    assert_eq!(failed["structuredContent"]["ok"], false);

    // An existing design is left alone: the new one gets the next free name, and says so.
    std::fs::write(&output, b"SENTINEL").unwrap();
    let kept = client.call(
        "convert",
        json!({"input": cube, "output": output, "verify": false}),
    );
    assert_eq!(kept["isError"], false, "{kept}");
    assert_eq!(
        kept["structuredContent"]["output"]["path"],
        output
            .with_file_name("cube (2).solidcraft")
            .to_str()
            .unwrap()
    );
    assert_eq!(std::fs::read(&output).unwrap(), b"SENTINEL");
    // overwrite: true replaces it.
    let replaced = client.call(
        "convert",
        json!({"input": cube, "output": output, "verify": false, "overwrite": true}),
    );
    assert_eq!(replaced["isError"], false, "{replaced}");
    assert_ne!(std::fs::read(&output).unwrap(), b"SENTINEL");
    let schema = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "convert")
        .unwrap()["inputSchema"]["properties"]
        .clone();
    assert!(schema["output"]["description"]
        .as_str()
        .unwrap()
        .contains("never replaced unless overwrite is true"));
    assert_eq!(schema["overwrite"]["type"], "boolean");

    let out_dir = dir.path().join("all");
    let all = client.call(
        "convert_all",
        json!({"inputs": [cube, fixture("synthetic_cube.ipt")], "out_dir": out_dir,
               "verify": false, "jobs": 2}),
    );
    assert_eq!(all["isError"], false, "{all}");
    assert_eq!(all["structuredContent"]["schema"], "dutchman.convert-all/1");
    assert_eq!(all["structuredContent"]["converted"], 2);
    assert!(out_dir.join("generated_unit_cube.sc").is_file());
    assert!(out_dir.join("synthetic_cube.sc").is_file());

    // The same batch, each file in a converter of its own, with an anonymous report.
    let anon = dir.path().join("anon.json");
    let journal = dir.path().join("journal.jsonl");
    let all = client.call(
        "convert_all",
        json!({"inputs": [cube], "out_dir": out_dir, "verify": false, "timeout": 300,
               "max_memory_mb": 4096, "journal": journal, "report_anon": anon}),
    );
    assert_eq!(all["isError"], false, "{all}");
    let salt = all["structuredContent"]["report_anon"]["salt"]
        .as_str()
        .unwrap();
    assert_eq!(salt.len(), 32);
    let report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&anon).unwrap()).unwrap();
    assert_eq!(report["schema"], "dutchman.report-anon/1");
    assert_eq!(report["totals"]["converted"], 1);
    assert_eq!(report["run"]["max_memory_mb"], 4096);
    assert!(journal.is_file());

    client.finish();
}

#[test]
fn contents_matches_the_cli_report_without_writing_a_design() {
    let _integration_test = crate::parallel_test();
    check_contents_matches_cli("design_sketch_constraints.f3d", "mapped");
}

#[cfg(feature = "freecad")]
#[test]
fn freecad_contents_matches_the_cli_report_without_writing_a_design() {
    let _integration_test = crate::parallel_test();
    // The old generated archive carries legacy reader history summaries.
    // Use the public FreeCAD recipe whose history is read into typed design.
    check_contents_matches_cli("freecad-1.1.4-A01/P01a.FCStd", "needs_solidcraft_check");
}

fn check_contents_matches_cli(fixture_name: &str, verdict: &str) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("project folder");
    std::fs::create_dir(&folder).unwrap();
    let input = folder.join(std::path::Path::new(fixture_name).file_name().unwrap());
    std::fs::copy(fixture(fixture_name), &input).unwrap();

    let mut server_command = Command::new(env!("CARGO_BIN_EXE_dutchman-mcp"));
    let mut cli_command = Command::new(env!("CARGO_BIN_EXE_dutchman"));
    server_command.env("SOLIDCRAFT_CLI", dir.path().join("no-solidcraft-cli"));
    cli_command.env("SOLIDCRAFT_CLI", dir.path().join("no-solidcraft-cli"));
    #[cfg(unix)]
    let marker = {
        use std::os::unix::fs::PermissionsExt;
        let fake_cli = dir.path().join("solidcraft-cli");
        std::fs::write(
            &fake_cli,
            "#!/bin/sh\nprintf invoked > \"$0.called\"\nprintf 'solidcraft-cli 0.18.2\\n'\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        server_command.env("SOLIDCRAFT_CLI", &fake_cli);
        cli_command.env("SOLIDCRAFT_CLI", &fake_cli);
        fake_cli.with_extension("called")
    };
    let mut client = Client::start_command(server_command);
    let reply = client.call("contents", json!({"input": input}));
    assert_eq!(reply["isError"], false, "{reply}");
    let report = &reply["structuredContent"];
    assert_eq!(report["schema"], "dutchman.contents/1");
    assert_eq!(report["input"]["path"], input.display().to_string());
    assert_eq!(
        report["solidcraft_version"],
        dutchman_solidcraft::SolidCraftVersion::default().to_string()
    );
    assert!(report["features"]["count"].as_u64().unwrap() > 0);
    assert!(report["features"]["verdicts"][verdict].as_u64().unwrap() > 0);
    let text: Value = serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(&text, report);

    let cli = cli_command
        .args(["contents", "--json"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(cli.status.success(), "{cli:?}");
    let cli_report: Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(&cli_report, report);
    client.finish();
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    #[cfg(unix)]
    assert!(!marker.exists(), "contents must not launch SolidCraft");
}

#[test]
fn iges_tools_return_the_shared_refusal_without_decoding() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("design.iges");
    let output = dir.path().join("out.solidcraft");
    std::fs::write(&input, b"not IGES data").unwrap();
    let mut client = Client::start();
    for (tool, arguments) in [
        ("convert", json!({"input": input, "output": output})),
        ("inspect", json!({"input": input})),
        ("contents", json!({"input": input})),
        (
            "convert_all",
            json!({"inputs": [input], "out_dir": dir.path().join("out")}),
        ),
    ] {
        let result = client.call(tool, arguments);
        assert_eq!(result["isError"], true);
        let content = &result["structuredContent"];
        let report = if tool == "convert_all" {
            &content["results"][0]
        } else {
            content
        };
        assert_eq!(report["input"]["words"], "open it in SolidCraft directly");
        assert_eq!(
            report["error"]["message"],
            "Dutchman doesn't convert IGES yet: open it in SolidCraft directly (File > Import)."
        );
        let text: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(&text, content);
    }
    client.finish();
    assert!(!output.exists());
    assert!(!dir.path().join("out").join("design.solidcraft").exists());
}

#[test]
fn dry_run_estimates_without_decoding_or_writing_and_narrows_presets() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("synthetic.ipt");
    std::fs::write(&input, b"not a CAD design; pre-read only").unwrap();
    let output = dir.path().join("never-written.solidcraft");
    let mut client = Client::start();
    for (preset, positions) in [
        ("fast", "smart"),
        ("standard", "last-shown"),
        ("full", "first-placed"),
    ] {
        let reply = client.call(
            "convert",
            json!({"input": input, "output": output, "dry_run": true,
            "preset": preset, "part_positions":positions, "history": false, "sketches": false, "joints": false}),
        );
        assert_eq!(reply["isError"], false, "{reply}");
        let report = &reply["structuredContent"];
        assert!(report["estimate"]["peak_bytes"].as_u64().unwrap() > 0);
        assert!(report["estimate"]["seconds"].as_u64().unwrap() > 0);
        assert!(report["estimate"]["band"].as_f64().unwrap() > 0.0);
        assert_eq!(
            report["choices"],
            json!({"preset": preset, "part_positions":positions, "stored_placements":positions=="first-placed", "history": false, "sketches": false, "joints": false})
        );
        assert!(report["fits"].is_boolean() || report["fits"].is_null());
        assert!(!output.exists());
    }
    let reply = client.call("convert", json!({"input": input, "dry_run": true}));
    assert_eq!(
        reply["isError"], false,
        "output is optional for a dry run: {reply}"
    );
    let reply = client.call(
        "convert",
        json!({"input": input, "dry_run": true, "preset": "quick"}),
    );
    assert_eq!(reply["isError"], true);
    let reply = client.call(
        "convert",
        json!({"input": input, "dry_run": true, "history": "no"}),
    );
    assert_eq!(reply["isError"], true);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    client.finish();
}

#[test]
fn a_dry_run_reports_the_estimate_and_conversion_does_not_refuse_on_it() {
    let _integration_test = crate::parallel_test();
    let Some(available) = dutchman::choices::available_memory() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("synthetic.step");
    std::fs::File::create(&input)
        .unwrap()
        .set_len(available.saturating_add(2_000_000_000))
        .unwrap();
    let output = dir.path().join("never-written.solidcraft");
    let mut client = Client::start();
    let preview = client.call(
        "convert",
        json!({"input": input, "preset": "full", "dry_run": true}),
    );
    assert_eq!(preview["isError"], false);
    assert_eq!(preview["structuredContent"]["fits"], false);
    // An estimate doesn't refuse; the decoder's own file-size guard answers here.
    let converted = client.call(
        "convert",
        json!({"input": input, "output": output, "preset": "full"}),
    );
    assert_eq!(converted["isError"], true, "{converted}");
    assert!(!converted["structuredContent"]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("needs about"));
    assert!(!output.exists());
    client.finish();
}

#[test]
fn diagnostics_paths_are_optional_on_both_converting_tools() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start();
    let tools = client.request("tools/list", json!({}));
    for name in ["convert", "convert_all"] {
        let tool = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap();
        assert_eq!(
            tool["inputSchema"]["properties"]["diagnostics"]["type"],
            "string"
        );
        assert_eq!(
            tool["inputSchema"]["properties"]["diagnostics_default"]["type"],
            "boolean"
        );
    }
    for batch in [false, true] {
        let log = dir.path().join(format!("{batch}.jsonl"));
        let (name, args) = if batch {
            (
                "convert_all",
                json!({"inputs": [fixture("generated_unit_cube.f3d")],
                "out_dir": dir.path().join("batch"), "diagnostics": log, "verify": false, "jobs": 1}),
            )
        } else {
            (
                "convert",
                json!({"input": fixture("generated_unit_cube.f3d"),
                "output": dir.path().join("cube.solidcraft"), "diagnostics": log, "verify": false}),
            )
        };
        let result = client.call(name, args);
        assert_eq!(result["isError"], false, "{result}");
        let records: Vec<Value> = std::fs::read_to_string(log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records[0]["type"], "start");
        assert_eq!(records.last().unwrap()["type"], "end");
    }
    let result = client.call("convert", json!({"input": fixture("generated_unit_cube.f3d"),
        "output": dir.path().join("refused.solidcraft"), "diagnostics": dir.path().join("refused.jsonl"), "diagnostics_default": true}));
    assert_eq!(result["isError"], true);
    assert!(!dir.path().join("refused.jsonl").exists());
    client.finish();
}

#[test]
fn repro_returns_anonymous_content_and_only_explicitly_returns_the_local_key() {
    let _integration_test = crate::parallel_test();
    let mut client = Client::start();
    for include in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let result = client.call(
            "repro",
            json!({"input": fixture("generated_unit_cube.f3d"),
            "out": dir.path(), "include_local_key": include}),
        );
        assert_eq!(result["isError"], false, "{result}");
        let content = &result["structuredContent"];
        assert_eq!(content["anonymous"]["status"], "no_failure_to_reproduce");
        assert_eq!(content.get("local_key").is_some(), include);
        assert!(content["paths"]["local_key"]
            .as_str()
            .unwrap()
            .ends_with("local-key.json"));
    }
}

#[test]
fn diagnostic_tools_use_guarded_workers_and_do_not_return_local_paths() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start();
    for tool in ["diagnose", "diagnose_narrow"] {
        let result = client.call(
            tool,
            json!({"input": fixture("generated_unit_cube.f3d"), "out": dir.path().join(tool)}),
        );
        assert_eq!(result["isError"], false, "{result}");
        let text = result.to_string();
        assert!(!text.contains(dir.path().to_str().unwrap()), "{text}");
        assert!(!text.contains("generated_unit_cube"), "{text}");
        assert!(result["structuredContent"]["paths"].is_null());
    }
    for (tool, args) in [
        (
            "convert_part",
            json!({"input": fixture("generated_unit_cube.f3d"), "part": 1}),
        ),
        (
            "stop_at_feature",
            json!({"input": fixture("generated_unit_cube.f3d"), "part": 1, "feature": 0}),
        ),
    ] {
        let result = client.call(tool, args);
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(result["structuredContent"]["converted"], true, "{result}");
        assert_eq!(
            result["structuredContent"]["schema"],
            "dutchman.part-trial/1"
        );
    }
    for key in ["neighbors", "neighbours"] {
        let result = client.call(
            "convert_part",
            json!({"input": fixture("generated_unit_cube.f3d"), "part": 1, key: true}),
        );
        assert_eq!(result["isError"], false, "{key}: {result}");
        assert_eq!(result["structuredContent"]["neighbors"], true, "{key}");
    }
    for tool in [
        "diagnose",
        "diagnose_narrow",
        "same_failure",
        "make_report",
        "convert_part",
        "stop_at_feature",
    ] {
        let error = client.call(
            tool,
            json!({"input": "/private/design-name.f3d", "out": dir.path()}),
        );
        assert_eq!(error["isError"], true);
        assert!(!error.to_string().contains("design-name"));
        assert!(!error.to_string().contains(dir.path().to_str().unwrap()));
    }
    client.finish();
}

#[test]
#[cfg(feature = "freecad")]
#[ignore = "0.7-blocker #1933: cutting a FreeCAD history in the middle is refused"]
fn mcp_narrows_checks_and_builds_a_report_with_anonymous_results() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_dutchman-mcp"))
        .env("DUTCHMAN_DIAGNOSE_TEST_FAULT", "1:feature:2:fail")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut client = Client {
        stdin: child.stdin.take(),
        stdout: BufReader::new(child.stdout.take().unwrap()),
        child,
        next_id: 1,
    };
    let original = fixture("design_history.FCStd");
    let result = client.call(
        "diagnose_narrow",
        json!({"input": original, "out": dir.path()}),
    );
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(
        result["structuredContent"]["result"]["first_failing_feature"],
        2
    );
    let recipe = result["structuredContent"]["result"]["recipe"]
        .as_str()
        .unwrap();
    assert!(recipe.contains("Fusion"));
    let next_steps =
        std::fs::read_to_string(dir.path().join("diagnose/kit/next-steps.md")).unwrap();
    assert!(next_steps.contains(recipe));
    // Repack a synthetic fixture, giving it different bytes without adding any CAD source.
    let small = dir.path().join("private-small.FCStd");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&original).unwrap()).unwrap();
    let mut copy = zip::ZipWriter::new(std::fs::File::create(&small).unwrap());
    copy.set_comment("synthetic rebuilt file").unwrap();
    for at in 0..archive.len() {
        let mut member = archive.by_index(at).unwrap();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut member, &mut bytes).unwrap();
        copy.start_file(
            member.name().unwrap(),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        copy.write_all(&bytes).unwrap();
    }
    copy.finish().unwrap();
    let checked = client.call("same_failure", json!({"input": small, "out": dir.path()}));
    assert_eq!(checked["structuredContent"]["verdict"], "same", "{checked}");
    let made = client.call("make_report", json!({"input": small, "out": dir.path()}));
    assert_eq!(made["isError"], false, "{made}");
    assert!(dir.path().join("diagnose/dutchman-report.zip").exists());
    for value in [result, checked, made] {
        let text = value.to_string();
        assert!(!text.contains("private-small"));
        assert!(!text.contains(dir.path().to_str().unwrap()));
        assert!(!text.contains("design_history"));
    }
    client.finish();
}

#[test]
fn local_check_tools_return_anonymous_reports_and_fixed_errors() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("zq-secret-project");
    std::fs::create_dir(&input).unwrap();
    let file = input.join("zq-secret-part.f3d");
    std::fs::copy(fixture("generated_unit_cube.f3d"), &file).unwrap();
    let mut client = Client::start();
    for (tool, arguments) in [
        (
            "diagnose",
            json!({"input": file,"out": dir.path().join("ranked"),"part":1,
                "step_path":dir.path().join("zq-secret-missing.step"),
                "time_limit":"30s","memory_limit_mb":2048}),
        ),
        (
            "compare_step",
            json!({"input": file,"step_path": dir.path().join("zq-secret-missing.step"),
                "time_limit":30,"memory_mb":2048}),
        ),
        (
            "doctor",
            json!({"input": input,"out":dir.path().join("checked"),"jobs":1,"memory_mb":2048}),
        ),
    ] {
        let result = client.call(tool, arguments);
        assert_eq!(result["isError"], false, "{result}");
        let text = result.to_string();
        assert!(!text.contains("zq-secret-"), "{text}");
        assert!(
            !text.contains(&dir.path().to_string_lossy().to_string()),
            "{text}"
        );
    }
    let failed = client.call("diagnose", json!({"input":file,"out":false}));
    assert_eq!(failed["isError"], true);
    assert_eq!(failed["structuredContent"]["input"], Value::Null);
    assert!(!failed.to_string().contains("zq-secret-"));
    client.finish();
}

#[test]
fn read_report_preserves_saved_losses_after_original_and_design_are_deleted() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("original.f3d");
    let output = dir.path().join("result.sc");
    std::fs::copy(fixture("generated_unit_cube.f3d"), &input).unwrap();
    let mut client = Client::start();
    let converted = client.call(
        "convert",
        json!({"input": input, "output": output, "verify": false}),
    );
    assert_eq!(converted["isError"], false);
    let saved = converted["structuredContent"].clone();
    assert!(!saved["losses"].as_array().unwrap().is_empty());
    dutchman::saved_report::save(&output, &saved).unwrap();
    std::fs::remove_file(&input).unwrap();
    std::fs::remove_file(&output).unwrap();
    for path in [&output, &output.with_extension("report.json")] {
        let reply = client.call("read_report", json!({"input": path}));
        assert_eq!(reply["isError"], false);
        let mut read = reply["structuredContent"].clone();
        let groups = read.as_object_mut().unwrap().remove("loss_groups").unwrap();
        // A saved report now also names Dutchman and the source it was made from, which is how
        // a later conversion knows the report is its own to replace.
        let generator = read.as_object_mut().unwrap().remove("generator").unwrap();
        assert_eq!(generator["name"], "Dutchman");
        assert!(generator["source"]["path_sha256"].is_string());
        assert_eq!(read, saved);
        let count: u64 = groups
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["count"].as_u64().unwrap())
            .sum();
        assert_eq!(count, saved["losses"].as_array().unwrap().len() as u64);
        for group in groups.as_array().unwrap() {
            for loss in group["losses"].as_array().unwrap() {
                assert_eq!(loss["code"], group["code"]);
                assert_eq!(loss["stage"], group["stage"]);
                assert!(saved["losses"].as_array().unwrap().contains(loss));
            }
        }
    }
    assert!(!input.exists());
    assert!(!output.exists());
    client.finish();
}

#[test]
fn read_report_groups_by_both_code_and_stage_and_keeps_all_recorded_outcomes() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.report.json");
    let saved = json!({"schema": dutchman::json::CONVERT, "ok": true,
        "input": {"path": "/private/part.f3d"}, "output": {"path": "/private/part.sc"},
        "losses": [
            {"code": "test", "stage": "decode", "message": "first"},
            {"code": "test", "stage": "write", "message": "second"},
            {"code": "test", "stage": "decode", "message": "third"},
            {"code": null, "stage": "write", "message": "uncoded"}],
        "history": {"features": [{"name": "Private feature", "status": "blocked"}], "parts": [{"features": []}]},
        "completeness": {"placed": 3, "placements": 4, "left_out": [{"file": "missing.ipt", "count": 1}]},
        "verification": {"status": "partial"}});
    std::fs::write(&path, saved.to_string()).unwrap();
    let mut client = Client::start();
    let reply = client.call("read_report", json!({"input": path}));
    assert_eq!(reply["isError"], false);
    let mut read = reply["structuredContent"].clone();
    let groups = read.as_object_mut().unwrap().remove("loss_groups").unwrap();
    assert_eq!(read, saved);
    assert_eq!(groups.as_array().unwrap().len(), 3);
    let decode = groups
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["stage"] == "decode")
        .unwrap();
    assert_eq!(decode["count"], 2);
    assert_eq!(
        decode["losses"],
        json!([saved["losses"][0], saved["losses"][2]])
    );
    client.finish();
}

#[test]
fn read_report_refuses_missing_malformed_wrong_schema_and_oversized_reports() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.report.json");
    let mut client = Client::start();
    assert_eq!(
        client.call("read_report", json!({"input": path}))["isError"],
        true
    );
    for bytes in [
        "not JSON",
        "{}",
        r#"{"schema":"dutchman.convert-all/1","ok":true}"#,
        r#"{"schema":"dutchman.convert/1","ok":true}"#,
    ] {
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(
            client.call("read_report", json!({"input": path}))["isError"],
            true
        );
    }
    std::fs::File::create(&path)
        .unwrap()
        .set_len(dutchman::saved_report::MAX_BYTES + 1)
        .unwrap();
    assert_eq!(
        client.call("read_report", json!({"input": path}))["isError"],
        true
    );
    let failed = dir.path().join("part.failed.json");
    std::fs::write(&failed, json!({"schema": dutchman::json::CONVERT, "ok": false, "error": {"message": "not supported yet"}}).to_string()).unwrap();
    let reply = client.call("read_report", json!({"input": failed}));
    assert_eq!(reply["isError"], true);
    assert_eq!(
        reply["structuredContent"]["error"]["message"],
        "not supported yet"
    );
    client.finish();
}

#[test]
fn version_and_help_print_and_exit_without_stdin() {
    let _integration_test = crate::parallel_test();
    for (flag, expected) in [
        (
            "--version",
            format!("dutchman-mcp {}", env!("CARGO_PKG_VERSION")),
        ),
        ("-V", format!("dutchman-mcp {}", env!("CARGO_PKG_VERSION"))),
        ("--help", "Usage: dutchman-mcp".to_string()),
    ] {
        // stdin is left open and never written to; the process must still exit by itself.
        let mut child = Command::new(env!("CARGO_BIN_EXE_dutchman-mcp"))
            .arg(flag)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = String::new();
        std::io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut out).unwrap();
        assert!(child.wait().unwrap().success(), "{flag}");
        assert!(out.contains(&expected), "{flag}: {out}");
    }
}

#[test]
fn mcp_path_tools_refuse_escapes_and_keep_allowed_paths() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("allowed");
    let outside = dir.path().join("outside");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_dutchman-mcp"));
    command.current_dir(&root).env("DUTCHMAN_MCP_ROOT", &root);
    let mut client = Client::start_command(command);
    let listed = client.request("tools/list", json!({}));
    let path_keys = [
        "input",
        "output",
        "out",
        "out_dir",
        "inputs",
        "folder",
        "project",
        "search",
        "solidcraft",
        "diagnostics",
        "journal",
        "report_anon",
        "report_key",
        "step_path",
        "bearer_token_file",
    ];
    let mut escapes = vec![PathBuf::from("../outside/file"), outside.join("file")];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
        escapes.push(root.join("escape/new/file"));
    }
    #[cfg(windows)]
    {
        // Directory junctions do not require the symlink privilege on Windows.
        let status = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(root.join("escape"))
            .arg(&outside)
            .status()
            .unwrap();
        assert!(status.success());
        escapes.push(root.join("escape/new/file"));
    }
    for tool in listed["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        for (key, property) in tool["inputSchema"]["properties"].as_object().unwrap() {
            if !path_keys.contains(&key.as_str()) {
                continue;
            }
            for escape in &escapes {
                let value = if property["type"] == "array" {
                    json!([root.join("allowed"), escape])
                } else {
                    json!(escape)
                };
                let reply = client.call(name, json!({key: value}));
                assert_eq!(reply["isError"], true, "{name}.{key}: {reply}");
                let text = reply.to_string();
                assert!(text.contains("allowed root"), "{name}.{key}: {reply}");
                assert!(
                    text.contains(&root.to_string_lossy().replace('\\', "\\\\")),
                    "{reply}"
                );
            }
        }
    }
    // Check allowed report paths and write a synthetic preview under the root.
    // An ordinary tool error here must not be mistaken for a root refusal.
    for input in [
        json!("missing.report.json"),
        json!(root.join("missing.report.json")),
    ] {
        let reply = client.call("read_report", json!({"input": input}));
        assert!(!reply.to_string().contains("allowed root"), "{reply}");
    }
    let preview = client.call(
        "report_preview",
        json!({
            "folder": root.join("new/report"), "report_id": "f0123456789abcdef",
            "source_format": "f3d", "signature": "decode"
        }),
    );
    assert_ne!(preview["isError"], true, "{preview}");
    assert!(root.join("new/report").exists());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    client.finish();
}

/// Check full paths, so mentioning a similarly named field elsewhere is insufficient.
fn assert_convert_fields_documented(value: &Value, path: &str) {
    let docs = include_str!("../../../../docs/mcp.md");
    match value {
        Value::Object(fields) => {
            for (key, child) in fields {
                let field = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                assert!(
                    docs.lines()
                        .any(|line| line.starts_with(&format!("| `{field}` |"))),
                    "MCP convert field `{field}` needs a row in docs/mcp.md"
                );
                assert_convert_fields_documented(child, &field);
            }
        }
        Value::Array(items) => {
            for child in items {
                assert_convert_fields_documented(child, &format!("{path}[]"));
            }
        }
        _ => {}
    }
}

#[test]
fn convert_result_fields_are_documented() {
    let _integration_test = crate::parallel_test();
    let dir = tempfile::tempdir().unwrap();
    let mut client = Client::start();
    // Existing fixtures are synthetic; no installed SolidCraft CLI is needed.
    for name in ["generated_unit_cube.f3d", "design_sketch_constraints.f3d"] {
        let reply = client.call(
            "convert",
            json!({"input": fixture(name), "output": dir.path().join(format!("{name}.sc")),
                   "verify": false, "solidcraft_version": "0.18.2", "preset": "full"}),
        );
        assert_eq!(reply["isError"], false, "{reply}");
        assert_convert_fields_documented(&reply["structuredContent"], "");
    }
    let dry = client.call(
        "convert",
        json!({"input": fixture("generated_unit_cube.f3d"), "dry_run": true}),
    );
    assert_eq!(dry["isError"], false, "{dry}");
    assert_convert_fields_documented(&dry["structuredContent"], "");
    let failed = client.call(
        "convert",
        json!({"input": fixture("generated_unit_cube.f3d"), "output": dir.path().join("cube.step"),
               "verify": false, "solidcraft_version": "0.18.2"}),
    );
    assert_eq!(failed["isError"], true, "{failed}");
    assert_convert_fields_documented(&failed["structuredContent"], "");
    client.finish();
}

#[test]
#[should_panic(expected = "MCP convert field `history.features[].undocumented` needs a row")]
fn convert_field_documentation_check_rejects_unknown_nested_fields() {
    let _integration_test = crate::parallel_test();
    assert_convert_fields_documented(
        &json!({"history": {"features": [{"undocumented": true}]}}),
        "",
    );
}

/// Pin the public discovery contract, including descriptions, schemas, and annotations.
/// Only the build version varies between releases; tool and schema versions stay pinned.
#[test]
fn tools_list_matches_golden() {
    let _integration_test = crate::parallel_test();
    let mut client = Client::start();
    let init = client.request(
        "initialize",
        json!({"protocolVersion": "2025-06-18", "capabilities": {},
               "clientInfo": {"name": "test", "version": "0"}}),
    );
    let mut server_info = init["result"]["serverInfo"].clone();
    assert!(server_info["version"]
        .as_str()
        .is_some_and(|v| !v.is_empty()));
    server_info["version"] = json!("<version>");
    client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let listed = client.request("tools/list", json!({}));
    client.finish();

    let actual = json!({"serverInfo": server_info, "tools": listed["result"]["tools"]});
    let expected: Value =
        serde_json::from_str(include_str!("../golden/mcp-tools-list.json")).unwrap();
    assert_eq!(
        actual, expected,
        "Review public tool changes and update the golden intentionally"
    );

    let docs = include_str!("../../../../docs/mcp.md");
    for tool in expected["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        assert!(
            docs.contains(&format!("`{name}`")),
            "Document {name} in docs/mcp.md"
        );
    }
}
