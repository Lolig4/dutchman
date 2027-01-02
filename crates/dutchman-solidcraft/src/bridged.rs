//! The runs over a part's history that [`history::bridge`] asks for, to import the result of
//! the steps that can't be rebuilt: whole runs, and the cheaper probes between them.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dutchman_core::design_history::states::measures::DesignStates;
use dutchman_core::{FeatureStatus, Loss, Model, Progress, Report};
use serde_json::Value;

use crate::history::bridge::{self, Attempt, Bridge, Next, Retries};
use crate::history::{self, Mapping};
use crate::{
    evaluator, verify, Check, Error, Live, Measuring, MeasuringStored, SolidCraftEvaluator,
    SolidCraftWriter,
};

/// Counts what is asked of SolidCraft, below the memory of its answers.
#[derive(Debug)]
struct Tally {
    evaluator: Arc<dyn SolidCraftEvaluator>,
    replays: Arc<AtomicUsize>,
}

impl SolidCraftEvaluator for Tally {
    fn supports_measured_rollbacks(&self) -> bool {
        self.evaluator.supports_measured_rollbacks()
    }

    fn evaluate(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.replays.fetch_add(1, Ordering::Relaxed);
        self.evaluator.evaluate(design, timeout, label)
    }

    fn measure(&self, design: &[u8], timeout: Duration, label: &str) -> Result<Value, String> {
        self.replays.fetch_add(1, Ordering::Relaxed);
        self.evaluator.measure(design, timeout, label)
    }

    fn run(
        &self,
        design: &[u8],
        commands: &[Value],
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<Value>, String> {
        self.replays.fetch_add(1, Ordering::Relaxed);
        self.evaluator.run(design, commands, timeout, label)
    }
}

/// One whole run over the history of a part written alone.
pub(crate) struct Tried {
    pub(crate) mapping: Mapping,
    pub(crate) history_report: Report,
    pub(crate) checked: Option<verify::Outcome>,
    pub(crate) partial_check: Option<Check>,
    /// What the checks of this run reported: kept only for the run that is written.
    pub(crate) notes: Report,
    pub(crate) unmapped: Option<usize>,
}

impl Attempt for Tried {
    fn mapping(&self) -> &Mapping {
        &self.mapping
    }

    fn unmapped(&self) -> Option<usize> {
        self.unmapped
    }
}

/// One whole run over the history of a part that has no geometry of its own.
pub(crate) struct Own {
    pub(crate) mapping: Mapping,
    pub(crate) report: Report,
    /// The check of the rebuilt bodies; `None` when the history keeps only sketches.
    pub(crate) check: Option<Check>,
    pub(crate) unmapped: Option<usize>,
}

impl Attempt for Own {
    fn mapping(&self) -> &Mapping {
        &self.mapping
    }

    fn unmapped(&self) -> Option<usize> {
        self.unmapped
    }
}

impl SolidCraftWriter {
    /// This writer with one memory of what SolidCraft answered: runs that differ only behind a
    /// step ask the same of everything before it. Also the count of what it was asked.
    pub(crate) fn remembering(&self) -> (Self, Arc<AtomicUsize>) {
        let mut writer = self.clone();
        let replays = Arc::new(AtomicUsize::new(0));
        if let Ok(evaluator) = writer.selected_evaluator(&writer.verification) {
            let tally = Tally {
                evaluator,
                replays: replays.clone(),
            };
            writer.evaluator = Some(Arc::new(evaluator::Remembering::new(Arc::new(tally))));
        }
        (writer, replays)
    }

    /// This writer doing what `retries` says.
    pub(crate) fn retrying(&self, retries: &Retries) -> Self {
        let mut writer = self.clone();
        writer.bridges = Arc::new(retries.bridges.clone());
        writer
            .contradicted
            .extend(retries.contradicted.iter().cloned());
        writer.merge_fillets |= retries.merge_fillets;
        writer.unchained.extend(retries.unchained.iter().cloned());
        writer.arranged.extend(retries.arranged.clone());
        writer
    }

    /// One run over the history of a part without geometry of its own: the bodies it makes
    /// are compared with those the source stores after each step.
    pub(crate) fn own_attempt(
        &self,
        model: &Model,
        losses: &[Loss],
        stored: &DesignStates<'_>,
        progress: Option<&Progress<'_>>,
    ) -> Result<Own, Error> {
        let mut report = Report::default();
        let mut mapping = history::map_with_source_profile_check(
            model,
            &mut report,
            self.resolved_version(),
            self.sketches,
            &mut MeasuringStored(Measuring {
                writer: self,
                model,
                // Replayed without the source's solid: this part has none.
                step: "",
                progress,
                stored,
                known: Default::default(),
                recorded: Default::default(),
                refusal: None,
            }),
            progress,
            losses,
        );
        if let Ok(history) = &mut mapping.result {
            if let Err(why) = history::base::restate(history, model) {
                mapping.result = Err(why);
            }
        }
        let unmapped = bridge::unmapped(&mapping);
        // With sketches alone there is no body to compare, only parameters to keep.
        let makes_bodies = mapping.result.as_ref().is_ok_and(|history| {
            history
                .features
                .iter()
                .any(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))
        });
        let check =
            makes_bodies.then(|| self.check_own_history(model, &mut mapping, stored, &mut report));
        Ok(Own {
            mapping,
            report,
            check,
            unmapped,
        })
    }

    /// Maps a history and proves it step by step, without the checks of a whole run. `step` is
    /// empty for a part without geometry of its own.
    fn probe_mapping(
        &self,
        model: &Model,
        step: &str,
        losses: &[Loss],
        stored: &DesignStates<'_>,
        progress: Option<&Progress<'_>>,
    ) -> Result<(Mapping, Option<usize>), Error> {
        let mut report = Report::default();
        let measuring = Measuring {
            writer: self,
            model,
            step,
            progress,
            stored,
            known: Default::default(),
            recorded: Default::default(),
            refusal: None,
        };
        let version = self.resolved_version();
        let mut mapping = if step.is_empty() {
            history::map_with_source_profile_check(
                model,
                &mut report,
                version,
                self.sketches,
                &mut MeasuringStored(measuring),
                progress,
                losses,
            )
        } else {
            let mut measuring = measuring;
            history::map_with_source_profile_check(
                model,
                &mut report,
                version,
                self.sketches,
                &mut measuring,
                progress,
                losses,
            )
        };
        if let Ok(history) = &mut mapping.result {
            if let Err(why) = history::base::restate(history, model) {
                mapping.result = Err(why);
            }
        }
        let unmapped = bridge::unmapped(&mapping);
        self.prove_blends(model, &mut mapping, step, progress)?;
        self.confirm_recovered(model, &mut mapping, step, &mut report, progress);
        Ok((mapping, unmapped))
    }

    /// The next thing to try where the history, written as this writer does, stops: found by
    /// one mapping and its proofs, and one replay when those pass.
    pub(crate) fn bridge_probe(
        &self,
        model: &Model,
        step: &str,
        losses: &[Loss],
        stored: &DesignStates<'_>,
        progress: Option<&Progress<'_>>,
    ) -> Result<Option<Next>, Error> {
        if self.memory_refusal().is_some() {
            return Ok(None);
        }
        let (mapping, unmapped) = self.probe_mapping(model, step, losses, stored, progress)?;
        if let Some(survey) = &self.survey {
            survey.note(&mapping, None);
        }
        let tried = Retries {
            bridges: self.bridges.as_ref().clone(),
            contradicted: self.contradicted.clone(),
            merge_fillets: self.merge_fillets,
            unchained: self.unchained.clone(),
            arranged: self.arranged.clone(),
        };
        if let Some(at) = bridge::stop(&mapping) {
            let Some(row) = mapping.features.get(at) else {
                return Ok(None);
            };
            let next = bridge::next_for(
                row,
                at,
                mapping
                    .causes
                    .get(&at)
                    .copied()
                    .filter(|_| unmapped != Some(at)),
                &tried,
                || {
                    let mut merged = self.clone();
                    merged.merge_fillets = true;
                    merged
                        .probe_mapping(model, step, losses, stored, progress)
                        .is_ok_and(|(mapping, _)| {
                            mapping.result.is_ok()
                                && bridge::stop(&mapping).is_none_or(|next| next > at)
                        })
                },
                || {
                    // Only the recorded body can tell which arrangement is the source's.
                    let id = row.source_id.as_deref().unwrap_or_default();
                    let measured = stored.after(model, id).is_some_and(|step| {
                        step.bodies
                            .iter()
                            .any(|body| body.volume.is_some() || body.faces.is_some())
                    });
                    if measured {
                        history::arrangements(model, id)
                    } else {
                        0
                    }
                },
            );
            return Ok(next.or_else(|| {
                // A survey goes on behind every stop.
                self.survey.as_ref()?;
                let reason = row.reason.clone().unwrap_or_default();
                let cause = bridge::Cause::Incomplete;
                Some(Next::Bridge(
                    row.source_id.clone()?,
                    Bridge { at, reason, cause },
                ))
            }));
        }
        // Every step passed its own proofs: the replay of the whole may still refuse one.
        let Ok(history) = &mapping.result else {
            return Ok(None);
        };
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return Ok(None);
        };
        let design = self.history_design(model, history, step, Live::History, false)?;
        let whole = verify::replay(cli.as_ref(), self.timeout, &design).0;
        if let Some(survey) = &self.survey {
            let said = match &whole {
                verify::Outcome::Matches => "matches",
                verify::Outcome::Differs(why) | verify::Outcome::Unverified(why) => why,
            };
            survey.note(&mapping, Some(said));
        }
        let verify::Outcome::Differs(why) = whole else {
            return Ok(None);
        };
        Ok(bridge::refused(&mapping, &why).and_then(|at| {
            let row = mapping
                .features
                .get(at)
                .filter(|row| row.status == FeatureStatus::Mapped)?;
            let id = row.source_id.clone()?;
            Some(Next::Bridge(
                id,
                Bridge {
                    at,
                    reason: why,
                    cause: bridge::Cause::Refused,
                },
            ))
        }))
    }
}
