//! Explicit release check only: normal CI never enters this test.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use dutchman::onshape::{fetch_gated, DocumentUrl, FetchAuth, NetworkClient, Store};
use serde_json::Value;
use std::process::Command;

#[test]
#[ignore = "requires DUTCHMAN_ONSHAPE_LIVE_URL and Onshape API credentials; spends API calls"]
fn live_part_studio_fetch_converts_with_history_within_budget() {
    let _integration_test = crate::parallel_test();
    // Require the explicit opt-in before loading credentials or creating a network client.
    let url = std::env::var("DUTCHMAN_ONSHAPE_LIVE_URL")
        .expect("Set DUTCHMAN_ONSHAPE_LIVE_URL to a Part Studio with feature history");
    let source = DocumentUrl::parse(&url, None).expect("Use an Onshape Part Studio URL");
    let credentials = Store::system()
        .load()
        .expect("Connect Onshape or set both API key variables");
    dutchman::onshape::check_key_host(credentials.host(), &source.host)
        .expect("Use credentials for the URL's Onshape host");
    // A cold cache makes the count meaningful and keeps captured data out of the shared cache.
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let bundle = dir.path().join("live.onshape-bundle");
    const BUDGET: u32 = 50;
    let result = fetch_gated(
        &mut NetworkClient::default(),
        &FetchAuth::ApiKeys(credentials),
        &source,
        &bundle,
        &dir.path().join("cache"),
        Some(BUDGET),
        true,
    );
    // Print only categories and counts: the document and responses stay private.
    let report = result.unwrap_or_else(|error| {
        panic!(
            "Live fetch refused or failed: {} after {} calls",
            error.kind.code(),
            error.calls
        )
    });
    assert!(report.calls > 0 && report.calls <= BUDGET);
    eprintln!("Live fetch: {} API calls (budget {BUDGET})", report.calls);
    let output = Command::new(env!("CARGO_BIN_EXE_dutchman"))
        .arg("convert")
        .arg(&bundle)
        .arg("-o")
        .arg(dir.path().join("live.sc"))
        .arg("--json")
        .output()
        .expect("Run the converter");
    assert!(
        output.status.success(),
        "Live conversion failed; keep diagnostics private"
    );
    let converted: Value = serde_json::from_slice(&output.stdout).expect("Conversion JSON report");
    assert!(
        converted["history"]["features"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()),
        "Expected feature history rows"
    );
}
