//! Stable diagnostics for construction gaps that retain the imported final body.
use dutchman_core::{Report, Severity};
use serde_json::Value;

const GAPS: &[(&str, &str, &str)] = &[
    ("overlapping blend groups with different tangent-chain settings", "history/blend-overlap-unresolved", "The overlapping selections have different tangent propagation settings; an equivalent combined blend has not been proven."),
    ("an extrude along its terminal cylinder axis", "history/terminal-cylinder-axis", "The extrusion direction is parallel to the terminal cylinder axis, so intersecting that cylindrical surface does not define a unique end."),
    ("a hole referring to a curved face", "history/curved-face-hole", "A curved support does not define a single sketch plane; a proven hole axis and entry location are needed."),
    ("its through-all cut has no earlier named body", "history/through-all-body-unresolved", "A through-all cut needs its earlier body resolved before its scope can be selected."),
    ("an extrude of a face from an object or to a plane", "history/face-extrude-object", "A body-face profile with object extents needs a proven start frame and terminating surface."),
    ("fillets other than constant-radius or chord-length", "history/fillet-construction-unresolved", "This fillet construction has no exact editable mapping yet; substituting a constant radius would change its shape."),
    ("two-offset fillets", "history/fillet-construction-unresolved", "This fillet has an offset on each face and its editable form is not proven here; substituting a constant radius would change its shape."),
    ("variable fillets", "history/fillet-construction-unresolved", "This fillet's radius changes along its edges and has no exact editable mapping yet; substituting a constant radius would change its shape."),
    ("curvature-continuous fillets", "history/fillet-construction-unresolved", "This fillet blends with curvature continuity and has no exact editable mapping yet; substituting a circular fillet would change its shape."),
    ("fillets with a tangency weight", "history/fillet-construction-unresolved", "This fillet's tangency weight has no exact editable mapping yet; substituting a circular fillet would change its shape."),
    ("its edges include one the decoder picked as the likeliest", "history/fillet-edge-ambiguous", "The source names several possible edges for this fillet and the rounded one is not proven; rounding the likeliest could put the fillet on the wrong edge."),
    ("its thread designation", "history/thread-unit-mismatch", "The thread designation and numeric dimensions disagree; resolve the source thread table units before writing an editable annotation."),
];

pub(super) fn report(feature: &Value, reason: &str, report: &mut Report) {
    if let Some((_, code, explanation)) = GAPS
        .iter()
        .find(|(prefix, _, _)| reason.starts_with(prefix))
    {
        report.push_coded(
            Severity::Degraded,
            super::describe(feature),
            code,
            format!("{explanation} The imported final geometry is retained. {reason}"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unrelated_refusals_do_not_claim_a_construction_gap() {
        let mut notes = Report::default();
        report(&json!({}), "its face is missing", &mut notes);
        assert!(notes.losses().is_empty());
    }

    #[test]
    fn construction_gaps_keep_distinct_named_losses_and_source_reasons() {
        for (reason, code, explanation) in GAPS {
            let mut notes = Report::default();
            report(&json!({"name": "Synthetic feature"}), reason, &mut notes);
            let loss = notes.losses().first().unwrap();
            assert_eq!(loss.code.as_deref(), Some(*code));
            assert_eq!(loss.severity, Severity::Degraded);
            assert!(loss.detail.contains(reason));
            assert!(loss.detail.contains(explanation));
        }
    }
}
