//! Counts and structural states only; native decoding stays in cadmpeg.
#[path = "alibre_profile_counts/revolve.rs"]
mod alibre_revolve_counts;
use dutchman_core::{design_history, read, Format, Report};
use serde_json::{json, Value};
use std::path::Path;
fn state(value: Option<&Value>) -> &'static str {
    match value.and_then(|v| v.get("kind")).and_then(Value::as_str) {
        Some("named") => "named",
        Some("unread") => "unread",
        Some("apply") => "apply",
        Some("new_body") => "new_body",
        Some("join") => "join",
        Some("cut") => "cut",
        Some("intersect") => "intersect",
        None => "absent",
        _ => "other",
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    for (part, input) in std::env::args().skip(1).enumerate() {
        let model = read(
            Format::AlibrePart,
            Path::new(&input),
            &mut Report::default(),
        )?;
        let index = design_history::states::StateIndex::new(&model.ir);
        let design = serde_json::to_value(&model.ir.design)?;
        let projected = design_history::project(&model.ir, &mut Report::default());
        let mut features = Vec::new();
        for (position, feature) in design
            .get("features")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let operation = feature
                .pointer("/definition/operation")
                .unwrap_or(&Value::Null);
            let kind = match operation.get("kind").and_then(Value::as_str) {
                Some("extrude") => "extrude",
                Some("revolve") => "revolve",
                _ => continue,
            };
            let id = feature.get("id").and_then(Value::as_str).unwrap_or("");
            let reason = projected
                .as_ref()
                .and_then(|(rows, _)| rows.get("features"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
                .and_then(|row| row.pointer("/definition/value/value/projection_reason"))
                .and_then(Value::as_str);
            let refusal = match reason {
                None => "none at projection",
                Some(r) if r.contains("profile") || r.contains("boundary") => {
                    "profile mapping or boundary proof is not supported yet"
                }
                Some(r) if r.contains("target") || r.contains("Boolean") => {
                    "Boolean targets are not supported yet"
                }
                Some(_) => "another operand is not supported yet",
            };
            features.push(json!({"position":position,"kind":kind,
                "refusal":refusal,"profile":state(operation.pointer("/value/profile/picks")),
                "boolean":state(operation.pointer("/value/output/boolean")),
                "operation":state(operation.pointer("/value/output/boolean/op")),
                "targets":state(operation.pointer("/value/output/boolean/targets/picks")),
                "revolve_structure":(kind == "revolve").then(|| alibre_revolve_counts::counts(&design, operation)),
                "proof_failure":proof_failure(reason),"body_counts":index.body_counts(id)}));
        }
        println!(
            "{}",
            json!({"part":part+1,"features":features,"projection_available":projected.is_some()})
        );
    }
    Ok(())
}

fn proof_failure(reason: Option<&str>) -> Value {
    if let Some(inner) =
        reason.and_then(|r| r.strip_prefix("its revolve axis sketch reference is not projected: "))
    {
        return json!({"selection_use":"revolve_axis", "failure":proof_failure(Some(inner))});
    }
    // Only literal messages present in our own source may be printed verbatim.
    // Dynamically formatted messages can contain private identities or dimensions.
    if let Some(reason) = reason {
        for (module, source) in [
            ("ops", include_str!("../src/design_history/ops.rs")),
            ("sketch", include_str!("../src/design_history/sketch.rs")),
            (
                "fragments",
                include_str!("../src/design_history/fragments.rs"),
            ),
        ] {
            if let Some(position) = source.find(&format!("\"{reason}\"")) {
                let function = source
                    .get(..position)
                    .and_then(|prefix| prefix.rsplit("fn ").next())
                    .and_then(|suffix| suffix.split(['(', '<']).next())
                    .unwrap_or("unknown");
                return json!({"function":format!("{module}::{function}"),"condition":reason});
            }
        }
    }
    let (function, condition) = match reason {
        None => ("none", "projection accepted"),
        Some(r) if r.starts_with("fragment boundary is not uniquely closed:") => (
            "fragments::ring",
            "boundary connectivity is not uniquely closed",
        ),
        Some("its profile picks are not boundaries of one sketch") => {
            ("ops::profile", "mixed sketches or extra pick fields")
        }
        Some("its profile has a native selection, which is not projected yet") => {
            ("ops::profile", "native annotation on selection")
        }
        Some("its profile sketch is malformed") => {
            ("ops::profile", "first pick does not resolve a sketch")
        }
        Some("its profile is read in a state other than its input") => {
            ("ops::profile", "selection state is not input")
        }
        Some("it states a profile fit, which is not projected yet") => {
            ("ops::refuse_stated", "profile fit is stated")
        }
        Some("a region boundary curve is not stated") => (
            "fragments::whole_ring",
            "selected carrier is absent, including filtered construction curves",
        ),
        Some(r) if r.contains("fragment carrier") && r.contains("not stated") => (
            "fragments::ring",
            "named carrier was not included in the curve map",
        ),
        Some(r) if r.contains("intersections with") => (
            "fragments::Curve::from",
            "curve kind has no analytic intersection implementation",
        ),
        Some(r) if r.contains("profile sketch") && r.contains("not projected") => (
            "ops::carrier -> Sketches::build",
            "selected sketch entity projection failed",
        ),
        Some(r) if r.contains("timeline position") || r.contains("not available before") => (
            "ops::carrier",
            "sketch is unavailable in the feature input state",
        ),
        Some(r) if r.contains("profile") && r.contains("named pick") => {
            ("ops::profile", "profile picks are not named")
        }
        Some(_) => (
            "unclassified",
            "add this static refusal to the counts allowlist",
        ),
    };
    json!({"function":function,"condition":condition})
}
