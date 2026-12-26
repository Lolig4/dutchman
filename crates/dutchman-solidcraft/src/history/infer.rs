//! Selections the source does not record, inferred by measuring candidates in SolidCraft.
//!
//! Two plausible readings of an unresolved sketch pick come first, each admitted by the
//! source body check as soon as one passes. When neither does, every region of the sketch
//! the pick can name is rebuilt in SolidCraft and measured against the source; the one
//! candidate that matches is kept, and a tie or no match keeps the refusal.

use crate::work::Budget;
use std::time::Duration;

use super::{describe, map_feature, profile, stored_body_centers, Context, History, Mapped};
use dutchman_core::{Inferred, InferredAgainst, InferredSelection, Report, Severity};
use serde_json::{json, Value};

#[path = "infer_line_rings.rs"]
pub(super) mod line_rings;

/// What measuring one candidate's replay against the source found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Fit {
    /// It matches within the check's tolerances.
    Matches(Measure),
    /// It replays, and does not match.
    Differs(String),
    /// It could not be measured (no SolidCraft, a timeout, nothing stored to compare with).
    Unknown,
    /// A deterministic proof-work limit was reached.
    Exhausted(String),
}

/// How a matching candidate was measured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Measure {
    pub(crate) against: InferredAgainst,
    /// The candidate's solid and the source's compared directly, when asked for and possible.
    pub(crate) deviation: Option<crate::verify::Deviation>,
}

/// [`dutchman_core::design_history::states::measures::DesignStates::operand_shapes`].
pub(crate) type OperandShapes = std::collections::BTreeMap<
    (String, String),
    (String, dutchman_core::design_history::states::RecordedBody),
>;

/// The measurement the writer supplies: the existing body comparison (body count, box,
/// volume and area against the source's final shape, or the centers of the bodies the source
/// stores after the feature). `final_state` means no later active feature builds geometry, so
/// the final source is also this feature's state; `compare` also loads the source's solid
/// beside the replay, when it has one body, for the distance between their surfaces.
pub(crate) trait Host {
    /// Complete final-body measurements and a surface comparison for every body.
    fn extent_fit(&mut self, _prefix: &History, _budget: Duration) -> Fit {
        Fit::Unknown
    }

    fn fit(
        &mut self,
        prefix: &History,
        stored: Option<&[crate::verify::StoredBody]>,
        final_state: bool,
        compare: bool,
    ) -> Fit;

    /// Measure with a counted evaluator-call budget for this candidate.
    fn fit_bounded(
        &mut self,
        prefix: &History,
        stored: Option<&[crate::verify::StoredBody]>,
        final_state: bool,
        _budget: Duration,
    ) -> Fit {
        self.fit(prefix, stored, final_state, true)
    }

    /// The bodies the replay of `prefix` holds, each with its name in SolidCraft, their faces
    /// counted so that they compare with the bodies `stored`.
    fn bodies(
        &mut self,
        _prefix: &History,
        _stored: &[crate::verify::StoredBody],
    ) -> Option<Vec<(String, crate::verify::Placed)>> {
        None
    }

    /// The bodies features take from other components, as the whole design last left them.
    fn operand_shapes(&mut self, _part: &dutchman_core::Model) -> OperandShapes {
        OperandShapes::default()
    }

    /// SolidCraft's refusal of a step of `prefix`. `None` where it builds them all or cannot be
    /// asked.
    fn refuses(&mut self, _prefix: &History) -> Option<String> {
        None
    }

    /// The refusal that kept [`Host::bodies`] from answering since this was last asked.
    fn refused(&mut self) -> Option<String> {
        None
    }

    /// The bodies recorded after the source feature with this id as SolidCraft holds each,
    /// imported alone.
    fn recorded_bodies(&mut self, _feature: &str) -> Vec<crate::verify::Placed> {
        Vec::new()
    }

    /// Whether an earlier replay showed that the profile given for the source feature `id` does
    /// not rebuild the body recorded after it.
    fn contradicted(&self, _id: &str) -> bool {
        false
    }

    /// The steps to import the recorded result of, by source feature id.
    fn bridges(&self) -> std::collections::BTreeMap<String, super::bridge::Bridge> {
        Default::default()
    }

    /// Whether the source fillet `id` is written without tangent chain.
    fn unchains(&self, _id: &str) -> bool {
        false
    }

    /// Whether the edge groups of one size of a fillet are read as one ([`crate::fillet_merge`]).
    fn merges_fillets(&self) -> bool {
        false
    }

    /// Count SolidCraft's regions in one discovery proof step.
    /// Centroids alone cannot prove selections for these regions.
    fn regions(&mut self, _prefix: &History, _sketch: u64, _budget: Duration) -> Option<usize> {
        None
    }

    /// The bodies a Fusion design stores right after the source feature with this id, as closely
    /// as each is known.
    fn step(
        &mut self,
        _feature: &str,
    ) -> Option<dutchman_core::design_history::states::measures::StoredStep> {
        None
    }

    /// The bodies a Fusion design stores right after the source feature with this id, when all
    /// of them are known exactly.
    fn stored(&mut self, _feature: &str) -> Option<Vec<crate::verify::StoredBody>> {
        None
    }

    /// SolidCraft's reply about the solved `sketch` at the end of `prefix`.
    fn solved(&mut self, _prefix: &History, _sketch: u64) -> Option<Value> {
        None
    }
}

/// Planning measures nothing: every candidate is unknown, so the refusal stands.
pub(crate) struct Unmeasured;

impl Host for Unmeasured {
    fn fit(
        &mut self,
        _: &History,
        _: Option<&[crate::verify::StoredBody]>,
        _: bool,
        _: bool,
    ) -> Fit {
        Fit::Unknown
    }
}

/// The measuring host, as the mapper takes it.
pub(crate) type Check<'a> = dyn Host + 'a;

const UNCONFIRMED: &str =
    "its inferred profile region could not be confirmed by the source body check";

/// Regions measured for one feature, at most. Each costs one SolidCraft replay of the history
/// up to the feature; the pull request that set this gives the measurements.
pub(crate) const MAX_CANDIDATES: usize = 24;

/// Per-call transport timeout, not a candidate-selection allowance. Searches are
/// bounded by EXTENT_PLANES and MAX_CANDIDATES, regardless of elapsed time.
pub(crate) const MEASURE_BUDGET: Duration = Duration::from_secs(120);
pub(super) const EXTENT_PLANES: usize = 8;

/// None means the ordinary mapping applies. Every trial has its own mapping state and
/// report, so a refused candidate cannot leave names, parameters, or helper sketches behind.
pub(super) fn map(
    feature: &Value,
    ctx: &mut Context,
    report: &mut Report,
    history: &mut History,
    params: &[Value],
    final_state: bool,
    check: &mut Check<'_>,
) -> Option<Result<Mapped, String>> {
    // A cut that empties a body is written as its removal, which needs no profile.
    if super::new_piece::emptied(feature, ctx).is_some() {
        return None;
    }
    // An outline read from recorded faces is drawn along the solved sketches.
    let from_record = super::operation(feature)
        .pointer("/profile/value/kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| matches!(kind, "native" | "historical_faces"));
    if from_record {
        super::solved::ask(ctx, history, params, check);
    }
    if final_state {
        if let Some(found) = circular_start(feature, ctx, report, history, params, check) {
            return Some(found);
        }
    }
    let spatial = ctx.target_version >= crate::SolidCraftVersion::V0_44_0
        && super::operation_kind(feature) == Some("extrude")
        && super::operation(feature)
            .pointer("/profile/kind")
            .and_then(Value::as_str)
            == Some("spatial_sketch_profiles");
    // A join that leaves the source with as many bodies as before merged nothing into its
    // output: the extrude targets exactly that body, as the source's body list shows. Without
    // the target, SolidCraft joins every body the profile touches.
    if !final_state && !spatial {
        if let Some(targets) = unchanged_join_targets(feature, ctx, history) {
            if let Some(trial) =
                Trial::map(feature, Some(&targets), ctx, history, params, &mut None)
            {
                *ctx = trial.ctx;
                history.features = trial.preceding;
                report.append(trial.notes);
                report.push_coded(
                    Severity::Info,
                    describe(feature),
                    "history/body-scope-confirmed",
                    "The source's body list confirmed the extrude's target body: the join merged no other body into it",
                );
                return Some(Ok(Mapped::Feature(trial.mapped)));
            }
        }
    }
    let scope = body_scope(feature, ctx).filter(|_| final_state);
    let first = if spatial {
        vec![feature.clone()]
    } else {
        candidates(feature, ctx)
    };
    // A selection the source reports as naming curves its sketch no longer has can read as
    // another region than the feature used, at the same place: only the recorded body's
    // volume and face count tell. Without them there is nothing to hold it to.
    let contradicted = !spatial
        && feature
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| check.contradicted(id))
        && has_measured_result(feature, ctx);
    let stale = contradicted
        || !spatial
            && (names_deleted_curves(feature) || closed_over_rounding(feature))
            && has_measured_result(feature, ctx);
    let unconfirmed = if spatial {
        "its planar 3D sketch profile has not been confirmed against the source body"
    } else {
        UNCONFIRMED
    };
    // Faces the source states as the profile are tried like any reading, and the recorded
    // body stands behind them: a face that cannot be written, or whose step differs, would
    // otherwise only show in the steps after it.
    let faced =
        !spatial && stated_faces(feature) && super::recovered_profile::has_body(feature, ctx);
    let inferred_profile = !spatial && (!first.is_empty() || stale || faced);
    if first.is_empty() && scope.is_none() && !stale && !faced {
        return None;
    }
    let mut candidates = if contradicted {
        // Only the recorded body is left to read it from.
        Vec::new()
    } else if first.is_empty() {
        vec![feature.clone()]
    } else {
        first
    };
    if inferred_profile {
        // The last candidate, when no reading of the selection fits: the profile read from the
        // one recorded body the feature made or changed.
        let slot = match super::new_piece::separate(feature, ctx) {
            Ok(Some(slots)) => match slots.as_slice() {
                [slot] => Some(*slot),
                _ => None,
            },
            Ok(None) => super::new_piece::copied(feature, ctx)
                .or_else(|| super::new_piece::handed_on(feature, ctx))
                .map(|copied| copied.slot)
                .or_else(|| super::new_piece::changed(feature, ctx)),
            Err(why) => return Some(Err(why)),
        };
        let mut piece = feature.clone();
        if let Some(profile) = piece.pointer_mut("/definition/value/value/profile") {
            let sketch = profile::planar(profile)
                .pointer("/value/sketch")
                .and_then(Value::as_str)
                .map(str::to_owned);
            *profile = json!({"kind": "planar", "value": {"kind": "native"}});
            if let (Some(slot), Some(fields)) = (slot, piece.as_object_mut()) {
                fields.insert(super::new_piece::RECOVER.to_owned(), json!(slot));
                super::solved::ask(ctx, history, params, check);
            }
            let readings = readings_of(piece, ctx);
            // The design's own sketch first, wherever the recorded outline runs along it: a
            // sketch drawn from the body has none of its dimensions.
            if let Some(sketch) = sketch.filter(|_| !final_state) {
                for reading in &readings {
                    let found = super::source_region::candidates(
                        feature,
                        reading,
                        &sketch,
                        ctx,
                        &history.features,
                    );
                    for candidate in found {
                        if !candidates.contains(&candidate) {
                            candidates.push(candidate);
                        }
                    }
                }
            }
            if slot.is_some() || faced {
                candidates.extend(readings);
            }
        }
    }
    // Design history stores checkpoint topology, not the legacy body's center
    // strings. Use the same complete, current, local-state proof used when
    // retaining a checkpoint; do not infer from final-geometry alias caches.
    let mut stored = super::captured_centers(feature, ctx).or_else(|| stored_body_centers(feature));
    if inferred_profile && !final_state {
        if let Some(centers) = stored.as_mut() {
            // Candidate admission precedes checkpoint insertion: load the stored
            // topology's measures here too, before the first fit can accept it.
            super::stored_body_faces(feature, ctx, centers);
            super::attach_recorded_result(feature, ctx, centers);
            super::measure_unread(feature, centers, check);
        }
    }
    // A Fusion design stores whole states: a candidate is confirmed by the volume and the faces
    // there, not only by its place.
    if stored.is_none() && !final_state {
        stored = feature
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| check.stored(id));
    }
    // Without a stored state there is nothing to measure a trial against. The replay still
    // tells whether SolidCraft builds the step, and a face it refuses would break every
    // step after it.
    if faced && stored.is_none() && !final_state {
        for candidate in &candidates {
            let Some(trial) = Trial::map(candidate, None, ctx, history, params, &mut None) else {
                continue;
            };
            let mut refusal = check.refuses(&trial.prefix);
            let mut trial = trial;
            while let Some(why) = refusal.take_if(|why| refused_earlier(history, why)) {
                if !settle(&why, ctx, report, history, params, check) {
                    break;
                }
                trial = Trial::map(candidate, None, ctx, history, params, &mut None)?;
                refusal = check.refuses(&trial.prefix);
            }
            if refusal.is_some() {
                let linked = (candidate == feature)
                    .then(|| trial.linked(&trial.target()?, history, params))
                    .flatten()
                    .filter(|linked| check.refuses(&linked.prefix).is_none());
                if let Some(linked) = linked {
                    *ctx = linked.ctx;
                    history.features = linked.preceding;
                    report.append(linked.notes);
                    return Some(Ok(Mapped::Feature(linked.mapped)));
                }
                continue;
            }
            if candidate == feature {
                return None;
            }
            *ctx = trial.ctx;
            history.features = trial.preceding;
            report.append(trial.notes);
            report.push_coded(
                Severity::Degraded,
                describe(feature),
                "history/profile-region-inferred",
                "SolidCraft does not build the face this extrude states as its profile; the profile was recovered from the recorded body, and no stored state is there to check it against",
            );
            return Some(Ok(Mapped::Feature(trial.mapped)));
        }
        return None;
    }
    let mut mapping_failure = None;
    let mut tried = 0usize;
    let mut difference = None;
    // Only final-source comparison can establish every participant in a scope.
    let mut trials: std::collections::VecDeque<_> = scope
        .iter()
        .flat_map(|targets| {
            candidates
                .iter()
                .map(move |candidate| (candidate, Some(targets.clone())))
        })
        .chain(
            candidates
                .iter()
                .filter(|_| inferred_profile || spatial)
                .map(|candidate| (candidate, None)),
        )
        .collect();
    // A cut takes every body in its way when it names none, and a join merges every one it
    // touches, also one the source kept out of it.
    // When no trial fits, each is tried once more on the bodies the record shows it changed.
    let mut scoped = inferred_profile && !final_state;
    // Chosen sketch regions whose boolean SolidCraft refused.
    let mut refused: Vec<(&Value, Option<Vec<String>>)> = Vec::new();
    let mut answers = Answers::default();
    loop {
        let Some((candidate, targets)) = trials.pop_front() else {
            if std::mem::take(&mut scoped) && tried > 0 {
                if let Some(names) = changed_bodies(feature, ctx, history, params, check) {
                    trials.extend(
                        candidates
                            .iter()
                            .map(|candidate| (candidate, Some(names.clone()))),
                    );
                    continue;
                }
            }
            break;
        };
        let judged = judged(
            (candidate, targets.as_ref()),
            ctx,
            report,
            history,
            params,
            &mut mapping_failure,
            check,
            |prefix, check| check.fit(prefix, stored.as_deref(), final_state, false),
        );
        let Some((mut trial, mut fit_)) = judged else {
            continue;
        };
        tried += 1;
        // A face SolidCraft doesn't take as drawn is still there on the body.
        let refusal = match &fit_ {
            Fit::Differs(why) => faced && candidate == feature && step_refused(&trial.mapped, why),
            _ => false,
        };
        let body = refusal.then(|| {
            trial.target().or_else(|| {
                match changed_bodies(feature, ctx, history, params, check)?.as_slice() {
                    [body] => Some(body.clone()),
                    _ => None,
                }
            })
        });
        let linked = body
            .flatten()
            .and_then(|body| trial.linked(&body, history, params));
        if let Some(linked) = linked {
            let fit = check.fit(&linked.prefix, stored.as_deref(), final_state, false);
            if matches!(fit, Fit::Matches(_)) {
                (trial, fit_) = (linked, fit);
            }
        }
        eprintln!(
            "HDBG try {:?} rec {:?} choice {:?} targets {targets:?} -> {}",
            feature.get("name"),
            candidate.get(super::new_piece::RECOVER),
            candidate.get("recovered_choice"),
            match &fit_ {
                Fit::Matches(_) => "ok".to_owned(),
                Fit::Differs(w) | Fit::Exhausted(w) => w.clone(),
                Fit::Unknown => "unknown".to_owned(),
            }
        );
        answers.note(&trial.mapped, &fit_);
        let measure = match fit_ {
            Fit::Matches(measure) => measure,
            Fit::Differs(why) => {
                if candidate.get("profile_on_source").is_some() && step_refused(&trial.mapped, &why)
                {
                    refused.push((candidate, targets));
                }
                difference = Some(why);
                continue;
            }
            Fit::Exhausted(why) => return Some(Err(why)),
            Fit::Unknown => continue,
        };
        if spatial {
            if targets.is_some() {
                report.push_coded(
                    Severity::Info,
                    describe(feature),
                    "history/body-scope-confirmed",
                    "The source body check confirmed the extrude's selected target bodies",
                );
            }
            *ctx = trial.ctx;
            ctx.profile_unverified = false;
            history.features = trial.preceding;
            report.append(trial.notes);
            report.push(Severity::Info, describe(feature), "its planar 3D sketch profile is written as a separate planar sketch; the source body check confirmed it");
            return Some(Ok(Mapped::Feature(trial.mapped)));
        }
        let stated = faced && candidate == feature;
        let recovered = candidate.get(super::new_piece::RECOVER).is_some() || faced && !stated;
        let mapped = if inferred_profile && !recovered && !stated {
            trial.admit(ctx, history, report, measure, tried, 1)
        } else {
            *ctx = trial.ctx;
            history.features = trial.preceding;
            report.append(trial.notes);
            Mapped::Feature(trial.mapped)
        };
        if targets.is_some() {
            report.push_coded(
                Severity::Info,
                describe(feature),
                "history/body-scope-confirmed",
                "The source body check confirmed the extrude's selected target bodies",
            );
        }
        if faced && !stated {
            report.push_coded(
                Severity::Degraded,
                describe(feature),
                "history/profile-region-inferred",
                "The face this extrude states as its profile cannot be written so that it rebuilds the body it records; the profile was recovered from that recorded body and the source body check confirmed it",
            );
        } else if recovered {
            report.push_coded(
                Severity::Degraded,
                describe(feature),
                "history/profile-region-inferred",
                "No reading of the sketch selection rebuilds the body this feature records; its profile was recovered from that recorded body and the source body check confirmed it; the dimensions of its sketch do not change this feature",
            );
        }
        if inferred_profile && !recovered && !stated && candidate.get("recovered_choice").is_none()
        {
            report.push_coded(
            Severity::Degraded,
            describe(feature),
            "history/profile-region-inferred",
            "Dutchman inferred the profile region from the sketch selection; the source body check confirmed it",
        );
        }
        return Some(Ok(mapped));
    }
    if let Some(id) = feature.get("id").and_then(Value::as_str) {
        for (what, side) in [("before", true), ("after", false)] {
            for body in super::recovered_pool::bodies(ctx, id, side) {
                eprintln!(
                    "HDBG {what} {:?} faces {:?} vol {:?}",
                    body.pointer("/topology/body/id"),
                    body.pointer("/topology/faces")
                        .and_then(Value::as_array)
                        .map(Vec::len),
                    super::recovered_profile::volume(body).map(|v| v.volume)
                );
            }
        }
        eprintln!("HDBG failed {:?} stored {stored:?} tried {tried} mapping {mapping_failure:?} diff {difference:?} choices {} changed {:?} copied {}", feature.get("name"), super::recovered_profile::choices(feature, super::operation(feature), ctx), super::new_piece::changed(feature, ctx), super::new_piece::copied(feature, ctx).is_some());
    }
    // Scope trials cannot replace ordinary mapping without confirmation, and stated faces
    // that no trial confirms are mapped as they are.
    if (!inferred_profile || faced) && !spatial {
        return None;
    }
    if !spatial {
        if let Some(found) = measured(feature, ctx, report, history, params, final_state, check) {
            return Some(found);
        }
    }
    if inferred_profile {
        if let Some(found) = recorded(
            feature,
            ctx,
            report,
            history,
            params,
            final_state,
            check,
            &mut answers,
        ) {
            return Some(found);
        }
    }
    if !final_state {
        if let Some(mapped) = confirmed_but_refused(
            feature,
            &refused,
            stored.as_deref(),
            ctx,
            report,
            history,
            params,
            check,
        ) {
            return Some(Ok(mapped));
        }
    }
    // Each reading of the step was written with all its operands, and SolidCraft built none.
    if let Some(why) = answers
        .only_refusals()
        .filter(|_| mapping_failure.is_none())
    {
        ctx.refused_as_read = true;
        return Some(Err(why));
    }
    if let Some(why) = difference.filter(|why| {
        inferred_profile && !final_state && (why.contains("volume") || why.contains("face count"))
    }) {
        let reason = format!("{unconfirmed}: {why}");
        report.push_coded(
            Severity::Degraded,
            describe(feature),
            "history/profile-region-inferred",
            &reason,
        );
        return Some(Err(reason));
    }
    Some(Err(if tried > 0 {
        unconfirmed.to_owned()
    } else {
        mapping_failure.unwrap_or_else(|| unconfirmed.to_owned())
    }))
}

/// What SolidCraft made of the readings of one step.
#[derive(Default)]
struct Answers {
    /// Its last refusal to build the step.
    refusal: Option<String>,
    /// Whether it built the step, or gave no answer, for any of them.
    other: bool,
}

impl Answers {
    fn note(&mut self, mapped: &Value, fit: &Fit) {
        match fit {
            Fit::Differs(why) if step_refused(mapped, why) => self.refusal = Some(why.clone()),
            _ => self.other = true,
        }
    }

    /// Its refusal, when it refused the step in every reading.
    fn only_refusals(self) -> Option<String> {
        self.refusal.filter(|_| !self.other)
    }
}

/// Whether `why` is SolidCraft's refusal to build the written step itself.
fn step_refused(mapped: &Value, why: &str) -> bool {
    mapped
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| why.starts_with(&format!("feature \"{name}\" failed:")))
}

/// Whether `why` is SolidCraft's refusal of a step already in `history`: a trial of a later one
/// then says nothing about that one.
fn refused_earlier(history: &History, why: &str) -> bool {
    history.features.iter().any(|step| step_refused(step, why))
}

/// Writes the earlier fillet that SolidCraft refuses with `why` without its tangent chain, where
/// the body recorded after it confirms it so. False when nothing was changed.
pub(super) fn settle(
    why: &str,
    ctx: &Context,
    report: &mut Report,
    history: &mut History,
    params: &[Value],
    check: &mut Check<'_>,
) -> bool {
    let mut confirm = |history: &mut History, id: u64, _: bool, _: bool| {
        let last = history
            .features
            .iter()
            .position(|step| step.get("id").and_then(Value::as_u64) == Some(id));
        let steps = last.and_then(|last| history.features.get(..=last));
        let (Some(steps), Some(stored)) = (steps, history.stored_bodies.get(&id)) else {
            return Ok(Fit::Unknown);
        };
        let prefix = replay_prefix(steps.to_vec(), ctx, history, params);
        Ok(check.fit(&prefix, Some(stored), false, false))
    };
    if super::unchain_refused(history, why, &mut confirm).is_none() {
        return false;
    }
    let fillet = history.features.iter().find(|step| step_refused(step, why));
    let name = fillet.and_then(|step| step.get("name")?.as_str());
    let subject = format!("feature \"{}\"", name.unwrap_or("fillet"));
    report.push(Severity::Degraded, subject, super::UNCHAINED);
    true
}

/// A trial of `candidate` on the given targets, and what `ask` finds of it. A replay that fails
/// at an earlier step is no verdict on this one: that step is settled first and the trial made
/// again, or nothing is known of it.
#[allow(clippy::too_many_arguments)]
fn judged<'a>(
    (candidate, targets): (&Value, Option<&Vec<String>>),
    ctx: &Context<'a>,
    report: &mut Report,
    history: &mut History,
    params: &[Value],
    mapping_failure: &mut Option<String>,
    check: &mut Check<'_>,
    mut ask: impl FnMut(&History, &mut Check<'_>) -> Fit,
) -> Option<(Trial<'a>, Fit)> {
    // Each round takes the chain off a fillet, so there are no more rounds than those.
    loop {
        let trial = Trial::map(candidate, targets, ctx, history, params, mapping_failure)?;
        match ask(&trial.prefix, check) {
            Fit::Differs(why) if refused_earlier(history, &why) => {
                if !settle(&why, ctx, report, history, params, check) {
                    return Some((trial, Fit::Unknown));
                }
            }
            fit => return Some((trial, fit)),
        }
    }
}

/// Whether the volume a cut or join changed by is that of the material of its regions alone.
fn volume_explains(op: &str, before: f64, after: f64, prism: f64) -> bool {
    let changed = match op {
        "cut" => before - after,
        "join" => after - before,
        _ => return false,
    };
    changed > 0.0 && (changed - prism).abs() <= crate::verify::VOLUME_TOLERANCE * changed
}

/// The step on chosen sketch regions that SolidCraft refuses to cut or join, when the same
/// regions extruded on their own hold exactly the volume the recorded bodies changed by. The
/// step is kept as written: the refusal is then SolidCraft's alone, as for any mapped step.
#[allow(clippy::too_many_arguments)]
fn confirmed_but_refused(
    feature: &Value,
    refused: &[(&Value, Option<Vec<String>>)],
    stored: Option<&[crate::verify::StoredBody]>,
    ctx: &mut Context,
    report: &mut Report,
    history: &mut History,
    params: &[Value],
    check: &mut Check<'_>,
) -> Option<Mapped> {
    let op = super::operation(feature)
        .get("op")
        .and_then(Value::as_str)?;
    let stored = stored.filter(|bodies| !bodies.is_empty())?;
    let after: Option<f64> = stored.iter().map(|body| body.volume).sum();
    let after = after?;
    let total = |bodies: Vec<(String, crate::verify::Placed)>| -> Option<f64> {
        bodies.iter().map(|(_, body)| body.volume).sum()
    };
    let before = total(check.bodies(&so_far(ctx, history, params), &[])?)?;
    // Only one choice of regions may explain the change.
    let mut confirmed: Option<(&Value, &Option<Vec<String>>)> = None;
    for (candidate, targets) in refused {
        if confirmed.is_some_and(|(known, _)| {
            known.get("profile_on_source") == candidate.get("profile_on_source")
        }) {
            continue;
        }
        let mut alone = (*candidate).clone();
        *alone.pointer_mut("/definition/value/value/op")? = Value::from("new_body");
        let mut failure = None;
        let Some(trial) = Trial::map(&alone, None, ctx, history, params, &mut failure) else {
            continue;
        };
        let Some(with) = check.bodies(&trial.prefix, &[]).and_then(total) else {
            continue;
        };
        if volume_explains(op, before, after, with - before)
            && confirmed.replace((candidate, targets)).is_some()
        {
            return None;
        }
    }
    let (candidate, targets) = confirmed?;
    let mut failure = None;
    let trial = Trial::map(
        candidate,
        targets.as_ref(),
        ctx,
        history,
        params,
        &mut failure,
    )?;
    *ctx = trial.ctx;
    history.features = trial.preceding;
    report.append(trial.notes);
    report.push_coded(
        Severity::Degraded,
        describe(feature),
        "history/profile-region-inferred",
        "Its profile regions were chosen by the recorded bodies and hold exactly the volume they changed by, but SolidCraft refused to build the step",
    );
    Some(Mapped::Feature(trial.mapped))
}

fn circular_start(
    feature: &Value,
    ctx: &mut Context,
    report: &mut Report,
    history: &mut History,
    params: &[Value],
    check: &mut Check<'_>,
) -> Option<Result<Mapped, String>> {
    let candidates = super::faces::circular_start_candidates(feature, ctx)?;
    let mut trials = Vec::new();
    let chosen = choose_extent_candidate(candidates.len(), MEASURE_BUDGET, |index, remaining| {
        let candidate = candidates.get(index)?;
        let mut failure = None;
        let trial = Trial::map(candidate, None, ctx, history, params, &mut failure);
        let fit = trial.as_ref().map(|trial| {
            if remaining.is_zero() {
                Fit::Unknown
            } else {
                check.extent_fit(&trial.prefix, remaining)
            }
        });
        trials.push(trial);
        fit
    })?;
    let index = match chosen {
        Ok(index) => index,
        Err(why) => return Some(Err(why)),
    };
    let trial = trials.get_mut(index)?.take()?;
    *ctx = trial.ctx;
    history.features = trial.preceding;
    report.append(trial.notes);
    if index != 0 {
        ctx.measured = Some("starting face");
        report.push_coded(
            Severity::Degraded,
            describe(feature),
            "history/extent-face-inferred",
            format!("The decoded starting face disagrees with the source checkpoint; Dutchman inferred a unique planar starting face from {} candidates by comparing every replayed body and its surfaces with the source", candidates.len()),
        );
    }
    Some(Ok(Mapped::Feature(trial.mapped)))
}

fn choose_extent_candidate(
    count: usize,
    budget: Duration,
    mut measure: impl FnMut(usize, Duration) -> Option<Fit>,
) -> Option<Result<usize, String>> {
    let work = Budget::new(EXTENT_PLANES, "circular starting face inference");
    let mut winner = None;
    let mut matches = 0usize;
    for index in 0..count {
        if let Err(why) = work.charge() {
            return Some(Err(why));
        }
        let remaining = budget;
        let fit = match measure(index, remaining) {
            None if index == 0 => return None,
            None => return Some(Err("its circular starting face could not be inferred: a candidate input plane could not be mapped".to_owned())),
            Some(Fit::Matches(measure)) if !measure.deviation.is_some_and(|d| d.max.is_finite() && d.size.is_finite() && d.faces.is_some_and(|(a,b)| a > 0 && b > 0) && d.within()) => Fit::Unknown,
            Some(fit) => fit,
        };
        match fit {
            Fit::Exhausted(why) => return Some(Err(why)),
            Fit::Unknown if index == 0 => return None,
            Fit::Unknown => return Some(Err("its circular starting face could not be inferred: a candidate input plane could not be measured, so no match is shown to be unique".to_owned())),
            Fit::Matches(_) if index == 0 => return Some(Ok(0)),
            Fit::Matches(_) => { matches += 1; winner = Some(index); }
            Fit::Differs(_) if index == 0 && count > EXTENT_PLANES => {
                return Some(Err("inferring a circular starting face from more than eight input planes is not supported yet".to_owned()));
            }
            Fit::Differs(_) => {}
        }
    }
    if matches != 1 {
        return Some(Err(if matches == 0 {
            "its circular starting face could not be inferred: no candidate input plane matches the source checkpoint"
        } else {
            "its circular starting face could not be inferred: several candidate input planes match the source checkpoint"
        }.to_owned()));
    }
    Some(Ok(winner?))
}

/// One candidate mapped on a copy of the mapping state, with the history it would end.
struct Trial<'a> {
    ctx: Context<'a>,
    notes: Report,
    preceding: Vec<Value>,
    mapped: Value,
    prefix: History,
}

impl<'a> Trial<'a> {
    fn map(
        candidate: &Value,
        targets: Option<&Vec<String>>,
        ctx: &Context<'a>,
        history: &History,
        params: &[Value],
        mapping_failure: &mut Option<String>,
    ) -> Option<Self> {
        let mut trial = ctx.clone();
        let mut notes = Report::default();
        let mut preceding = history.features.clone();
        let mut mapped = match map_feature(candidate, &mut trial, &mut notes, &mut preceding) {
            Ok(Mapped::Feature(mapped)) => mapped,
            Err(why) => {
                mapping_failure.get_or_insert(why);
                return None;
            }
            Ok(_) => return None,
        };
        if let (Some(targets), Some(fields)) = (targets, mapped.as_object_mut()) {
            fields.insert("targets".to_owned(), json!(targets));
            // A split extrude must apply both sweeps to the same confirmed scope.
            for extra in &mut trial.extra {
                if extra.get("type").and_then(Value::as_str) == Some("extrude")
                    && matches!(
                        extra.get("operation").and_then(Value::as_str),
                        Some("join" | "cut")
                    )
                {
                    if let Some(fields) = extra.as_object_mut() {
                        fields.insert("targets".to_owned(), json!(targets));
                    }
                }
            }
        }
        let name = trial.unique_name(&mapped, preceding.iter());
        if let Some(fields) = mapped.as_object_mut() {
            fields.insert("name".to_owned(), json!(name));
        }
        let mut features = preceding.clone();
        features.extend(trial.extra.iter().cloned());
        features.push(mapped.clone());
        let prefix = replay_prefix(features, &trial, history, params);
        Some(Trial {
            ctx: trial,
            notes,
            preceding,
            mapped,
            prefix,
        })
    }

    /// The one body the step names to cut or join.
    fn target(&self) -> Option<String> {
        match self.mapped.get("targets")?.as_array()?.as_slice() {
            [body] => body.as_str().map(str::to_owned),
            _ => None,
        }
    }

    /// This trial with the face it extrudes linked to the body `body`, where it was drawn from
    /// its edges.
    fn linked(&self, body: &str, history: &History, params: &[Value]) -> Option<Self> {
        let proof = self.ctx.blends.last()?.face.as_ref()?;
        if self.mapped.get("type").and_then(Value::as_str) != Some("extrude")
            || self.mapped.get("sketch").and_then(Value::as_u64) != Some(proof.sketch)
        {
            return None;
        }
        let projected = super::face_profile::linked_on(proof, body)?;
        let mut trial = self.ctx.clone();
        let drawn = trial
            .extra
            .iter_mut()
            .find(|extra| extra.get("id").and_then(Value::as_u64) == Some(proof.sketch))?;
        let mut mapped = self.mapped.clone();
        super::link_face(drawn, &mut mapped, &projected);
        let mut features = self.preceding.clone();
        features.extend(trial.extra.iter().cloned());
        features.push(mapped.clone());
        let prefix = replay_prefix(features, &trial, history, params);
        Some(Trial {
            ctx: trial,
            notes: self.notes.clone(),
            preceding: self.preceding.clone(),
            mapped,
            prefix,
        })
    }

    /// Keep this candidate: its mapping state becomes the mapping's, and the feature is
    /// reported as inferred.
    fn admit(
        self,
        ctx: &mut Context<'a>,
        history: &mut History,
        report: &mut Report,
        measure: Measure,
        candidates: usize,
        matches: usize,
    ) -> Mapped {
        *ctx = self.ctx;
        ctx.inferred = Some(Inferred {
            selection: InferredSelection::ProfileRegion,
            candidates,
            matches,
            against: measure.against,
            deviation_nm: measure.deviation.and_then(|d| nanometres(d.max)),
        });
        history.features = self.preceding;
        report.append(self.notes);
        Mapped::Feature(self.mapped)
    }
}

/// Whether an extrude states faces of the model as its profile.
fn stated_faces(feature: &Value) -> bool {
    // The design projection calls captured face selections `historical`.
    super::operation_kind(feature) == Some("extrude")
        && super::operation(feature)
            .pointer("/profile")
            .map(super::profile::planar)
            .is_some_and(|profile| {
                matches!(
                    profile.get("kind").and_then(Value::as_str),
                    Some("historical" | "historical_faces")
                ) && profile.pointer("/value/faces").is_some()
            })
}

/// A distance in whole nanometres, so the report compares equal.
pub(crate) fn nanometres(mm: f64) -> Option<u64> {
    let nm = (mm * 1e6).round();
    // Bounded first, so the conversion cannot saturate.
    (nm.is_finite() && (0.0..1e15).contains(&nm)).then_some(nm as u64)
}

/// Measure every region the pick can name, and keep the only one that matches: within the
/// check's tolerances and, where the solids were compared, the surface distance allowed. Of
/// several, only one with as many faces as the source's solid; otherwise it is a tie.
/// `None` when the feature has no such regions, so the earlier refusal stands.
fn measured(
    feature: &Value,
    ctx: &mut Context,
    report: &mut Report,
    history: &mut History,
    params: &[Value],
    final_state: bool,
    check: &mut Check<'_>,
) -> Option<Result<Mapped, String>> {
    let stored = stored_body_centers(feature);
    // Stored body centers cannot prove an unrecorded region's shape. New measured
    // selections require the source's final solid; the earlier two readings stay unchanged.
    if !final_state {
        return None;
    }
    let discovery = Budget::new(1, "profile region discovery");
    let features = match discover(&discovery, MEASURE_BUDGET, |_| {
        regions(feature, ctx, history, params, check)
    })? {
        Ok(features) => features,
        Err(why) => return Some(Err(why)),
    };
    let total = features.len();
    let mut found: Vec<(Trial, Measure)> = Vec::new();
    let mut measured = 0usize;
    let mut unknown = false;
    // The refusal of the candidate that passed the most checks, and how far it got.
    let mut difference: Option<(u8, String)> = None;
    let mut keep = |stage: u8, why: String| {
        if difference.as_ref().is_none_or(|(best, _)| stage >= *best) {
            difference = Some((stage, why));
        }
    };
    let mut mapping_failure = None;
    let work = Budget::new(MAX_CANDIDATES, "profile region inference");
    for candidate in &features {
        if let Err(why) = work.charge() {
            return Some(Err(why));
        }
        let judged = judged(
            (candidate, None),
            ctx,
            report,
            history,
            params,
            &mut mapping_failure,
            check,
            |prefix, check| {
                check.fit_bounded(prefix, stored.as_deref(), final_state, MEASURE_BUDGET)
            },
        );
        let Some((trial, fit)) = judged else {
            continue;
        };
        measured += 1;
        match fit {
            Fit::Matches(measure) if measure.deviation.is_none_or(|d| d.within()) => {
                found.push((trial, measure));
            }
            Fit::Differs(why) => keep(crate::verify::mismatch_stage(&why), why),
            Fit::Matches(measure) => {
                if let Some(deviation) = measure.deviation {
                    let faces = match deviation.faces {
                        Some((got, want)) => format!("; face count is {got}, the source’s {want}"),
                        None => String::new(),
                    };
                    let why = format!(
                        "the candidate surface differs by {:.6} mm over a {:.6} mm body{faces}",
                        deviation.max, deviation.size
                    );
                    keep(crate::verify::SURFACE_STAGE, why);
                }
            }
            // Nothing measured at all (planning, or no SolidCraft): the earlier refusal stands.
            Fit::Exhausted(why) => return Some(Err(why)),
            Fit::Unknown if measured == 1 => return None,
            Fit::Unknown => unknown = true,
        }
    }
    if unknown {
        return Some(Err(
            "its profile region could not be inferred: some candidate regions could not be \
             measured in SolidCraft, so no match is shown to be the only one"
                .to_owned(),
        ));
    }
    let matches = found.len();
    if matches > 1 {
        // Several candidates with the same body measures: only a face count that alone
        // agrees with the source's solid tells them apart.
        found.retain(|(_, measure)| {
            measure
                .deviation
                .and_then(|d| d.faces)
                .is_some_and(|(replayed, source)| replayed == source)
        });
        if found.len() != 1 {
            return Some(Err(format!(
                "its profile region could not be inferred: {matches} of {total} candidate \
                 regions match the source equally"
            )));
        }
    }
    let Some((trial, measure)) = found.pop() else {
        return Some(Err(if measured == 0 {
            mapping_failure.unwrap_or_else(|| UNCONFIRMED.to_owned())
        } else {
            let reason = format!(
                "its profile region could not be inferred: none of {measured} candidate regions \
                 matches the source"
            );
            match difference {
                Some((_, why)) => format!("{reason}; closest candidate: {why}"),
                None => reason,
            }
        }));
    };
    let against = match measure.against {
        InferredAgainst::OriginalShape => "the source's final shape",
        InferredAgainst::StoredBodies => "the bodies the source stores after it",
    };
    let mapped = trial.admit(ctx, history, report, measure, measured, matches);
    ctx.measured = Some("profile region");
    report.push_coded(
        Severity::Degraded,
        describe(feature),
        "history/profile-region-measured",
        format!(
            "Dutchman inferred the profile region by rebuilding {measured} candidate regions in \
             SolidCraft; it is the only one that matches {against}"
        ),
    );
    Some(Ok(mapped))
}

/// Whether the source reports that the feature's selection names curves its sketch lost.
pub(super) fn names_deleted_curves(feature: &Value) -> bool {
    feature
        .pointer("/source_properties/profile_from_bodies")
        .is_some()
}

/// Whether the reader closed the picked boundary only over the rounding between its pieces, so
/// that the recorded bodies have to confirm it before a later step builds on it.
fn closed_over_rounding(feature: &Value) -> bool {
    let key = dutchman_core::design_history::PROFILE_OVER_ROUNDING;
    let marked = feature.get("source_properties").and_then(|it| it.get(key));
    marked.is_some()
}

/// The bodies the source records after `feature`, when at least one has a volume and a face
/// count to hold a rebuilt body to.
fn measured_result(feature: &Value, ctx: &Context) -> Option<Vec<crate::verify::StoredBody>> {
    let mut stored = stored_body_centers(feature)?;
    super::stored_body_faces(feature, ctx, &mut stored);
    super::stored_body_volumes(feature, ctx, &mut stored);
    stored
        .iter()
        .any(|body| body.volume.is_some() && body.faces.is_some())
        .then_some(stored)
}

fn has_measured_result(feature: &Value, ctx: &Context) -> bool {
    super::operation_kind(feature) == Some("extrude") && measured_result(feature, ctx).is_some()
}

/// The profile regions of an extrude chosen by the body the source recorded after it.
///
/// Every region set the pick can name is rebuilt in SolidCraft and compared with that body
/// (body count, volume, face count and place); the only one that matches is kept, and the
/// source body check stays the final judge. When the current sketch cannot express the
/// selection (its curves were deleted after the feature), the profile is read from the
/// recorded body as for a deleted sketch: the real sketch is left as it is and a recovered
/// profile sketch is written beside it. `None` when no body was recorded after the feature.
#[allow(clippy::too_many_arguments)]
fn recorded(
    feature: &Value,
    ctx: &mut Context,
    report: &mut Report,
    history: &mut History,
    params: &[Value],
    final_state: bool,
    check: &mut Check<'_>,
    answers: &mut Answers,
) -> Option<Result<Mapped, String>> {
    if super::operation_kind(feature) != Some("extrude") {
        return None;
    }
    let id = feature.get("id")?.as_str()?;
    if super::recovered_pool::bodies(ctx, id, false).is_empty() {
        return None;
    }
    let stored = measured_result(feature, ctx)?;
    let mut failure = None;
    let discovery = Budget::new(1, "profile region discovery");
    let features = discover(&discovery, MEASURE_BUDGET, |_| {
        regions(feature, ctx, history, params, check)
    });
    // Too many candidate regions to measure is no refusal here: the recorded body still reads.
    if let Some(Ok(features)) = features {
        let work = Budget::new(MAX_CANDIDATES, "profile region inference");
        let mut found: Vec<(Trial, Measure)> = Vec::new();
        let mut measured = 0usize;
        for candidate in &features {
            if let Err(why) = work.charge() {
                return Some(Err(why));
            }
            let judged = judged(
                (candidate, None),
                ctx,
                report,
                history,
                params,
                &mut failure,
                check,
                |prefix, check| {
                    check.fit_bounded(prefix, Some(&stored), final_state, MEASURE_BUDGET)
                },
            );
            let Some((trial, fit)) = judged else {
                continue;
            };
            measured += 1;
            answers.note(&trial.mapped, &fit);
            match fit {
                Fit::Matches(measure) if measure.deviation.is_none_or(|d| d.within()) => {
                    found.push((trial, measure));
                }
                Fit::Exhausted(why) => return Some(Err(why)),
                _ => {}
            }
        }
        if let (1, Some((trial, measure))) = (found.len(), found.pop()) {
            let mapped = trial.admit(ctx, history, report, measure, measured, 1);
            ctx.measured = Some("profile region");
            report.push_coded(
                Severity::Degraded,
                describe(feature),
                "history/profile-region-measured",
                format!(
                    "Dutchman inferred the profile region by rebuilding {measured} candidate regions in SolidCraft; it is the only one that matches the body the source recorded after the feature"
                ),
            );
            return Some(Ok(mapped));
        }
    }
    // The sketch's current regions do not give the recorded body: read the profile from it.
    let (path, native) = match unresolved(feature, ctx).as_deref() {
        Some([(path, selection)]) => (
            path.clone(),
            selection.pointer("/value/selections/0")?.clone(),
        ),
        // A selection that resolves only because it lost curves is replaced as a whole.
        _ if names_deleted_curves(feature) => (
            "/definition/value/value/profile/value".to_owned(),
            json!(id),
        ),
        _ => return None,
    };
    let mut candidate = feature.clone();
    *candidate.pointer_mut(&path)? = json!({"kind": "native", "value": native});
    let mut trial = Trial::map(&candidate, None, ctx, history, params, &mut failure)?;
    if trial.ctx.measured != Some(super::recovered_profile::KIND) {
        return None;
    }
    name_pieces(id, &mut trial, check);
    *ctx = trial.ctx;
    history.features = trial.preceding;
    report.append(trial.notes);
    report.push(
        Severity::Degraded,
        describe(feature),
        "its profile selection names curves its sketch no longer has; the profile was read from the recorded result body and written as a separate sketch beside the real one",
    );
    Some(Ok(Mapped::Feature(trial.mapped)))
}

/// Discovery costs one proof step; host speed cannot discard a completed answer.
fn discover<T>(
    work: &Budget,
    timeout: Duration,
    inspect: impl FnOnce(Duration) -> Option<Result<T, String>>,
) -> Option<Result<T, String>> {
    if let Err(why) = work.charge() {
        return Some(Err(why));
    }
    inspect(timeout)
}

/// The regions an unresolved native pick can name, as features selecting them: every choice of
/// as many loop regions as the pick has selections (one or two), the whole sketch aside, which
/// the first two readings already tried. `None` when the feature has no single unresolved
/// sketch pick whose sketch's loops alone bound its regions; the reason when there are more
/// regions than are measured.
fn regions(
    feature: &Value,
    ctx: &Context,
    history: &History,
    params: &[Value],
    check: &mut Check<'_>,
) -> Option<Result<Vec<Value>, String>> {
    let refs = unresolved(feature, ctx)?;
    let [(path, selection)] = refs.as_slice() else {
        return None;
    };
    let sketch = selection.pointer("/value/sketch")?.as_str()?;
    let picks = selection.pointer("/value/selections")?.as_array()?.len();
    if !(1..=2).contains(&picks) {
        return None;
    }
    let row = ctx.row("sketches", sketch)?;
    let entities = profile::sketch_entities(ctx, sketch);
    // A native design pick can retain solved lines without the old reader's
    // profile table. Recover candidate rings locally; never add source evidence
    // to the sketch or bypass the later uniqueness and body-measure checks.
    let recovered = row
        .get("profiles")
        .and_then(Value::as_array)
        .filter(|profiles| profiles.is_empty())
        .and_then(|_| line_rings::recover(&entities));
    let candidate_row = recovered.as_ref().unwrap_or(row);
    let Some(loops) = super::crossing::loop_regions(candidate_row, &entities) else {
        // Other curves divide the source loops. SolidCraft reports centroids, which may
        // select a different region (an annulus and its inner disc share one), so refuse.
        return solidcraft_regions(sketch, ctx, history, params, check);
    };
    let count = loops.len();
    if count <= picks {
        return None;
    }
    let choices = match choices(count, picks) {
        Ok(choices) => choices,
        Err(why) => return Some(Err(why)),
    };
    let mut features = Vec::new();
    let mut seen: Vec<Vec<usize>> = Vec::new();
    for choice in choices {
        // Under even-odd nesting a union of regions is the loops in an odd number of them.
        let mut taken: Vec<usize> = Vec::new();
        for region in choice.iter().filter_map(|&index| loops.get(index)) {
            for &member in region {
                if let Some(at) = taken.iter().position(|&loop_index| loop_index == member) {
                    taken.remove(at);
                } else {
                    taken.push(member);
                }
            }
        }
        taken.sort_unstable();
        if taken.is_empty() || taken.len() == count || seen.contains(&taken) {
            continue;
        }
        let mut candidate = feature.clone();
        let slot = candidate.pointer_mut(path)?;
        *slot = if let Some(recovered) = &recovered {
            let ids: Option<Vec<&Vec<Value>>> = taken
                .iter()
                .map(|index| recovered.get("profiles")?.get(*index)?.as_array())
                .collect();
            let ids: Vec<_> = ids?
                .into_iter()
                .flatten()
                .filter_map(|edge| edge.get("entity"))
                .collect();
            json!({"kind":"sketch_entities","value":{"sketch":sketch,"entities":ids}})
        } else {
            json!({"kind": "sketch_profiles", "value": {"sketch": sketch, "profiles": taken}})
        };
        seen.push(taken);
        features.push(candidate);
    }
    (!features.is_empty()).then_some(Ok(features))
}

/// Every choice of `picks` (one or two) of `count` regions, or the reason when there are more
/// than are measured.
fn choices(count: usize, picks: usize) -> Result<Vec<Vec<usize>>, String> {
    // Reject before allocating or enumerating a file-controlled number of combinations.
    let total = if picks == 1 {
        Some(count)
    } else {
        count.checked_mul(count.saturating_sub(1)).map(|n| n / 2)
    };
    if total.is_none_or(|total| total > MAX_CANDIDATES) {
        return Err(format!(
            "its profile region could not be inferred: its sketch has more than the \
             {MAX_CANDIDATES} candidate regions measured"
        ));
    }
    let mut choices: Vec<Vec<usize>> = Vec::new();
    if picks == 1 {
        choices.extend((0..count).map(|a| vec![a]));
    } else {
        for a in 0..count {
            for b in a + 1..count {
                choices.push(vec![a, b]);
            }
        }
    }
    Ok(choices)
}

/// The history mapped so far, as it replays.
pub(super) fn so_far(ctx: &Context, history: &History, params: &[Value]) -> History {
    let mut prefix = history.clone();
    prefix.params = params.to_vec();
    prefix.next_id = ctx.next_id;
    prefix.looks = ctx.looks.clone();
    prefix.default_bodies = ctx.default_bodies.clone();
    super::params::unsigned_dimensions(&mut prefix, ctx);
    prefix.sheet_rules = ctx
        .sheet_rules
        .iter()
        .map(super::sheet::SheetRule::value)
        .collect();
    prefix
}

/// Refuse discovery without a proven selection for every region. Do not deduplicate
/// centroid points: equal points need not identify equal regions.
fn solidcraft_regions(
    sketch: &str,
    ctx: &Context,
    history: &History,
    params: &[Value],
    check: &mut Check<'_>,
) -> Option<Result<Vec<Value>, String>> {
    let id = ctx.sketches.get(sketch)?.feature;
    let prefix = so_far(ctx, history, params);
    let remaining = MEASURE_BUDGET;
    let count = check.regions(&prefix, id, remaining)?;
    Some(Err(format!(
        "its profile region could not be inferred: the sketch has {count} regions without \
         proven interior selections; region centroids do not prove a unique selection"
    )))
}

/// The feature's unresolved sketch picks: each one's JSON pointer and its selection. `None`
/// when it has none, or a pick names no earlier mapped sketch.
fn unresolved(feature: &Value, ctx: &Context) -> Option<Vec<(String, Value)>> {
    fn visit(
        value: &Value,
        path: String,
        depth: usize,
        ctx: &Context,
        refs: &mut Vec<(String, Value)>,
    ) -> Option<()> {
        // The supported loft has at most fifty sections. Do not expand unbounded selections.
        if depth > 32 || refs.len() > 50 {
            return None;
        }
        if value.get("kind").and_then(Value::as_str) == Some("sketch_selection") {
            if profile::profile(Some(value), ctx).is_ok() {
                return Some(());
            }
            let sketch = value.pointer("/value/sketch")?.as_str()?;
            ctx.sketches.get(sketch)?;
            if value.pointer("/value/selections")?.as_array()?.len() > 10_000 {
                return None;
            }
            refs.push((path, value.clone()));
            return Some(());
        }
        match value {
            Value::Object(fields) => {
                for (key, child) in fields {
                    visit(
                        child,
                        format!("{path}/{}", key.replace('~', "~0").replace('/', "~1")),
                        depth + 1,
                        ctx,
                        refs,
                    )?;
                }
            }
            Value::Array(values) => {
                for (index, child) in values.iter().enumerate() {
                    visit(child, format!("{path}/{index}"), depth + 1, ctx, refs)?;
                }
            }
            _ => {}
        }
        Some(())
    }
    let mut refs = Vec::new();
    visit(
        feature.get("definition").unwrap_or(&Value::Null),
        "/definition".to_owned(),
        0,
        ctx,
        &mut refs,
    )?;
    (!refs.is_empty()).then_some(refs)
}

/// CADIR extrudes carry modified body identities in their outputs, but no participant
/// operand. Try those identities as targets only when every one is already named. A join's
/// outputs need not name every consumed input, so even resolved identities require replay
/// against the source state before this candidate can be used. Never interpret native ids.
fn body_scope(feature: &Value, ctx: &Context) -> Option<Vec<String>> {
    if !crate::VersionGate::ScopedBodies.supported(ctx.target_version)
        || super::operation_kind(feature) != Some("extrude")
        || !matches!(
            super::operation(feature).get("op").and_then(Value::as_str),
            Some("join" | "cut" | "intersect")
        )
        || ctx.named_bodies.len() < 2
    {
        return None;
    }
    let outputs = feature.get("outputs")?.as_array()?;
    if outputs.is_empty() {
        return None;
    }
    // A multi-target join may consume names. CADIR outputs do not establish which name
    // survives each union, so leave those to the ordinary checked mapping.
    if outputs.len() > 1
        && super::operation(feature).get("op").and_then(Value::as_str) == Some("join")
    {
        return None;
    }
    let selection = json!({"kind": "bodies", "value": outputs});
    super::modify::body_names(feature, &selection, ctx).ok()
}

/// The history slots of the bodies the source says a join merged into its target.
pub(super) fn consumed_slots(feature: &Value) -> Vec<&str> {
    feature
        .pointer("/source_properties/consumed_bodies")
        .and_then(Value::as_str)
        .map(|slots| slots.split(',').map(str::trim).collect())
        .unwrap_or_default()
}

/// The bodies a join takes part with where the source says it consumed some: the ones it
/// outputs and those. Without them SolidCraft applies the join to every body it touches.
/// `None` unless the source names consumed bodies and every participant is already named.
pub(super) fn stated_targets(feature: &Value, ctx: &Context) -> Option<Vec<String>> {
    let consumed = consumed_slots(feature);
    if !crate::VersionGate::ScopedBodies.supported(ctx.target_version)
        || super::operation(feature).get("op").and_then(Value::as_str) != Some("join")
        || consumed.is_empty()
    {
        return None;
    }
    let mut ids: Vec<&str> = feature
        .get("outputs")?
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    if ids.is_empty() {
        return None;
    }
    let dependencies = feature.get("dependencies").and_then(Value::as_array);
    for slot in consumed {
        // Bodies are named by the identity of their topology, which ends in the slot.
        let body = ctx.arena("history_bodies").iter().rev().find_map(|body| {
            let id = body.pointer("/topology/body/id")?.as_str()?;
            let made_before = dependencies?.contains(body.get("produced_by")?);
            (made_before && super::recorded::slot(id).is_some_and(|own| own.to_string() == slot))
                .then_some(id)
        })?;
        ids.push(body);
    }
    let selection = json!({"kind": "bodies", "value": ids});
    let mut names = super::modify::body_names(feature, &selection, ctx).ok()?;
    let mut seen = std::collections::BTreeSet::new();
    names.retain(|name| seen.insert(name.clone()));
    Some(names)
}

/// The bodies the design names as the ones an extrude works on, when those are only some of its
/// input. `None` unless every one of them is already named.
pub(super) fn selected_targets(feature: &Value, ctx: &Context) -> Option<Vec<String>> {
    if !crate::VersionGate::ScopedBodies.supported(ctx.target_version) {
        return None;
    }
    let selection = super::operation(feature)
        .get("targets")
        .filter(|targets| targets.get("kind").and_then(Value::as_str) == Some("bodies"))?;
    let recorded = feature
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| ctx.states()?.recorded(id));
    let selection = changed_pieces(selection, |id| {
        recorded
            .as_ref()
            .is_some_and(|recorded| recorded.before.iter().all(|body| body.id != id))
    });
    let emptied = super::new_piece::emptied_before(feature, ctx).unwrap_or_default();
    let selection = left_bodies(&selection, &emptied);
    let names = super::modify::body_names(feature, &selection, ctx);
    if let Err(why) = &names {
        eprintln!(
            "HDBG untargeted {:?} {why} {}",
            feature.get("name"),
            selection["value"]
        );
    }
    names.ok().filter(|names| !names.is_empty())
}

/// `selection` without the bodies of the slots an earlier step `emptied`, which the source goes
/// on naming. One of which nothing is left stays whole.
fn left_bodies(selection: &Value, emptied: &[u64]) -> Value {
    let mut out = selection.clone();
    if let Some(bodies) = out.get_mut("value").and_then(Value::as_array_mut) {
        let gone = |body: &Value| {
            let slot = body.as_str().and_then(super::recorded::slot);
            slot.is_some_and(|slot| emptied.contains(&slot))
        };
        if !bodies.iter().all(gone) {
            bodies.retain(|body| !gone(body));
        }
    }
    out
}

/// `selection` without the pieces of a split body the step leaves as they are, or that are gone
/// before it: the source names the body that was split, and a later edit must not make the step
/// take a piece it never changed. A selection of unchanged pieces only stays whole.
fn changed_pieces(selection: &Value, unchanged: impl Fn(&str) -> bool) -> Value {
    let mut out = selection.clone();
    let pieces = selection.get("pieces").and_then(Value::as_array);
    let (Some(pieces), Some(bodies)) = (pieces, out.get_mut("value").and_then(Value::as_array_mut))
    else {
        return out;
    };
    let left_alone = |body: &Value| pieces.contains(body) && body.as_str().is_some_and(&unchanged);
    if !bodies.iter().all(left_alone) {
        bodies.retain(|body| !left_alone(body));
    }
    out
}

/// As [`stated_targets`], with the names the bodies have in SolidCraft's replay of the history
/// before the join. A cut that splits a body leaves pieces SolidCraft names itself, so no name
/// given here says which piece is in which of the source's slots; the place and the measures
/// the source recorded of each do. The body the join leaves comes first, and its slot is given
/// with the names; one the record shows unchanged takes no part. `None` unless every
/// participant fits exactly one replayed body, each another, and where the stated names are
/// the same ones.
pub(super) fn replayed_targets(
    feature: &Value,
    ctx: &Context,
    history: &History,
    params: &[Value],
    check: &mut Check<'_>,
) -> Option<(u64, Vec<String>)> {
    let consumed = consumed_slots(feature);
    if !crate::VersionGate::ScopedBodies.supported(ctx.target_version)
        || super::operation_kind(feature) != Some("extrude")
        || super::operation(feature).get("op").and_then(Value::as_str) != Some("join")
        || consumed.is_empty()
    {
        return None;
    }
    let (state, mut slots) = changed_slots(feature, ctx)?;
    let gone: Vec<u64> = consumed
        .iter()
        .map(|slot| slot.parse().ok())
        .collect::<Option<_>>()?;
    let kept = if let Some(handed) = super::new_piece::handed_on(feature, ctx) {
        // The slot of the result held no body before the join.
        slots = vec![handed.from];
        handed.slot
    } else {
        slots.retain(|slot| !gone.contains(slot));
        // One body stays; which of several would is not recorded.
        let [kept] = *slots.as_slice() else {
            return None;
        };
        slots.extend(gone);
        kept
    };
    let names = names_in_replay(state, &slots, ctx, &so_far(ctx, history, params), check)?;
    // The same bodies under names already known: which of them comes first is then only the
    // name of the result, and the known order keeps it.
    let known = stated_targets(feature, ctx).is_some_and(|stated| {
        stated.len() == names.len() && stated.iter().all(|name| names.contains(name))
    });
    (!known).then_some((kept, names))
}

/// Tells which body of the replay each body is that `feature` names or changes, by where it
/// stands: a cut that split a body leaves pieces SolidCraft named itself, and which piece keeps
/// the old name is not the source's choice. Only bodies without a known name are looked for.
pub(super) fn name_bodies(
    feature: &Value,
    ctx: &mut Context,
    history: &History,
    params: &[Value],
    check: &mut Check<'_>,
) {
    let sketch = |built: &Value| built.get("type").and_then(Value::as_str) == Some("sketch");
    if !crate::VersionGate::ScopedBodies.supported(ctx.target_version)
        || history.features.iter().all(sketch)
    {
        return;
    }
    let stated = |body: &Value| -> Option<String> {
        Some(body.pointer("/topology/body/id")?.as_str()?.to_owned())
    };
    let mut ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    if let Some(id) = feature.get("id").and_then(Value::as_str) {
        ids.extend(
            super::recovered_pool::bodies(ctx, id, true)
                .into_iter()
                .filter_map(stated),
        );
    }
    let mut texts = Vec::new();
    strings(super::operation(feature), &mut texts);
    ids.extend(
        ctx.arena("history_bodies")
            .iter()
            .filter_map(stated)
            .filter(|id| texts.contains(&id.as_str())),
    );
    ids.retain(|id| !ctx.named_bodies.iter().any(|(named, _)| named == id));
    if ids.is_empty() {
        return;
    }
    let (ids, stored): (Vec<String>, Vec<crate::verify::StoredBody>) = ids
        .into_iter()
        .filter_map(|id| {
            let body = super::recovered_pool::last_stored(ctx, feature, &id)?;
            Some((id, body))
        })
        .unzip();
    if stored.is_empty() {
        return;
    }
    let Some(replayed) = check.bodies(&so_far(ctx, history, params), &stored) else {
        return;
    };
    for (id, body) in ids.into_iter().zip(stored) {
        let Some(name) = name_at(&body, &replayed) else {
            continue;
        };
        ctx.named_bodies
            .retain(|(known, held)| *held != name || !known.is_empty());
        if ctx.named_bodies.iter().all(|(_, held)| *held != name) {
            ctx.named_bodies.push((id, name));
        }
    }
}

/// Every text in `value`.
fn strings<'v>(value: &'v Value, out: &mut Vec<&'v str>) {
    match value {
        Value::String(text) => out.push(text),
        Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Object(fields) => fields.values().for_each(|item| strings(item, out)),
        _ => {}
    }
}

/// Takes the names off the bodies `feature` left where it split one: SolidCraft's name for the
/// piece the source goes on with is only known by where the piece stands.
pub(super) fn forget_split(feature: &Value, ctx: &mut Context) {
    let Some(id) = feature.get("id").and_then(Value::as_str) else {
        return;
    };
    let stated = |consumed: bool| -> Vec<String> {
        super::recovered_pool::bodies(ctx, id, consumed)
            .into_iter()
            .filter_map(|body| Some(body.pointer("/topology/body/id")?.as_str()?.to_owned()))
            .collect()
    };
    let (before, after) = (stated(true), stated(false));
    if before.is_empty() || after.len() <= before.len() {
        return;
    }
    for (known, _) in &mut ctx.named_bodies {
        if before.contains(known) || after.contains(known) {
            known.clear();
        }
    }
}

/// Tells which of the names the new-body extrude `id` gave its bodies each recorded body has,
/// by where they stand in the replay. The names stay without a body when that is not proven.
fn name_pieces(id: &str, trial: &mut Trial<'_>, check: &mut Check<'_>) {
    let given = |ctx: &Context| -> Vec<String> {
        let open = ctx.named_bodies.iter().filter(|(body, _)| body.is_empty());
        open.map(|(_, name)| name.clone()).collect()
    };
    let open = given(&trial.ctx);
    if open.is_empty() {
        return;
    }
    let made: Vec<(String, u64)> = super::recovered_pool::bodies(&trial.ctx, id, false)
        .iter()
        .filter_map(|body| {
            let name = body.pointer("/topology/body/id")?.as_str()?;
            Some((name.to_owned(), super::recovered_pool::slot(body)?))
        })
        .collect();
    let state = super::recovered_pool::bodies(&trial.ctx, id, false)
        .first()
        .and_then(|body| body.pointer("/state/identifier").cloned());
    let slots: Vec<u64> = made.iter().map(|(_, slot)| *slot).collect();
    let names = state
        .and_then(|state| names_in_replay(&state, &slots, &trial.ctx, &trial.prefix, check))
        .filter(|names| names.iter().all(|name| open.contains(name)));
    for ((body, _), name) in made.iter().zip(names.into_iter().flatten()) {
        for entry in &mut trial.ctx.named_bodies {
            if entry.0.is_empty() && entry.1 == name {
                entry.0.clone_from(body);
            }
        }
    }
}

/// The recorded state before `feature` and the slots of the bodies in it that the feature
/// changed: those it took in, without the ones the record shows as they were. `None` unless
/// they are all of one state.
fn changed_slots<'a>(feature: &Value, ctx: &Context<'a>) -> Option<(&'a Value, Vec<u64>)> {
    let id = feature.get("id")?.as_str()?;
    let before = super::recovered_pool::bodies(ctx, id, true);
    let state = before.first()?.pointer("/state/identifier")?;
    if before
        .iter()
        .any(|body| body.pointer("/state/identifier") != Some(state))
    {
        return None;
    }
    let after = super::recovered_pool::bodies(ctx, id, false);
    let unchanged = |body: &Value| {
        after.iter().any(|left| {
            super::recovered_pool::slot(left) == super::recovered_pool::slot(body)
                && super::recovered_profile::same_faces(body, left)
        })
    };
    let slots = before
        .iter()
        .filter(|body| !unchanged(body))
        .map(|body| super::recovered_pool::slot(body))
        .collect::<Option<_>>()?;
    Some((state, slots))
}

/// The names the bodies a cut or join changed have in SolidCraft's replay of the history before
/// it. `None` for another feature, for a join that merged bodies
/// ([`replayed_targets`]), and unless the replay holds each of them exactly once.
fn changed_bodies(
    feature: &Value,
    ctx: &Context,
    history: &History,
    params: &[Value],
    check: &mut Check<'_>,
) -> Option<Vec<String>> {
    if !crate::VersionGate::ScopedBodies.supported(ctx.target_version)
        || super::operation_kind(feature) != Some("extrude")
        || !matches!(
            super::operation(feature).get("op").and_then(Value::as_str),
            Some("cut" | "join")
        )
        || !consumed_slots(feature).is_empty()
    {
        return None;
    }
    let (state, slots) = changed_slots(feature, ctx)?;
    let names = names_in_replay(state, &slots, ctx, &so_far(ctx, history, params), check)?;
    (!names.is_empty()).then_some(names)
}

/// The names the recorded bodies in `slots` of `state` have in the replay of the history so
/// far. `None` unless each fits exactly one replayed body by place and measures, each another.
fn names_in_replay(
    state: &Value,
    slots: &[u64],
    ctx: &Context,
    replayed: &History,
    check: &mut Check<'_>,
) -> Option<Vec<String>> {
    let stored: Vec<crate::verify::StoredBody> = slots
        .iter()
        .map(|slot| super::recovered_pool::stored(ctx, state, *slot))
        .collect::<Option<_>>()?;
    names_at(&stored, replayed, check)
}

/// The names the bodies `stored` have in the replay, which holds each of them exactly once.
fn names_at(
    stored: &[crate::verify::StoredBody],
    replayed: &History,
    check: &mut Check<'_>,
) -> Option<Vec<String>> {
    let replayed = check.bodies(replayed, stored)?;
    let mut names: Vec<String> = Vec::new();
    for body in stored {
        let name = name_at(body, &replayed)?;
        if names.contains(&name) {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

/// The name of the one replayed body that `stored` can be.
fn name_at(
    stored: &crate::verify::StoredBody,
    replayed: &[(String, crate::verify::Placed)],
) -> Option<String> {
    let mut fits = replayed.iter().filter(|(_, placed)| {
        placed.center.is_some()
            && placed.size.is_some()
            && crate::verify::profile_bodies_differ(
                Some(std::slice::from_ref(stored)),
                Some(std::slice::from_ref(placed)),
            )
            .is_none()
    });
    let ((name, _), None) = (fits.next()?, fits.next()) else {
        return None;
    };
    let single = replayed.iter().filter(|(other, _)| other == name).count() == 1;
    single.then(|| name.clone())
}

/// `history` with `features` in place of its own, as the check replays it in the state of `ctx`.
pub(super) fn replay_prefix(
    features: Vec<Value>,
    ctx: &Context,
    history: &History,
    params: &[Value],
) -> History {
    let mut prefix = history.clone();
    prefix.features = features;
    prefix.params = params.to_vec();
    prefix.next_id = ctx.next_id;
    prefix.looks = ctx.looks.clone();
    prefix.default_bodies = ctx.default_bodies.clone();
    super::params::unsigned_dimensions(&mut prefix, ctx);
    prefix.sheet_rules = ctx
        .sheet_rules
        .iter()
        .map(super::sheet::SheetRule::value)
        .collect();
    prefix
}

/// The ids of the features a later, active pattern or mirror repeats.
pub(super) fn repeated_features<'a>(
    features: impl IntoIterator<Item = &'a Value>,
) -> std::collections::BTreeSet<String> {
    features
        .into_iter()
        .filter(|feature| feature.get("suppressed").and_then(Value::as_bool) != Some(true))
        .filter(|feature| super::operation_kind(feature) == Some("pattern"))
        .filter_map(|feature| super::operation(feature).get("seeds")?.as_array())
        .flatten()
        .filter(|seed| seed.get("kind").and_then(Value::as_str) == Some("feature"))
        .filter_map(|seed| seed.get("value").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// A mirror or pattern repeats a join or cut with its target bodies, so the copy of a join
/// that names them cannot join the copy of a body. For the steps from `from` on, which a later
/// feature repeats, the targets are dropped when the replay without them still gives what the
/// source recorded after `feature`; otherwise they stay.
pub(super) fn untarget_repeated(
    feature: &Value,
    ctx: &Context,
    history: &mut History,
    from: usize,
    params: &[Value],
    final_state: bool,
    check: &mut Check<'_>,
) {
    let mut features = history.features.clone();
    let mut dropped = false;
    for step in features.iter_mut().skip(from) {
        if matches!(
            step.get("type").and_then(Value::as_str),
            Some("extrude" | "revolve" | "sweep" | "loft")
        ) && matches!(
            step.get("operation").and_then(Value::as_str),
            Some("join" | "cut")
        ) {
            if let Some(fields) = step.as_object_mut() {
                dropped |= fields.remove("targets").is_some();
            }
        }
    }
    if !dropped {
        return;
    }
    let mut stored = stored_body_centers(feature);
    if !final_state {
        if let Some(centers) = stored.as_mut() {
            super::stored_body_faces(feature, ctx, centers);
            super::attach_recorded_result(feature, ctx, centers);
        }
    }
    let prefix = replay_prefix(features, ctx, history, params);
    if matches!(
        check.fit(&prefix, stored.as_deref(), final_state, false),
        Fit::Matches(_)
    ) {
        history.features = prefix.features;
    }
}

/// Puts a Delete Face that changes nothing into effect when the replay of it, too, gives the
/// bodies the source recorded after `feature`: after an edit it may have something to take away,
/// as in the source. Otherwise, or where its picks name no face, it stays suppressed.
pub(super) fn put_into_effect(
    feature: &Value,
    ctx: &mut Context,
    history: &mut History,
    params: &[Value],
    check: &mut Check<'_>,
) {
    let mut features = history.features.clone();
    let Some(step) = features.last_mut().and_then(Value::as_object_mut) else {
        return;
    };
    let picks = step.get("faces").and_then(Value::as_array);
    let name = step
        .get("name")
        .and_then(Value::as_str)
        .and_then(|name| name.strip_suffix(super::delete_face::NO_CHANGE))
        .map(str::to_owned);
    let (Some(name), true) = (name, picks.is_some_and(|picks| !picks.is_empty())) else {
        return;
    };
    if history
        .features
        .iter()
        .any(|other| other.get("name").and_then(Value::as_str) == Some(&name))
    {
        return;
    }
    step.insert("suppressed".to_owned(), Value::Bool(false));
    step.insert("name".to_owned(), Value::String(name.clone()));
    let Some(mut stored) = stored_body_centers(feature) else {
        return;
    };
    super::stored_body_volumes(feature, ctx, &mut stored);
    super::attach_recorded_result(feature, ctx, &mut stored);
    if !stored.iter().any(|body| body.volume.is_some()) {
        return;
    }
    let mut prefix = so_far(ctx, history, params);
    prefix.features = features;
    if matches!(
        check.fit(&prefix, Some(&stored), false, false),
        Fit::Matches(_)
    ) {
        history.features = prefix.features;
        if let Some(id) = feature.get("id").and_then(Value::as_str) {
            ctx.feature_names.insert(id.to_owned(), name);
        }
    }
}

/// The one body a join extrude's output names, when the source stores as many bodies right
/// after it as right before it, so the join consumed none. `None` when either state is not
/// stored, or the join has several outputs.
fn unchanged_join_targets(
    feature: &Value,
    ctx: &Context,
    history: &History,
) -> Option<Vec<String>> {
    if super::operation(feature).get("op").and_then(Value::as_str) != Some("join") {
        return None;
    }
    let targets = body_scope(feature, ctx).filter(|targets| targets.len() == 1)?;
    if let Some((before, after)) = feature
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| ctx.states()?.body_counts(id))
    {
        return (before > 0 && before == after).then_some(targets);
    }
    let after = stored_body_centers(feature)?;
    let before = history.stored_bodies_at_end()?;
    (after.len() == before.len()).then_some(targets)
}

/// A feature whose profile is read from the recorded bodies, once for each profile they
/// leave open, for the replay to measure; unchanged when they leave one or none.
pub(super) fn readings_of(feature: Value, ctx: &Context) -> Vec<Value> {
    let count = super::recovered_profile::choices(&feature, super::operation(&feature), ctx);
    if count <= 1 {
        return vec![feature];
    }
    (0..count)
        .filter_map(|choice| {
            let mut reading = feature.clone();
            reading
                .as_object_mut()?
                .insert("recovered_choice".to_owned(), json!(choice));
            Some(reading)
        })
        .collect()
}

/// Try the selected neutral curve identities first, then the whole carrier sketch. Native
/// strings are opaque: only exact matches to mapped entity ids can supply curve identities.
/// There are at most two trials, including when a loft has several unresolved sections.
fn candidates(feature: &Value, ctx: &Context) -> Vec<Value> {
    // A deleted sketch's profile that the recorded bodies leave several ways to read: each
    // reading is a candidate, simplest first, for the replay to measure against the source.
    if super::operation_kind(feature) == Some("extrude") {
        let definition = super::operation(feature);
        let native = definition
            .get("profile")
            .map(super::profile::planar)
            .and_then(|profile| {
                profile
                    .get("kind")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .as_deref()
            == Some("native");
        if native && super::recovered_profile::has_body(feature, ctx) {
            let readings = readings_of(feature.clone(), ctx);
            if readings.len() > 1 {
                return readings;
            }
        }
    }
    let Some(refs) = unresolved(feature, ctx) else {
        return Vec::new();
    };
    let mut readings = Vec::new();
    for (path, selection) in refs {
        let Some(sketch) = selection.pointer("/value/sketch").and_then(Value::as_str) else {
            return Vec::new();
        };
        let (Some(ids), Some(mapped)) = (
            selection
                .pointer("/value/selections")
                .and_then(Value::as_array),
            ctx.sketches.get(sketch),
        ) else {
            return Vec::new();
        };
        let whole = json!({"kind": "sketch", "value": sketch});
        let selected_ids: Vec<&Value> = ids
            .iter()
            .filter(|id| id.as_str().is_some_and(|id| mapped.curve(id).is_some()))
            .collect();
        let selected = if !selected_ids.is_empty() {
            json!({"kind": "sketch_entities", "value": {"sketch": sketch, "entities": selected_ids}})
        } else {
            whole.clone()
        };
        readings.push((path, selected, whole));
    }
    let mut out = Vec::new();
    for whole in [false, true] {
        let mut candidate = feature.clone();
        for (path, selected, all) in &readings {
            let Some(slot) = candidate.pointer_mut(path) else {
                return Vec::new();
            };
            *slot = if whole { all } else { selected }.clone();
        }
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out
}

/// Blend edges whose proof failed, inferred when the blend is the last feature that builds
/// geometry: each combination of nearby rebuilt edges ([`super::blend::candidates`]) is
/// written and the complete replay measured against the source's final shape. The one that
/// matches is kept, as for profile regions. `None` keeps the proof's refusal: the blend is not
/// last, or no candidate edges are near enough.
pub(super) fn edges(
    history: &History,
    at: usize,
    source: usize,
    pending: &super::blend::Pending,
    bodies: &crate::verify::ReplayedBodies,
    measure: &mut dyn FnMut(&History, Duration) -> Fit,
) -> Option<Result<(Vec<super::blend::Selection>, Inferred), String>> {
    let last = history
        .features
        .iter()
        .skip(at.saturating_add(1))
        .all(|feature| feature.get("type").and_then(Value::as_str) == Some("sketch"));
    if !last {
        return None;
    }
    let candidates = super::blend::candidates(pending, bodies, MAX_CANDIDATES)?;
    let total = candidates.len();
    let mut found = Vec::new();
    let mut unknown = false;
    let work = Budget::new(MAX_CANDIDATES, "edge selection inference");
    for (index, selections) in candidates.into_iter().enumerate() {
        if let Err(why) = work.charge() {
            return Some(Err(why));
        }
        let mut trial = history.clone();
        if super::split_blend(&mut trial, at, source, selections.clone()).is_err() {
            continue;
        }
        match measure(&trial, MEASURE_BUDGET) {
            Fit::Matches(measure) if measure.deviation.is_none_or(|d| d.within()) => {
                found.push((selections, measure));
            }
            Fit::Matches(_) | Fit::Differs(_) => {}
            Fit::Exhausted(why) => return Some(Err(why)),
            Fit::Unknown if index == 0 => return None,
            Fit::Unknown => unknown = true,
        }
    }
    if unknown {
        return Some(Err(
            "its edges could not be inferred: some candidate edge selections could not be \
             measured in SolidCraft, so no match is shown to be the only one"
                .to_owned(),
        ));
    }
    let matches = found.len();
    if matches > 1 {
        found.retain(|(_, measure)| {
            measure
                .deviation
                .and_then(|d| d.faces)
                .is_some_and(|(replayed, source)| replayed == source)
        });
        if found.len() != 1 {
            return Some(Err(format!(
                "its edges could not be inferred: {matches} of {total} candidate edge \
                 selections match the source equally"
            )));
        }
    }
    let Some((selections, measure)) = found.pop() else {
        return Some(Err(format!(
            "its edges could not be inferred: none of {total} candidate edge selections \
             matches the source"
        )));
    };
    Some(Ok((
        selections,
        Inferred {
            selection: InferredSelection::Edges,
            candidates: total,
            matches,
            against: measure.against,
            deviation_nm: measure.deviation.and_then(|d| nanometres(d.max)),
        },
    )))
}

#[cfg(test)]
mod tests {
    #[test]
    fn regions_are_confirmed_only_by_the_volume_the_body_changed_by() {
        assert!(super::volume_explains("cut", 1000.0, 948.0, 52.0));
        assert!(super::volume_explains("join", 948.0, 1000.0, 52.0));
        // One region too few, a body that grew under a cut, and no change at all.
        assert!(!super::volume_explains("cut", 1000.0, 948.0, 48.1));
        assert!(!super::volume_explains("cut", 948.0, 1000.0, 52.0));
        assert!(!super::volume_explains("cut", 1000.0, 1000.0, 0.0));
    }

    #[test]
    fn only_the_refusal_of_the_step_itself_counts() {
        let step = serde_json::json!({"name": "Cut"});
        assert!(super::step_refused(
            &step,
            "feature \"Cut\" failed: no solid"
        ));
        assert!(!super::step_refused(
            &step,
            "feature \"Other\" failed: no solid"
        ));
        assert!(!super::step_refused(&step, "the volume differs"));
    }

    /// SolidCraft that refuses the fillet while its chain is on, and the step on trial always
    /// when `.0`; without the chain it gives the body the record has when `.1`.
    struct Chained(bool, bool);
    impl super::Host for Chained {
        fn fit(
            &mut self,
            prefix: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            let refused = |name: &str| Fit::Differs(format!("feature \"{name}\" failed: no room"));
            if prefix.features[0].get("tangent_chain").is_none() {
                return refused("Rim");
            }
            match prefix
                .features
                .last()
                .and_then(|step| step["name"].as_str())
            {
                Some("Rim") if !self.1 => Fit::Differs("another body".to_owned()),
                Some(name) if self.0 && name != "Rim" => refused(name),
                _ => extent_match(),
            }
        }
    }

    #[test]
    fn a_trial_counts_against_its_step_only_where_that_step_itself_fails() {
        use crate::history::{extrude, Context, History};
        use dutchman_core::Report;
        use serde_json::json;
        let model = json!({"features": [], "feature_result_topologies": [
            {"id": "r", "output_of": "f:block", "members": [{"kind": "body", "id": "1"}]}]});
        let mut ctx = Context::testing(&model);
        let block = json!({"id": "f:block", "name": "Block", "outputs": []});
        extrude::body_names(&block, &mut ctx, "new_body").unwrap();
        let step = json!({"id": "f:step", "ordinal": 2, "name": "Step", "suppressed": false,
            "definition": {"kind": "operation", "value": {"kind": "delete_body", "value": {
                "bodies": {"kind": "generated", "value": {
                    "bodies": [{"feature": "f:block", "local_id": "1"}], "native": "n"}},
                "mode": "delete_selected"}}},
            "dependencies": [], "source_properties": {}, "source_content": [], "outputs": []});
        let body = crate::verify::StoredBody {
            lengths: None,
            center: [0.0; 3],
            exact: true,
            volume: Some(5.0),
            volume_bound: 0.0,
            faces: Some(8),
            merged: None,
            complete: false,
        };
        let run = |mut host: Chained| {
            let mut history = History {
                features: vec![json!({"id": 1, "type": "fillet", "name": "Rim"})],
                sources: [(1, 0)].into(),
                stored_bodies: [(1, vec![body])].into(),
                ..History::default()
            };
            let mut report = Report::default();
            let (trial, fit) = super::judged(
                (&step, None),
                &ctx,
                &mut report,
                &mut history,
                &[],
                &mut None,
                &mut host,
                |prefix, check| check.fit(prefix, None, false, false),
            )
            .unwrap();
            assert_eq!(trial.mapped["name"], "Step");
            let chained = history.features[0].get("tangent_chain").is_none();
            (fit, chained, report.losses().len())
        };
        // The fillet before it is refused: it is settled, and the step tried again.
        let (fit, chained, notes) = run(Chained(false, true));
        assert!(matches!(fit, Fit::Matches(_)));
        assert_eq!((chained, notes), (false, 1));
        // The step itself is refused, once the fillet is settled.
        let (fit, chained, _) = run(Chained(true, true));
        assert!(matches!(fit, Fit::Differs(why) if why.starts_with("feature \"Step\" failed")));
        assert!(!chained);
        // The record does not confirm the fillet without its chain: it stays as the source has
        // it, and nothing is known of the step.
        let (fit, chained, notes) = run(Chained(false, false));
        assert!(matches!(fit, Fit::Unknown));
        assert_eq!((chained, notes), (true, 0));
    }

    use super::{choices, choose_extent_candidate, discover, Fit, Measure, MAX_CANDIDATES};
    use crate::work::Budget;
    use std::time::Duration;

    fn extent_match() -> Fit {
        Fit::Matches(Measure {
            against: dutchman_core::InferredAgainst::OriginalShape,
            deviation: Some(crate::verify::Deviation {
                max: 0.0,
                size: 1.0,
                faces: Some((6, 6)),
            }),
        })
    }

    #[test]
    fn extent_inference_requires_a_unique_completely_measured_candidate() {
        let fits = [
            Fit::Differs("source differs".to_owned()),
            extent_match(),
            Fit::Differs("source differs".to_owned()),
        ];
        let mut measured = 0;
        let result =
            choose_extent_candidate(fits.len(), Duration::from_secs(1), |index, budget| {
                assert!(!budget.is_zero() && budget <= Duration::from_secs(1));
                measured += 1;
                fits.get(index).cloned()
            });
        assert_eq!(result, Some(Ok(1)));
        assert_eq!(measured, fits.len());
        for last in [extent_match(), Fit::Unknown] {
            let fits = [
                Fit::Differs("source differs".to_owned()),
                extent_match(),
                last,
            ];
            let result = choose_extent_candidate(fits.len(), Duration::from_secs(1), |index, _| {
                fits.get(index).cloned()
            });
            assert!(result.unwrap().is_err());
        }
    }

    #[test]
    fn extent_work_exhaustion_is_repeatable_with_slow_candidates() {
        for delay in [Duration::ZERO, Duration::from_millis(2)] {
            for _ in 0..4 {
                let result = crate::work::with_limit("circular starting face inference", 1, || {
                    choose_extent_candidate(3, Duration::from_secs(1), |index, _| {
                        std::thread::sleep(delay);
                        Some(if index == 0 {
                            Fit::Differs("source differs".to_owned())
                        } else {
                            extent_match()
                        })
                    })
                });
                assert_eq!(result, Some(Err("circular starting face inference exhausted its work budget of 1 proof steps".to_owned())));
            }
        }
    }

    struct RegionHost(Duration);
    impl super::Host for RegionHost {
        fn fit(
            &mut self,
            _: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            std::thread::sleep(self.0);
            Fit::Differs("synthetic whole-sketch mismatch".to_owned())
        }
        fn fit_bounded(
            &mut self,
            _: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: Duration,
        ) -> Fit {
            std::thread::sleep(self.0);
            Fit::Matches(Measure {
                against: dutchman_core::InferredAgainst::OriginalShape,
                deviation: None,
            })
        }
    }

    #[test]
    fn region_candidate_work_exhaustion_is_independent_of_host_speed() {
        let mut model = crate::historical_profiles::tests::model();
        // Historical faces have their own mapping path. This budget bounds unresolved
        // sketch picks, so explicitly give the sweep that operand while retaining the
        // synthetic sketch's three loops and preceding base body.
        let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
        wire["model"]["features"][2]["definition"]["value"]["value"]["profile"]["value"] = serde_json::json!({"kind": "sketch_selection", "value": {
            "sketch": "synthetic:model:sketch#rings", "selections": ["synthetic pick"]
        }});
        model.ir = crate::testing::design::legacy::from_value(wire).unwrap();
        for delay in [Duration::ZERO, Duration::from_millis(2)] {
            for _ in 0..4 {
                let mapping = crate::work::with_limit("profile region inference", 0, || {
                    crate::history::map_with_profile_check(
                        &model,
                        &mut dutchman_core::Report::default(),
                        crate::SolidCraftVersion::default(),
                        true,
                        &mut RegionHost(delay),
                        None,
                    )
                });
                let reasons: Vec<_> = mapping
                    .features
                    .iter()
                    .filter_map(|f| f.reason.as_deref())
                    .collect();
                assert!(
                    reasons.iter().any(|why| why.contains(
                        "profile region inference exhausted its work budget of 0 proof steps"
                    )),
                    "{reasons:?}"
                );
            }
        }
    }

    /// SolidCraft refuses the last step of every trial, or builds another body.
    struct Refusing(bool);
    impl super::Host for Refusing {
        fn fit(
            &mut self,
            prefix: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            let step = prefix
                .features
                .last()
                .and_then(|step| step["name"].as_str());
            Fit::Differs(if !self.0 {
                "another body".to_owned()
            } else {
                format!(
                    "feature \"{}\" failed: its volume is 0",
                    step.unwrap_or_default()
                )
            })
        }
    }

    #[test]
    fn a_step_refused_in_every_reading_can_be_imported_and_one_built_wrong_cannot() {
        use crate::history::bridge;
        let mut model = crate::historical_profiles::tests::model();
        let mut wire = dutchman_core::ir_wire::to_value(&model.ir).unwrap();
        wire["model"]["features"][2]["definition"]["value"]["value"]["profile"]["value"] = serde_json::json!({"kind": "sketch_selection", "value": {
            "sketch": "synthetic:model:sketch#rings", "selections": ["synthetic pick"]
        }});
        // A step behind it: nothing is imported at the end of a history.
        let mut later = wire["model"]["features"][2].clone();
        later["id"] = serde_json::json!("synthetic:model:feature#later");
        later["name"] = serde_json::json!("Later");
        later["ordinal"] = serde_json::json!(99);
        wire["model"]["features"]
            .as_array_mut()
            .unwrap()
            .push(later);
        model.ir = crate::testing::design::legacy::from_value(wire).unwrap();
        for refused in [true, false] {
            let mapping = crate::history::map_with_profile_check(
                &model,
                &mut dutchman_core::Report::default(),
                crate::SolidCraftVersion::default(),
                true,
                &mut Refusing(refused),
                None,
            );
            let at = bridge::stop(&mapping).unwrap();
            let cause = mapping.causes.get(&at).copied();
            assert_eq!(cause, refused.then_some(bridge::Cause::Refused));
            assert_eq!(bridge::unmapped(&mapping), (!refused).then_some(at));
            let why = mapping.features[at].reason.as_deref().unwrap();
            assert_eq!(why.contains("failed: its volume is 0"), refused, "{why}");
        }
    }

    #[test]
    fn one_reading_that_is_built_or_unanswered_makes_it_no_refusal_of_the_step() {
        let step = json!({"name": "Cut"});
        let refused = || Fit::Differs("feature \"Cut\" failed: no solid".to_owned());
        let said = |fits: &[Fit]| {
            let mut answers = super::Answers::default();
            for fit in fits {
                answers.note(&step, fit);
            }
            answers.only_refusals().is_some()
        };
        assert!(said(&[refused(), refused()]));
        assert!(!said(&[]));
        for other in [
            Fit::Differs("another body".to_owned()),
            Fit::Differs("feature \"Other\" failed: no solid".to_owned()),
            Fit::Unknown,
            extent_match(),
        ] {
            assert!(!said(&[refused(), other.clone()]));
            assert!(!said(&[other, refused()]));
        }
    }

    #[test]
    fn extent_inference_preserves_a_confirmed_reference_independent_of_speed() {
        let result = choose_extent_candidate(2, Duration::from_secs(1), |index, _| {
            assert_eq!(index, 0);
            Some(extent_match())
        });
        assert_eq!(result, Some(Ok(0)));
        let result = choose_extent_candidate(9, Duration::from_secs(1), |index, _| {
            assert_eq!(index, 0);
            Some(extent_match())
        });
        assert_eq!(result, Some(Ok(0)));
        let result = choose_extent_candidate(9, Duration::from_secs(1), |index, _| {
            assert_eq!(index, 0);
            Some(Fit::Differs("source differs".to_owned()))
        });
        assert!(result.unwrap().unwrap_err().contains("eight input planes"));
        assert_eq!(
            choose_extent_candidate(2, Duration::from_secs(1), |_, _| Some(Fit::Unknown)),
            None
        );
        let result = choose_extent_candidate(1, Duration::from_millis(1), |_, _| {
            std::thread::sleep(Duration::from_millis(2));
            Some(extent_match())
        });
        assert_eq!(result, Some(Ok(0)));
    }

    #[test]
    fn extent_inference_refuses_incomplete_surface_evidence() {
        for deviation in [
            None,
            Some(crate::verify::Deviation {
                max: 0.0,
                size: 1.0,
                faces: None,
            }),
            Some(crate::verify::Deviation {
                max: 0.0,
                size: 1.0,
                faces: Some((0, 6)),
            }),
            Some(crate::verify::Deviation {
                max: 1.0,
                size: 1.0,
                faces: Some((6, 6)),
            }),
        ] {
            let fits = [
                Fit::Differs("source differs".to_owned()),
                Fit::Matches(Measure {
                    against: dutchman_core::InferredAgainst::OriginalShape,
                    deviation,
                }),
            ];
            let result = choose_extent_candidate(fits.len(), Duration::from_secs(1), |index, _| {
                fits.get(index).cloned()
            });
            assert!(result.unwrap().is_err());
        }
    }

    #[test]
    fn discovery_work_refusal_and_slow_answers_are_repeatable() {
        for delay in [Duration::ZERO, Duration::from_millis(2)] {
            for _ in 0..4 {
                let work = Budget::new(1, "profile region discovery");
                let result = discover(&work, Duration::from_millis(1), |_| {
                    std::thread::sleep(delay);
                    Some(Ok(vec!["candidate"]))
                });
                assert_eq!(result, Some(Ok(vec!["candidate"])));
                let result = discover::<()>(&work, Duration::from_secs(1), |_| {
                    panic!("exhausted discovery started")
                });
                assert_eq!(result, Some(Err(work.reason())));
            }
        }
    }

    use serde_json::json;

    /// Replays to these bodies: a name, the box center and the volume.
    struct Replayed(Vec<(&'static str, [f64; 3], f64)>);
    impl super::Host for Replayed {
        fn fit(
            &mut self,
            _: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            Fit::Unknown
        }
        fn bodies(
            &mut self,
            _: &super::History,
            _: &[crate::verify::StoredBody],
        ) -> Option<Vec<(String, crate::verify::Placed)>> {
            let placed = |(name, center, volume): &(&str, [f64; 3], f64)| {
                let placed = crate::verify::Placed {
                    lengths: None,
                    center: Some(*center),
                    size: Some(5.0),
                    volume: Some(*volume),
                    faces: Some(6),
                    kernel_faces: Some(6),
                };
                ((*name).to_owned(), placed)
            };
            Some(self.0.iter().map(placed).collect())
        }
    }

    /// Matches a replay whose last step names no targets only when `without` says so.
    struct Untargeted {
        without: bool,
    }
    impl super::Host for Untargeted {
        fn fit(
            &mut self,
            prefix: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            assert!(prefix
                .features
                .iter()
                .all(|step| step.get("targets").is_none()));
            if self.without {
                Fit::Matches(super::Measure {
                    against: super::InferredAgainst::OriginalShape,
                    deviation: None,
                })
            } else {
                Fit::Differs("another body".to_owned())
            }
        }
    }

    #[test]
    fn a_repeated_join_keeps_targets_only_when_the_record_needs_them() {
        let model = json!({"features": [
            {"id": "join", "definition": {"kind": "operation", "value": {"kind": "extrude",
                "value": {"op": "join"}}}},
            {"id": "mirror", "definition": {"kind": "operation", "value": {"kind": "pattern",
                "value": {"seeds": [{"kind": "feature", "value": "join"}]}}}},
        ]});
        let ctx = super::Context::testing(&model);
        let features = [model["features"][0].clone(), model["features"][1].clone()];
        let repeated = super::repeated_features(features.iter());
        assert!(repeated.contains("join") && repeated.len() == 1);
        for without in [true, false] {
            let mut history = super::History {
                features: vec![
                    json!({"type": "extrude", "operation": "join", "targets": ["Body"]}),
                ],
                ..super::History::default()
            };
            let mut check = Untargeted { without };
            super::untarget_repeated(&features[0], &ctx, &mut history, 0, &[], false, &mut check);
            assert_eq!(history.features[0].get("targets").is_none(), without);
        }
    }

    #[test]
    fn a_delete_face_without_effect_is_active_only_where_the_replay_shows_the_record() {
        let mut body = crate::history::recovered_profile::tests::block("cut", 2.0, 2.0, 2.0);
        body["id"] = json!("nest-2");
        body["topology"]["body"]["id"] = json!("h#s-2");
        body["produced_by"] = json!("delete");
        let model = json!({"history_bodies": [body], "features": [
            {"id": "delete", "source_properties": {"body_centers": "2:0,0,0",
                "body_centers_exact": "2"},
                "definition": {"kind": "operation", "value": {"kind": "delete_face"}}}]});
        let mut ctx = super::Context::testing(&model);
        let mut active = |picks: serde_json::Value, without: bool| {
            let mut history = super::History {
                features: vec![json!({"type": "delete_face", "suppressed": true,
                    "name": "Delete (no change)", "faces": picks})],
                ..super::History::default()
            };
            let mut check = Untargeted { without };
            super::put_into_effect(
                &model["features"][0],
                &mut ctx,
                &mut history,
                &[],
                &mut check,
            );
            let step = history.features[0].clone();
            assert_eq!(step["name"] == "Delete", step["suppressed"] == false);
            step["suppressed"] == false
        };
        assert!(active(json!([[0, 0, 0]]), true));
        assert!(!active(json!([[0, 0, 0]]), false), "another result");
        assert!(!active(json!([]), true), "no face to take away");
    }

    #[test]
    fn a_join_names_the_pieces_of_a_split_as_the_replay_does() {
        // A cut left two pieces of one body; the join after it merges both and leaves a third
        // body that it touches alone.
        // The join names that third body among those it affects, though it left it as it was.
        let recorded = |slot: u64, size: f64| {
            let mut body = crate::history::recovered_profile::tests::block("cut", size, size, size);
            body["id"] = json!(format!("nest-{slot}"));
            body["state"] = json!({"identifier": 7});
            body["topology"]["body"]["id"] = json!(format!("h#s-{slot}"));
            body
        };
        let mut before = recorded(2, 2.0);
        before["consumed_by"] = json!("join");
        let (mut apart, mut left_alone) = (recorded(4, 3.0), recorded(4, 3.0));
        apart["consumed_by"] = json!("join");
        left_alone["produced_by"] = json!("join");
        let model = json!({"history_bodies": [before, recorded(3, 2.0), apart, left_alone],
        "features": [
            {"id": "cut", "source_properties": {"body_centers": "2:0,0,0;3:30,0,0;4:15,0,0",
                "body_centers_exact": "2,3,4"}},
            {"id": "join", "source_properties": {"consumed_bodies": "3"},
                "definition": {"kind": "operation", "value": {"kind": "extrude",
                    "value": {"op": "join"}}}},
        ]});
        let ctx = super::Context::testing(&model);
        let names = |bodies: Vec<(&'static str, [f64; 3], f64)>| {
            let history = super::History::default();
            super::replayed_targets(
                &model["features"][1],
                &ctx,
                &history,
                &[],
                &mut Replayed(bodies),
            )
            .map(|(kept, names)| {
                assert_eq!(kept, 2);
                names
            })
        };
        let (left, right, middle) = ([0.0; 3], [30.0, 0.0, 0.0], [15.0, 0.0, 0.0]);
        // The slot that stays is the piece SolidCraft numbered, and comes first.
        assert_eq!(
            names(vec![
                ("Part", right, 8.0),
                ("Part (1)", left, 8.0),
                ("Other", middle, 27.0)
            ]),
            Some(vec!["Part (1)".to_owned(), "Part".to_owned()])
        );
        // Another volume there, two bodies at one place, or two of one name prove nothing.
        assert_eq!(
            names(vec![("Part", right, 8.0), ("Part (1)", left, 9.0)]),
            None
        );
        assert_eq!(
            names(vec![
                ("Part", right, 8.0),
                ("Part (1)", left, 8.0),
                ("Copy", left, 8.0)
            ]),
            None
        );
        assert_eq!(names(vec![("Part", right, 8.0), ("Part", left, 8.0)]), None);
    }

    /// Replays to the bodies of `Replayed`; a cut fits only when it names `target` alone.
    struct Scoped(Replayed, &'static str, usize);
    impl super::Host for Scoped {
        fn fit(
            &mut self,
            prefix: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            self.2 += 1;
            if prefix.features.last().unwrap()["targets"] == json!([self.1]) {
                Fit::Matches(Measure {
                    against: dutchman_core::InferredAgainst::StoredBodies,
                    deviation: None,
                })
            } else {
                Fit::Differs("a retained body sits elsewhere".to_owned())
            }
        }
        fn bodies(
            &mut self,
            prefix: &super::History,
            _: &[crate::verify::StoredBody],
        ) -> Option<Vec<(String, crate::verify::Placed)>> {
            // The bodies here are no blocks: only their places and volumes are given.
            let mut bodies = self.0.bodies(prefix, &[])?;
            for (_, placed) in &mut bodies {
                (placed.faces, placed.kernel_faces) = (None, None);
            }
            Some(bodies)
        }
    }

    #[test]
    fn a_cut_that_fits_nowhere_is_tried_on_the_bodies_it_changed() {
        use crate::history::recovered_profile::{tests::chamfered, volume};
        // The cut takes the boss off a plate; it also passes a body it left as it was.
        let body = |boss: bool, slot: u64, state: u64| {
            let mut body = chamfered(boss.then_some([2.0, 2.0]), 3);
            body["id"] = json!(format!("nest-{state}-{slot}"));
            body["state"] = json!({"identifier": state});
            body["topology"]["body"]["id"] = json!(format!("h#s{state}-{slot}"));
            body
        };
        let size = volume(&body(true, 2, 1)).unwrap().volume;
        let (mut before, mut after) = (body(true, 2, 1), body(false, 2, 2));
        before["produced_by"] = json!("base");
        before["consumed_by"] = json!("cut");
        after["produced_by"] = json!("cut");
        let model = json!({"history_bodies": [before, after], "features": [
            {"id": "base", "source_properties": {"affected_bodies": "2",
                "body_centers": "1:50,0,0;2:0,0,0", "body_centers_exact": "1,2"}},
            {"id": "cut", "name": "Cut", "source_properties": {"affected_bodies": "2",
                "body_centers": "1:50,0,0;2:0,0,-1", "body_centers_exact": "1,2"},
             "definition": {"kind": "operation", "value": {"kind": "extrude", "value": {
                "op": "cut", "solid": true, "direction": {"kind": "profile_normal"},
                "extent": {"kind": "one_sided", "side": {"termination": {"kind": "blind", "length": 2.0}}},
                "start": {"kind": "profile_plane"},
                "profile": {"kind": "planar", "value": {"kind": "native", "value": "gone"}}}}}},
        ]});
        let run = |bodies: Vec<(&'static str, [f64; 3], f64)>| {
            let mut ctx = super::Context::testing(&model);
            ctx.builds = true;
            let mut history = super::History::default();
            let mut host = Scoped(Replayed(bodies), "Plate", 0);
            let mapped = super::map(
                &model["features"][1],
                &mut ctx,
                &mut super::Report::default(),
                &mut history,
                &[],
                false,
                &mut host,
            );
            (mapped, host.2)
        };
        let (mapped, tried) = run(vec![
            ("Beside", [50.0, 0.0, 0.0], 8.0),
            ("Plate", [0.0; 3], size),
        ]);
        let Some(Ok(super::Mapped::Feature(mapped))) = mapped else {
            panic!("not mapped")
        };
        assert_eq!(mapped["targets"], json!(["Plate"]));
        // Every reading was tried without a scope first.
        assert!(tried > 1);
        // No body of the replay is the one the record names: nothing is scoped.
        let (mapped, _) = run(vec![
            ("Beside", [50.0, 0.0, 0.0], 8.0),
            ("Plate", [0.0; 3], size + 1.0),
        ]);
        assert!(!matches!(mapped, Some(Ok(_))));
    }

    #[test]
    fn the_pieces_of_a_split_body_are_named_by_where_they_stand() {
        use crate::history::recovered_profile::{tests::chamfered, volume};
        let body = |slot: u64, state: u64| {
            let mut body = chamfered(None, 3);
            body["id"] = json!(format!("nest-{state}-{slot}"));
            body["state"] = json!({"identifier": state});
            body["topology"]["body"]["id"] = json!(format!("h#s{slot}"));
            body
        };
        let size = volume(&body(2, 1)).unwrap().volume;
        let (mut before, mut kept, mut split) = (body(2, 1), body(2, 2), body(3, 2));
        before["produced_by"] = json!("base");
        before["consumed_by"] = json!("cut");
        kept["produced_by"] = json!("cut");
        split["produced_by"] = json!("cut");
        let model = json!({"history_bodies": [before, kept, split], "features": [
            {"id": "base", "source_properties": {"affected_bodies": "2",
                "body_centers": "2:0,0,0", "body_centers_exact": "2"}},
            {"id": "cut", "source_properties": {"affected_bodies": "2,3",
                "body_centers": "2:0,0,0;3:50,0,0", "body_centers_exact": "2,3"}},
            {"id": "merge", "definition": {"kind": "operation", "value": {"kind": "combine",
                "value": {"operands": {"target": {"kind": "bodies", "value": ["h#s2"]},
                    "tools": {"kind": "bodies", "value": ["h#s3"]}}}}}},
        ]});
        let run = |bodies: Vec<(&'static str, [f64; 3], f64)>| {
            let mut ctx = super::Context::testing(&model);
            ctx.named_bodies = vec![("h#s2".to_owned(), "Bar".to_owned())];
            let history = super::History {
                features: vec![json!({"type": "extrude"})],
                ..super::History::default()
            };
            super::forget_split(&model["features"][1], &mut ctx);
            assert_eq!(ctx.named_bodies, [(String::new(), "Bar".to_owned())]);
            let mut host = Replayed(bodies);
            super::name_bodies(&model["features"][2], &mut ctx, &history, &[], &mut host);
            ctx.named_bodies.retain(|(id, _)| !id.is_empty());
            ctx.named_bodies
        };
        // SolidCraft kept the name on the piece the source counts as the new one.
        let pair = |a: &str, b: &str| {
            let name = |id: &str, name: &str| (id.to_owned(), name.to_owned());
            vec![name("h#s2", a), name("h#s3", b)]
        };
        let near = [0.0; 3];
        let far = [50.0, 0.0, 0.0];
        assert_eq!(
            run(vec![("Bar", far, size), ("Bar (1)", near, size)]),
            pair("Bar (1)", "Bar")
        );
        // Two bodies in one place tell neither apart.
        assert_eq!(
            run(vec![("Bar", near, size), ("Bar (1)", near, size)]),
            Vec::new()
        );
    }

    #[test]
    fn the_bodies_a_join_changed_are_named_as_those_of_a_cut_are() {
        use crate::history::recovered_profile::{tests::chamfered, volume};
        let body = |boss: bool, state: u64| {
            let mut body = chamfered(boss.then_some([2.0, 2.0]), 3);
            body["id"] = json!(format!("nest-{state}-2"));
            body["state"] = json!({"identifier": state});
            body["topology"]["body"]["id"] = json!(format!("h#s{state}-2"));
            body
        };
        let run = |op: &str, boss: bool, merged: bool| {
            let size = volume(&body(boss, 1)).unwrap().volume;
            let (mut before, mut after) = (body(boss, 1), body(!boss, 2));
            before["produced_by"] = json!("base");
            before["consumed_by"] = json!("step");
            after["produced_by"] = json!("step");
            let mut feature = json!({"id": "step", "source_properties": {"affected_bodies": "2"},
                "definition": {"kind": "operation", "value": {"kind": "extrude", "value": {"op": op}}}});
            if merged {
                feature["source_properties"]["consumed_bodies"] = json!("3");
            }
            let base = json!({"id": "base", "source_properties": {"affected_bodies": "2",
                "body_centers": "1:50,0,0;2:0,0,0", "body_centers_exact": "1,2"}});
            let model = json!({"history_bodies": [before, after], "features": [base, feature]});
            let ctx = super::Context::testing(&model);
            let bodies = vec![("Beside", [50.0, 0.0, 0.0], 8.0), ("Plate", [0.0; 3], size)];
            let mut host = Scoped(Replayed(bodies), "Plate", 0);
            super::changed_bodies(
                &model["features"][1],
                &ctx,
                &super::History::default(),
                &[],
                &mut host,
            )
        };
        for (op, boss) in [("cut", true), ("join", false)] {
            assert_eq!(run(op, boss, false), Some(vec!["Plate".to_owned()]), "{op}");
        }
        // A join that merged bodies has them named by `replayed_targets`.
        assert_eq!(run("join", false, true), None);
    }

    /// Holds every reading to be right; the flag says whether an earlier replay contradicted the profile.
    struct Contradicted(bool);
    impl super::Host for Contradicted {
        fn fit(
            &mut self,
            _: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            Fit::Matches(Measure {
                against: dutchman_core::InferredAgainst::StoredBodies,
                deviation: None,
            })
        }
        fn contradicted(&self, id: &str) -> bool {
            self.0 && id == "cut"
        }
    }

    #[test]
    fn a_body_an_earlier_step_emptied_is_no_target() {
        let step = |ordinal: u64, centers: &str| {
            json!({"id": format!("f{ordinal}"), "ordinal": ordinal, "product_definition": "part",
                "source_properties": {"body_centers": centers}})
        };
        let mut join = step(4, "1:0,0,0");
        join["definition"] = json!({"kind": "operation", "value": {"kind": "extrude", "value": {
            "op": "join", "targets": {"kind": "bodies", "value": ["b#1", "b#2", "b#3"]}}}});
        let targets = |join: &serde_json::Value, other: &str| {
            let model = json!({"features": [
                step(1, "1:0,0,0;2:5,0,0"),
                {"id": "f2", "ordinal": 2, "product_definition": other,
                    "source_properties": {"body_centers": "4:0,0,9"}},
                step(3, "1:0,0,0;3:9,0,0"),
                join.clone()]});
            let mut ctx = super::Context::testing(&model);
            ctx.target_version = crate::SolidCraftVersion::V0_44_1;
            ctx.named_bodies = vec![("b#1".into(), "One".into()), ("b#3".into(), "Three".into())];
            super::selected_targets(join, &ctx)
        };
        assert_eq!(
            targets(&join, "other"),
            Some(vec!["One".to_owned(), "Three".to_owned()])
        );
        // One that was never in this component is not known to be gone, only not known.
        join["definition"]["value"]["value"]["targets"]["value"] = json!(["b#1", "b#4"]);
        assert_eq!(targets(&join, "other"), None);
        let emptied = json!({"kind": "bodies", "value": ["b#2"]});
        assert_eq!(super::left_bodies(&emptied, &[2]), emptied);
    }

    #[test]
    fn a_piece_the_step_leaves_alone_is_no_target() {
        let run = |pieces: serde_json::Value, unchanged: &[&str]| {
            let selection = json!({"kind": "bodies", "value": ["a", "b", "c"], "pieces": pieces});
            super::changed_pieces(&selection, |id| unchanged.contains(&id))["value"].clone()
        };
        assert_eq!(run(json!(["a", "b"]), &["b"]), json!(["a", "c"]));
        // A body picked for itself stays, changed or not.
        assert_eq!(run(json!(["a", "b"]), &["c"]), json!(["a", "b", "c"]));
        assert_eq!(
            run(json!(["a", "b", "c"]), &["a", "b", "c"]),
            json!(["a", "b", "c"])
        );
    }

    #[test]
    fn a_profile_the_record_contradicts_is_read_from_the_recorded_body() {
        use crate::history::recovered_profile::tests::chamfered;
        let body = |boss: bool, state: u64| {
            let mut body = chamfered(boss.then_some([2.0, 2.0]), 3);
            body["id"] = json!(format!("nest-{state}-2"));
            body["state"] = json!({"identifier": state});
            body["topology"]["body"]["id"] = json!(format!("h#s{state}-2"));
            body
        };
        let (mut before, mut after) = (body(true, 1), body(false, 2));
        before["produced_by"] = json!("base");
        before["consumed_by"] = json!("cut");
        after["produced_by"] = json!("cut");
        let model = json!({"history_bodies": [before, after], "features": [
            {"id": "base", "ordinal": 0, "source_properties": {"affected_bodies": "2",
                "body_centers": "2:0,0,0", "body_centers_exact": "2"}},
            {"id": "cut", "name": "Cut", "ordinal": 1, "source_properties": {"affected_bodies": "2",
                "body_centers": "2:0,0,-1", "body_centers_exact": "2"},
             "definition": {"kind": "operation", "value": {"kind": "extrude", "value": {
                "op": "cut", "solid": true, "direction": {"kind": "profile_normal"},
                "extent": {"kind": "one_sided", "side": {"termination": {"kind": "blind", "length": 2.0}}},
                "start": {"kind": "profile_plane"},
                "profile": {"kind": "planar", "value": {"kind": "historical_faces",
                    "value": {"faces": ["elsewhere"], "state": "s"}}}}}}},
        ]});
        let run = |known: bool| {
            let mut ctx = super::Context::testing(&model);
            ctx.builds = true;
            let mut history = super::History::default();
            let mapped = super::map(
                &model["features"][1],
                &mut ctx,
                &mut super::Report::default(),
                &mut history,
                &[],
                false,
                &mut Contradicted(known),
            );
            (mapped, ctx.extra)
        };
        // The face this step states cannot be written, so it is read from the recorded body,
        // whether or not an earlier replay contradicted it.
        for known in [false, true] {
            let (mapped, extra) = run(known);
            assert!(matches!(mapped, Some(Ok(super::Mapped::Feature(_)))));
            assert!(extra[0]["name"]
                .as_str()
                .unwrap()
                .starts_with("Recovered Sketch"));
        }
    }

    /// SolidCraft refuses the face drawn from its edges; `0` says whether it builds the step on
    /// the face itself.
    struct Undrawable(bool);
    impl super::Host for Undrawable {
        fn fit(
            &mut self,
            prefix: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            let step = prefix.features.last().unwrap();
            let sketch = prefix.features.iter().find(|f| f["id"] == step["sketch"]);
            let on_face = step["profiles"]["type"] == "linked_faces";
            let drawn = sketch
                .and_then(|sketch| sketch["name"].as_str())
                .is_some_and(|name| name.starts_with("Face Sketch"));
            if on_face && !self.0 || drawn && !on_face {
                let name = step["name"].as_str().unwrap();
                return Fit::Differs(format!("feature \"{name}\" failed: no such profile"));
            }
            Fit::Matches(super::Measure {
                against: dutchman_core::InferredAgainst::StoredBodies,
                deviation: None,
            })
        }
        fn bodies(
            &mut self,
            _: &super::History,
            stored: &[crate::verify::StoredBody],
        ) -> Option<Vec<(String, crate::verify::Placed)>> {
            let placed = stored.iter().map(|body| crate::verify::Placed {
                lengths: None,
                center: Some(body.center),
                size: Some(1.0),
                volume: body.volume,
                faces: None,
                kernel_faces: None,
            });
            Some(placed.map(|body| ("Part".to_owned(), body)).collect())
        }
    }

    #[test]
    fn a_face_that_cannot_be_drawn_is_linked_to_its_body() {
        use crate::history::recovered_profile::tests::chamfered;
        let body = |boss: bool, state: u64| {
            let mut body = chamfered(boss.then_some([2.0, 2.0]), 3);
            body["id"] = json!(format!("nest-{state}-2"));
            body["state"] = json!({"identifier": state});
            body["topology"]["body"]["id"] = json!(format!("h#s{state}-2"));
            body
        };
        let (mut before, mut after) = (body(true, 1), body(false, 2));
        before["produced_by"] = json!("base");
        before["consumed_by"] = json!("cut");
        after["produced_by"] = json!("cut");
        let at = |x: f64, y: f64| json!({"x": x, "y": y, "z": 0.0});
        let corners = [[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]];
        let edges: Vec<serde_json::Value> = (0..4)
            .map(|k| {
                let ([ax, ay], [bx, by]) = (corners[k], corners[(k + 1) % 4]);
                json!({"edge": format!("e{k}"), "faces": ["f"], "start": at(ax, ay),
                    "end": at(bx, by), "interior": at((ax + bx) / 2.0, (ay + by) / 2.0),
                    "tangent": at((bx - ax) / 4.0, (by - ay) / 4.0)})
            })
            .collect();
        let model = json!({"history_bodies": [before, after],
            "feature_input_topologies": [{"id": "s", "input_of": "cut", "faces": ["f"],
                "edge_geometry": edges}],
            "features": [
            {"id": "base", "ordinal": 0, "source_properties": {"affected_bodies": "2",
                "body_centers": "2:0,0,0", "body_centers_exact": "2"}},
            {"id": "cut", "name": "Cut", "ordinal": 1, "source_properties": {"affected_bodies": "2",
                "body_centers": "2:0,0,-1", "body_centers_exact": "2"},
             "definition": {"kind": "operation", "value": {"kind": "extrude", "value": {
                "op": "cut", "solid": true, "direction": {"kind": "profile_normal"},
                "extent": {"kind": "one_sided", "side": {"termination": {"kind": "blind", "length": 2.0}}},
                "start": {"kind": "profile_plane"},
                "profile": {"kind": "planar", "value": {"kind": "historical_faces",
                    "value": {"faces": ["f"], "state": "s"}}}}}}},
        ]});
        for builds in [true, false] {
            let mut ctx = super::Context::testing(&model);
            ctx.builds = true;
            let mapped = super::map(
                &model["features"][1],
                &mut ctx,
                &mut super::Report::default(),
                &mut super::History::default(),
                &[],
                false,
                &mut Undrawable(builds),
            );
            let Some(Ok(super::Mapped::Feature(mapped))) = mapped else {
                panic!("not mapped");
            };
            let sketch = ctx.extra.iter().find(|f| f["id"] == mapped["sketch"]);
            let sketch = sketch.unwrap();
            if builds {
                assert_eq!(
                    mapped["profiles"],
                    json!({"type": "linked_faces", "links": ["j1"]}),
                    "{mapped}"
                );
                let link = &sketch["sketch"]["links"][0];
                assert_eq!(link["source"]["body"], "Part");
                assert_eq!(sketch["sketch"]["curves"], json!([]));
            } else {
                let name = sketch["name"].as_str().unwrap();
                assert!(name.starts_with("Recovered Sketch"), "{name}");
            }
        }
    }

    #[test]
    fn a_native_pick_of_lost_curves_is_read_from_the_body_after_it() {
        use crate::history::recovered_profile::tests::chamfered;
        let body = |boss: bool, state: u64| {
            let mut body = chamfered(boss.then_some([2.0, 2.0]), 3);
            body["id"] = json!(format!("nest-{state}-2"));
            body["state"] = json!({"identifier": state});
            body["topology"]["body"]["id"] = json!(format!("h#s{state}-2"));
            body
        };
        let run = |after: bool, mark: &str| {
            let (mut had, mut has) = (body(true, 1), body(false, 2));
            had["produced_by"] = json!("base");
            had["consumed_by"] = json!("cut");
            has["produced_by"] = json!("cut");
            let bodies = if after { vec![had, has] } else { vec![had] };
            let mut model = json!({"history_bodies": bodies, "features": [
                {"id": "base", "ordinal": 0, "source_properties": {"affected_bodies": "2",
                    "body_centers": "2:0,0,0", "body_centers_exact": "2"}},
                {"id": "cut", "name": "Cut", "ordinal": 1, "source_properties": {
                    "affected_bodies": "2",
                    "body_centers": "2:0,0,-1", "body_centers_exact": "2"},
                 "definition": {"kind": "operation", "value": {"kind": "extrude", "value": {
                    "op": "cut", "solid": true, "direction": {"kind": "profile_normal"},
                    "extent": {"kind": "one_sided",
                        "side": {"termination": {"kind": "blind", "length": 2.0}}},
                    "start": {"kind": "profile_plane"},
                    "profile": {"kind": "planar", "value": {"kind": "native", "value": "7"}}}}}},
            ]});
            let marks = model["features"][1]["source_properties"].as_object_mut();
            marks.unwrap().insert(mark.to_owned(), json!("true"));
            let mut ctx = super::Context::testing(&model);
            ctx.builds = true;
            let mapped = super::map(
                &model["features"][1],
                &mut ctx,
                &mut super::Report::default(),
                &mut super::History::default(),
                &[],
                false,
                &mut Contradicted(false),
            );
            (matches!(mapped, Some(Ok(_))), ctx.extra)
        };
        let rounded = dutchman_core::design_history::PROFILE_OVER_ROUNDING;
        for mark in ["profile_from_bodies", rounded] {
            let (mapped, extra) = run(true, mark);
            assert!(mapped, "{mark}");
            assert!(extra[0]["name"]
                .as_str()
                .unwrap()
                .starts_with("Recovered Sketch"));
        }
        // Without a body stored after the step there is nothing to read the profile from.
        let (mapped, extra) = run(false, "profile_from_bodies");
        assert!(!mapped && extra.is_empty());
    }

    #[test]
    fn oversized_region_sets_are_refused_before_enumeration() {
        assert_eq!(choices(MAX_CANDIDATES, 1).unwrap().len(), MAX_CANDIDATES);
        assert!(choices(MAX_CANDIDATES + 1, 1).is_err());
        assert_eq!(choices(7, 2).unwrap().len(), 21);
        assert!(choices(8, 2).is_err());
        assert!(choices(usize::MAX, 1).is_err());
        assert!(choices(usize::MAX, 2).is_err());
    }

    /// SolidCraft moves the points of a solved sketch by `shift`, and only an outline with a corner
    /// exactly at `corner` rebuilds the body. Counts the questions.
    struct Solver {
        shift: Option<[f64; 2]>,
        corner: [f64; 2],
        asked: usize,
    }
    impl super::Host for Solver {
        fn fit(
            &mut self,
            prefix: &super::History,
            _: Option<&[crate::verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            let sketch = prefix
                .features
                .iter()
                .rev()
                .find(|row| row["type"] == "sketch")
                .unwrap();
            let read = |value: &serde_json::Value| {
                serde_json::from_value::<[f64; 3]>(value.clone()).unwrap()
            };
            let [origin, x, y] =
                ["origin", "x_dir", "y_dir"].map(|key| read(&sketch["plane"]["plane"][key]));
            let at = |i: usize, p: &serde_json::Value| {
                origin[i]
                    + x[i] * p["pos"][0].as_f64().unwrap()
                    + y[i] * p["pos"][1].as_f64().unwrap()
            };
            let there =
                |p: &serde_json::Value| (0..2).all(|i| (at(i, p) - self.corner[i]).abs() < 1e-12);
            if sketch["sketch"]["points"]
                .as_array()
                .unwrap()
                .iter()
                .any(there)
            {
                Fit::Matches(Measure {
                    against: dutchman_core::InferredAgainst::StoredBodies,
                    deviation: None,
                })
            } else {
                Fit::Differs("Face Near missing Seam".to_owned())
            }
        }
        fn solved(&mut self, prefix: &super::History, sketch: u64) -> Option<serde_json::Value> {
            self.asked += 1;
            let [u, v] = self.shift?;
            let row = prefix.features.last().unwrap();
            assert_eq!(row["id"], json!(sketch));
            let points: Vec<serde_json::Value> = row["sketch"]["points"].as_array().unwrap().iter().map(|p| json!({"id": p["id"],
                "world": [p["pos"][0].as_f64().unwrap() + u, p["pos"][1].as_f64().unwrap() + v, 0.0]})).collect();
            let curves: Vec<serde_json::Value> = row["sketch"]["curves"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| json!({"id": c["id"], "radius": c["r"]}))
                .collect();
            Some(json!({"status": "solved", "points": points, "curves": curves}))
        }
    }

    #[test]
    fn a_recovered_profile_meets_the_seam_where_the_solver_leaves_it() {
        use crate::history::recovered_profile::tests::chamfered;
        let body = |boss: bool, state: i64| {
            let mut body = chamfered(boss.then_some([2.0, 2.0]), 3);
            body["id"] = json!(format!("nest-{state}-2"));
            body["state"] = json!({"identifier": state});
            body["topology"]["body"]["id"] = json!(format!("h#s{state}-2"));
            body
        };
        let (mut before, mut after) = (body(true, 1), body(false, 2));
        before["produced_by"] = json!("base");
        before["consumed_by"] = json!("cut");
        after["produced_by"] = json!("cut");
        let sketch = |id: &str| {
            json!({"id": id, "placement": {"kind": "resolved", "frame": {
            "origin": {"x": 0.0, "y": 0.0, "z": 0.0}, "normal": {"x": 0.0, "y": 0.0, "z": 1.0},
            "u_axis": {"x": 1.0, "y": 0.0, "z": 0.0}}}})
        };
        // The profile has corners at x = 4 and 8, y = 2 and 5; the wall of the circle has its seam
        // at (8, 2).
        let model = json!({"history_bodies": [before, after], "sketches": [sketch("drawn")],
            "sketch_entities": [{"id": "c", "sketch": "drawn", "construction": false, "geometry":
                {"kind": "circle", "center": {"u": 7.0, "v": 2.0}, "radius": 1.0}}],
            "features": [
            {"id": "base", "source_properties": {"affected_bodies": "2",
                "body_centers": "2:0,0,0", "body_centers_exact": "2"}},
            {"id": "cut", "name": "Cut", "source_properties": {"affected_bodies": "2",
                "body_centers": "2:0,0,-1", "body_centers_exact": "2"},
             "definition": {"kind": "operation", "value": {"kind": "extrude", "value": {
                "op": "cut", "solid": true, "direction": {"kind": "profile_normal"},
                "extent": {"kind": "one_sided", "side": {"termination": {"kind": "blind", "length": 2.0}}},
                "start": {"kind": "profile_plane"},
                "profile": {"kind": "planar", "value": {"kind": "native", "value": "gone"}}}}}},
        ]});
        let run = |constrained: bool, shift: Option<[f64; 2]>, corner: [f64; 2]| {
            let mut ctx = super::Context::testing(&model);
            ctx.builds = true;
            let mut history = super::History::default();
            let binding = json!({"sketch": {"kind": "planar", "sketch": "drawn"}});
            let mut row = crate::history::sketch::map(
                &json!({"id": "s", "name": "s"}),
                &binding,
                &mut ctx,
                &mut super::Report::default(),
            )
            .unwrap();
            if constrained {
                row["sketch"]["constraints"] =
                    json!([{"id": "k1", "type": "diameter", "c": 0, "value": 2.0}]);
            }
            history.features.push(row);
            let mut host = Solver {
                shift,
                corner,
                asked: 0,
            };
            let mapped = super::map(
                &model["features"][1],
                &mut ctx,
                &mut super::Report::default(),
                &mut history,
                &[],
                false,
                &mut host,
            );
            (matches!(mapped, Some(Ok(_))), host.asked)
        };
        let shift = [3e-7, -2e-7];
        assert_eq!(run(true, Some(shift), [8.0 + 3e-7, 2.0 - 2e-7]), (true, 1));
        // As recorded: no constraint to solve, no answer, or a curve that lies elsewhere.
        assert_eq!(run(false, Some(shift), [8.0, 2.0]), (true, 0));
        assert_eq!(run(true, None, [8.0, 2.0]), (true, 1));
        assert_eq!(run(true, Some([1e-3, 0.0]), [8.0, 2.0]), (true, 1));
    }
}
