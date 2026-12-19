#![allow(clippy::unwrap_used)]

use dutchman::{batch, identity, json};
use serde_json::json;

#[test]
fn partial_conversion_text_report_matches_golden() {
    let _integration_test = crate::parallel_test();
    // Synthetic conversion report: no CAD files or external programs are needed.
    let report = json!({
        "schema": "dutchman.convert/1", "ok": true,
        "input": {"path": "sources/bracket.ipt"},
        "output": {"path": "converted/bracket.sc"},
        "mode": "partial_history",
        "history": {"rebuilt": 2, "needing": 3},
        "verification": {"status": "partial", "reason": "2 of 3 features kept"},
        "losses": [
            {"level": "Degraded", "subject": "history",
             "message": "The fillet is not supported yet. The remaining geometry was imported."},
            {"level": "Info", "subject": "appearance",
             "message": "The body color was retained."}
        ]
    });
    // Use the same rendering path as the text report saved beside a conversion.
    let rendered = json::full_log(&report, &batch::line(&report));
    let header = identity::header(&report);
    let body = rendered.strip_prefix(&format!("{header}\n")).unwrap();
    let actual = format!("<build identity>\n{body}");
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/partial-conversion.report.txt");
    if std::env::var_os("DUTCHMAN_UPDATE_GOLDEN").is_some() {
        std::fs::write(&golden, &actual).unwrap();
    }
    let expected = std::fs::read_to_string(&golden).unwrap();
    assert_eq!(
        actual,
        expected,
        "Text report changed; review it, then set DUTCHMAN_UPDATE_GOLDEN=1 to update {}",
        golden.display()
    );
}
