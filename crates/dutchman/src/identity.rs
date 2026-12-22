//! Build identity shared by saved logs and reports.
use serde_json::{json, Map, Value};

/// The commit this program was built from, as the build stated it in `DUTCHMAN_COMMIT` (or
/// the CI's `GITHUB_SHA`, see `build.rs`). `None` when the build stated none, or something
/// that is not a commit hash.
pub fn stated_commit() -> Option<&'static str> {
    checked(option_env!("DUTCHMAN_COMMIT"))
}

/// A commit hash is 7 to 40 lowercase hex characters; anything else is not claimed.
fn checked(value: Option<&str>) -> Option<&str> {
    value.filter(|hash| {
        (7..=40).contains(&hash.len())
            && hash
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The short commit the reports and logs name, or `unknown`.
pub fn commit() -> &'static str {
    short(stated_commit())
}

fn short(commit: Option<&str>) -> &str {
    commit.and_then(|hash| hash.get(..7)).unwrap_or("unknown")
}

pub fn target(report: &Value) -> Option<&str> {
    report
        .get("solidcraft_target")
        .and_then(Value::as_str)
        .or_else(|| report.pointer("/solidcraft/target").and_then(Value::as_str))
        .or_else(|| {
            report
                .get("results")
                .and_then(Value::as_array)?
                .iter()
                .find_map(target)
        })
}

pub fn fields(target: Option<&str>) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("version".into(), json!(crate::BUILD_VERSION));
    fields.insert("commit".into(), json!(commit()));
    fields.insert("solidcraft_target".into(), json!(target));
    fields.insert("os".into(), json!(std::env::consts::OS));
    fields.insert("arch".into(), json!(std::env::consts::ARCH));
    fields
}

pub fn add(report: &mut Value) {
    let fields = fields(target(report));
    if let Some(out) = report.as_object_mut() {
        out.extend(fields);
    }
}

pub fn header(report: &Value) -> String {
    let target = target(report).map_or_else(|| "not chosen".to_owned(), str::to_owned);
    format!(
        "Dutchman {} ({}) · SolidCraft target {} · {} {}",
        crate::BUILD_VERSION,
        commit(),
        target,
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_commit_hash_is_claimed() {
        let full = "0123456789abcdef0123456789abcdef01234567";
        for hash in ["0123abc", full] {
            assert_eq!(checked(Some(hash)), Some(hash));
        }
        let too_long = "0123456789abcdef0123456789abcdef012345678";
        for value in ["", "012abc", too_long, "0123abg", "0123ABC", " 0123abc"] {
            assert_eq!(checked(Some(value)), None, "{value:?}");
        }
        assert_eq!(checked(None), None);
        assert_eq!(short(Some(full)), "0123456");
        assert_eq!(short(None), "unknown");
    }

    #[test]
    fn saved_logs_start_with_identity() {
        for target in [None, Some("0.53")] {
            let mut report = json!({"solidcraft": {"target": target}, "results": []});
            add(&mut report);
            for key in ["version", "commit", "solidcraft_target", "os", "arch"] {
                assert!(report.get(key).is_some(), "{key}");
            }
            assert_eq!(report["solidcraft_target"], json!(target));
            for text in [
                crate::json::full_log(&report, "converted"),
                crate::batch::full_log(&report),
                crate::diagnose::text(&report),
            ] {
                assert_eq!(text.lines().next(), Some(header(&report).as_str()));
            }
        }
    }
}
