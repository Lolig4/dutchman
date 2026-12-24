//! SolidCraft adapter for Dutchman: writes the neutral model as a `.sc` design.
//!
//! When every feature of the model's history maps onto SolidCraft features, the design is
//! that history, followed by the original geometry as a suppressed import; the history is
//! checked against the original in SolidCraft's own CLI when one is available. A blocked or
//! differing history keeps its editable prefix hidden beside the visible original. Without
//! a body-building prefix, the design is what SolidCraft saves when it imports a
//! STEP file: a design container holding one component, one occurrence of it, and a
//! non-parametric `import` feature whose geometry is STEP text (cadmpeg's restatement of the
//! model). The adapter writes the container itself rather than linking SolidCraft's crates,
//! so it carries none of SolidCraft's kernel or renderer.

mod assembly;
mod canvas;
// Advisory comparisons include native CLI snapshots; conversion checks use the evaluator.
#[cfg(not(target_family = "wasm"))]
pub mod compare;
mod container;
mod document;
pub mod drawing;
mod evaluator;
mod linked;
mod mesh;
mod missing;
mod opening;
mod openscad;
mod output_links;
mod work;
mod written_verification;
#[cfg(not(target_family = "wasm"))]
pub use evaluator::CliEvaluator;
pub use evaluator::SolidCraftEvaluator;
mod fillet_merge;
mod historical_profiles;
mod history;
mod placements;
mod repeats;
mod replay;
mod step;
mod tolerances;
pub use tolerances::report as verification_tolerances;
#[cfg(test)]
mod testing;
mod thumbnail;
mod verdicts;
mod verify;
pub use verdicts::{FeatureVerdict, PartVerdicts, Verdict};

use std::sync::OnceLock;
use std::time::Duration;

use dutchman_core::{
    Check, Error, FeatureOutcome, FeatureStatus, Mode, Model, Outcome, Report, Severity, Stage,
    Writer,
};
use serde_json::{json, Value};

pub use verify::{
    cached_solidcraft_version, chosen_cli, discover, find_cli, flatpak_app_of, search_report,
    solidcraft_minor, solidcraft_status, solidcraft_version, target_loses_history,
    target_version_notice, usable_cli, version_timed_out, Discovery, NoCli, Place,
    SolidCraftVersion, Verification, VersionGate, CLI_ENV, DEFAULT_SOLIDCRAFT, DEFAULT_TIMEOUT,
    NEWEST_SOLIDCRAFT, OLDEST_SOLIDCRAFT, VOLUME_TOLERANCE, WINDOW_OLDEST,
};

#[cfg(not(target_family = "wasm"))]
pub use verify::{hide_console, watch_check_memory};

use document::Live;
pub use replay::replay_script;

/// Debug-only fixture hook; release builds never read this variable.
#[cfg(all(debug_assertions, not(target_family = "wasm")))]
fn slow_part(name: &str) {
    if std::env::var("DUTCHMAN_TEST_SLOW_PART").ok().as_deref() == Some(name) {
        if let Some(release) = std::env::var_os("DUTCHMAN_TEST_SLOW_PART_RELEASE") {
            // Let integration tests keep the step alive until they observe a heartbeat.
            // Bound the wait even if the test process exits before releasing it.
            let started = dutchman_core::time::Instant::now();
            while !std::path::Path::new(&release).exists()
                && started.elapsed() < Duration::from_secs(60)
            {
                std::thread::sleep(Duration::from_millis(10));
            }
        } else {
            std::thread::sleep(Duration::from_secs(6));
        }
    }
}

/// The SolidCraft design format this adapter writes: the first in which an Import may name a
/// non-STEP source file whose geometry it keeps as restated STEP text. Every newer
/// SolidCraft upgrades it on open. Keep this fixed for every target, including 0.28:
/// its format 45 adds nested Browser groups, point cloud properties/filters and print
/// faces, which this writer does not use. Likewise, 0.50 saves format 69 (drawing format 8),
/// which this writer does not emit. Format 23 also keeps older targets readable.
pub const FORMAT: &str = "solidcraft/23";

/// The report subject of the lines that say what became of the history.
const HISTORY: &str = "history";

/// The report subject of what SolidCraft shows of the written geometry.
const GEOMETRY: &str = "geometry";

/// What the report says turned history off, unless a front end names its own choice.
const IMPORT_ONLY_REASON: &str = "--import-only";

/// Legacy construction-repair allowance. Saved-archive verification now uses
/// `timeout` or the explicit `opening_timeout`, independently of construction work.
pub const OPENING_CHECK_FLOOR: Duration = Duration::from_secs(15 * 60);

/// Writes `.sc` designs.
#[derive(Clone, Debug)]
pub struct SolidCraftWriter {
    evaluator: Option<std::sync::Arc<dyn SolidCraftEvaluator>>,
    construction: bool,
    construction_failure: std::sync::Arc<OnceLock<String>>,
    threads: usize,
    #[cfg(test)]
    reuse_evaluations: bool,
    #[cfg(test)]
    prepare_hook: Option<fn(&Model)>,
    #[cfg(test)]
    prepare_available: Option<u64>,
    plan_deadline: Option<dutchman_core::time::Instant>,
    import_only: bool,
    import_only_reason: String,
    sketches: bool,
    joints: bool,
    target_version: Option<SolidCraftVersion>,
    detected_version: OnceLock<SolidCraftVersion>,
    verification: Verification,
    replay: Verification,
    timeout: Duration,
    opening_timeout: Option<Duration>,
    hide_unverified: bool,
    orientation: dutchman_core::Orientation,
    /// Whether the caller rotates the written design itself and says so in the report.
    caller_orients: bool,
    /// The orientation fixed for the design being written, once its report has been read.
    stands_up: Option<bool>,
    memory_budget: Option<u64>,
    memory_skip: std::sync::Arc<OnceLock<(u64, u64)>>,
}

impl Default for SolidCraftWriter {
    fn default() -> Self {
        SolidCraftWriter {
            evaluator: None,
            construction: false,
            construction_failure: std::sync::Arc::new(OnceLock::new()),
            threads: 0,
            #[cfg(test)]
            reuse_evaluations: true,
            #[cfg(test)]
            prepare_hook: None,
            #[cfg(test)]
            prepare_available: None,
            plan_deadline: None,
            import_only: false,
            import_only_reason: IMPORT_ONLY_REASON.to_owned(),
            sketches: true,
            joints: true,
            target_version: None,
            detected_version: OnceLock::new(),
            verification: Verification::Auto,
            replay: Verification::Auto,
            timeout: DEFAULT_TIMEOUT,
            opening_timeout: None,
            hide_unverified: false,
            orientation: dutchman_core::Orientation::Auto,
            caller_orients: false,
            stands_up: None,
            memory_budget: None,
            memory_skip: std::sync::Arc::new(OnceLock::new()),
        }
    }
}

impl SolidCraftWriter {
    /// A writer that writes history when it can, checked with the SolidCraft CLI it finds.
    pub fn new() -> Self {
        SolidCraftWriter::default()
    }

    /// Supply the host evaluator for all proofs and final checks. The existing
    /// verification and replay switches still apply.
    /// Set target_version explicitly to the host's SolidCraft release.
    pub fn evaluator(mut self, evaluator: std::sync::Arc<dyn SolidCraftEvaluator>) -> Self {
        self.evaluator = Some(evaluator);
        self.detected_version = OnceLock::new();
        self
    }

    fn selected_evaluator(
        &self,
        verification: &Verification,
    ) -> Result<std::sync::Arc<dyn SolidCraftEvaluator>, NoCli> {
        if !matches!(verification, Verification::Off) {
            if let Some(evaluator) = &self.evaluator {
                return Ok(self.guard_evaluator(evaluator.clone()));
            }
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let path = if self.construction {
                verify::construction(|| verify::usable_cli(verification))?
            } else {
                verify::usable_cli(verification)?
            };
            if let Some(found) = verify::solidcraft_version(verification) {
                if let Some(notice) = verify::target_version_notice(self.resolved_version(), &found)
                {
                    eprintln!("{notice}");
                }
            }
            Ok(self.guard_evaluator(std::sync::Arc::new(CliEvaluator::new(path))))
        }
        #[cfg(target_family = "wasm")]
        {
            Err(NoCli::NotFound(
                if matches!(verification, Verification::Off) {
                    "verification turned off"
                } else {
                    "no SolidCraft evaluator supplied"
                }
                .to_owned(),
            ))
        }
    }

    fn guard_evaluator(
        &self,
        host: std::sync::Arc<dyn SolidCraftEvaluator>,
    ) -> std::sync::Arc<dyn SolidCraftEvaluator> {
        if self.construction {
            std::sync::Arc::new(evaluator::Proof {
                evaluator: host,
                failed: self.construction_failure.clone(),
            })
        } else {
            host
        }
    }

    /// Share only plain evaluation answers between checks of this written design.
    /// The selected host (and therefore binary, version and evaluation options) is fixed
    /// for this scope. Replay scripts and other proofs keep their own evaluator.
    fn final_evaluator(&self) -> Option<std::sync::Arc<dyn SolidCraftEvaluator>> {
        let evaluator = self.selected_evaluator(&self.verification).ok()?;
        #[cfg(test)]
        if !self.reuse_evaluations {
            return Some(evaluator);
        }
        Some(std::sync::Arc::new(evaluator::Reusing::new(evaluator)))
    }

    /// A design of sketches alone has no source bodies to compare with. Replaying it shows
    /// whether SolidCraft rebuilds every sketch: it must run without a feature error and,
    /// like its source, build no body.
    fn check_sketches(
        &self,
        design: &[u8],
        evaluator: Option<&std::sync::Arc<dyn SolidCraftEvaluator>>,
    ) -> Check {
        const NO_BODIES: &str = "the design contains sketches and no source bodies to compare";
        let cli = match evaluator
            .cloned()
            .map(Ok)
            .unwrap_or_else(|| self.selected_evaluator(&self.verification))
        {
            Ok(cli) => cli,
            Err(why) => return Check::NotApplicable(format!("{NO_BODIES}; not replayed: {why}")),
        };
        if let Some(why) = self.memory_refusal() {
            return Check::NotApplicable(format!("{NO_BODIES}; not replayed: {why}"));
        }
        match verify::replay(cli.as_ref(), self.timeout, design) {
            (verify::Outcome::Matches, Some(bodies)) if bodies.is_empty() => Check::Verified,
            (verify::Outcome::Matches, _) => Check::Differs(
                "SolidCraft built a body from a design whose source has only sketches".to_owned(),
            ),
            (verify::Outcome::Differs(why), _) => {
                Check::Differs(format!("SolidCraft cannot replay the sketches: {why}"))
            }
            (verify::Outcome::Unverified(why), _) => Check::Unverified(why),
        }
    }

    /// Maximum simultaneous assembly part preparations (0: automatic, 1: serial).
    /// Available memory and the number of parts may reduce this limit.
    pub fn threads(mut self, threads: usize) -> Self {
        self.threads = threads;
        self
    }

    fn preparation_memory(&self) -> Option<u64> {
        #[cfg(test)]
        if let Some(available) = self.prepare_available {
            return Some(available);
        }
        dutchman_core::available_memory()
    }

    /// Target this SolidCraft release, or detect the installed CLI's version when absent.
    /// Without a known CLI version, use the newest release known at build time.
    pub fn target_version(mut self, version: Option<SolidCraftVersion>) -> Self {
        self.target_version = version;
        self
    }

    /// The release the written features must open in.
    pub fn resolved_version(&self) -> SolidCraftVersion {
        self.target_version.unwrap_or_else(|| {
            *self.detected_version.get_or_init(|| {
                if self.evaluator.is_some() {
                    SolidCraftVersion::default()
                } else {
                    if self.construction {
                        verify::construction(|| SolidCraftVersion::detected(&self.verification))
                    } else {
                        SolidCraftVersion::detected(&self.verification)
                    }
                }
            })
        })
    }

    /// Always write the geometry as one import, never the history.
    pub fn import_only(mut self, import_only: bool) -> Self {
        self.import_only = import_only;
        self
    }

    /// How the report names the choice that turned history off, in the words of the front
    /// end that offers it: `--import-only` (the command line's flag) by default.
    pub fn import_only_reason(mut self, reason: impl Into<String>) -> Self {
        self.import_only_reason = reason.into();
        self
    }

    /// Keep reference sketches, including those beside imported geometry.
    pub fn sketches(mut self, enabled: bool) -> Self {
        self.sketches = enabled;
        self
    }

    /// Keep assembly joints and their solved placements.
    pub fn joints(mut self, enabled: bool) -> Self {
        self.joints = enabled;
        self
    }

    /// How a written history is checked, and which SolidCraft CLI finds the input edges of
    /// its blends and body-edge sweep paths (see [`SolidCraftWriter::replay`]).
    pub fn verification(mut self, verification: Verification) -> Self {
        self.replay = verification.clone();
        self.verification = verification;
        self.detected_version = OnceLock::new();
        self
    }

    /// Which SolidCraft CLI replays the history to prove blend and body-edge sweep-path input edges,
    /// after [`SolidCraftWriter::verification`] has set it too. Without one
    /// ([`Verification::Off`], or none found) those selections are refused, saying why.
    pub fn replay(mut self, replay: Verification) -> Self {
        self.replay = replay;
        self
    }

    /// Whether a history that could not be checked against the original is kept hidden:
    /// the original geometry stays the visible model and the mapped history goes into a
    /// hidden "Editable history (unverified)" part, as a history that fails the check is
    /// kept. For a writer with no SolidCraft CLI at all, such as one running in a sandbox.
    pub fn hide_unverified_history(mut self, hide: bool) -> Self {
        self.hide_unverified = hide;
        self
    }

    /// Whether to orient Y-up models (such as Fusion 360 designs) to SolidCraft's Z-up
    /// coordinate system: `Some(true)` always, `Some(false)` never, `None` (the default) when
    /// the source states that the design is Y-up.
    pub fn stand_up(self, stand_up: Option<bool>) -> Self {
        self.orientation(match stand_up {
            Some(true) => dutchman_core::Orientation::StandUp,
            Some(false) => dutchman_core::Orientation::KeepAxes,
            None => dutchman_core::Orientation::Auto,
        })
    }

    /// The orientation to give the design, as a person chose it.
    pub fn orientation(mut self, orientation: dutchman_core::Orientation) -> Self {
        self.orientation = orientation;
        self.stands_up = None;
        self
    }

    /// Leaves the rotation to the caller, who turns the written design and records it in the
    /// report: the writer then neither rotates nor reports an orientation.
    pub fn caller_orients(mut self) -> Self {
        self.caller_orients = true;
        self
    }

    /// Whether the design being written is stood up. Before a report has said what the
    /// source states, only an explicit choice counts.
    pub(crate) fn should_stand_up(&self) -> bool {
        self.stands_up
            .unwrap_or(self.orientation == dutchman_core::Orientation::StandUp)
    }

    /// This writer with the orientation fixed from what `report` says the source states, and
    /// the report's note of what was done.
    fn oriented(&self, report: &mut Report) -> Self {
        if self.caller_orients {
            let mut writer = self.clone();
            writer.stands_up = Some(false);
            return writer;
        }
        let found = report
            .up_axis()
            .map(|up| up.found.clone())
            .unwrap_or_default();
        let stands_up = self.orientation.stands_up(&found);
        report.record_orientation(self.orientation, stands_up);
        if report
            .up_axis()
            .is_some_and(dutchman_core::UpAxisReport::worth_stating)
        {
            report.push_at(
                Stage::Write,
                Severity::Info,
                "orientation",
                self.orientation.sentence(&found),
            );
        }
        let mut writer = self.clone();
        writer.stands_up = Some(stands_up);
        writer
    }

    /// Additional memory estimated after reading the design. Recheck current free memory
    /// immediately before every geometry replay; a skipped check stays skipped for this design.
    pub fn history_check_memory(mut self, needed: u64, available: Option<u64>) -> Self {
        self.memory_budget = Some(needed);
        self.memory_skip = std::sync::Arc::new(OnceLock::new());
        if let Some(available) = available.filter(|free| needed > *free) {
            let _ = self.memory_skip.set((needed, available));
        }
        self
    }

    /// Bytes needed and free when replay was skipped for memory.
    pub fn history_check_skipped(&self) -> Option<(u64, u64)> {
        self.memory_skip.get().copied()
    }

    fn memory_refusal(&self) -> Option<String> {
        if self.construction {
            return None;
        }
        let needed = self.memory_budget?;
        if self.memory_skip.get().is_none() {
            let available = dutchman_core::available_memory()?;
            if needed <= available {
                return None;
            }
            let _ = self.memory_skip.set((needed, available));
        }
        self.memory_skip.get().map(|(needed, available)| {
            let why = format!(
                "History check skipped: needs about {:.1} GB, {:.1} GB free",
                *needed as f64 / 1_000_000_000.0,
                *available as f64 / 1_000_000_000.0,
            );
            why
        })
    }

    fn keep_unverified_hidden(&self) -> bool {
        self.hide_unverified || self.memory_skip.get().is_some()
    }

    /// The bodies of `history` after each of its features, as far as SolidCraft replays it.
    fn steps(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
    ) -> history::as_written::Steps {
        let mut steps = history::as_written::Steps::new();
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return steps;
        };
        let ids: Vec<(usize, u64)> = history
            .features
            .iter()
            .enumerate()
            .filter(|(_, feature)| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            .filter_map(|(at, feature)| Some((at, feature.get("id")?.as_u64()?)))
            .collect();
        let design = |history: &history::History| {
            self.history_design(model, history, step, Live::History, false)
        };
        if cli.supports_measured_rollbacks() {
            let ids: Vec<u64> = ids.iter().map(|(_, id)| *id).collect();
            return design(history).map_or(steps, |design| {
                verify::checkpoints::named(cli.as_ref(), self.timeout, &design, &ids)
            });
        }
        for (at, id) in ids {
            if self.memory_refusal().is_some() {
                break;
            }
            let mut prefix = history.clone();
            prefix.features.truncate(at + 1);
            let Ok(design) = design(&prefix) else { break };
            match verify::replay_named(cli.as_ref(), self.timeout, &design) {
                (verify::Outcome::Matches, Some(placed), Some(names)) => {
                    steps.insert(id, names.into_iter().zip(placed).collect());
                }
                _ => break,
            }
        }
        steps
    }

    /// Whether a partial history is written as its features, a Remove of the bodies they
    /// make, and the Import of the rest: when SolidCraft has the Remove feature and a replay
    /// of the features gave the bodies' names.
    fn writes_rest_visibly(&self, history: &history::History) -> bool {
        history.replayed_bodies.is_some()
            && VersionGate::RemoveBody.supported(self.resolved_version())
    }

    fn keep_unverified_history_hidden(&self, history: &history::History) -> bool {
        self.keep_unverified_hidden() || history.topological_replay_required
    }

    /// The time available for report-only verification of the completed archive.
    /// Reaching it keeps the built file and reports incomplete verification.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Override the saved-archive verification budget (otherwise `timeout`).
    /// This limits checking only; it never changes the construction work allowance.
    pub fn opening_timeout(mut self, timeout: Duration) -> Self {
        self.opening_timeout = Some(timeout);
        self
    }

    fn opening_budget(&self) -> Duration {
        self.opening_timeout
            .unwrap_or_else(|| self.timeout.max(OPENING_CHECK_FLOOR))
    }

    /// Whether `model` can be written at all: `Err` with the reason a conversion would fail
    /// with, when it has no geometry SolidCraft can import (for an assembly, when none of its
    /// parts has). Plans the STEP restatement without writing anything.
    pub fn convertible(&self, model: &Model) -> Result<(), String> {
        let recovered = step::recover_voids(model, &mut Report::default());
        let model = recovered.as_ref().unwrap_or(model);
        if model.openscad.is_some() {
            return Ok(());
        }
        if let Some(flat) = flattened_assembly(model) {
            return self.convertible(&flat);
        }
        match &model.assembly {
            Some(assembly)
                if any_part(assembly)
                    || assembly.placements.is_empty()
                    || geometry_free_assembly(model) =>
            {
                Ok(())
            }
            Some(_) => {
                Err("none of the assembly's parts has geometry SolidCraft can import".to_owned())
            }
            None if parameters_only(model)
                || (sketches_only(model) && !self.import_only && self.sketches) =>
            {
                Ok(())
            }
            None => step::restatable(model).map_err(|err| match err {
                Error::Encode(reason) | Error::NoGeometry(reason) | Error::Restate(reason) => {
                    reason
                }
                other => other.to_string(),
            }),
        }
    }

    /// Cooperatively stop planning at the deadline; an expired plan supplies no forecast.
    pub fn plan_until(
        &self,
        model: &Model,
        report: &mut Report,
        deadline: dutchman_core::time::Instant,
    ) -> Option<Outcome> {
        let mut bounded = self.clone();
        bounded.plan_deadline = Some(deadline);
        let outcome = bounded.plan(model, report);
        (dutchman_core::time::Instant::now() < deadline).then_some(outcome)
    }

    /// Maps history without writing output or replaying geometry.
    pub fn plan(&self, model: &Model, report: &mut Report) -> Outcome {
        let recovered = step::recover_voids(model, report);
        let model = recovered.as_ref().unwrap_or(model);
        if self.import_only {
            report.mark_history_not_asked();
        }
        if self
            .plan_deadline
            .is_some_and(|deadline| dutchman_core::time::Instant::now() >= deadline)
        {
            return empty_outcome();
        }
        if model.openscad.is_some() {
            // The script's features are mapped when it is written.
            return Outcome {
                mode: Mode::History,
                check: Check::NotApplicable(
                    "an OpenSCAD script has no source geometry to plan against".to_owned(),
                ),
                features: Vec::new(),
            };
        }
        document::report_scoped_attributes(model, report);
        if let Some(flat) = flattened_assembly(model) {
            report.push(Severity::Degraded, GEOMETRY, FLATTENED_ASSEMBLY);
            return self.plan(&flat, report);
        }
        if empty_assembly(model) {
            return empty_outcome();
        }
        if let Some(assembly) = &model.assembly {
            return assembly::plan(self, model, assembly, report);
        }
        if parameters_only(model) {
            return parameters_outcome(model);
        }
        if self.import_only {
            return Outcome {
                mode: Mode::Import,
                check: Check::NotApplicable(self.import_only_reason.clone()),
                features: Vec::new(),
            };
        }
        let mut history_report = Report::default();
        let mut mapping = if sketches_only(model) && self.sketches {
            history::map_with_sketches(model, &mut history_report, self.resolved_version(), true)
        } else {
            history::map_until(
                model,
                &mut history_report,
                self.resolved_version(),
                self.sketches,
                report.losses(),
                self.plan_deadline,
            )
        };
        self.plan_blends(&mut mapping);
        output_links::not_written(&mut mapping.features);
        let undecoded = no_decoded_history(&mapping.features);
        match mapping.result {
            Ok(ref history) if history.stop.is_some() => {
                report.append(history_report);
                report.push(Severity::Degraded, HISTORY, partial_summary(history));
                Outcome {
                    mode: Mode::PartialHistory,
                    check: Check::Partial(format!(
                        "{}; prefix unverified: inspect writes nothing",
                        partial_summary(history)
                    )),
                    features: mapping.features,
                }
            }
            Ok(_) if only_stored_geometry(&mapping.features) => {
                report.append(history_report);
                Outcome {
                    mode: Mode::Import,
                    check: Check::NotApplicable(history::base::STORED_SOLID.to_owned()),
                    features: mapping.features,
                }
            }
            Ok(_) => {
                report.append(history_report);
                Outcome {
                    mode: Mode::History,
                    check: if sketches_only(model) {
                        Check::NotApplicable(
                            "the design contains sketches and no source bodies to compare"
                                .to_owned(),
                        )
                    } else {
                        Check::Unverified("not checked: inspect writes nothing".to_owned())
                    },
                    features: mapping.features,
                }
            }
            Err(reason) if mapping.features.is_empty() => {
                report.append(history_report);
                Outcome {
                    mode: Mode::Import,
                    check: unrebuilt(model, reason),
                    features: Vec::new(),
                }
            }
            Err(_) if undecoded.is_some() => {
                report.append(history_report);
                Outcome {
                    mode: Mode::Import,
                    check: Check::Flattened(undecoded.unwrap_or_default()),
                    features: mapping.features,
                }
            }
            Err(reason) => {
                report.append(history_report);
                Outcome {
                    mode: Mode::Import,
                    check: Check::Flattened(reason),
                    features: mapping.features,
                }
            }
        }
    }

    fn history_summary(&self, history: &history::History) -> String {
        let summary = format!(
            "{} of {} features rebuilt",
            history.rebuilt(),
            history.needing()
        );
        let uses_target = history.features.iter().any(|feature| {
            (feature.get("type").and_then(Value::as_str) == Some("coil")
                && feature.get("sketch").is_some())
                || feature.pointer("/hole/tip_angle").and_then(Value::as_str) == Some("180")
        });
        if uses_target {
            format!(
                "{summary}; target SolidCraft {}",
                self.resolved_version().minor()
            )
        } else {
            summary
        }
    }

    /// Adds the design's canvases, and says in the report what became of every image. Each
    /// canvas is first opened on its own in a bare design, when a SolidCraft CLI is at hand:
    /// one SolidCraft cannot open is left out and reported, so it cannot cost the conversion.
    /// This runs before the opening check, so the check covers the canvases that stay.
    fn with_images(
        &self,
        model: &Model,
        bytes: Vec<u8>,
        report: &mut Report,
        evaluator: Option<&std::sync::Arc<dyn SolidCraftEvaluator>>,
    ) -> Result<Vec<u8>, Error> {
        let mut images = canvas::plan(model, self.should_stand_up());
        if !images.canvases.is_empty() && self.memory_refusal().is_none() {
            if let Ok(cli) = evaluator
                .cloned()
                .map(Ok)
                .unwrap_or_else(|| self.selected_evaluator(&self.verification))
            {
                let bare = container::Container::empty()
                    .finish(&document::parameters_design(model, &[]))?;
                images = canvas::keep_openable(images, |single| {
                    let probe = canvas::add_to_container(bare.clone(), single)?;
                    match cli.measure(&probe, self.opening_budget(), "canvas") {
                        Ok(result) => Ok(result
                            .get("evaluation_failed")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .or_else(|| {
                                result
                                    .get("timeline")
                                    .and_then(Value::as_array)
                                    .into_iter()
                                    .flatten()
                                    .find_map(|row| {
                                        row.get("error")
                                            .and_then(Value::as_str)
                                            .filter(|why| !why.is_empty())
                                            .map(str::to_owned)
                                    })
                            })),
                        // Time spent is not a verdict on the canvas.
                        Err(why) if why.contains("timed out") => Ok(None),
                        Err(why) => Ok(Some(why)),
                    }
                })?;
            }
        }
        canvas::report(&images, report);
        canvas::add_to_container(bytes, &images)
    }

    fn import_design(
        &self,
        model: &Model,
        step: &str,
        references: Option<&history::History>,
        report: &mut Report,
    ) -> Result<Vec<u8>, Error> {
        let references = references.filter(|_| self.sketches);
        document::report_unmapped(model, references, report);
        let design = container::Container::for_model(model, step)?;
        let mut doc = document::import_design(model, design.step_blob(), self.should_stand_up());
        let looks = history::imported(model, step, report, false)?;
        document::import_looks(&mut doc, &looks);
        if let Some(references) = references {
            document::keep_sketches(&mut doc, references, model);
            let kept = references.features.len();
            let left_out = model.ir.model.sketches.len().saturating_sub(kept);
            if kept > 0 || left_out > 0 {
                let noun = if kept == 1 { "sketch" } else { "sketches" };
                let detail = if left_out > 0 {
                    format!("kept {kept} {noun} for reference; {left_out} left out")
                } else {
                    format!("kept {kept} {noun} for reference")
                };
                report.push(Severity::Info, "sketches", detail);
            }
        }
        design.finish(&doc)
    }

    fn history_design(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        live: Live,
        stand_up: bool,
    ) -> Result<Vec<u8>, Error> {
        self.history_design_report(model, history, step, live, stand_up, &mut Report::default())
    }

    fn history_design_report(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        live: Live,
        stand_up: bool,
        report: &mut Report,
    ) -> Result<Vec<u8>, Error> {
        // With no original geometry to hold beside it, the history is the whole design.
        let live = if step.is_empty() && live == Live::History {
            Live::Whole
        } else {
            live
        };
        let mut design = if live == Live::Whole {
            container::Container::empty()
        } else {
            container::Container::for_model(model, step)?
        };
        let mut history = history.clone();
        history.preserve_import_names();
        history::base::store(&mut history.features, &mut design)?;
        let mut doc: Value = document::history_design(
            model,
            &history,
            design.step_blob(),
            live,
            self.resolved_version(),
            stand_up,
        );
        if live == Live::Partial {
            let folded = history.folded_sketches().len();
            if folded > 0 {
                report.push(Severity::Info, HISTORY, document::folded_note(folded));
            }
        }
        if matches!(live, Live::Partial | Live::PartialHidden | Live::Unverified) {
            let mut looks = history::imported(model, step, report, false)?;
            // The bodies of a partial history are removed before the import, so the import
            // may keep every name; beside hidden history, its names must stay apart.
            let mut taken: history::BodyNames = if live == Live::Partial {
                history::BodyNames::default()
            } else {
                history
                    .features
                    .iter()
                    .filter_map(|feature| feature.get("body_names").and_then(Value::as_array))
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            };
            if live != Live::Partial {
                taken.add_defaults(history.default_bodies.keys().cloned());
            }
            looks.rename_bodies("Original geometry", &mut taken, false);
            document::original_looks(&mut doc, &looks);
        }
        linked::store(&mut doc, &mut design)?;
        design.finish(&doc)
    }

    /// What inspecting says of the blends, which it does not replay: refused when no
    /// SolidCraft CLI would find their edges, as writing would refuse them.
    fn plan_blends(&self, mapping: &mut history::Mapping) {
        if self.evaluator.is_none() || matches!(self.replay, Verification::Off) {
            if let Err(why) = verify::find_cli(&self.replay) {
                history::prove_blends(
                    mapping,
                    |_, _, _| Err(why.clone()),
                    |_, _| history::infer::Fit::Unknown,
                    |_, _, _| history::infer::Fit::Unknown,
                );
            }
        }
    }

    /// Finds the input edges of the history's blends on SolidCraft's replay of the history
    /// written so far (two base CLI runs, plus a carrier pass for closed circles, within
    /// the timeout), or
    /// refuses them, saying why.
    fn prove_blends(
        &self,
        model: &Model,
        mapping: &mut history::Mapping,
        step: &str,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Result<(), Error> {
        let remaining = self.timeout;
        let work = work::Budget::calls(self.timeout, "blend proofs");
        let mut failure = None;
        let mut circles = false;
        history::prove_blends(
            mapping,
            |history, after, faces| {
                circles |= history
                    .blends
                    .iter()
                    .any(|pending| pending.needs_circle_carriers());
                if let Some(why) = self.memory_refusal() {
                    return Err(why);
                }
                let cli = self
                    .selected_evaluator(&self.replay)
                    .map_err(|why| why.to_string())?;
                // SolidCraft evaluates a whole design when it opens it, rolled back or not, so
                // the replay gets the history only up to the last step it inspects: a slow later
                // feature would otherwise cost every proof run its full time.
                let prefix = through_last(history, after);
                let history = prefix.as_ref().unwrap_or(history);
                let design = match self.history_design(model, history, step, Live::History, false) {
                    Ok(design) => design,
                    Err(err) => {
                        let why = err.to_string();
                        failure = Some(err);
                        return Err(why);
                    }
                };
                let _checking = progress.map(|p| {
                    p.step(
                        dutchman_core::StepKind::CheckingBlends,
                        Some(&model.name),
                        Some(remaining),
                        Some(work::TRANSPORT_STOP),
                    )
                });
                let counted = evaluator::Counted {
                    evaluator: cli.as_ref(),
                    work: &work,
                };
                verify::replay_edges(&counted, remaining, &design, after, faces, circles)
            },
            |history, budget| {
                self.bounded_profile_check(model, history, step, None, true, budget, progress)
            },
            |history, id, final_state| {
                use history::infer::{Fit, Measure};
                let Ok(cli) = self.selected_evaluator(&self.verification) else {
                    return Fit::Unknown;
                };
                let prefix = through_last(history, &[id]);
                let prefix = prefix.as_ref().unwrap_or(history);
                if final_state {
                    return self.profile_check(model, prefix, step, None, true, false, progress);
                }
                let Some(stored) = history.stored_bodies.get(&id) else {
                    return Fit::Unknown;
                };
                let Ok(design) = self.history_design(model, prefix, step, Live::History, false)
                else {
                    return Fit::Unknown;
                };
                let (outcome, bodies) = verify::replay(cli.as_ref(), self.timeout, &design);
                if matches!(outcome, verify::Outcome::Matches)
                    && verify::bodies_match(Some(stored), bodies.as_deref())
                {
                    Fit::Matches(Measure {
                        against: dutchman_core::InferredAgainst::StoredBodies,
                        deviation: None,
                    })
                } else {
                    Fit::Unknown
                }
            },
        );
        match failure {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Ends the history before the first profile recovered from recorded bodies that does not
    /// rebuild them: SolidCraft's replay up to the feature has to give the body the source
    /// recorded there, by place, face count and volume. True when it ended the history.
    fn confirm_recovered(
        &self,
        model: &Model,
        mapping: &mut history::Mapping,
        step: &str,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> bool {
        let Ok(history) = &mapping.result else {
            return false;
        };
        let (code, source, why) = match self.unrebuilt_recovery(model, history, step, progress) {
            Some((source, why)) => ("history/recovered-profile-refused", source, why),
            None => {
                let walked = self.unmatched_measures(model, history, step);
                let Ok(history) = &mut mapping.result else {
                    return false;
                };
                history.compared = walked.compared;
                // Each kept removal has passed `not_removed` above.
                history.confirmed_removals = history.removals.keys().copied().collect();
                match walked.differs {
                    Some((source, why)) => ("history/body-mismatch", source, why),
                    None => {
                        if !history.measures_walked {
                            report_joined_faces(history, report);
                        }
                        history.measures_walked = true;
                        return false;
                    }
                }
            }
        };
        report.push_coded(Severity::Degraded, model.name.as_str(), code, &why);
        history::shorten(mapping, source, why);
        true
    }

    /// The first kept feature after which a rebuilt body has another volume or face count
    /// than the one the source recorded there, however the feature was read, and the
    /// features that were compared. Features the source recorded no readable measure for are
    /// passed over, as are replays that cannot be measured here or within the budget: those
    /// keep their place and are not counted as compared.
    fn unmatched_measures(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
    ) -> Measured {
        let mut walked = Measured {
            differs: None,
            compared: history.compared.clone(),
        };
        if history.measures_walked || !history.records_measures() {
            return walked;
        }
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return walked;
        };
        walked.differs = self
            .checkpoint_walk(
                model,
                history,
                step,
                cli.as_ref(),
                self.timeout,
                &mut Report::default(),
                Walk::Measures,
                &mut walked.compared,
            )
            .flatten();
        walked
    }

    /// The source row of the first recovered profile that is not shown to rebuild the body the
    /// source recorded after it, and why.
    fn unrebuilt_recovery(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Option<(usize, String)> {
        use history::infer::Fit;
        const WHY: &str = "its source sketch is gone, and the profile recovered from the recorded result body";
        const EDIT_WHY: &str = "the body this edit gives, replayed on the history before it,";
        const STALE_WHY: &str =
            "its selection names curves its sketch no longer has, and the feature as read";
        const REMOVAL_WHY: &str =
            "the removal written for a cut that empties a body, replayed on the history before it,";
        const WALL_WHY: &str = "the flat region of the cylinder wall it extrudes, replayed on the history before it,";
        for history::Recovered {
            id,
            source,
            stored,
            edit,
            wall,
            stale,
            removed,
        } in history.recovered()
        {
            let why_prefix = if removed.is_some() {
                REMOVAL_WHY
            } else if stale {
                STALE_WHY
            } else if wall {
                WALL_WHY
            } else if edit {
                EDIT_WHY
            } else {
                WHY
            };
            let prefix = through_last(history, &[id]);
            let prefix = prefix.as_ref().unwrap_or(history);
            if let Some(gone) = removed {
                if let Some(why) = self.not_removed(model, prefix, id, gone, step) {
                    return Some((
                        source,
                        format!("the removal written for a cut that empties a body {why}"),
                    ));
                }
                // The source may record no body beside the one removed.
                if stored.is_none() {
                    continue;
                }
            }
            let fit = match &stored {
                Some(stored) => self.bounded_profile_check(
                    model,
                    prefix,
                    step,
                    Some(stored),
                    false,
                    self.timeout,
                    progress,
                ),
                None => Fit::Unknown,
            };
            let why = match fit {
                Fit::Matches(_) => continue,
                Fit::Differs(why) if edit || wall || removed.is_some() => {
                    format!("{why_prefix} is not the body the source recorded after it: {why}")
                }
                Fit::Differs(why) => format!("{why_prefix} does not rebuild it: {why}"),
                Fit::Exhausted(why) => format!("{why_prefix} could not be checked: {why}"),
                Fit::Unknown => format!("{why_prefix} could not be checked in SolidCraft"),
            };
            return Some((source, why));
        }
        None
    }

    /// Why replaying `prefix`, which ends in the removal `id`, does not show it taking away
    /// the recorded body and nothing else.
    fn not_removed(
        &self,
        model: &Model,
        prefix: &history::History,
        id: u64,
        gone: history::Emptied,
        step: &str,
    ) -> Option<String> {
        const UNCHECKED: &str = "could not be checked in SolidCraft";
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return Some(UNCHECKED.to_owned());
        };
        let bodies = |history: &history::History| {
            let design = self
                .history_design(model, history, step, Live::History, false)
                .ok()?;
            match verify::replay(cli.as_ref(), self.timeout, &design) {
                (verify::Outcome::Matches, bodies) => bodies,
                _ => None,
            }
        };
        let mut without = prefix.clone();
        without
            .features
            .retain(|feature| feature.get("id").and_then(Value::as_u64) != Some(id));
        let (Some(before), Some(after)) = (bodies(&without), bodies(prefix)) else {
            return Some(UNCHECKED.to_owned());
        };
        verify::not_only_removed(&before, &after, gone.volume, gone.bound, gone.faces)
    }

    /// Count evaluator calls across original, replay and surface measurements.
    #[allow(clippy::too_many_arguments)]
    fn bounded_profile_check(
        &self,
        model: &Model,
        prefix: &history::History,
        step: &str,
        stored: Option<&[verify::StoredBody]>,
        final_state: bool,
        budget: Duration,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> history::infer::Fit {
        let Ok(evaluator) = self.selected_evaluator(&self.verification) else {
            return history::infer::Fit::Unknown;
        };
        let mut writer = self.clone();
        let bounded = std::sync::Arc::new(evaluator::Budgeted::new(evaluator, budget));
        writer.evaluator = Some(bounded.clone());
        let fit = writer.profile_check(model, prefix, step, stored, final_state, true, progress);
        bounded
            .refusal()
            .map(history::infer::Fit::Exhausted)
            .unwrap_or(fit)
    }

    /// Measure an inferred profile with the same comparison used for unconfirmed whole-sketch
    /// profiles. Unknown measurements never confirm an inference. At the final body-building
    /// feature, compare the complete replay with the source as well; with `compare`, also load
    /// the source's solid beside a one-body replay for the distance between their surfaces.
    #[allow(clippy::too_many_arguments)]
    fn profile_check(
        &self,
        model: &Model,
        prefix: &history::History,
        step: &str,
        stored: Option<&[verify::StoredBody]>,
        final_state: bool,
        compare: bool,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> history::infer::Fit {
        use dutchman_core::InferredAgainst;
        use history::infer::{Fit, Measure};
        if self.memory_refusal().is_some() {
            return Fit::Unknown;
        }
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return Fit::Unknown;
        };
        let _measuring = progress.map(|p| p.measuring());
        let Ok(design) = self.history_design(model, prefix, step, Live::History, false) else {
            return Fit::Unknown;
        };
        if final_state {
            return match self.check_measurements(model, prefix, step, &design, progress, compare) {
                Ok(verify::Outcome::Matches) => {
                    let one_body = solid_bodies(model) == 1 && sheet_bodies(model) == 0;
                    let deviation = if compare {
                        if !one_body {
                            return Fit::Unknown;
                        }
                        let Some(deviation) =
                            verify::deviation(cli.as_ref(), self.timeout, &design, prefix.next_id)
                                .filter(|deviation| deviation.faces.is_some())
                        else {
                            return Fit::Unknown;
                        };
                        Some(deviation)
                    } else {
                        None
                    };
                    Fit::Matches(Measure {
                        against: InferredAgainst::OriginalShape,
                        deviation,
                    })
                }
                Ok(verify::Outcome::Differs(why)) => Fit::Differs(why),
                Ok(verify::Outcome::Unverified(_)) | Err(_) => Fit::Unknown,
            };
        }
        let Some(stored) = stored.filter(|stored| !stored.is_empty()) else {
            return Fit::Unknown;
        };
        let (outcome, bodies) = verify::replay(cli.as_ref(), self.timeout, &design);
        match (outcome, bodies) {
            (verify::Outcome::Matches, Some(bodies))
                if bodies
                    .iter()
                    .all(|body| body.center.is_some() && body.size.is_some()) =>
            {
                match verify::profile_bodies_differ(Some(stored), Some(&bodies)) {
                    None => Fit::Matches(Measure {
                        against: InferredAgainst::StoredBodies,
                        deviation: None,
                    }),
                    Some(why) => Fit::Differs(why),
                }
            }
            (verify::Outcome::Differs(why), _) => Fit::Differs(why),
            _ => Fit::Unknown,
        }
    }

    /// Count the regions the written sketch has. `sketch.inspect` supplies centroids,
    /// which do not prove interior selections, so these regions cannot yet be inferred.
    fn sketch_regions(
        &self,
        model: &Model,
        prefix: &history::History,
        step: &str,
        sketch: u64,
        budget: Duration,
    ) -> Option<usize> {
        if self.memory_refusal().is_some() {
            return None;
        }
        let cli = self.selected_evaluator(&self.verification).ok()?;
        let cli = evaluator::Budgeted::new(cli, budget);
        let design = self
            .history_design(model, prefix, step, Live::History, false)
            .ok()?;
        let script = [json!({"command": "sketch.inspect", "params": {"sketch": sketch}})];
        let results = cli
            .run(&design, &script, self.timeout, "sketch regions")
            .ok()?;
        Some(results.first()?.get("profiles")?.as_array()?.len())
    }

    /// Keeps the prefix before SolidCraft's first error or a measured geometry difference.
    /// Replaying successfully cannot establish that a differing body is correct.
    fn partial(
        &self,
        model: &Model,
        mapping: &mut history::Mapping,
        step: &str,
        why: Option<String>,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Result<Check, Error> {
        let calls = work::Budget::calls(self.timeout, "partial-prefix evaluator calls");
        let mut checkpoint_verified = false;
        if let Some(why) = why {
            let error = why
                .strip_prefix("replay differs (")
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(&why);
            let identified = self.stop_replay(mapping, error, report);
            // An unverified pattern is represented as a replay difference so its
            // original stays visible; it is not a measured geometry mismatch.
            let measured = why.starts_with("replay differs (")
                && !error.starts_with("the pattern instance set could not be verified:");
            if !identified && measured {
                // Localize a complete replay mismatch before removing any history.
                // Removing the first body here loses the checkpoints that can prove
                // an earlier prefix and identify a later failing extent.
                let located = self
                    .selected_evaluator(&self.verification)
                    .ok()
                    .and_then(|cli| {
                        let history = mapping.result.as_ref().ok()?;
                        let counted = evaluator::Counted {
                            evaluator: cli.as_ref(),
                            work: &calls,
                        };
                        self.divergence(model, history, step, &counted, report)
                    });
                let stop = self
                    .selected_evaluator(&self.verification)
                    .ok()
                    .filter(|_| located.is_none())
                    .and_then(|cli| {
                        mapping.result.as_ref().ok().and_then(|history| {
                            let counted = evaluator::Counted {
                                evaluator: cli.as_ref(),
                                work: &calls,
                            };
                            self.checkpoint_stop(
                                model,
                                history,
                                step,
                                &counted,
                                self.timeout,
                                report,
                            )
                        })
                    });
                if let Some(why) = calls.refusal() {
                    mapping.result = Err(why.clone());
                    return Ok(Check::Flattened(format!(
                        "no replayable prefix remains: {why}"
                    )));
                }
                if let Some((source, reason)) = located {
                    history::shorten(mapping, source, reason);
                } else if let Some(Some((source, reason))) = stop {
                    history::shorten(mapping, source, reason);
                    checkpoint_verified = true;
                } else {
                    Self::stop_geometry_difference(mapping, why);
                }
            } else if !identified && !unconfirmed_stop(mapping) {
                if let Ok(history) = &mut mapping.result {
                    history.stop = Some(why);
                }
            }
        }
        let cli = self.selected_evaluator(&self.verification);
        let _checking = progress.map(|p| {
            p.step(
                dutchman_core::StepKind::CheckingPrefix,
                Some(&model.name),
                Some(self.timeout),
                Some(work::TRANSPORT_STOP),
            )
        });
        let work = work::Budget::new(64, "partial-prefix verification");
        while let Ok(history) = &mapping.result {
            let summary = partial_summary(history);
            if let Some(why) = self.memory_refusal() {
                return Ok(Check::Partial(format!(
                    "{summary}; prefix unverified: {why}"
                )));
            }
            let cli = match &cli {
                Ok(cli) => cli,
                Err(why) => {
                    return Ok(Check::Partial(format!(
                        "{summary}; prefix unverified: {why}"
                    )))
                }
            };
            if let Err(why) = work.charge() {
                mapping.result = Err(why.clone());
                return Ok(Check::Flattened(format!(
                    "no replayable prefix remains: {why}"
                )));
            }
            let remaining = self.timeout;
            let design = self.history_design(model, history, step, Live::History, false)?;
            if let Some(why) = self.memory_refusal() {
                return Ok(Check::Partial(format!("{summary}; {why}")));
            }
            let counted = evaluator::Counted {
                evaluator: cli.as_ref(),
                work: &calls,
            };
            let (outcome, bodies, names) = verify::replay_named(&counted, remaining, &design);
            if let Some(why) = calls.refusal() {
                mapping.result = Err(why.clone());
                return Ok(Check::Flattened(format!(
                    "no replayable prefix remains: {why}"
                )));
            }
            match outcome {
                verify::Outcome::Matches => {
                    // The bodies at the end don't show what a profile recovered earlier
                    // built: each is compared where the source recorded its body.
                    if self.confirm_recovered(model, mapping, step, report, progress) {
                        continue;
                    }
                    let Ok(history) = &mapping.result else { break };
                    let stored = history.stored_bodies_at_end();
                    let differs = verify::profile_bodies_differ(stored, bodies.as_deref());
                    // A whole-sketch profile of several stays only when the source's bodies
                    // at this point are known and the replay holds them.
                    let confirmed = differs.is_none() && stored.is_some() && bodies.is_some();
                    // The centers the source stores cannot tell a region chosen without proof
                    // from the right one when both are centered alike. The final shape can,
                    // where nothing after the prefix builds material.
                    let conflict = if differs.is_none() {
                        let budget = self.timeout;
                        self.prefix_conflict(model, history, step, &counted, budget)
                    } else {
                        None
                    };
                    if let Some(why) = calls.refusal() {
                        mapping.result = Err(why.clone());
                        return Ok(Check::Flattened(format!(
                            "no replayable prefix remains: {why}"
                        )));
                    }
                    // A difference at a later feature says nothing about the earlier ones.
                    // Where a checkpoint locates it, the history stops there first: cutting
                    // at the first unconfirmed feature would take all that the shorter
                    // prefix can still confirm.
                    if !confirmed {
                        // Where the history ends the source states no bodies, so nothing
                        // there can confirm it: it goes back to the last point that can.
                        let tail = match &mapping.result {
                            Ok(history) if history.first_unconfirmed().is_some() => {
                                history.uncompared_tail()
                            }
                            _ => None,
                        };
                        if let Some(source) = tail {
                            let reason = "the source states no bodies after it, so nothing \
                                          confirms the features inferred before it"
                                .to_owned();
                            history::shorten(mapping, source, reason);
                            continue;
                        }
                        let located = match &mapping.result {
                            Ok(history) if differs.is_some() || conflict.is_some() => {
                                self.divergence(model, history, step, &counted, report)
                            }
                            _ => None,
                        };
                        if let Some(why) = calls.refusal() {
                            mapping.result = Err(why.clone());
                            return Ok(Check::Flattened(format!(
                                "no replayable prefix remains: {why}"
                            )));
                        }
                        if let Some((source, reason)) = located {
                            report.push_coded(
                                Severity::Degraded,
                                model.name.as_str(),
                                "history/body-mismatch",
                                &reason,
                            );
                            history::shorten(mapping, source, reason);
                            continue;
                        }
                        if unconfirmed_stop(mapping) {
                            continue;
                        }
                    }
                    let Ok(history) = &mapping.result else { break };
                    if !checkpoint_verified && (differs.is_some() || conflict.is_some()) {
                        let budget = self.timeout;
                        let stop =
                            self.checkpoint_stop(model, history, step, &counted, budget, report);
                        if let Some(why) = calls.refusal() {
                            mapping.result = Err(why.clone());
                            return Ok(Check::Flattened(format!(
                                "no replayable prefix remains: {why}"
                            )));
                        }
                        if let Some(stop) = stop {
                            checkpoint_verified = true;
                            let Some((source, reason)) = stop else {
                                continue;
                            };
                            // A checkpoint that couldn't be checked differs from nothing.
                            let code = if reason.starts_with(CHECKPOINT_UNVERIFIED) {
                                "history/checkpoint-unverified"
                            } else {
                                "history/body-mismatch"
                            };
                            report.push_coded(
                                Severity::Degraded,
                                model.name.as_str(),
                                code,
                                &reason,
                            );
                            history::shorten(mapping, source, reason);
                            continue;
                        }
                    }
                    if let Some(why) = differs {
                        report.push_coded(
                            Severity::Degraded,
                            model.name.as_str(),
                            "history/body-mismatch",
                            &why,
                        );
                        Self::stop_geometry_difference(mapping, format!("replay differs ({why})"));
                        continue;
                    }
                    if let Some(why) = conflict {
                        report.push_coded(
                            Severity::Degraded,
                            model.name.as_str(),
                            "history/body-mismatch",
                            &why,
                        );
                        Self::stop_geometry_difference(mapping, format!("replay differs ({why})"));
                        continue;
                    }
                    let rest = mapping
                        .features
                        .iter()
                        .find(|feature| feature.status == dutchman_core::FeatureStatus::Blocked)
                        .and_then(|feature| feature.name.clone());
                    if let Ok(history) = &mut mapping.result {
                        history.replayed_bodies = names;
                        history.rest_from = rest;
                    }
                    return Ok(Check::Partial(format!("{summary}; retained features replay in SolidCraft; the full history is not verified")));
                }
                verify::Outcome::Unverified(why) => {
                    return Ok(Check::Partial(format!(
                        "{summary}; prefix unverified: {why}"
                    )))
                }
                verify::Outcome::Differs(why) => {
                    if !self.stop_replay(mapping, &why, report) {
                        mapping.result = Err(format!("cannot replay retained history: {why}"));
                        break;
                    }
                }
            }
        }
        if mapping.result.is_ok() {
            mapping.result = Err("retained history exceeded the replay repair limit".to_owned());
        }
        Ok(Check::Flattened("no replayable prefix remains".to_owned()))
    }

    /// Checks the history of a part with no geometry of its own to compare it with: a
    /// component whose bodies were moved to another component or consumed by a combine, or
    /// whose only body is a wire. The history is replayed in SolidCraft and every feature
    /// that makes bodies must leave the bodies the source stored after it; the history ends
    /// before the first that does not, or cannot be checked. The bodies it makes are removed
    /// again, so the part adds no geometry. `history.replayed_bodies` then names them.
    fn check_own_history(
        &self,
        model: &Model,
        mapping: &mut history::Mapping,
        report: &mut Report,
    ) -> Check {
        const NO_STATE: &str = "the source stores no body state after it to compare the rebuilt bodies with";
        let cli = match self.selected_evaluator(&self.verification) {
            Ok(cli) => cli,
            Err(why) => {
                let why = why.to_string();
                mapping.result = Err(format!("the history could not be replayed: {why}"));
                return Check::Unverified(why);
            }
        };
        // Face sides and blend edges are only known on SolidCraft's replay, as in a part's
        // main history.
        if let Err(err) = self.prove_blends(model, mapping, "", None) {
            let why = err.to_string();
            mapping.result = Err(why.clone());
            return Check::Unverified(why);
        }
        let calls = work::Budget::calls(self.timeout, "own-history evaluator calls");
        let work = work::Budget::new(64, "own-history verification");
        while mapping.result.is_ok() {
            if let Some(why) = self.memory_refusal() {
                mapping.result = Err(why.clone());
                return Check::Unverified(why);
            }
            if let Err(why) = work.charge() {
                mapping.result = Err(why.clone());
                return Check::Flattened(format!("no replayable prefix remains: {why}"));
            }
            let design = match mapping
                .result
                .as_ref()
                .map_err(|why| Error::Encode(why.clone()))
                .and_then(|history| self.history_design(model, history, "", Live::History, false))
            {
                Ok(design) => design,
                Err(err) => {
                    mapping.result = Err(err.to_string());
                    break;
                }
            };
            let counted = evaluator::Counted {
                evaluator: cli.as_ref(),
                work: &calls,
            };
            let (outcome, _, names) = verify::replay_named(&counted, self.timeout, &design);
            if let Some(why) = calls.refusal() {
                mapping.result = Err(why.clone());
                return Check::Flattened(format!("no replayable prefix remains: {why}"));
            }
            match outcome {
                verify::Outcome::Matches => {}
                verify::Outcome::Unverified(why) => {
                    mapping.result = Err(format!("the history could not be replayed: {why}"));
                    return Check::Unverified(why);
                }
                verify::Outcome::Differs(why) => {
                    if !self.stop_replay(mapping, &why, report) {
                        mapping.result = Err(format!("cannot replay retained history: {why}"));
                        break;
                    }
                    continue;
                }
            }
            let makes_bodies = mapping.result.as_ref().is_ok_and(|history| {
                history
                    .features
                    .iter()
                    .any(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            });
            if !makes_bodies {
                return Check::NotApplicable(
                    "the part keeps only sketches: no bodies to compare".to_owned(),
                );
            }
            // No complete geometry of the part exists to confirm an inferred selection with;
            // the checkpoints below compare every kept feature's bodies with the source's, and
            // a profile recovered from recorded bodies is replayed against them first.
            if self.confirm_recovered(model, mapping, "", report, None) {
                continue;
            }
            let stop = mapping.result.as_ref().ok().and_then(|history| {
                self.checkpoint_stop(model, history, "", &counted, self.timeout, report)
            });
            if let Some(why) = calls.refusal() {
                mapping.result = Err(why.clone());
                return Check::Flattened(format!("no replayable prefix remains: {why}"));
            }
            match stop {
                None => {
                    Self::stop_geometry_difference(mapping, NO_STATE.to_owned());
                    continue;
                }
                Some(Some((source, reason))) => {
                    let code = if reason.starts_with(CHECKPOINT_UNVERIFIED) {
                        "history/checkpoint-unverified"
                    } else {
                        "history/body-mismatch"
                    };
                    report.push_coded(Severity::Degraded, model.name.as_str(), code, &reason);
                    history::shorten(mapping, source, reason);
                    continue;
                }
                Some(None) => {}
            }
            // Removing the bodies needs their names; without them the part would add geometry.
            let Some(names) = names else {
                mapping.result = Err("SolidCraft named no bodies for the replay".to_owned());
                break;
            };
            if let Ok(history) = &mut mapping.result {
                history.replayed_bodies = Some(names);
                let rebuilt = format!(
                    "{} of {} features rebuilt",
                    history.rebuilt(),
                    history.needing()
                );
                let uncompared = match history.uncompared() {
                    0 => String::new(),
                    n => format!(
                        "; {n} kept features were not compared by volume or face count"
                    ),
                };
                return Check::Partial(match &history.stop {
                    Some(stop) => format!(
                        "history stopped at {stop} ({rebuilt}); the rebuilt features replay in \
                         SolidCraft and match the bodies the source stored{uncompared}"
                    ),
                    None => format!(
                        "{rebuilt}; they replay in SolidCraft and match the bodies the source \
                         stored{uncompared}"
                    ),
                });
            }
            break;
        }
        Check::Flattened("no replayable prefix remains".to_owned())
    }

    /// The first checkpoint at which a history with an unconfirmed feature differs from the
    /// source. Checkpoints that cannot be checked are passed over: they show no difference,
    /// and the shortened prefix still has to be confirmed.
    fn divergence(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        report: &mut Report,
    ) -> Option<(usize, String)> {
        history.first_unconfirmed()?;
        let compared = &mut Default::default();
        let walk = Walk::Divergence;
        self.checkpoint_walk(model, history, step, cli, self.timeout, report, walk, compared)
            .flatten()
            .filter(|(_, why)| !why.starts_with(CHECKPOINT_UNVERIFIED))
    }

    /// Walk source checkpoints in order; never keep an edit across a missing or
    /// unverified checkpoint. It uses the endpoint comparison's tolerances, but passes a
    /// checkpoint only when every rebuilt body was measured. Named measurement errors
    /// on stored base imports leave those source bodies explicitly unchecked.
    /// Outer None means no usable checkpoints; inner None means every edit passed.
    #[allow(clippy::too_many_arguments)]
    fn checkpoint_stop(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        budget: Duration,
        report: &mut Report,
    ) -> Option<Option<(usize, String)>> {
        let compared = &mut Default::default();
        self.checkpoint_walk(model, history, step, cli, budget, report, Walk::Strict, compared)
    }

    #[allow(clippy::too_many_arguments)]
    fn checkpoint_walk(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        budget: Duration,
        report: &mut Report,
        walk: Walk,
        compared: &mut std::collections::BTreeMap<u64, u64>,
    ) -> Option<Option<(usize, String)>> {
        let past_unchecked = walk != Walk::Strict;
        if history.stored_bodies.is_empty() {
            return None;
        }
        let work = work::Budget::calls(budget, "checkpoint localization");
        let counted = evaluator::Counted {
            evaluator: cli,
            work: &work,
        };
        let cli = &counted;
        let batch = self.checkpoint_batch(model, history, step, cli, budget);
        for feature in &history.features {
            if feature.get("type").and_then(Value::as_str) == Some("sketch") {
                continue;
            }
            let id = feature.get("id")?.as_u64()?;
            let source = *history.sources.get(&id)?;
            // A helper emitted ahead of the last feature of its source row is not a
            // checkpoint: the source states the bodies only after the whole feature.
            let helper = history
                .features
                .iter()
                .skip_while(|other| other.get("id").and_then(Value::as_u64) != Some(id))
                .skip(1)
                .filter(|other| other.get("type").and_then(Value::as_str) != Some("sketch"))
                .find_map(|other| history.sources.get(&other.get("id")?.as_u64()?))
                .is_some_and(|next| *next == source);
            if helper {
                continue;
            }
            let unverified_because = |cause: &str| {
                (source, format!("{CHECKPOINT_UNVERIFIED}; {cause}"))
            };
            if walk == Walk::Measures
                && (compared.contains_key(&id) || !history.records_measures_after(id))
            {
                continue;
            }
            let Some(stored) = history.stored_bodies.get(&id) else {
                if past_unchecked {
                    continue;
                }
                return Some(Some(unverified_because(
                    "the source states no bodies after it",
                )));
            };
            let remaining = budget;
            if self.memory_refusal().is_some() {
                // Running out of means to measure shows no difference.
                if walk == Walk::Measures {
                    break;
                }
                return Some(Some(unverified_because("there is no memory to replay it")));
            }
            let (outcome, bodies) = if let Some(bodies) =
                batch.as_ref().and_then(|batch| batch.get(&id))
            {
                (verify::Outcome::Matches, Some(bodies.clone()))
            } else {
                let prefix = through_last(history, &[id]);
                let design = self.history_design(
                    model,
                    prefix.as_ref().unwrap_or(history),
                    step,
                    Live::History,
                    false,
                );
                let design = match design {
                    Ok(design) => design,
                    Err(_) if walk == Walk::Measures => continue,
                    Err(_) => return None,
                };
                // Stored source imports remain source evidence at later checkpoints.
                // Batch answers with body errors fall back here as well.
                let names: Vec<Value> = history
                    .features
                    .iter()
                    .take_while(|earlier| earlier.get("id").and_then(Value::as_u64) != Some(id))
                    .chain(std::iter::once(feature))
                    .filter(|earlier| earlier.get("type").and_then(Value::as_str) == Some("import"))
                    .filter_map(|earlier| earlier.get("body_names").and_then(Value::as_array))
                    .flatten()
                    .cloned()
                    .collect();
                let (outcome, bodies, notes) =
                    verify::source_checkpoint(cli, remaining, &design, &names, stored);
                let unchecked = !notes.is_empty();
                for note in notes {
                    report.push_coded(
                        Severity::Degraded,
                        model.name.as_str(),
                        "history/checkpoint-body-unchecked",
                        &note,
                    );
                }
                // The source checkpoint helper compared all measured bodies and
                // accounted for the remaining centers with named source errors.
                if unchecked && matches!(outcome, verify::Outcome::Matches) {
                    continue;
                }
                (outcome, bodies)
            };
            if let Some(why) = work.refusal() {
                if walk == Walk::Measures {
                    break;
                }
                return Some(Some((source, format!("{CHECKPOINT_UNVERIFIED}; {why}"))));
            }
            // Only a measured difference counts here: a replay that fails is found by the
            // checks of the whole history.
            if walk == Walk::Measures && !matches!(outcome, verify::Outcome::Matches) {
                continue;
            }
            if !matches!(outcome, verify::Outcome::Matches) || bodies.is_none() {
                let cause = match &outcome {
                    verify::Outcome::Unverified(why) | verify::Outcome::Differs(why) => {
                        format!("SolidCraft's replay: {why}")
                    }
                    verify::Outcome::Matches => "SolidCraft measured no bodies after it".to_owned(),
                };
                if past_unchecked {
                    // A replay that fails or differs here is the divergence searched for.
                    if let verify::Outcome::Differs(why) = &outcome {
                        return Some(Some((
                            source,
                            format!("SolidCraft's replay fails after this feature: {why}"),
                        )));
                    }
                    continue;
                }
                return Some(Some(unverified_because(&cause)));
            }
            // A checkpoint passes only on a positive match: a replayed body without a center
            // or box is no proof, so it stops the walk unverified.
            if let Some(why) = verify::profile_bodies_differ(Some(stored), bodies.as_deref()) {
                return Some(Some((
                    source,
                    format!("body differs from the source after this feature: {why}"),
                )));
            }
            if !verify::bodies_match(Some(stored), bodies.as_deref()) {
                if past_unchecked {
                    continue;
                }
                return Some(Some(unverified_because(
                    "a rebuilt body has no center or box to compare",
                )));
            }
            compared.insert(
                id,
                verify::merged_joints(Some(stored), bodies.as_deref()),
            );
        }
        Some(None)
    }

    /// Batch only the measured leading checkpoints, leaving the original walk responsible
    /// for missing checkpoints, mismatches, and unsupported or incomplete host answers.
    fn checkpoint_batch(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        budget: Duration,
    ) -> Option<std::collections::BTreeMap<u64, Vec<verify::Placed>>> {
        if !cli.supports_measured_rollbacks() || self.memory_refusal().is_some() {
            return None;
        }
        let budget = budget.min(Duration::from_secs(30));
        let mut ids = Vec::new();
        for feature in &history.features {
            if feature.get("type").and_then(Value::as_str) == Some("sketch") {
                continue;
            }
            let Some(id) = feature.get("id").and_then(Value::as_u64) else {
                break;
            };
            let Some(source) = history.sources.get(&id) else {
                break;
            };
            let helper = history
                .features
                .iter()
                .skip_while(|other| other.get("id").and_then(Value::as_u64) != Some(id))
                .skip(1)
                .filter(|other| other.get("type").and_then(Value::as_str) != Some("sketch"))
                .find_map(|other| history.sources.get(&other.get("id")?.as_u64()?))
                == Some(source);
            if helper {
                continue;
            }
            if !history.stored_bodies.contains_key(&id) {
                break;
            }
            // A batch gives only boxes: where the source records a volume or face count the
            // walk replays the prefix, which measures them.
            if history.records_measures_after(id) {
                continue;
            }
            ids.push(id);
            if ids.len() == verify::checkpoints::LIMIT {
                break;
            }
        }
        if ids.len() < 2 {
            return None;
        }
        let prefix = through_last(history, &[*ids.last()?]);
        let design = self
            .history_design(
                model,
                prefix.as_ref().unwrap_or(history),
                step,
                Live::History,
                false,
            )
            .ok()?;
        if self.memory_refusal().is_some() {
            return None;
        }
        verify::checkpoints::replay(cli, budget, &design, &ids)
    }

    /// Why the replay of the retained `history` cannot be the state before the source features
    /// after it: its box or material falls short of the source's final shape, though none of
    /// those features builds material. `None` when they might, or when it cannot be measured.
    fn prefix_conflict(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        budget: Duration,
    ) -> Option<String> {
        let removes = history.unreachable_prefix()?;
        if budget.is_zero() || self.memory_refusal().is_some() {
            return None;
        }
        let source = self
            .history_design(model, history, step, Live::Original, false)
            .ok()?;
        let prefix = self
            .history_design(model, history, step, Live::History, false)
            .ok()?;
        let source = verify::extents(cli, budget, "original", &source)?;
        let prefix = verify::extents(cli, budget, "prefix", &prefix)?;
        verify::prefix_misses_source(&prefix, &source, removes)
    }

    /// A final-body difference does not identify the operation that introduced it.
    /// Keep source imports before the first unconfirmed body edit, and independent
    /// sketches; a replayable but unproven edited body must not survive in the file.
    fn stop_geometry_difference(mapping: &mut history::Mapping, reason: String) {
        let source = mapping.result.as_ref().ok().and_then(|history| {
            history
                .features
                .iter()
                .find_map(|feature| {
                    if matches!(
                        feature.get("type").and_then(Value::as_str),
                        Some("sketch" | "import")
                    ) {
                        return None;
                    }
                    history.sources.get(&feature.get("id")?.as_u64()?).copied()
                })
                .or_else(|| {
                    history.features.iter().find_map(|feature| {
                        if feature.get("type").and_then(Value::as_str) == Some("sketch") {
                            return None;
                        }
                        history.sources.get(&feature.get("id")?.as_u64()?).copied()
                    })
                })
        });
        if let Some(source) = source {
            history::shorten(mapping, source, reason);
        } else {
            // Even a stored body must be discarded if it is itself the differing
            // result. The final import is the only confirmed geometry in this case.
            mapping.result = Err(reason);
        }
    }

    fn stop_replay(&self, mapping: &mut history::Mapping, why: &str, report: &mut Report) -> bool {
        let Ok(history) = &mut mapping.result else {
            return false;
        };
        let failed = history
            .features
            .iter()
            .enumerate()
            .find(|(_, feature)| {
                feature
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| why.starts_with(&format!("feature \"{name}\" failed:")))
            })
            .map(|(at, _)| at);
        if let Some(at) = failed {
            let source = history
                .features
                .get(at)
                .and_then(|f| f.get("id"))
                .and_then(Value::as_u64)
                .and_then(|id| history.sources.get(&id))
                .copied();
            let mut repaired = false;
            let mut dropped = 0usize;
            // The refused feature is dropped below; a written replay keeps its command.
            // A sketch is not a command, so only the features built from one are kept.
            if let Some(feature) = history
                .features
                .get(at)
                .filter(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            {
                report.record_refused_command(replay::refused_command(feature, why));
            }
            if history
                .features
                .get(at)
                .and_then(|f| f.get("type"))
                .and_then(Value::as_str)
                == Some("sketch")
            {
                // Retry the solved geometry without constraints before giving up its sketch.
                for key in ["constraints", "wire_constraints"] {
                    if let Some(constraints) = history
                        .features
                        .get_mut(at)
                        .and_then(|f| f.get_mut("sketch"))
                        .and_then(|s| s.get_mut(key))
                        .and_then(Value::as_array_mut)
                        .filter(|constraints| !constraints.is_empty())
                    {
                        dropped += constraints.len();
                        constraints.clear();
                        repaired = true;
                        if key == "wire_constraints" {
                            if let Some(sketch) = history
                                .features
                                .get_mut(at)
                                .and_then(|f| f.get_mut("sketch"))
                                .and_then(Value::as_object_mut)
                            {
                                sketch.insert("wires_joined".to_owned(), Value::Bool(false));
                            }
                        }
                    }
                }
                if repaired {
                    if let Some(sketch) = history.features.get(at) {
                        if let Some(reference) = mapping
                            .references
                            .features
                            .iter_mut()
                            .find(|f| f.get("id") == sketch.get("id"))
                        {
                            *reference = sketch.clone();
                        }
                    }
                    if let Some(feature) =
                        source.and_then(|source| mapping.features.get_mut(source))
                    {
                        feature.reason = Some(format!("{} not carried after replay failed: {why}; its solved geometry is retained", count(dropped, "constraint", "constraints")));
                    }
                } else {
                    let removed = history.features.remove(at);
                    mapping
                        .references
                        .features
                        .retain(|feature| feature.get("id") != removed.get("id"));
                    if let Some(feature) =
                        source.and_then(|source| mapping.features.get_mut(source))
                    {
                        feature.status = FeatureStatus::Blocked;
                        feature.reason = Some(why.to_owned());
                    }
                }
            }
            if let Some(source) = source {
                history::shorten(mapping, source, why.to_owned());
            } else {
                let detail = if repaired {
                    format!(
                        "a sketch's {} not carried after replay failed: {why}",
                        count(dropped, "constraint", "constraints")
                    )
                } else {
                    format!("a sketch was left out: {why}")
                };
                history.stop = Some(match history.stop.take() {
                    Some(stop) => format!("{stop}; {detail}"),
                    None => detail,
                });
            }
            true
        } else {
            history.stop = Some(why.to_owned());
            false
        }
    }

    /// Retry retained loop subsets when the decoded face cannot replay faithfully.
    /// Every candidate must be measured against the complete original shape; a
    /// center-only match cannot distinguish a bore from an annular cut.
    fn confirm_historical_profile(
        &self,
        model: &Model,
        step: &str,
        progress: Option<&dutchman_core::Progress<'_>>,
        source_losses: &[dutchman_core::Loss],
    ) -> Option<(history::Mapping, Report)> {
        if matches!(self.verification, Verification::Off) {
            return None;
        }
        if !VersionGate::HistoricalProfileRecovery.supported(self.resolved_version()) {
            return None;
        }
        let budget = self.timeout.min(Duration::from_secs(120));
        let mut found = None;
        let mut measured_count = 0usize;
        let candidates = historical_profiles::candidates(model);
        for (index, definition) in candidates {
            if self.memory_refusal().is_some() {
                return None;
            }
            let source = model.ir.model.features.get(index)?;
            let source_id = source.id.to_string();
            let subject = source.name.as_deref().unwrap_or("extrude");
            let mut candidate = model.clone();
            candidate
                .ir
                .model
                .features
                .get_mut(index)?
                .evaluation
                .edit(|current, _| *current = definition);
            // Candidate count is bounded to seven by historical_profiles::readings.
            // Give each proof the same timeout, independent of earlier candidates.
            let remaining = budget;
            if remaining.is_zero() {
                return None;
            }
            let mut writer = self.clone();
            writer.timeout = remaining;
            let mut notes = Report::default();
            let mut mapping = history::map_with_source_profile_check(
                &candidate,
                &mut notes,
                self.resolved_version(),
                self.sketches,
                &mut Measuring {
                    writer: &writer,
                    model: &candidate,
                    step,
                    progress,
                },
                progress,
                source_losses,
            );
            let Ok(history) = &mut mapping.result else {
                continue;
            };
            if history.stop.is_some() || only_stored_geometry(&mapping.features) {
                continue;
            }
            if history::base::restate(history, model).is_err() {
                continue;
            }
            // Pending edge proofs are not candidates for this bounded retry.
            if !history.blends.is_empty() {
                continue;
            }
            let written = writer
                .history_design(model, history, step, Live::History, false)
                .ok()?;
            writer.timeout = budget;
            if writer.timeout.is_zero() {
                return None;
            }
            let measured = writer
                .check(model, history, step, &written, progress, &mut notes)
                .ok()?;
            measured_count = measured_count.checked_add(1)?;
            match measured {
                verify::Outcome::Matches => {
                    if found.is_some() {
                        return None;
                    }
                    notes.push_coded(
                        Severity::Degraded,
                        subject,
                        "history/profile-selection-confirmed",
                        "The complete source shape confirmed the retained sketch profile selection",
                    );
                    found = Some((mapping, notes, source_id));
                }
                verify::Outcome::Differs(_) => {}
                verify::Outcome::Unverified(_) => return None,
            }
        }
        let (mut mapping, notes, source_id) = found?;
        let outcome = mapping
            .features
            .iter_mut()
            .find(|feature| feature.source_id.as_deref() == Some(source_id.as_str()))?;
        outcome.inferred = Some(dutchman_core::Inferred {
            selection: dutchman_core::InferredSelection::ProfileRegion,
            candidates: measured_count,
            matches: 1,
            against: dutchman_core::InferredAgainst::OriginalShape,
            deviation_nm: None,
        });
        Some((mapping, notes))
    }

    /// Retry fillets whose same-size edge groups SolidCraft may refuse one by one, with those
    /// groups merged into one blend ([`fillet_merge`]). The merged reading is kept only when the
    /// complete replay matches the source shape.
    fn confirm_merged_fillets(
        &self,
        model: &Model,
        step: &str,
        progress: Option<&dutchman_core::Progress<'_>>,
        source_losses: &[dutchman_core::Loss],
    ) -> Option<(history::Mapping, Report)> {
        if matches!(self.verification, Verification::Off) || self.memory_refusal().is_some() {
            return None;
        }
        let edits = fillet_merge::candidates(model);
        if edits.is_empty() {
            return None;
        }
        let mut candidate = model.clone();
        for (index, definition) in edits {
            candidate
                .ir
                .model
                .features
                .get_mut(index)?
                .evaluation
                .edit(|current, _| *current = definition);
        }
        let mut writer = self.clone();
        writer.timeout = self.timeout.min(Duration::from_secs(120));
        let mut notes = Report::default();
        let mut mapping = history::map_with_source_profile_check(
            &candidate,
            &mut notes,
            self.resolved_version(),
            self.sketches,
            &mut Measuring {
                writer: &writer,
                model: &candidate,
                step,
                progress,
            },
            progress,
            source_losses,
        );
        {
            let Ok(history) = &mut mapping.result else {
                return None;
            };
            if history.stop.is_some() || only_stored_geometry(&mapping.features) {
                return None;
            }
            history::base::restate(history, model).ok()?;
        }
        writer.prove_blends(&candidate, &mut mapping, step, progress).ok()?;
        let history = mapping.result.as_ref().ok()?;
        if history.stop.is_some() || !history.blends.is_empty() {
            return None;
        }
        let written = writer
            .history_design(model, history, step, Live::History, false)
            .ok()?;
        match writer
            .check(model, history, step, &written, progress, &mut notes)
            .ok()?
        {
            verify::Outcome::Matches => {
                notes.push_coded(
                    Severity::Degraded,
                    &model.name,
                    "history/fillet-groups-merged",
                    "Fillet edge groups of one size were rebuilt as one blend: SolidCraft refused them one by one and the merged blend matches the complete source shape",
                );
                Some((mapping, notes))
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        written: &[u8],
        progress: Option<&dutchman_core::Progress<'_>>,
        report: &mut Report,
    ) -> Result<verify::Outcome, Error> {
        let unavailable = |reason: String, report: &mut Report| {
            verify::record_unavailable(report, &model.name, &reason);
            verify::Outcome::Unverified(reason)
        };
        if let Some(why) = self.memory_refusal() {
            return Ok(unavailable(why, report));
        }
        let cli = match self.selected_evaluator(&self.verification) {
            Ok(cli) => cli,
            Err(why) => return Ok(unavailable(why.to_string(), report)),
        };
        let original = self.history_design(model, history, step, Live::Original, false)?;
        if let Some(why) = self.memory_refusal() {
            return Ok(unavailable(why, report));
        }
        let result = verify::compare_report(
            cli.as_ref(),
            self.timeout,
            written,
            &original,
            verify::Expected {
                solids: solid_bodies(model),
                sheets: sheet_bodies(model),
                single_body_regions: single_body_regions(model),
            },
            progress,
            model,
            work::TRANSPORT_STOP,
            report,
        );
        Ok(match result {
            verify::Outcome::Unverified(why) if history.pattern_replay_required => {
                verify::Outcome::Differs(format!(
                    "the pattern instance set could not be verified: {why}"
                ))
            }
            result => result,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn check_measurements(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        written: &[u8],
        progress: Option<&dutchman_core::Progress<'_>>,
        complete: bool,
    ) -> Result<verify::Outcome, Error> {
        if let Some(why) = self.memory_refusal() {
            return Ok(verify::Outcome::Unverified(why));
        }
        let cli = match self.selected_evaluator(&self.verification) {
            Ok(cli) => cli,
            Err(why) => return Ok(verify::Outcome::Unverified(why.to_string())),
        };
        let original = self.history_design(model, history, step, Live::Original, false)?;
        if let Some(why) = self.memory_refusal() {
            return Ok(verify::Outcome::Unverified(why));
        }
        let compare = if complete {
            verify::compare_complete
        } else {
            verify::compare_with_progress
        };
        let result = compare(
            cli.as_ref(),
            self.timeout,
            written,
            &original,
            verify::Expected {
                solids: solid_bodies(model),
                sheets: sheet_bodies(model),
                single_body_regions: single_body_regions(model),
            },
            progress,
            &model.name,
            work::TRANSPORT_STOP,
        );
        Ok(match result {
            // New inference must retain Unknown so an unmeasured candidate cannot be
            // treated as a nonmatch when proving uniqueness.
            verify::Outcome::Unverified(why) if history.pattern_replay_required && !complete => {
                verify::Outcome::Differs(format!(
                    "the pattern instance set could not be verified: {why}"
                ))
            }
            result => result,
        })
    }
}

/// The writer's SolidCraft measurements, as measured inference asks for them.
pub(crate) struct Measuring<'a, 'p> {
    pub(crate) writer: &'a SolidCraftWriter,
    pub(crate) model: &'a Model,
    pub(crate) step: &'a str,
    pub(crate) progress: Option<&'a dutchman_core::Progress<'p>>,
}

/// [`Measuring`] for a part with no geometry of its own: an inferred selection is measured
/// against the bodies the source stored after the feature. There is no final solid to compare
/// with, so a selection that only the final solid could confirm stays unknown.
pub(crate) struct MeasuringStored<H>(pub(crate) H);

impl<H: history::infer::Host> history::infer::Host for MeasuringStored<H> {
    fn bodies(&mut self, prefix: &history::History) -> Option<Vec<(String, verify::Placed)>> {
        self.0.bodies(prefix)
    }

    fn fit(
        &mut self,
        prefix: &history::History,
        stored: Option<&[verify::StoredBody]>,
        final_state: bool,
        compare: bool,
    ) -> history::infer::Fit {
        if final_state {
            return history::infer::Fit::Unknown;
        }
        self.0.fit(prefix, stored, false, compare)
    }

    fn fit_bounded(
        &mut self,
        prefix: &history::History,
        stored: Option<&[verify::StoredBody]>,
        final_state: bool,
        budget: Duration,
    ) -> history::infer::Fit {
        if final_state {
            return history::infer::Fit::Unknown;
        }
        self.0.fit_bounded(prefix, stored, false, budget)
    }
}

impl history::infer::Host for Measuring<'_, '_> {
    fn extent_fit(&mut self, prefix: &history::History, budget: Duration) -> history::infer::Fit {
        use history::infer::{Fit, Measure};
        let Ok(cli) = self.writer.selected_evaluator(&self.writer.verification) else {
            return Fit::Unknown;
        };
        let mut writer = self.writer.clone();
        writer.timeout = writer.timeout.min(budget);
        let bounded = std::sync::Arc::new(evaluator::Budgeted::new(cli, budget));
        writer.evaluator = Some(bounded.clone());
        let Ok(design) = writer.history_design(self.model, prefix, self.step, Live::History, false)
        else {
            return Fit::Unknown;
        };
        let outcome =
            writer.check_measurements(self.model, prefix, self.step, &design, self.progress, true);
        if let Some(why) = bounded.refusal() {
            return Fit::Exhausted(why);
        }
        match outcome {
            Ok(verify::Outcome::Matches) => {}
            Ok(verify::Outcome::Differs(why)) => return Fit::Differs(why),
            _ => return Fit::Unknown,
        }
        let remaining = budget;
        let Ok(cli) = writer.selected_evaluator(&writer.verification) else {
            return Fit::Unknown;
        };
        match verify::body_set_deviation(cli.as_ref(), remaining, &design, prefix.next_id) {
            Some(Ok(deviation)) => Fit::Matches(Measure {
                against: dutchman_core::InferredAgainst::OriginalShape,
                deviation: Some(deviation),
            }),
            Some(Err(why)) if why.contains("exhausted its work budget") => Fit::Exhausted(why),
            Some(Err(why)) => Fit::Differs(why),
            None => bounded
                .refusal()
                .map(Fit::Exhausted)
                .unwrap_or(Fit::Unknown),
        }
    }

    fn fit(
        &mut self,
        prefix: &history::History,
        stored: Option<&[verify::StoredBody]>,
        final_state: bool,
        compare: bool,
    ) -> history::infer::Fit {
        self.writer.profile_check(
            self.model,
            prefix,
            self.step,
            stored,
            final_state,
            compare,
            self.progress,
        )
    }

    fn fit_bounded(
        &mut self,
        prefix: &history::History,
        stored: Option<&[verify::StoredBody]>,
        final_state: bool,
        budget: Duration,
    ) -> history::infer::Fit {
        self.writer.bounded_profile_check(
            self.model,
            prefix,
            self.step,
            stored,
            final_state,
            budget,
            self.progress,
        )
    }

    fn bodies(&mut self, prefix: &history::History) -> Option<Vec<(String, verify::Placed)>> {
        let writer = self.writer;
        if writer.memory_refusal().is_some() {
            return None;
        }
        let cli = writer.selected_evaluator(&writer.verification).ok()?;
        let design = writer.history_design(self.model, prefix, self.step, Live::History, false).ok()?;
        match verify::replay_named(cli.as_ref(), writer.timeout, &design) {
            (verify::Outcome::Matches, Some(placed), Some(names)) if placed.len() == names.len() => {
                Some(names.into_iter().zip(placed).collect())
            }
            _ => None,
        }
    }

    fn regions(
        &mut self,
        prefix: &history::History,
        sketch: u64,
        budget: Duration,
    ) -> Option<usize> {
        self.writer
            .sketch_regions(self.model, prefix, self.step, sketch, budget)
    }
}

fn report_sketches(features: &[FeatureOutcome], report: &mut Report) {
    for feature in features.iter().filter(|f| {
        (f.kind == "sketch"
            || (f.kind == "spatial_sketch"
                && f.reason
                    .as_deref()
                    .is_some_and(|r| r.contains("not carried after replay failed"))))
            && (f.status == FeatureStatus::Blocked || f.reason.is_some())
    }) {
        report.push(
            Severity::Degraded,
            format!(
                "sketch \"{}\"",
                feature.name.as_deref().unwrap_or("Unnamed")
            ),
            if feature.status == FeatureStatus::Blocked {
                format!(
                    "sketch left out: {}",
                    feature
                        .reason
                        .as_deref()
                        .unwrap_or("its geometry is not resolved")
                )
            } else {
                feature.reason.clone().unwrap_or_default()
            },
        );
    }
}

/// How a design whose history is live ends: with the original geometry, unless the history
/// already is that geometry.
fn final_live(history: &history::History, model: &Model) -> Live {
    if history::base::whole(history, model) {
        Live::Whole
    } else {
        Live::History
    }
}

/// `history` ending at the last of its features whose id is in `after`, or `None` when that
/// is its last feature already (or none of them is in it).
fn through_last(history: &history::History, after: &[u64]) -> Option<history::History> {
    let last = history.features.iter().rposition(|feature| {
        feature
            .get("id")
            .and_then(Value::as_u64)
            .is_some_and(|id| after.contains(&id))
    })?;
    if last.saturating_add(1) >= history.features.len() {
        return None;
    }
    let mut prefix = history.clone();
    prefix.features.truncate(last.saturating_add(1));
    Some(prefix)
}

/// The reason a checkpoint walk stops at a feature whose checkpoint it could not check.
const CHECKPOINT_UNVERIFIED: &str = "source checkpoint could not be verified after this feature";

/// Cuts the history before its first selection needing complete replay confirmation.
/// False when it has none.
fn unconfirmed_stop(mapping: &mut history::Mapping) -> bool {
    let Some((source, why)) = mapping
        .result
        .as_ref()
        .ok()
        .and_then(history::History::first_unconfirmed)
    else {
        return false;
    };
    history::shorten(mapping, source, why);
    true
}

/// What a walk over the source's checkpoints looks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// Every checkpoint has to pass: the first that differs or cannot be checked ends it.
    Strict,
    /// The first difference, passing over checkpoints that cannot be checked.
    Divergence,
    /// The first difference after a feature with a recorded volume or face count.
    Measures,
}

/// What the walk over the recorded volumes and face counts found.
struct Measured {
    differs: Option<(usize, String)>,
    /// The features whose rebuilt bodies were compared with the recorded ones and agree,
    /// with the joints [`verify::merged_joints`] counts there.
    compared: std::collections::BTreeMap<u64, u64>,
}

/// Name each feature whose bodies first lack a face boundary the source recorded: the two
/// faces lie in one plane and SolidCraft shows them as one.
fn report_joined_faces(history: &history::History, report: &mut Report) {
    let mut before = 0;
    for feature in &history.features {
        let joints = feature
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|id| history.compared.get(&id));
        let Some(&joints) = joints else {
            continue;
        };
        if joints > before {
            let name = feature.get("name").and_then(Value::as_str).unwrap_or("?");
            report.push_coded(
                Severity::Info,
                name,
                "history/coplanar-faces-joined",
                &format!(
                    "SolidCraft joins coplanar faces the source keeps apart: {} face \
                     boundaries fewer after this feature, with the same volume and place",
                    joints - before
                ),
            );
        }
        before = joints;
    }
}

fn partial_summary(history: &history::History) -> String {
    format!(
        "history stopped at {} ({} of {} features rebuilt); the rest is the imported final shape",
        history.stop.as_deref().unwrap_or("a replay difference"),
        history.rebuilt(),
        history.needing()
    )
}

/// How many sheet bodies an assembly places, through its sub-assemblies, each as often as it
/// is placed.
fn placed_sheets(assembly: &dutchman_core::Assembly, depth: usize) -> usize {
    if depth > 64 {
        return 0;
    }
    assembly
        .placements
        .iter()
        .filter_map(|placement| assembly.parts.get(placement.part))
        .map(|part| {
            sheet_bodies(part).saturating_add(
                part.assembly
                    .as_ref()
                    .map_or(0, |inner| placed_sheets(inner, depth + 1)),
            )
        })
        .fold(0, usize::saturating_add)
}

/// How many of the model's bodies are sheets: surfaces, open by design.
fn sheet_bodies(model: &Model) -> usize {
    use cadmpeg_ir::topology::BodyKind;
    model
        .ir
        .geometry
        .bodies
        .iter()
        .filter(|body| {
            body.visible != Some(false) && matches!(body.kind, BodyKind::Sheet | BodyKind::General)
        })
        .count()
}

/// Whether the mapped timeline only retains bodies without a construction recipe.
fn only_stored_geometry(features: &[FeatureOutcome]) -> bool {
    features.iter().any(|f| f.status == FeatureStatus::Mapped)
        && features
            .iter()
            .all(|f| f.status != FeatureStatus::Mapped || f.kind == "stored_geometry")
}

/// The check of a design whose history mapped to no feature row, for `reason`. A source that
/// holds a history only in its design layer (CADIR v11) has features nothing rebuilt: that is
/// a stop, not a design without history.
fn unrebuilt(model: &Model, reason: String) -> Check {
    if design_history_to_rebuild(model) {
        Check::Flattened(reason)
    } else {
        Check::NotApplicable(reason)
    }
}

/// Whether `model` holds its feature history only in its design layer (CADIR v11), which
/// Dutchman does not map yet: the same test `history::map_into` refuses on.
pub(crate) fn design_only_history(model: &Model) -> bool {
    model.ir.model.features.is_empty()
        && !model.ir.design.features.is_empty()
        && !dutchman_core::design_history::without_design_history(&model.ir)
}

/// Whether a design-only history (see [`design_only_history`]) holds anything to rebuild. A
/// layer of stored solids alone (a base body), or of joints and component inserts, builds
/// nothing a history could: that is a design without history, not a stop.
pub(crate) fn design_history_to_rebuild(model: &Model) -> bool {
    if !design_only_history(model) {
        return false;
    }
    let Ok(rows) = serde_json::to_value(&model.ir.design.features) else {
        return true;
    };
    rows.as_array().into_iter().flatten().any(|row| {
        let kind = row
            .pointer("/definition/operation/kind")
            .and_then(Value::as_str)
            .unwrap_or("");
        !(kind == "stored"
            || kind.contains("joint")
            || kind.contains("insert")
            || kind.contains("occurrence"))
    })
}

/// Why nothing of a design's history is rebuilt, when cadmpeg decodes none of its features:
/// every one it keeps (suppressed ones and those SolidCraft needs none for aside) is in its
/// native form. The design converts as geometry, and the history is reported `flattened` with
/// this reason: the source has one, so it is a stop, not a design without history.
fn no_decoded_history(features: &[FeatureOutcome]) -> Option<String> {
    let kept: Vec<&FeatureOutcome> = features
        .iter()
        .filter(|f| matches!(f.status, FeatureStatus::Mapped | FeatureStatus::Blocked))
        .collect();
    let native = kept
        .iter()
        .all(|f| f.status == FeatureStatus::Blocked && f.kind == "native");
    (!kept.is_empty() && native).then(|| {
        format!(
            "no feature history cadmpeg decodes: {}",
            if kept.len() == 1 {
                "its one feature is kept in its native form".to_owned()
            } else {
                format!("its {} features are kept in their native form", kept.len())
            }
        )
    })
}

/// Whether `model` is a part holding parameters and nothing else: no features and no
/// geometry SolidCraft can import. It is a design of parameters other designs use, written
/// as a design of parameters alone.
fn parameters_only(model: &Model) -> bool {
    model.assembly.is_none()
        && model.ir.model.sketches.is_empty()
        && !model.ir.model.parameters.is_empty()
        && model.ir.model.features.is_empty()
        && matches!(step::restatable(model), Err(Error::NoGeometry(_)))
}

/// A neutral timeline that builds sketches and no solids or surfaces needs no STEP fallback.
/// Use the STEP planner: stored sketch geometry can include a sheet whose faces have no
/// writable bounds, as well as wire bodies. Neither supplies an imported body.
fn sketches_only(model: &Model) -> bool {
    use cadmpeg_ir::features::FeatureOperation;
    model.assembly.is_none()
        && model.source_step.is_none()
        && !model.ir.model.sketches.is_empty()
        && model.ir.model.features.iter().all(|feature| {
            feature.suppressed == Some(true)
                || matches!(
                    feature.evaluation.definition().operation(),
                    FeatureOperation::Sketch { .. }
                        | FeatureOperation::TreeNode { .. }
                        | FeatureOperation::DatumPrincipalPlane { .. }
                        | FeatureOperation::DatumPlane { .. }
                        | FeatureOperation::DatumOffsetPlane { .. }
                        | FeatureOperation::Native { .. }
                        // A reference image is presentation and builds no geometry.
                        | FeatureOperation::ReferenceImage { .. }
                )
        })
        && matches!(step::geometry_restatable(model), Err(Error::NoGeometry(_)))
}

/// Whether any part `assembly` places, at any depth, has geometry SolidCraft can import.
fn any_part(assembly: &dutchman_core::Assembly) -> bool {
    assembly.parts.iter().any(|part| match &part.assembly {
        Some(sub) => any_part(sub),
        None => step::restatable(part).is_ok(),
    })
}

/// A placement-only design may deliberately retain unavailable linked components.
fn geometry_free_assembly(model: &Model) -> bool {
    model.ir.geometry.bodies.is_empty()
        && model.assembly.as_ref().is_some_and(|assembly| {
            assembly.parts.iter().all(|part| {
                part.ir.geometry.bodies.is_empty()
                    && (part.assembly.is_none() || geometry_free_assembly(part))
            })
        })
}

/// What the report says when an assembly is written as one part by [`flattened_assembly`].
const FLATTENED_ASSEMBLY: &str = "the assembly's placed parts hold no geometry SolidCraft can \
    import, so the design's own bodies are written as one part without component placements";

/// `model` without its assembly, when the assembly places parts but none of them has geometry
/// SolidCraft can import while the design's own bodies do: those bodies are then written as
/// one part instead of failing the conversion.
fn flattened_assembly(model: &Model) -> Option<Model> {
    let assembly = model.assembly.as_ref()?;
    if assembly.placements.is_empty() || model.ir.geometry.bodies.is_empty() || any_part(assembly) {
        return None;
    }
    // Restating reads only the design's own geometry, never its assembly.
    step::restatable(model).ok()?;
    Some(Model {
        assembly: None,
        ..model.clone()
    })
}

/// Whether `model` is an assembly that places no parts, written as an empty design.
fn empty_assembly(model: &Model) -> bool {
    model
        .assembly
        .as_ref()
        .is_some_and(|assembly| assembly.placements.is_empty())
}

/// What the report says of a part that holds sketches and no solids or surfaces.
const SKETCHES_ONLY_NOTE: &str = "This part has only sketches; Dutchman wrote them as sketches.";

/// What writing an assembly that places no parts does.
fn empty_outcome() -> Outcome {
    Outcome {
        mode: Mode::Import,
        check: Check::NotApplicable("the assembly places no parts".to_owned()),
        features: Vec::new(),
    }
}

/// What writing a design of parameters alone does.
fn parameters_outcome(model: &Model) -> Outcome {
    Outcome {
        mode: Mode::Import,
        check: Check::NotApplicable(format!(
            "the design holds {} and no geometry",
            count(model.ir.model.parameters.len(), "parameter", "parameters")
        )),
        features: Vec::new(),
    }
}

/// `n` and the noun for one or for many.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// How many of the model's bodies are solids, each of which should have a volume.
pub(crate) fn expected_bodies(model: &Model) -> verify::Expected {
    verify::Expected {
        solids: solid_bodies(model).max(single_body_regions(model)),
        sheets: sheet_bodies(model),
        single_body_regions: single_body_regions(model),
    }
}

fn solid_bodies(model: &Model) -> usize {
    model
        .ir
        .geometry
        .bodies
        .iter()
        .filter(|body| body.kind == cadmpeg_ir::topology::BodyKind::Solid)
        .count()
}

/// Only one solid body gives an unambiguous owner for all imported regions.
/// Keep the ordinary per-piece comparison for mixed or multiple source bodies.
fn single_body_regions(model: &Model) -> usize {
    let geometry = &model.ir.geometry;
    match geometry.bodies.as_slice() {
        [body] if body.kind == cadmpeg_ir::topology::BodyKind::Solid => geometry
            .regions
            .iter()
            .filter(|region| region.body == body.id)
            .count(),
        _ => 0,
    }
}

impl SolidCraftWriter {
    /// Opens geometry written as an import in SolidCraft, when a SolidCraft CLI is found, and
    /// reports it as Degraded when SolidCraft shows less of it than the model holds: geometry
    /// that is wrong but opens would otherwise go unnoticed.
    fn check_import(
        &self,
        model: &Model,
        design: &[u8],
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
        evaluator: Option<&std::sync::Arc<dyn SolidCraftEvaluator>>,
    ) {
        let opened = self.check_geometry(
            design,
            expected_bodies(model),
            report,
            progress,
            &model.name,
            evaluator,
        );
        match opened {
            Some(opened) => missing::opened(model, &opened, report),
            None => missing::unchecked(model, report),
        }
    }

    /// Judges a part's history that SolidCraft verified. It matches the original, and the
    /// original itself may be incomplete.
    fn check_verified(
        &self,
        model: &Model,
        design: &[u8],
        report: &mut Report,
        evaluator: Option<&std::sync::Arc<dyn SolidCraftEvaluator>>,
    ) {
        if self.memory_refusal().is_some() {
            return;
        }
        if let Some(opened) =
            evaluator.and_then(|cli| verify::opened(cli.as_ref(), self.timeout, design))
        {
            missing::opened(model, &opened, report);
        }
    }

    /// Judges the parts of an assembly one by one, when the opened design leaves a doubt.
    /// Each distinct part is opened once, within the time of the opening check.
    fn check_parts(
        &self,
        assembly: &dutchman_core::Assembly,
        opened: Option<&verify::Opened>,
        report: &mut Report,
        evaluator: Option<&std::sync::Arc<dyn SolidCraftEvaluator>>,
    ) {
        let repeats = repeats::find(assembly);
        let mut parts = Vec::new();
        repeats::leaves(assembly, &repeats, &mut Vec::new(), &mut parts);
        parts.retain(|part| !part.ir.geometry.bodies.is_empty());
        let (Some(opened), Some(cli)) = (opened, evaluator) else {
            for part in parts {
                missing::unchecked(part, report);
            }
            return;
        };
        if !missing::parts_in_doubt(&parts, placed_sheets(assembly, 0), opened, report) {
            return;
        }
        let started = dutchman_core::time::Instant::now();
        let budget = self.opening_budget();
        for part in parts {
            // The original of a partly kept history was opened when the part was prepared.
            let judged = report
                .parts()
                .iter()
                .any(|known| known.name == part.name && matches!(known.check, Check::Partial(_)));
            if judged {
                continue;
            }
            let remaining = budget.saturating_sub(started.elapsed());
            if remaining.is_zero() || self.memory_refusal().is_some() {
                missing::unchecked(part, report);
                continue;
            }
            let mut notes = Report::default();
            let design = step::restate_for_imports(part, &mut notes)
                .and_then(|step| self.import_design(part, &step, None, &mut notes));
            match design {
                Ok(design) => {
                    match verify::opened(cli.as_ref(), self.timeout.min(remaining), &design) {
                        Some(opened) => missing::opened(part, &opened, report),
                        None => missing::unchecked(part, report),
                    }
                }
                // It could not be written, so the assembly lacks it.
                Err(_) => missing::left_out(part, report),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_geometry(
        &self,
        design: &[u8],
        expected: verify::Expected,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
        name: &str,
        evaluator: Option<&std::sync::Arc<dyn SolidCraftEvaluator>>,
    ) -> Option<verify::Opened> {
        if let Some(why) = self.memory_refusal() {
            report.push(Severity::Info, HISTORY, why);
            return None;
        }
        let cli = match evaluator
            .cloned()
            .map(Ok)
            .unwrap_or_else(|| self.selected_evaluator(&self.verification))
        {
            Ok(cli) => cli,
            // Report a CLI that was found but cannot check the design.
            Err(verify::NoCli::TooOld(why) | verify::NoCli::Blocked(why)) => {
                report.push_at(
                    Stage::SolidCraft,
                    Severity::Info,
                    GEOMETRY,
                    format!("not checked: {why}"),
                );
                return None;
            }
            Err(verify::NoCli::NotFound(_)) => return None,
        };
        if let Some(why) = self.memory_refusal() {
            report.push(Severity::Info, HISTORY, why);
            return None;
        }
        let _checking = progress.map(|p| {
            p.step(
                dutchman_core::StepKind::CheckingGeometry,
                Some(name),
                Some(self.timeout),
                Some(work::TRANSPORT_STOP),
            )
        });
        let (shown, opened) = verify::check_import(cli.as_ref(), self.timeout, design, expected);
        if expected.sheets > 0 && !matches!(shown, verify::Shown::Unchecked(_)) {
            report.push_at(
                Stage::SolidCraft,
                Severity::Info,
                GEOMETRY,
                format!(
                    "{} surface bod{} (sheets, open by design) not checked for a volume or a \
                     closed shell",
                    expected.sheets,
                    if expected.sheets == 1 { "y" } else { "ies" }
                ),
            );
        }
        match shown {
            verify::Shown::Whole => {}
            verify::Shown::Short(what) => {
                report.push_at(Stage::SolidCraft, Severity::Degraded, GEOMETRY, what);
            }
            verify::Shown::Unchecked(why) => {
                report.push_at(
                    Stage::SolidCraft,
                    Severity::Info,
                    GEOMETRY,
                    format!("not checked: {why}"),
                );
            }
        }
        opened
    }
}

impl SolidCraftWriter {
    fn write_design(
        &self,
        model: &Model,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Result<Vec<u8>, Error> {
        let recovered = step::recover_voids(model, report);
        let model = recovered.as_ref().unwrap_or(model);
        if self.import_only {
            report.mark_history_not_asked();
        }
        if let Some(document) = &model.openscad {
            let mut bytes = Vec::new();
            self.write_openscad(model, document, &mut bytes, report)?;
            return Ok(bytes);
        }
        if self.stands_up.is_none() {
            let writer = self.oriented(report);
            return writer.write_design(model, report, progress);
        }
        document::report_scoped_attributes(model, report);
        let _preparing = progress
            .filter(|_| model.assembly.is_none())
            .map(|p| p.stage_step(dutchman_core::StepKind::Preparing, Some(&model.name)));
        #[cfg(all(debug_assertions, not(target_family = "wasm")))]
        if model.assembly.is_none() {
            slow_part(&model.name);
        }
        if let Some(flat) = flattened_assembly(model) {
            report.push(Severity::Degraded, GEOMETRY, FLATTENED_ASSEMBLY);
            return self.write_design(&flat, report, progress);
        }
        report.set_threads(self.threads, 1);
        if empty_assembly(model) {
            report.push(
                Severity::Info,
                GEOMETRY,
                "none: the assembly places no parts",
            );
            let bytes =
                container::Container::empty().finish(&document::parameters_design(model, &[]))?;
            report.set_outcome(empty_outcome());
            let bytes = self.with_thumbnail(bytes, report);
            return Ok(bytes);
        }
        let final_evaluator = self.final_evaluator();
        if let Some(assembly) = &model.assembly {
            let bytes = assembly::write(self, model, assembly, report, progress)?;
            // Decoded Fusion tessellations are already in document coordinates.
            // Keep them at the design root: placing them inside the solid components
            // would apply those transforms a second time.
            let meshes = mesh::bodies(model, self.resolved_version());
            let bytes = if meshes.is_empty() {
                bytes
            } else {
                mesh::add_to_container(&bytes, model, &meshes, self.should_stand_up(), report)?
            };
            let bytes = self.check_opening(bytes, report, final_evaluator.as_ref())?;
            // Each part is placed any number of times, so only SolidCraft's own warnings count.
            let expected = verify::Expected {
                sheets: placed_sheets(assembly, 0),
                ..verify::Expected::default()
            };
            let opened = self.check_geometry(
                &bytes,
                expected,
                report,
                progress,
                &model.name,
                final_evaluator.as_ref(),
            );
            self.check_parts(assembly, opened.as_ref(), report, final_evaluator.as_ref());
            let bytes = self.with_images(model, bytes, report, final_evaluator.as_ref())?;
            let bytes = self.with_thumbnail(bytes, report);
            if let Some(p) = progress {
                p.finish_work((model.ir.model.features.len() as u64).max(1));
                p.end_assembly();
            }
            return Ok(bytes);
        }
        if mesh::only(model, self.resolved_version()) {
            let bodies = mesh::bodies(model, self.resolved_version());
            let mut doc = document::parameters_design(model, &[]);
            mesh::add_to_design(&mut doc, model, &bodies, self.should_stand_up(), report)?;
            let mut design = container::Container::empty();
            for body in &bodies {
                let (name, bytes) = mesh::blob(body);
                design.add_blob(&name, &bytes)?;
            }
            let bytes = design.finish(&doc)?;
            report.set_outcome(Outcome {
                mode: Mode::Import,
                check: Check::NotApplicable(
                    "the design holds mesh bodies, kept as they are; there is no history to replay"
                        .to_owned(),
                ),
                features: Vec::new(),
            });
            let bytes = self.check_opening(bytes, report, final_evaluator.as_ref())?;
            let bytes = self.with_thumbnail(bytes, report);
            return Ok(bytes);
        }
        if parameters_only(model) {
            let (params, _) = history::params::map(model, report);
            report.push(
                Severity::Info,
                GEOMETRY,
                format!(
                    "none: the design holds {} and no geometry",
                    count(params.len(), "parameter", "parameters")
                ),
            );
            let bytes = container::Container::empty()
                .finish(&document::parameters_design(model, &params))?;
            report.set_outcome(parameters_outcome(model));
            let bytes = self.with_images(model, bytes, report, final_evaluator.as_ref())?;
            let bytes = self.with_thumbnail(bytes, report);
            return Ok(bytes);
        }
        if sketches_only(model) {
            if self.import_only || !self.sketches {
                return Err(Error::NoGeometry("the design contains only sketches; enable sketches and editable history to convert it".to_owned()));
            }
            let mapping = history::map_with_sketches(model, report, self.resolved_version(), true);
            let history = mapping.result.map_err(Error::Encode)?;
            report.push(
                Severity::Info,
                GEOMETRY,
                "the design contains sketches and no bodies",
            );
            report.set_result_note(SKETCHES_ONLY_NOTE);
            report.push(Severity::Info, HISTORY, self.history_summary(&history));
            let bytes = self.history_design_report(
                model,
                &history,
                "",
                Live::Whole,
                self.should_stand_up(),
                report,
            )?;
            report.set_outcome(Outcome {
                mode: if history.stop.is_some() {
                    Mode::PartialHistory
                } else {
                    Mode::History
                },
                check: match &history.stop {
                    Some(reason) => {
                        let replay = match self.check_sketches(&bytes, final_evaluator.as_ref()) {
                            Check::Verified => "sketches replayed without errors or bodies".to_owned(),
                            Check::Partial(why) | Check::Differs(why) | Check::Unverified(why)
                            | Check::Flattened(why) | Check::NotApplicable(why) => why,
                        };
                        Check::Partial(format!("sketches retained; source history not supported yet: {reason}; {replay}"))
                    },
                    None => self.check_sketches(&bytes, final_evaluator.as_ref()),
                },
                features: mapping.features,
            });
            let bytes = self.with_images(model, bytes, report, final_evaluator.as_ref())?;
            let bytes = self.check_opening(bytes, report, final_evaluator.as_ref())?;
            let bytes = self.with_thumbnail(bytes, report);
            return Ok(bytes);
        }
        let step = match &model.source_step {
            // A STEP input goes to SolidCraft as it is: restating it would only lose detail.
            Some(text) => {
                report.push(
                    Severity::Info,
                    GEOMETRY,
                    "the STEP file is passed to SolidCraft as it is",
                );
                std::borrow::Cow::Borrowed(text.as_str())
            }
            None => std::borrow::Cow::Owned(step::restate_for_imports(model, report)?),
        };
        let (bytes, outcome) = if self.import_only {
            report.push(
                Severity::Info,
                HISTORY,
                format!("not written ({})", self.import_only_reason),
            );
            let outcome = Outcome {
                mode: Mode::Import,
                check: Check::NotApplicable(self.import_only_reason.clone()),
                features: Vec::new(),
            };
            let references = self.sketches.then(|| history::sketches(model, report).0);
            (
                self.import_design(model, &step, references.as_ref(), report)?,
                outcome,
            )
        } else {
            let mut history_report = Report::default();
            let mut mapping = history::map_with_source_profile_check(
                model,
                &mut history_report,
                self.resolved_version(),
                self.sketches,
                &mut Measuring {
                    writer: self,
                    model,
                    step: &step,
                    progress,
                },
                progress,
                report.losses(),
            );
            if let Ok(history) = &mut mapping.result {
                if let Err(why) = history::base::restate(history, model) {
                    mapping.result = Err(why);
                }
            }
            self.prove_blends(model, &mut mapping, &step, progress)?;
            self.confirm_recovered(model, &mut mapping, &step, &mut history_report, progress);
            let mut checked = None;
            if let Ok(history) = &mapping.result {
                if history.stop.is_none() && !only_stored_geometry(&mapping.features) {
                    let written =
                        self.history_design(model, history, &step, Live::History, false)?;
                    checked = Some(self.check(model, history, &step, &written, progress, report)?);
                }
            }
            if checked.is_none() || matches!(&checked, Some(verify::Outcome::Differs(_))) {
                if let Some((confirmed, notes)) =
                    self.confirm_historical_profile(model, &step, progress, report.losses())
                {
                    mapping = confirmed;
                    history_report = notes;
                    checked = Some(verify::Outcome::Matches);
                    if self.confirm_recovered(model, &mut mapping, &step, &mut history_report, progress)
                    {
                        checked = None;
                    }
                }
            }
            if checked.is_none() || matches!(&checked, Some(verify::Outcome::Differs(_))) {
                if let Some((merged, notes)) =
                    self.confirm_merged_fillets(model, &step, progress, report.losses())
                {
                    mapping = merged;
                    history_report = notes;
                    checked = Some(verify::Outcome::Matches);
                }
            }
            let partial_check = if let Some(verify::Outcome::Differs(why)) = &checked {
                Some(self.partial(
                    model,
                    &mut mapping,
                    &step,
                    Some(format!("replay differs ({why})")),
                    report,
                    progress,
                )?)
            } else if mapping.result.as_ref().is_ok_and(|h| h.stop.is_some()) {
                Some(self.partial(model, &mut mapping, &step, None, report, progress)?)
            } else {
                None
            };

            report_sketches(&mapping.features, report);
            let flat = |reason: String| Outcome {
                mode: Mode::Import,
                check: Check::Flattened(reason),
                features: mapping.features.clone(),
            };
            let helper_notes = history::helper_notes(&history_report);
            let written = match (&mapping.result, no_decoded_history(&mapping.features)) {
                (Err(_), Some(why)) => {
                    report.append(history_report);
                    report.push(Severity::Info, HISTORY, format!("not written: {why}"));
                    let outcome = Outcome {
                        mode: Mode::Import,
                        check: Check::Flattened(why),
                        features: mapping.features.clone(),
                    };
                    (
                        self.import_design(model, &step, Some(&mapping.references), report)?,
                        outcome,
                    )
                }
                (Err(reason), None) => {
                    report.append(history_report);
                    report.push(Severity::Info, HISTORY, format!("flattened: {reason}"));
                    let outcome = if mapping.features.is_empty() {
                        Outcome {
                            mode: Mode::Import,
                            check: unrebuilt(model, reason.clone()),
                            features: Vec::new(),
                        }
                    } else {
                        flat(reason.clone())
                    };
                    (
                        self.import_design(model, &step, Some(&mapping.references), report)?,
                        outcome,
                    )
                }
                (Ok(history), _) if history.stop.is_some() => {
                    report.append(history_report);
                    let check =
                        partial_check.unwrap_or_else(|| Check::Partial(partial_summary(history)));
                    if let Check::Partial(message) = &check {
                        report.push(Severity::Degraded, HISTORY, message);
                    }
                    let live = if self.writes_rest_visibly(history) {
                        Live::Partial
                    } else {
                        Live::PartialHidden
                    };
                    let written = self.history_design_report(
                        model,
                        history,
                        &step,
                        live,
                        self.should_stand_up(),
                        report,
                    )?;
                    // Check the visible original separately: hidden editable bodies also
                    // appear in SolidCraft's numerical eval result.
                    let original =
                        self.history_design(model, history, &step, Live::Original, false)?;
                    self.check_import(model, &original, report, progress, final_evaluator.as_ref());
                    (
                        written,
                        Outcome {
                            mode: Mode::PartialHistory,
                            check,
                            features: mapping.features.clone(),
                        },
                    )
                }
                (Ok(history), _) if only_stored_geometry(&mapping.features) => {
                    report.append(history_report);
                    let written = self.history_design(
                        model,
                        history,
                        &step,
                        final_live(history, model),
                        self.should_stand_up(),
                    )?;
                    let outcome = Outcome {
                        mode: Mode::Import,
                        check: Check::NotApplicable(history::base::STORED_SOLID.to_owned()),
                        features: mapping.features.clone(),
                    };
                    (written, outcome)
                }
                (Ok(history), _) => {
                    let written = self.history_design(
                        model,
                        history,
                        &step,
                        final_live(history, model),
                        self.should_stand_up(),
                    )?;
                    let summary = self.history_summary(history);
                    let written_as = |check| Outcome {
                        mode: Mode::History,
                        check,
                        features: mapping.features.clone(),
                    };
                    match checked.unwrap_or(verify::Outcome::Unverified("not checked".to_owned())) {
                        verify::Outcome::Matches => {
                            report.append(history_report);
                            report.push(
                                Severity::Info,
                                HISTORY,
                                format!("{summary}; verified against the original in SolidCraft"),
                            );
                            (written, written_as(Check::Verified))
                        }
                        verify::Outcome::Unverified(why)
                            if self.keep_unverified_history_hidden(history) =>
                        {
                            report.append(history_report);
                            let message = format!(
                                "{summary}; unverified: {why}; kept hidden beside the original, which stays the visible model"
                            );
                            report.push_at(
                                Stage::SolidCraft,
                                Severity::Degraded,
                                HISTORY,
                                &message,
                            );
                            let written = self.history_design_report(
                                model,
                                history,
                                &step,
                                Live::Unverified,
                                self.should_stand_up(),
                                report,
                            )?;
                            (
                                written,
                                Outcome {
                                    mode: Mode::PartialHistory,
                                    check: Check::Unverified(why),
                                    features: mapping.features.clone(),
                                },
                            )
                        }
                        verify::Outcome::Unverified(why) => {
                            report.append(history_report);
                            report.push_at(
                                Stage::SolidCraft,
                                Severity::Info,
                                HISTORY,
                                format!("{summary}; unverified: {why}"),
                            );
                            (written, written_as(Check::Unverified(why)))
                        }
                        verify::Outcome::Differs(why) => {
                            report.append(helper_notes);
                            let reason = format!("replay differs ({why})");
                            report.push(Severity::Info, HISTORY, format!("flattened: {reason}"));
                            (
                                self.import_design(
                                    model,
                                    &step,
                                    Some(&mapping.references),
                                    report,
                                )?,
                                flat(reason),
                            )
                        }
                    }
                }
            };
            let (bytes, mut outcome) = written;
            let flattened = mapping.result.is_err() || matches!(outcome.check, Check::Flattened(_));
            if flattened {
                output_links::retain(
                    &mut outcome.features,
                    &mapping.references.features,
                    document::FEATURE,
                );
            } else if let Ok(history) = &mapping.result {
                output_links::history(&mut outcome.features, history, 0);
            }
            (bytes, outcome)
        };
        drop(step);
        if outcome.mode == Mode::Import {
            self.check_import(model, &bytes, report, progress, final_evaluator.as_ref());
        } else if outcome.check == Check::Verified {
            self.check_verified(model, &bytes, report, final_evaluator.as_ref());
        } else if matches!(outcome.check, Check::Unverified(_)) {
            missing::unchecked(model, report);
        }
        state_tolerances(report, &outcome);
        report.set_outcome(outcome);
        // Mesh bodies beside the solids go in after the solids are checked: SolidCraft's
        // replay of the history holds the solids alone.
        let meshes = mesh::bodies(model, self.resolved_version());
        let bytes = if meshes.is_empty() {
            bytes
        } else {
            mesh::add_to_container(&bytes, model, &meshes, self.should_stand_up(), report)?
        };
        let bytes = self.with_images(model, bytes, report, final_evaluator.as_ref())?;
        let bytes = self.check_opening(bytes, report, final_evaluator.as_ref())?;
        let bytes = self.with_thumbnail(bytes, report);
        Ok(bytes)
    }
}

impl Writer for SolidCraftWriter {
    fn companion_files(&self, encoded: &[u8]) -> Result<Vec<(String, Vec<u8>)>, Error> {
        linked::companions(encoded)
    }

    fn extension(&self) -> &'static str {
        self.resolved_version().extension()
    }

    fn accepts_extension(&self, extension: &str) -> bool {
        ["sc", "solidcraft", "solvecraft"]
            .iter()
            .any(|suffix| extension.eq_ignore_ascii_case(suffix))
    }

    fn write(
        &self,
        model: &Model,
        out: &mut dyn std::io::Write,
        report: &mut Report,
    ) -> Result<(), Error> {
        self.write_with_progress(model, out, report, None)
    }

    fn write_with_progress(
        &self,
        model: &Model,
        out: &mut dyn std::io::Write,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Result<(), Error> {
        let mut builder = self.clone();
        builder.construction = true;
        // Verification settings must not change candidate/proof work or archive bytes.
        // Keep the established construction work limits; finite timeouts belong
        // only to verify_written after the archive has been completed.
        builder.timeout = DEFAULT_TIMEOUT;
        builder.opening_timeout = None;
        builder.construction_failure = std::sync::Arc::new(OnceLock::new());
        builder.detected_version = OnceLock::new();
        builder.memory_skip = std::sync::Arc::new(OnceLock::new());
        let built = verify::construction(|| builder.write_design(model, report, progress));
        // A completed fallback archive is still useful even if a construction
        // proof was unavailable. Fail only when no archive could be built.
        let bytes = match built {
            Ok(bytes) => bytes,
            Err(error) => {
                return Err(builder
                    .construction_failure
                    .get()
                    .map_or(error, |why| Error::Encode(why.clone())))
            }
        };
        if !self.construction {
            self.verify_written(model, &bytes, report, progress);
        }
        out.write_all(&bytes)
            .map_err(|err| Error::Encode(format!("cannot write the design: {err}")))
    }
}

/// Records the tolerances of a history check that ran: the history verified, partly kept, or
/// rebuilt and found to differ. Nothing is recorded when no replay was compared.
pub(crate) fn state_tolerances(report: &mut Report, outcome: &Outcome) {
    let compared = match &outcome.check {
        Check::Verified | Check::Partial(_) => true,
        Check::Flattened(reason) => reason.starts_with("replay differs ("),
        _ => false,
    };
    if outcome.mode != Mode::Import && compared {
        report.set_verification_tolerances(verification_tolerances());
    }
}

/// Mapped feature data shared with other output adapters. This is an internal workspace
/// interface, not the SolidCraft document format or a stable public API.
pub struct MappedHistory {
    /// Features in timeline order, or the first reason the history cannot be rebuilt.
    pub features: Result<Vec<Value>, String>,
    /// Resolved sketch rows, also when a later feature blocks the history.
    pub sketches: Vec<Value>,
    /// One mapping result per source feature.
    pub outcomes: Vec<FeatureOutcome>,
    /// The value of each parameter the features may name, as a quantity, by parameter name.
    pub parameter_values: std::collections::BTreeMap<String, String>,
}

/// Maps history without writing a container or running SolidCraft.
pub fn mapped_history(model: &Model, report: &mut Report) -> MappedHistory {
    let mut mapping = history::map(model, report, SolidCraftVersion::default());
    // Blends are proven only on SolidCraft's replay of the history before them.
    history::prove_blends(
        &mut mapping,
        |_, _, _| Err("only a SolidCraft design is replayed to find them".to_owned()),
        |_, _| history::infer::Fit::Unknown,
        |_, _, _| history::infer::Fit::Unknown,
    );
    for feature in &mut mapping.features {
        feature.output = Default::default();
    }
    MappedHistory {
        features: mapping.result.and_then(|history| match history.stop {
            Some(why) => Err(why),
            None => Ok(history.features),
        }),
        sketches: mapping.references.features,
        outcomes: mapping.features,
        parameter_values: parameter_values(model, &mapping.references.params),
    }
}

/// The value of each parameter in `params` (the rows the mapped history names), as a quantity:
/// a source parameter's solved value, a literal expression as written, and a negated parameter
/// as the negation of its value.
fn parameter_values(
    model: &Model,
    params: &[serde_json::Value],
) -> std::collections::BTreeMap<String, String> {
    let mut values = history::params::values(model);
    for row in params {
        let (Some(name), Some(expr)) = (
            row.get("name").and_then(serde_json::Value::as_str),
            row.get("expr").and_then(serde_json::Value::as_str),
        ) else {
            continue;
        };
        if values.contains_key(name) {
            continue;
        }
        let expr = expr.trim();
        let value = match expr.strip_prefix('-').map(str::trim) {
            Some(negated) => {
                values
                    .get(negated)
                    .map(|value| match value.trim().strip_prefix('-') {
                        Some(positive) => positive.trim().to_owned(),
                        None => format!("-{}", value.trim()),
                    })
            }
            None if expr.starts_with(|c: char| c.is_ascii_digit() || c == '.') => {
                Some(expr.to_owned())
            }
            None => None,
        };
        if let Some(value) = value {
            values.insert(name.to_owned(), value);
        }
    }
    values
}

/// Restates geometry with the existing guarded STEP encoder, for output adapters that
/// preserve the original beside rebuilt features.
pub fn restate_step(model: &Model, report: &mut Report) -> Result<String, Error> {
    step::restate(model, report)
}

#[cfg(test)]
mod extension_tests {
    use super::*;

    #[test]
    fn target_release_selects_the_default_but_accepts_all_design_suffixes() {
        for (target, extension) in [
            ("0.18.2", "solidcraft"),
            ("0.25.0", "solidcraft"),
            ("0.25.1", "sc"),
        ] {
            let writer = SolidCraftWriter::new().target_version(Some(target.parse().unwrap()));
            assert_eq!(writer.extension(), extension);
            for suffix in ["sc", "SC", "solidcraft", "SOLVECRAFT"] {
                assert!(writer.accepts_extension(suffix));
            }
            assert!(!writer.accepts_extension("step"));
        }
        let newest = SolidCraftWriter::new().target_version(Some(SolidCraftVersion::default()));
        assert_eq!(newest.extension(), "sc");
    }
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    #[test]
    fn a_post_read_skip_is_sticky_and_keeps_unverified_history_hidden() {
        let writer =
            SolidCraftWriter::new().history_check_memory(9_000_000_000, Some(2_000_000_000));
        assert_eq!(
            writer.history_check_skipped(),
            Some((9_000_000_000, 2_000_000_000))
        );
        assert_eq!(
            writer.memory_refusal().as_deref(),
            Some("History check skipped: needs about 9.0 GB, 2.0 GB free")
        );
        assert!(writer.keep_unverified_hidden());
        // Current host headroom cannot undo the decision made for this design.
        assert!(writer.memory_refusal().is_some());
    }

    #[test]
    fn a_check_rechecks_free_memory_before_replay() {
        assert!(SolidCraftWriter::new().memory_refusal().is_none());
        let writer = SolidCraftWriter::new().history_check_memory(u64::MAX, None);
        if dutchman_core::available_memory().is_some() {
            assert!(writer.memory_refusal().is_some());
            assert!(writer.history_check_skipped().is_some());
        }
        let fits = SolidCraftWriter::new().history_check_memory(0, Some(0));
        assert!(fits.memory_refusal().is_none());
        assert!(!fits.keep_unverified_hidden());
    }
}

#[cfg(test)]
mod proof_prefix_tests {
    use super::*;

    #[test]
    fn a_blend_proof_replays_only_through_its_last_step() {
        let history = history::History {
            features: (1..=4)
                .map(|id| serde_json::json!({"id": id, "type": "extrude"}))
                .collect(),
            ..history::History::default()
        };
        let ids = |history: &history::History| -> Vec<u64> {
            history
                .features
                .iter()
                .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
                .collect()
        };
        assert_eq!(ids(&through_last(&history, &[1, 2]).unwrap()), [1, 2]);
        assert_eq!(ids(&through_last(&history, &[3]).unwrap()), [1, 2, 3]);
        // Already the whole history, or no step in it: nothing to trim.
        assert!(through_last(&history, &[4, 1]).is_none());
        assert!(through_last(&history, &[9]).is_none());
    }
}

#[cfg(test)]
mod mesh_only_tests {
    use super::*;

    /// A model whose only geometry is a mesh is written as a design of one mesh body.
    #[test]
    fn a_mesh_only_model_writes_its_mesh_body() {
        use cadmpeg_ir::math::Point3;
        use cadmpeg_ir::tessellation::{Tessellation, TessellationId, TessellationMesh};
        let point = |x: f64, y: f64, z: f64| Point3 { x, y, z };
        let mesh = TessellationMesh::List {
            vertices: vec![
                point(0.0, 0.0, 0.0),
                point(10.0, 0.0, 0.0),
                point(0.0, 10.0, 0.0),
                point(0.0, 0.0, 10.0),
            ],
            triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
        };
        let mut ir = cadmpeg_ir::CadIr::empty();
        ir.model.tessellations.push(
            Tessellation::new(
                TessellationId::mint("f3d:model:tessellation#1").unwrap(),
                mesh,
                Vec::new(),
            )
            .unwrap(),
        );
        let model = Model {
            ir,
            fidelity: None,
            name: "mesh".to_owned(),
            source_file: Some("mesh.f3d".to_owned()),
            assembly: None,
            source_step: None,
            configuration_geometry: Default::default(),
            merge_bodies: false,
            openscad: None,
        };
        let mut out = Vec::new();
        let mut report = Report::default();
        let result = SolidCraftWriter::default().write(&model, &mut out, &mut report);
        result.unwrap();
        assert!(!out.is_empty());
        assert!(report.losses().iter().any(|row| row
            .to_string()
            .contains("mesh kept as a mesh body (4 triangles)")));
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(out)).unwrap();
        let document: serde_json::Value =
            serde_json::from_reader(archive.by_name("document.json").unwrap()).unwrap();
        assert_eq!(document["features"][0]["type"], "mesh_import");
        let part = document["features"][0]["meshes"][0]["mesh_blob"]
            .as_str()
            .unwrap();
        assert!(part.starts_with("blobs/") && part.ends_with(".mesh"));
        assert!(archive.by_name(part).is_ok());
    }
}

#[cfg(test)]
mod reuse_tests;

#[cfg(test)]
mod checkpoint_tests;

#[cfg(test)]
mod determinism_tests;

#[cfg(test)]
mod measuring_stored_tests {
    use super::{history, verify, MeasuringStored};
    use history::infer::{Fit, Host, Measure};

    struct Always(usize);

    impl Host for Always {
        fn fit(
            &mut self,
            _: &history::History,
            _: Option<&[verify::StoredBody]>,
            _: bool,
            _: bool,
        ) -> Fit {
            self.0 += 1;
            Fit::Matches(Measure {
                against: dutchman_core::InferredAgainst::StoredBodies,
                deviation: None,
            })
        }
    }

    #[test]
    fn a_part_without_geometry_confirms_only_against_stored_bodies() {
        let mut host = MeasuringStored(Always(0));
        let history = history::History::default();
        assert!(matches!(
            host.fit(&history, None, false, false),
            Fit::Matches(_)
        ));
        // No final solid exists to compare with: never asked, never confirmed.
        assert!(matches!(host.fit(&history, None, true, false), Fit::Unknown));
        let budget = std::time::Duration::from_secs(1);
        assert!(matches!(
            host.fit_bounded(&history, None, true, budget),
            Fit::Unknown
        ));
        assert_eq!(host.0 .0, 1);
    }
}
