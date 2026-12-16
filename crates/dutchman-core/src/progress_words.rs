//! Local progress wording, kept together for a future message catalog.
use crate::{FeatureStep, ProgressEvent, RunningStep, Stage, StepKind};

pub fn counts(read: u64, total: Option<u64>) -> String {
    match total {
        Some(total) => format!("{read} of {total} designs read"),
        None => format!("{read} designs read"),
    }
}

pub fn total_elapsed(ms: u64) -> String {
    format!("{} elapsed", crate::elapsed(ms / 1000))
}

pub fn summary(event: &ProgressEvent) -> String {
    let checking = event
        .running
        .as_ref()
        .map_or(event.stage == Stage::SolidCraft, |step| {
            step.kind.is_check()
        });
    if checking {
        let mut text = event.running_line();
        let stopped = event.running.as_ref().is_some_and(check_stopped);
        if !stopped && (event.designs_total.is_some() || event.designs_read > 0) {
            text.push_str(&format!(
                ". {}.",
                counts(event.designs_read, event.designs_total)
            ));
        }
        return text;
    }
    let mut text = String::new();
    if let Some(job) = &event.job {
        text.push_str(&format!("Job: {} of {} designs; ", job.done, job.total));
    }
    if let Some(a) = &event.assembly {
        text.push_str(&format!(
            "Assembly: {}, {} of {} parts; ",
            a.name, a.done, a.total
        ));
    }
    text.push_str(&event.running_line());
    if let Some(feature) = event.feature_line() {
        text.push_str(&format!("; {feature}"));
        if event.measured_note().is_some() {
            text.push_str(" (checking by measurement, which takes longer)");
        }
    }
    if event.designs_total.is_some() || event.designs_read > 0 {
        text.push_str(&format!(
            "; {}",
            counts(event.designs_read, event.designs_total)
        ));
    }
    text.push_str(&format!("; {}", total_elapsed(event.elapsed_ms)));
    text
}

/// A stage in plain words: reading, building history, checking or writing.
pub fn stage(stage: Stage) -> &'static str {
    match stage {
        Stage::Input | Stage::Decode => "reading",
        Stage::Project | Stage::SolidCraft => "checking",
        Stage::Map => "building history",
        Stage::Write => "writing",
    }
}

/// The oldest active file stays visible even when its card is offscreen.
pub fn running_file(name: &str, event: &ProgressEvent, others: usize) -> String {
    let mut text = format!("{name}: {}", stage(event.stage));
    if others > 0 {
        text.push_str(&format!(
            " ({others} other file{} running)",
            if others == 1 { "" } else { "s" }
        ));
    }
    text.push_str(&format!("\n{}", event.running_line()));
    if let Some(feature) = event.feature_line() {
        text.push_str(&format!("\n{feature}"));
    }
    text
}

/// "Feature 29 of 37 · Extrude 1", or without the name when the source has none.
pub fn feature(feature: &FeatureStep) -> String {
    match &feature.name {
        Some(name) => format!("Feature {} of {} · {name}", feature.index, feature.total),
        None => format!("Feature {} of {}", feature.index, feature.total),
    }
}

/// Shown beside a feature while SolidCraft measures it against the original.
pub fn measured() -> &'static str {
    "Checking this feature by measurement in SolidCraft. Features checked by measurement take longer."
}

pub fn running(step: &RunningStep) -> String {
    running_text(step, true)
}

fn check_stopped(step: &RunningStep) -> bool {
    step.consequence.is_some() && step.limit_ms.is_some_and(|limit| step.elapsed_ms >= limit)
}

/// The part bar already identifies the target; keep just the step and elapsed time.
pub fn running_without_name(step: &RunningStep) -> String {
    running_text(step, false)
}

fn running_text(step: &RunningStep, show_name: bool) -> String {
    let name = step.name.as_deref().unwrap_or(match step.kind {
        StepKind::Opening => "the file",
        StepKind::Writing => "the output",
        _ => "the design",
    });
    if let (Some(limit), Some(consequence)) = (step.limit_ms, &step.consequence) {
        if step.elapsed_ms >= limit {
            // A part's own name stays as the file has it; a stand-in starts the sentence.
            let mut subject = name.to_owned();
            if step.name.is_none() {
                if let Some(first) = subject.get(..1) {
                    let upper = first.to_uppercase();
                    subject.replace_range(..1, &upper);
                }
            }
            if step.kind.is_check() {
                let outcome = if consequence == history_limit(false, true) {
                    "the history is kept, unverified and hidden, beside the imported geometry"
                } else {
                    consequence
                        .strip_prefix("the check stopped, and ")
                        .unwrap_or(consequence)
                };
                return format!(
                    "{subject}: SolidCraft's check passed its {} limit and stopped; {outcome}.",
                    crate::elapsed(limit / 1000)
                );
            }
            return format!(
                "{subject} took longer than the {} {} limit: {consequence}.",
                crate::elapsed(limit / 1000),
                if step.kind.is_check() {
                    "check"
                } else {
                    step.kind.id()
                }
            );
        }
    }
    let verb = match step.kind {
        StepKind::Opening | StepKind::Reading => "Reading",
        StepKind::Preparing if show_name => "Building history for",
        StepKind::Preparing => "Building history",
        StepKind::Checking
        | StepKind::CheckingOriginal
        | StepKind::CheckingHistory
        | StepKind::CheckingBlends
        | StepKind::CheckingPrefix
        | StepKind::CheckingGeometry => "Checking",
        StepKind::Writing => "Writing",
        StepKind::Projecting => "Checking",
    };
    let verb = if step.elapsed_ms > step.usual_ms {
        format!("Still {}", verb.to_lowercase())
    } else {
        verb.to_owned()
    };
    let target = match step.kind {
        StepKind::CheckingOriginal => format!("{name} (original geometry)"),
        StepKind::CheckingHistory => format!("{name} (rebuilt history)"),
        StepKind::CheckingBlends => format!("{name} (blend proof)"),
        StepKind::CheckingPrefix => format!("{name} (retained history)"),
        StepKind::CheckingGeometry => format!("{name} (converted geometry)"),
        _ => name.to_owned(),
    };
    if step.kind.is_check() && show_name {
        return format!(
            "{verb} {target} in SolidCraft: {} (--no-verify skips this step)",
            crate::elapsed(step.elapsed_ms / 1000)
        );
    }
    if !show_name {
        let detail = match step.kind {
            StepKind::CheckingOriginal => " (original geometry)",
            StepKind::CheckingHistory => " (rebuilt history)",
            StepKind::CheckingBlends => " (blend proof)",
            StepKind::CheckingPrefix => " (retained history)",
            StepKind::CheckingGeometry => " (converted geometry)",
            _ => "",
        };
        if step.kind.is_check() {
            return format!(
                "{verb}{detail} in SolidCraft: {} (--no-verify skips this step)",
                crate::elapsed(step.elapsed_ms / 1000)
            );
        }
        return format!("{verb}{detail}: {}", crate::elapsed(step.elapsed_ms / 1000));
    }
    format!(
        "{verb} {target}: {}",
        crate::elapsed(step.elapsed_ms / 1000)
    )
}

/// Consequences follow the writer's history retention policy.
pub fn history_limit(pattern: bool, hidden: bool) -> &'static str {
    if pattern {
        "the check stopped, and the imported geometry is kept with any retained history"
    } else if hidden {
        "the check stopped, and the history is kept unverified and hidden beside the imported geometry"
    } else {
        "the check stopped, and the history is kept unverified"
    }
}
pub fn prefix_limit() -> &'static str {
    "the check stopped, and the retained history is kept unverified while the imported geometry stays visible"
}
pub fn blend_limit() -> &'static str {
    "the check stopped, and the unproven feature was left out of the editable history while the imported geometry is kept"
}
pub fn geometry_limit() -> &'static str {
    "the check stopped, and the converted geometry is kept unchecked"
}
pub fn headless_limit(save: bool) -> &'static str {
    if save {
        "conversion stopped, and no output document was written"
    } else {
        "the check stopped, and the macro is kept unverified"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn part_steps_omit_names_but_preserve_check_details_and_slow_wording() {
        for (kind, expected) in [
            (StepKind::Preparing, "Building history: 0 s"),
            (StepKind::Reading, "Reading: 0 s"),
            (StepKind::Writing, "Writing: 0 s"),
            (
                StepKind::CheckingHistory,
                "Checking (rebuilt history) in SolidCraft: 0 s (--no-verify skips this step)",
            ),
        ] {
            let mut step = RunningStep {
                kind,
                name: Some("Bracket".into()),
                elapsed_ms: 0,
                usual_ms: 1000,
                limit_ms: None,
                consequence: None,
                feature: None,
            };
            assert_eq!(running_without_name(&step), expected);
            assert!(running(&step).contains("Bracket"));
            step.elapsed_ms = 2000;
            assert!(running_without_name(&step).starts_with("Still "));
        }
    }

    #[test]
    fn all_check_limits_state_the_actual_outcome_and_end_in_a_full_stop() {
        for (consequence, expected) in [
            (history_limit(false, false), "the check stopped, and the history is kept unverified"),
            (history_limit(false, true), "the check stopped, and the history is kept unverified and hidden beside the imported geometry"),
            (history_limit(true, false), "the check stopped, and the imported geometry is kept with any retained history"),
            (prefix_limit(), "the check stopped, and the retained history is kept unverified while the imported geometry stays visible"),
            (blend_limit(), "the check stopped, and the unproven feature was left out of the editable history while the imported geometry is kept"),
            (geometry_limit(), "the check stopped, and the converted geometry is kept unchecked"),
            (headless_limit(false), "the check stopped, and the macro is kept unverified"),
            (headless_limit(true), "conversion stopped, and no output document was written"),
        ] {
            let step = RunningStep {
                kind: StepKind::Checking,
                name: Some("Bracket".into()),
                elapsed_ms: 121_000,
                usual_ms: 60_000,
                limit_ms: Some(120_000),
                consequence: Some(consequence.into()),
                feature: None,
            };
            assert_eq!(running(&step), format!("Bracket: SolidCraft's check passed its 2 min limit and stopped; {}.", if consequence == history_limit(false, true) { "the history is kept, unverified and hidden, beside the imported geometry" } else { expected.strip_prefix("the check stopped, and ").unwrap_or(expected) }));
        }
    }

    #[test]
    fn cli_summary_uses_the_same_single_duration_format_as_the_step() {
        let mut event = ProgressEvent {
            stage: Stage::Map,
            elapsed_ms: 61_000,
            designs_read: 261,
            designs_total: Some(264),
            job: None,
            assembly: None,
            heartbeat: true,
            running: Some(RunningStep {
                kind: StepKind::Checking,
                name: Some("Bracket".into()),
                elapsed_ms: 61_000,
                usual_ms: 60_000,
                limit_ms: None,
                consequence: None,
                feature: None,
            }),
        };
        assert_eq!(
            event.to_string(),
            "Still checking Bracket in SolidCraft: 1 min 1 s (--no-verify skips this step). 261 of 264 designs read."
        );
        event.designs_total = None;
        event.designs_read = 0;
        assert_eq!(
            event.to_string(),
            "Still checking Bracket in SolidCraft: 1 min 1 s (--no-verify skips this step)"
        );
        if let Some(step) = &mut event.running {
            step.elapsed_ms = 120_000;
            step.limit_ms = Some(120_000);
            step.consequence = Some(history_limit(false, true).into());
        }
        event.designs_total = Some(264);
        assert_eq!(event.to_string(), "Bracket: SolidCraft's check passed its 2 min limit and stopped; the history is kept, unverified and hidden, beside the imported geometry.");
        event.elapsed_ms = 120_000;
        assert_eq!(total_elapsed(event.elapsed_ms), "2 min elapsed");
        event.elapsed_ms = 3_900_000;
        assert_eq!(total_elapsed(event.elapsed_ms), "1 h 5 min elapsed");
    }

    #[test]
    fn a_feature_shows_its_place_in_the_timeline_and_the_measured_note() {
        let mut event = ProgressEvent {
            stage: Stage::Map,
            elapsed_ms: 12_000,
            designs_read: 1,
            designs_total: Some(1),
            job: None,
            assembly: None,
            heartbeat: false,
            running: Some(RunningStep {
                kind: StepKind::Preparing,
                name: Some("Bracket".into()),
                elapsed_ms: 3_000,
                usual_ms: 30_000,
                limit_ms: None,
                consequence: None,
                feature: Some(FeatureStep {
                    index: 29,
                    total: 37,
                    name: Some("Extrude 1".into()),
                    measured: false,
                }),
            }),
        };
        assert_eq!(
            event.feature_line().as_deref(),
            Some("Feature 29 of 37 · Extrude 1")
        );
        assert_eq!(event.measured_note(), None);
        assert_eq!(
            event.to_string(),
            "Building history for Bracket: 3 s; Feature 29 of 37 · Extrude 1; 1 of 1 designs read; 12 s elapsed"
        );
        let feature = event.running.as_mut().unwrap().feature.as_mut().unwrap();
        feature.measured = true;
        feature.name = None;
        assert_eq!(event.measured_note(), Some(measured()));
        assert_eq!(
            event.to_string(),
            "Building history for Bracket: 3 s; Feature 29 of 37 (checking by measurement, which takes longer); 1 of 1 designs read; 12 s elapsed"
        );
        assert_eq!(
            running_file("Bracket.f3d", &event, 0),
            "Bracket.f3d: building history\nBuilding history for Bracket: 3 s\nFeature 29 of 37"
        );
    }

    #[test]
    fn usual_notice_is_strict_and_limit_notice_matches_timeout_boundary() {
        let mut step = RunningStep {
            kind: StepKind::Checking,
            name: Some("Bracket".into()),
            elapsed_ms: 12_000,
            usual_ms: 60_000,
            limit_ms: Some(120_000),
            consequence: Some(history_limit(false, true).into()),
            feature: None,
        };
        assert_eq!(
            running(&step),
            "Checking Bracket in SolidCraft: 12 s (--no-verify skips this step)"
        );
        step.elapsed_ms = 60_000;
        assert!(!running(&step).starts_with("Still"));
        step.elapsed_ms = 60_001;
        assert!(running(&step).starts_with("Still checking Bracket in SolidCraft:"));
        step.elapsed_ms = 119_999;
        assert!(running(&step).starts_with("Still checking"));
        step.elapsed_ms = 120_000;
        assert_eq!(running(&step), "Bracket: SolidCraft's check passed its 2 min limit and stopped; the history is kept, unverified and hidden, beside the imported geometry.");
    }
}
