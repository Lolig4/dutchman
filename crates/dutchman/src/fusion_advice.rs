//! Advice about the timeline exporter, shared by desktop results and the CLI.
use serde_json::Value;

pub const RELEASES: &str = "https://github.com/dutchman-cad/dutchman-export-fusion/releases";
pub const HINT: &str = "Have this design in Fusion? Our Fusion exporter often keeps more timeline steps: dutchman addin install fusion";

/// Offer help only for Fusion archives with an actual failure or loss. An unchecked but
/// otherwise complete history, and a design that never had history, need no suggestion.
pub fn needed(report: &Value) -> bool {
    let extension = report
        .pointer("/input/extension")
        .and_then(Value::as_str)
        .or_else(|| {
            std::path::Path::new(report.pointer("/input/path")?.as_str()?)
                .extension()?
                .to_str()
        });
    if !extension
        .is_some_and(|ext| ext.eq_ignore_ascii_case("f3d") || ext.eq_ignore_ascii_case("f3z"))
    {
        return false;
    }
    // A file that isn't there, or an output that can't be written, is not a design we lost
    // steps of. A memory limit is recorded at the same stage, and there the exporter helps.
    let error = |field: &str| {
        report
            .get("error")
            .and_then(|error| error.get(field))
            .and_then(Value::as_str)
    };
    if error("stage") == Some("input") && error("kind") != Some("memory_budget") {
        return false;
    }
    report.get("ok") == Some(&Value::Bool(false))
        || crate::present::incomplete(report)
        || report.get("mode").and_then(Value::as_str) == Some("partial_history")
        || matches!(
            report
                .pointer("/verification/status")
                .and_then(Value::as_str),
            Some("flattened" | "differs")
        )
        || report.get("history").is_some_and(history_lost)
        || report
            .pointer("/history/parts")
            .and_then(Value::as_array)
            .is_some_and(|parts| parts.iter().any(history_lost))
        || crate::json::components(report).iter().any(|component| {
            component.flattened.is_some() && (component.dropped > 0 || component.degraded > 0)
        })
        || report
            .get("losses")
            .and_then(Value::as_array)
            .is_some_and(|losses| {
                losses.iter().any(|loss| {
                    loss.get("code")
                        .and_then(Value::as_str)
                        .is_some_and(|code| {
                            matches!(
                                code,
                                "history/body-fallback-imported" | "history/curved-end-imported"
                            )
                        })
                })
            })
}

fn history_lost(history: &Value) -> bool {
    let count = |key: &str| history.get(key).and_then(Value::as_u64);
    count("mapped")
        .zip(count("needing"))
        .is_some_and(|(mapped, needing)| mapped < needing)
        || history.get("status").and_then(Value::as_str) == Some("flattened")
        || history
            .get("rest_imported_from")
            .is_some_and(|value| !value.is_null())
        || history
            .get("features")
            .and_then(Value::as_array)
            .is_some_and(|features| {
                features.iter().any(|feature| {
                    matches!(
                        feature.get("status").and_then(Value::as_str),
                        Some("left_out" | "blocked")
                    ) || feature.get("final_body") == Some(&Value::Bool(true))
                })
            })
}

/// Additive conversion advice; consumers can ignore it. This makes no installation or
/// network request, and carries no design data.
pub fn annotate(report: &mut Value) {
    if report.get("schema").and_then(Value::as_str) != Some(crate::json::CONVERT) || !needed(report)
    {
        return;
    }
    if let Some(fields) = report.as_object_mut() {
        fields.insert(
            "fusion_exporter".into(),
            serde_json::json!({
                "install_command": "dutchman addin install fusion",
                "releases": RELEASES,
            }),
        );
    }
}

/// At most one line for a batch; machine-readable and quiet output never gets this hint.
pub fn hint<'a>(
    reports: impl IntoIterator<Item = &'a Value>,
    json: bool,
    quiet: bool,
) -> Option<&'static str> {
    (!json && !quiet && reports.into_iter().any(needed)).then_some(HINT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fusion_failures_incomplete_results_and_lost_steps_only() {
        let losses = [
            json!({"ok": false}),
            json!({"ok": true, "completeness": {"left_out": [{"count": 1}]}}),
            json!({"ok": true, "mode": "partial_history"}),
            json!({"ok": true, "history": {"mapped": 2, "needing": 3}}),
            json!({"ok": true, "history": {"features": [{"status": "left_out"}]}}),
            json!({"ok": true, "history": {"features": [{"status": "mapped", "final_body": true}]}}),
            json!({"ok": true, "history": {"parts": [{"status": "flattened"}]}}),
            json!({"ok": true, "losses": [{"code": "history/body-fallback-imported"}]}),
            json!({"ok": true, "losses": [{"code": "history/curved-end-imported"}]}),
        ];
        let complete = [
            json!({"ok": true, "mode": "history", "verification": {"status": "unverified"},
                "history": {"mapped": 2, "needing": 2, "total": 3}}),
            json!({"ok": true, "mode": "import", "history": {"mapped": 0, "needing": 0}}),
            json!({"ok": true, "losses": [{"level": "Info", "subject": "history", "message": "a note"}]}),
            json!({"ok": true, "mode": "import", "verification": {"status": "not_applicable"},
                "losses": [{"level": "Info", "subject": "history", "message": "flattened: the design carries no feature history"}]}),
        ];
        let cases = losses
            .into_iter()
            .map(|report| (report, true))
            .chain(complete.into_iter().map(|report| (report, false)));
        for (mut report, expected) in cases {
            for extension in ["f3d", "F3Z", "step", "ipt"] {
                report["input"] =
                    json!({"path": format!("design.{extension}"), "extension": extension});
                assert_eq!(
                    needed(&report),
                    expected && matches!(extension, "f3d" | "F3Z"),
                    "{report}"
                );
            }
        }
    }

    #[test]
    fn optional_advice_is_only_in_affected_conversion_reports() {
        for (schema, path, ok, offered) in [
            (crate::json::CONVERT, "part.f3d", false, true),
            (crate::json::CONVERT, "part.f3z", false, true),
            (crate::json::CONVERT, "part.step", false, false),
            (crate::json::CONVERT, "part.f3d", true, false),
            (crate::json::INSPECT, "part.f3d", false, false),
        ] {
            let mut report = json!({"schema": schema, "input": {"path": path}, "ok": ok});
            annotate(&mut report);
            assert_eq!(report.get("fusion_exporter").is_some(), offered);
            if offered {
                assert_eq!(report["fusion_exporter"]["releases"], RELEASES);
            }
        }
    }

    #[test]
    fn a_file_that_was_never_read_gets_no_advice() {
        for (error, offered) in [
            (json!({"stage": "input", "kind": "io"}), false),
            (json!({"stage": "input"}), false),
            (json!({"stage": "input", "kind": "memory_budget"}), true),
            (json!({"stage": "decode", "kind": "decode"}), true),
        ] {
            let report = json!({"ok": false, "input": {"path": "design.f3d"}, "error": error});
            assert_eq!(needed(&report), offered, "{report}");
        }
    }

    #[test]
    fn batch_hint_once_and_only_in_text_mode() {
        let report = json!({"ok": false, "input": {"path": "design.f3d"}});
        assert_eq!(hint([&report, &report], false, false), Some(HINT));
        assert_eq!(hint([&report], true, false), None);
        assert_eq!(hint([&report], false, true), None);
        assert_eq!(hint([], false, false), None);
    }
}
