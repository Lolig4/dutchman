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

#[cfg(not(target_family = "wasm"))]
mod answers;
mod assembly;
mod bridged;
mod canvas;
// Advisory comparisons include native CLI snapshots; conversion checks use the evaluator.
#[cfg(not(target_family = "wasm"))]
pub mod compare;
mod container;
mod document;
pub mod drawing;
mod empty_bodies;
mod evaluator;
mod face_planes;
mod linked;
mod memo;
mod mesh;
mod missing;
mod opening;
mod openscad;
mod output_links;
mod picks;
mod region_picks;
mod work;
mod written_verification;
#[cfg(not(target_family = "wasm"))]
pub use evaluator::CliEvaluator;
pub use evaluator::SolidCraftEvaluator;
mod fillet_merge;
#[cfg(test)]
mod historical_profiles;
mod history;
mod onshape_rows;
mod placements;
mod repeats;
mod replay;
#[cfg(not(target_family = "wasm"))]
mod session;
mod source_params;
mod step;
mod survey;
mod tolerances;
pub use tolerances::report as verification_tolerances;
#[cfg(test)]
mod testing;
mod thumbnail;
mod verdicts;
mod verify;
pub use verdicts::{FeatureVerdict, PartVerdicts, Verdict};

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::time::Duration;

use dutchman_core::design_history::states::measures::{DesignStates, StoredStep};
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
    /// The source features whose given profile a replay contradicted, to be read from the
    /// recorded bodies instead.
    contradicted: std::collections::BTreeSet<String>,
    /// Read the edge groups of one size of a fillet as one ([`fillet_merge`]).
    merge_fillets: bool,
    /// The source fillets to write without tangent chain.
    unchained: std::collections::BTreeMap<String, history::bridge::Bridge>,
    /// The arrangement of the edge sets of these source fillets.
    arranged: std::collections::BTreeMap<String, usize>,
    /// The source features whose recorded result is imported in their place.
    bridges: std::sync::Arc<std::collections::BTreeMap<String, history::bridge::Bridge>>,
    /// Every step that can't be rebuilt is looked for, not only the first.
    survey: Option<survey::Survey>,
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
            contradicted: Default::default(),
            merge_fillets: false,
            unchained: Default::default(),
            arranged: Default::default(),
            bridges: Default::default(),
            survey: None,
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
        // Off applies to construction proofs as well as saved-design checks, including
        // hosts supplied by the caller. Refuse before discovery or version probing.
        if matches!(verification, Verification::Off) {
            return Err(NoCli::NotFound("verification turned off".to_owned()));
        }
        if let Some(evaluator) = &self.evaluator {
            return Ok(self.guard_evaluator(evaluator.clone()));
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
        self.keep_unverified_hidden()
            || history.topological_replay_required
            || history.native_loft_replay_required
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
        let summary = history.counted();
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
            let left_out = (model.ir.design.sketches.len()
                + onshape_rows::rows(model, "sketches").len())
            .saturating_sub(kept);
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
            // Linked-root originals need explicit names even without appearance overrides.
            let namespace_original = live == Live::Partial
                && history.stop.as_deref().is_some_and(|reason| {
                    reason.contains("cross-root") || reason.contains("multiple modeling timelines")
                })
                && model
                    .ir
                    .design
                    .scopes
                    .iter()
                    .any(|scope| scope.roots.len() > 1);
            let mut looks = history::imported(model, step, report, namespace_original)?;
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
            if namespace_original {
                looks.namespace_import_bodies(&model.name);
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
                    |_, _, _, _| Ok(history::infer::Fit::Unknown),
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
        // The steps before a blend whose proof may need the circles its edges lie on. A chamfer of
        // two setbacks looks past them.
        let mut circles = std::collections::BTreeSet::new();
        let mut everywhere = false;
        // All containment replays share a fixed evaluator-call allowance.
        let containment = work::Budget::calls(self.timeout, "outside-cut containment");
        history::prove_blends(
            mapping,
            |history, after, faces| {
                if history
                    .blends
                    .iter()
                    .any(|pending| pending.needs_circle_carriers())
                {
                    circles.extend(after.iter().copied());
                    everywhere |= history.blends.iter().any(|pending| pending.is_unequal());
                }
                let circles = everywhere || after.iter().any(|id| circles.contains(id));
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
            |history, id, final_state, outside| {
                use history::infer::{Fit, Measure};
                let cli = self
                    .selected_evaluator(&self.verification)
                    .map_err(|_| "result verification is unavailable".to_owned())?;
                let prefix = through_last(history, &[id]);
                let prefix = prefix.as_ref().unwrap_or(history);
                let contained = |history: &mut history::History| {
                    self.outside_contained(model, history, id, step, cli.clone(), &containment)
                };
                if !final_state && !history.stored_bodies.contains_key(&id) {
                    let agrees = history.stored_results.get(&id).map(|stored| {
                        self.agrees_with_result(model, prefix, step, cli.as_ref(), stored)
                    });
                    return result_proof(agrees, outside, || contained(history));
                }
                let finished = final_state
                    .then(|| self.finished(model, prefix, step).ok().flatten())
                    .flatten();
                let prefix = finished.as_ref().unwrap_or(prefix);
                let design = self
                    .history_design(model, prefix, step, Live::History, false)
                    .map_err(|_| "the result could not be prepared for verification".to_owned())?;
                if final_state {
                    let _measuring = progress.map(|p| p.measuring());
                    return match self
                        .check_measurements(model, prefix, step, &design, progress, false)
                    {
                        Ok(verify::Outcome::Matches) => Ok(Fit::Matches(Measure {
                            against: dutchman_core::InferredAgainst::OriginalShape,
                            deviation: None,
                        })),
                        Ok(verify::Outcome::Differs(why)) => Ok(Fit::Differs(why)),
                        Ok(verify::Outcome::Unverified(why)) => {
                            // A recorded body outranks containment, so it must not be skipped.
                            if outside && !history.stored_bodies.contains_key(&id) {
                                contained(history)
                            } else {
                                Err(why)
                            }
                        }
                        Err(_) => {
                            Err("the final solid could not be prepared for comparison".to_owned())
                        }
                    };
                }
                let stored = history
                    .stored_bodies
                    .get(&id)
                    .ok_or("no recorded result body at this step")?;
                let (outcome, bodies) = verify::replay(cli.as_ref(), self.timeout, &design);
                match outcome {
                    verify::Outcome::Matches => {}
                    verify::Outcome::Differs(why) | verify::Outcome::Unverified(why) => {
                        return Err(why);
                    }
                }
                if outside {
                    verify::outside_bodies_match(stored, bodies.as_deref())?;
                    return Ok(Fit::Matches(Measure {
                        against: dutchman_core::InferredAgainst::StoredBodies,
                        deviation: None,
                    }));
                }
                if verify::bodies_match(Some(stored), bodies.as_deref()) {
                    Ok(Fit::Matches(Measure {
                        against: dutchman_core::InferredAgainst::StoredBodies,
                        deviation: None,
                    }))
                } else {
                    Err(
                        verify::bodies_differ(Some(stored), bodies.as_deref()).unwrap_or_else(
                            || {
                                if stored.is_empty() {
                                    "no recorded result body at this step".to_owned()
                                } else if let Some(bodies) = &bodies {
                                    if bodies.iter().any(|body| body.center.is_none()) {
                                        "a replayed result body has no measured center".to_owned()
                                    } else {
                                        "a replayed result body has no measured size".to_owned()
                                    }
                                } else {
                                    "no replayed result bodies are available".to_owned()
                                }
                            },
                        ),
                    )
                }
            },
        );
        if failure.is_none() {
            history::link_projections(mapping, |history, after, script| {
                if let Some(why) = self.memory_refusal() {
                    return Err(why);
                }
                let cli = self
                    .selected_evaluator(&self.replay)
                    .map_err(|why| why.to_string())?;
                let prefix = through_last(history, after);
                let history = prefix.as_ref().unwrap_or(history);
                let design = self
                    .history_design(model, history, step, Live::History, false)
                    .map_err(|err| err.to_string())?;
                cli.run(&design, script, remaining, "projection")
            });
        }
        if let Some(err) = failure {
            return Err(err);
        }
        if let Ok(history) = &mapping.result {
            match self.finished(model, history, step) {
                Ok(Some(finished)) => mapping.result = Ok(finished),
                Ok(None) => {}
                // The bodies stay, and the final comparison says that there are too many.
                Err(why) => mapping.notes.push_coded(
                    Severity::Degraded,
                    model.name.as_str(),
                    "history/moved-body-unconfirmed",
                    why,
                ),
            }
        }
        Ok(())
    }

    /// The complete `history` as it ends: without the bodies the source moves into other
    /// components or has there from the start, which a step at its end takes away. `None` where
    /// there are none, or where it is not complete; `Err` where a moved body could not be told for certain among those the
    /// history ends with, so that none is taken away.
    fn finished(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
    ) -> Result<Option<history::History>, String> {
        use history::moved;
        if step.is_empty()
            || history.stop.is_some()
            || history.taken_out.is_some()
            || self.memory_refusal().is_some()
            || !VersionGate::RemoveBody.supported(self.resolved_version())
        {
            return Ok(None);
        }
        let mut recorded = moved::recorded(model);
        recorded.retain(|body| !moved::handed_on(&history.named_bodies, &body.id));
        if recorded.is_empty() {
            return Ok(None);
        }
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return Ok(None);
        };
        let count = recorded.len();
        let moved: Vec<(String, verify::StoredBody)> = recorded
            .into_iter()
            .filter_map(|body| {
                let text = history::base::recorded_alone(model, &body)?;
                let alone = self.measure_alone(model, cli.as_ref(), &text)?;
                Some((body.id, verify::StoredBody::measured(&alone)?))
            })
            .collect();
        let design = self
            .history_design(model, history, step, Live::History, false)
            .map_err(|why| why.to_string())?;
        let (verify::Outcome::Matches, Some(mut placed), Some(names)) =
            verify::replay_named(cli.as_ref(), self.timeout, &design)
        else {
            // A replay that fails is the matter of the checks after this.
            return Ok(None);
        };
        let stored: Vec<verify::StoredBody> = moved.iter().map(|(_, body)| *body).collect();
        // Without an answer the faces keep SolidCraft's own count.
        let _ =
            verify::joined::recount_each(cli.as_ref(), self.timeout, &design, &stored, &mut placed);
        let held: Vec<(String, verify::Placed)> = names.into_iter().zip(placed).collect();
        let found = moved::pair(&moved, &history.named_bodies, &held);
        let mut open: Vec<&str> = found
            .iter()
            .filter_map(|one| one.as_ref().err().copied())
            .collect();
        if moved.len() < count {
            open.push("a recorded one could not be measured");
        }
        let names: Vec<String> = found.iter().flatten().cloned().collect();
        let left = held.len().saturating_sub(names.len());
        let final_bodies = solid_bodies(model).saturating_add(sheet_bodies(model));
        if let (Some(why), true) = (open.first(), left > final_bodies) {
            return Err(format!(
                "the source has {count} bodies of this history in other components, and \
                 {} of them could not be told among the rebuilt ones: {why}",
                count.saturating_sub(names.len())
            ));
        }
        if names.is_empty() {
            return Ok(None);
        }
        let mut finished = history.clone();
        finished.take_out(&names);
        finished.elsewhere = moved
            .iter()
            .zip(&found)
            .filter_map(|((id, _), name)| Some((id.clone(), name.as_ref().ok()?.clone())))
            .collect();
        Ok(Some(finished))
    }

    /// Whether the replay of `prefix` holds exactly the bodies `stored`, which a Fusion design
    /// keeps after its last feature: as many, with the same boxes, volumes and face counts.
    fn agrees_with_result(
        &self,
        model: &Model,
        prefix: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        stored: &[verify::StoredBody],
    ) -> Result<(), String> {
        let design = self
            .history_design(model, prefix, step, Live::History, false)
            .map_err(|_| "the result could not be prepared for verification".to_owned())?;
        let (outcome, mut bodies) = verify::replay(cli, self.timeout, &design);
        if let verify::Outcome::Differs(why) | verify::Outcome::Unverified(why) = outcome {
            return Err(why);
        }
        if let Some(bodies) = &mut bodies {
            if !verify::joined::recount(cli, self.timeout, &design, stored, bodies) {
                return Err(verify::joined::UNCOUNTED.to_owned());
            }
        }
        verify::outside_bodies_match(stored, bodies.as_deref()).map_err(|_| {
            "its result differs from the bodies the source stores at this step".to_owned()
        })?;
        match verify::profile_bodies_differ(Some(stored), bodies.as_deref()) {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }

    /// Proves an estimated outside-cut region without a recorded result: the bodies before the
    /// cut, measured on SolidCraft's replay, lie inside the region, so nothing is left outside it.
    fn outside_contained(
        &self,
        model: &Model,
        history: &mut history::History,
        id: u64,
        step: &str,
        cli: std::sync::Arc<dyn evaluator::SolidCraftEvaluator>,
        work: &work::Budget,
    ) -> Result<history::infer::Fit, String> {
        let unprepared = |_| "the result could not be prepared for verification".to_owned();
        let missing = "no recorded result body at this step";
        let budget = self.timeout;
        let cli = evaluator::Counted {
            evaluator: cli.as_ref(),
            work,
        };
        let at = history
            .features
            .iter()
            .position(|feature| feature.get("id").and_then(Value::as_u64) == Some(id))
            .ok_or(missing)?;
        let cut = history.features.get(at).ok_or(missing)?;
        let bounds = cut.get(history::OUTSIDE_BOUNDS).ok_or(missing)?;
        let mut prefix = history.clone();
        prefix.features.truncate(at);
        let design = self
            .history_design(model, &prefix, step, Live::History, false)
            .map_err(unprepared)?;
        let (outcome, bodies, names) = verify::replay_named(&cli, budget, &design);
        if let verify::Outcome::Differs(why) | verify::Outcome::Unverified(why) = outcome {
            return Err(why);
        }
        let proof = verify::outside_contained(
            bounds,
            cut.get(history::OUTSIDE_TARGETS),
            bodies.as_deref(),
            names.as_deref(),
        );
        match proof {
            Err(why) if why == verify::OUTSIDE_TOO_SMALL => {
                history::rebuild_outside(
                    history,
                    at,
                    bodies
                        .as_deref()
                        .ok_or("the outside cut has no measured input body")?,
                )?;
                let cut = history.features.get(at).ok_or(missing)?;
                verify::outside_contained(
                    cut.get(history::OUTSIDE_BOUNDS).ok_or(missing)?,
                    cut.get(history::OUTSIDE_TARGETS),
                    bodies.as_deref(),
                    names.as_deref(),
                )?;
            }
            other => other?,
        }
        let mut prefix = history.clone();
        prefix.features.truncate(at.saturating_add(1));
        let design = self
            .history_design(model, &prefix, step, Live::History, false)
            .map_err(unprepared)?;
        match verify::replay(&cli, budget, &design).0 {
            verify::Outcome::Matches => Ok(history::infer::Fit::Matches(history::infer::Measure {
                against: dutchman_core::InferredAgainst::StoredBodies,
                deviation: None,
            })),
            verify::Outcome::Differs(why) | verify::Outcome::Unverified(why) => Err(why),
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
        let mut failed = self.unrebuilt_step(model, history, step, progress);
        if let Some((source, ..)) = failed {
            if self.split_source_fillet(model, mapping, source, step, report, progress) {
                return self.confirm_recovered(model, mapping, step, report, progress);
            }
        }
        if let (Some((source, ..)), Ok(history)) = (&failed, &mapping.result) {
            if let Some(found) = self.regroup_deletes(model, history, *source, step, progress) {
                report.push_coded(
                    Severity::Degraded,
                    model.name.as_str(),
                    "history/delete-faces-regrouped",
                    &found.note,
                );
                for (row, id, said) in found.rows {
                    if let Some(outcome) = mapping.features.get_mut(row) {
                        outcome.output.ids = vec![id];
                        outcome.reason = Some(said);
                    }
                }
                mapping.result = Ok(found.history);
                return self.confirm_recovered(model, mapping, step, report, progress);
            }
        }
        let Ok(history) = &mapping.result else {
            return false;
        };
        let (code, source, why, cause) = match failed.take() {
            Some((source, why, cause)) => ("history/recovered-profile-refused", source, why, cause),
            None => {
                let walked = self.unmatched_measures(model, history, step);
                if let Ok(history) = &mut mapping.result {
                    history.compared = walked.compared;
                    // Each kept removal has passed `not_removed` above.
                    history.confirmed_removals = history.removals.keys().copied().collect();
                }
                if let Some(&(source, _)) = walked.differs.as_ref() {
                    if self.split_source_fillet(model, mapping, source, step, report, progress) {
                        return self.confirm_recovered(model, mapping, step, report, progress);
                    }
                }
                let Ok(history) = &mut mapping.result else {
                    return false;
                };
                match walked.differs {
                    Some((source, why)) => (
                        "history/body-mismatch",
                        source,
                        why,
                        Some(history::bridge::Cause::Differs),
                    ),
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
        match cause {
            Some(cause) => history::shorten_for(mapping, source, why, cause),
            None => history::shorten(mapping, source, why),
        }
        true
    }

    /// The bodies recorded after the source feature `feature` as SolidCraft holds each, imported
    /// alone. One it cannot measure is left out.
    fn recorded_bodies(&self, model: &Model, feature: &str) -> Vec<verify::Placed> {
        /// The most bodies of one step that are measured.
        const MOST: usize = 16;
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return Vec::new();
        };
        let states = dutchman_core::design_history::states::StateIndex::new(&model.ir);
        let nests = states.recorded(feature).map(|recorded| recorded.after);
        let nests = nests
            .filter(|nests| nests.len() <= MOST)
            .unwrap_or_default();
        nests
            .into_iter()
            .filter_map(|nest| {
                let (id, records) = (&nest.id, nest.records);
                let text =
                    history::base::recorded_step("recorded body", "recorded", model, id, records);
                self.measure_alone(model, cli.as_ref(), &text.ok()?)
            })
            .collect()
    }

    /// The recorded body `id` after the source feature `feature` as SolidCraft holds it, imported
    /// alone.
    fn recorded_body(&self, model: &Model, feature: &str, id: &str) -> Option<verify::Placed> {
        let cli = self.selected_evaluator(&self.verification).ok()?;
        let states = dutchman_core::design_history::states::StateIndex::new(&model.ir);
        let nests = states.bodies_after(feature)?;
        let nest = nests.iter().find(|nest| nest.id == id)?;
        let text = history::base::recorded_alone(model, nest)?;
        self.measure_alone(model, cli.as_ref(), &text)
    }

    /// Takes the source's own state after each step as what the replay has to match. A body
    /// the reader cannot place, such as one with free-form faces, is measured by SolidCraft from
    /// the state's own shape, imported alone, as the replayed one is measured.
    fn complete_stored(
        &self,
        model: &Model,
        mapping: &mut history::Mapping,
        stored: &DesignStates<'_>,
    ) {
        /// A pattern repeats its bodies in every later state; each shape is measured once.
        const MOST_IMPORTS: usize = 256;
        let cli = self.selected_evaluator(&self.verification).ok();
        let states = dutchman_core::design_history::states::StateIndex::new(&model.ir);
        let mut after = std::collections::BTreeMap::new();
        let mut measured = std::collections::BTreeMap::new();
        history::stored_states::complete(mapping, stored, model, |feature, body| {
            let cli = cli.as_ref()?;
            let bodies = after
                .entry(feature.to_owned())
                .or_insert_with(|| states.bodies_after(feature).unwrap_or_default());
            let nest = bodies.iter().find(|nest| nest.id == body)?;
            let text = history::base::recorded_alone(model, nest)?;
            if let Some(known) = measured.get(&text) {
                return *known;
            }
            if measured.len() >= MOST_IMPORTS || self.memory_refusal().is_some() {
                return None;
            }
            let found = self
                .measure_alone(model, cli.as_ref(), &text)
                .and_then(|body| verify::StoredBody::measured(&body));
            measured.insert(text, found);
            found
        });
    }

    /// The history that imports the exact STEP body `text` and nothing else, as feature 1.
    fn alone(text: &str) -> history::History {
        history::History {
            features: vec![serde_json::json!({
                "id": 1, "name": "recorded", "type": "import", "suppressed": false,
                "file": "recorded.step", "step": "", history::base::STEP: text,
                "body_names": ["B"],
            })],
            next_id: 2,
            ..history::History::default()
        }
    }

    /// The exact STEP body `text` as SolidCraft holds it.
    fn measure_alone(
        &self,
        model: &Model,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        text: &str,
    ) -> Option<verify::Placed> {
        let alone = Self::alone(text);
        let design = self
            .history_design(model, &alone, "", Live::History, false)
            .ok()?;
        let (_, placed) = verify::replay(cli, self.timeout, &design);
        let [body] = placed?.try_into().ok()?;
        Some(body)
    }

    /// `history` with the run of Delete Face steps from the source row `source` in another
    /// order or grouping, when one of them rebuilds the body recorded after the run's last.
    fn regroup_deletes(
        &self,
        model: &Model,
        history: &history::History,
        source: usize,
        step: &str,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Option<history::delete_face::Regrouped> {
        history::delete_face::regroupings(history, source)
            .into_iter()
            .find(|found| {
                let prefix = through_last(&found.history, &[found.last]);
                matches!(
                    self.bounded_profile_check(
                        model,
                        prefix.as_ref().unwrap_or(&found.history),
                        step,
                        found
                            .history
                            .stored_bodies
                            .get(&found.last)
                            .map(Vec::as_slice),
                        false,
                        self.timeout,
                        progress,
                    ),
                    history::infer::Fit::Matches(_)
                )
            })
    }

    /// Writes the fillet of the source row `source` as two, one per side of its edges, when
    /// that rebuilds the recorded body and one fillet does not. True when it did.
    fn split_source_fillet(
        &self,
        model: &Model,
        mapping: &mut history::Mapping,
        source: usize,
        step: &str,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> bool {
        let feature = mapping
            .features
            .get(source)
            .and_then(|row| row.source_id.as_deref());
        let (Some(feature), Ok(history)) = (feature, &mapping.result) else {
            return false;
        };
        let Some(split) = self.split_rounds(model, history, source, feature, step, progress) else {
            return false;
        };
        report.push_coded(
            Severity::Degraded,
            model.name.as_str(),
            "history/fillet-split-by-side",
            "A fillet whose rounds of both sides run into each other was written as two \
             fillets, one side after the other: one SolidCraft fillet does not give the body \
             the source recorded",
        );
        mapping.result = Ok(split);
        true
    }

    /// `history` with the fillet of the source feature `source` as two fillets, one per side
    /// of its edges, when one order of them rebuilds the body the source recorded
    /// ([`history::fillet_sides`]).
    fn split_rounds(
        &self,
        model: &Model,
        history: &history::History,
        source: usize,
        feature: &str,
        step: &str,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Option<history::History> {
        let recorded = {
            let states = dutchman_core::design_history::states::StateIndex::new(&model.ir);
            let mut nests = states.recorded(feature)?.before.into_iter();
            let (nest, None) = (nests.next()?, nests.next()) else {
                return None;
            };
            serde_json::json!({"topology": nest.records})
        };
        history::fillet_sides::split(history, source, &recorded)
            .into_iter()
            .find(|split| {
                // Only the history up to this fillet has to be shown to rebuild it.
                let last = split
                    .sources
                    .iter()
                    .filter(|(_, row)| **row == source)
                    .map(|(id, _)| *id)
                    .collect::<Vec<_>>();
                let prefix = through_last(split, &last);
                let prefix = prefix.as_ref().unwrap_or(split);
                // The second of the two keeps the id the recorded bodies are kept under.
                let stored = last.iter().find(|id| split.stored_bodies.contains_key(id));
                let Some(stored) = stored.and_then(|id| split.stored_bodies.get(id)) else {
                    return false;
                };
                self.unrebuilt_recovery(model, prefix, step, progress)
                    .is_none()
                    && matches!(
                        self.bounded_profile_check(
                            model,
                            prefix,
                            step,
                            Some(stored),
                            false,
                            self.timeout,
                            progress,
                        ),
                        history::infer::Fit::Matches(_)
                    )
            })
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

    /// How each of `recovered` compares with the body recorded after it, measured several at a
    /// time. `None` for one that is still to be measured, as all are for a single worker.
    fn recovered_fits(
        &self,
        model: &Model,
        history: &history::History,
        recovered: &[history::Recovered],
        step: &str,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Vec<Option<history::infer::Fit>> {
        /// What one SolidCraft process takes, generously.
        const REPLAY_BYTES: u64 = 1 << 30;
        const MOST: usize = 4;
        let workers =
            dutchman_core::parallel::workers(self.threads, recovered.len(), REPLAY_BYTES).min(MOST);
        if workers < 2 {
            return recovered.iter().map(|_| None).collect();
        }
        // One replay rolled from step to step settles those that match in every measure; the
        // check of all steps asks for the same one.
        let rolled = match self.selected_evaluator(&self.verification) {
            Ok(cli) => self.measured_steps(
                model,
                history,
                step,
                cli.as_ref(),
                self.timeout,
                &Default::default(),
            ),
            Err(_) => Default::default(),
        };
        dutchman_core::parallel::prepare_ordered(recovered, workers, |row| {
            if row.stored.is_some() && rolled.contains_key(&row.id) {
                return Ok(history::infer::Fit::Matches(history::infer::Measure {
                    against: dutchman_core::InferredAgainst::StoredBodies,
                    deviation: None,
                }));
            }
            let prefix = through_last(history, &[row.id]);
            let prefix = prefix.as_ref().unwrap_or(history);
            match self.recovered_fit(model, prefix, step, &row.stored, progress) {
                // Alone it may still end in time.
                history::infer::Fit::Exhausted(why) => Err(why),
                fit => Ok(fit),
            }
        })
    }

    fn recovered_fit(
        &self,
        model: &Model,
        prefix: &history::History,
        step: &str,
        stored: &Option<Vec<verify::StoredBody>>,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> history::infer::Fit {
        match stored {
            Some(stored) => self.bounded_profile_check(
                model,
                prefix,
                step,
                Some(stored),
                false,
                self.timeout,
                progress,
            ),
            None => history::infer::Fit::Unknown,
        }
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
        self.unrebuilt_step(model, history, step, progress)
            .map(|(source, why, _)| (source, why))
    }

    /// As [`Self::unrebuilt_recovery`], also giving the cause that lets the step be tried another
    /// way: an edit written as the source states it gives another body here. What Dutchman read
    /// from the recorded bodies itself, and what could not be checked, has none.
    fn unrebuilt_step(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Option<(usize, String, Option<history::bridge::Cause>)> {
        use history::infer::Fit;
        const WHY: &str =
            "its source sketch is gone, and the profile recovered from the recorded result body";
        const EDIT_WHY: &str = "the body this edit gives, replayed on the history before it,";
        const STALE_WHY: &str =
            "its selection names curves its sketch no longer has, and the feature as read";
        const REMOVAL_WHY: &str =
            "the removal written for a cut that empties a body, replayed on the history before it,";
        const WALL_WHY: &str =
            "the flat region of the cylinder wall it extrudes, replayed on the history before it,";
        let recovered = history.recovered();
        // Each step is replayed on its own prefix, so several at a time say the same.
        let fits = self.recovered_fits(model, history, &recovered, step, progress);
        for (
            history::Recovered {
                id,
                source,
                stored,
                edit,
                wall,
                stale,
                removed,
            },
            fit,
        ) in recovered.into_iter().zip(fits)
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
                        None,
                    ));
                }
                // The source may record no body beside the one removed.
                if stored.is_none() {
                    continue;
                }
            }
            let fit =
                fit.unwrap_or_else(|| self.recovered_fit(model, prefix, step, &stored, progress));
            let cause = (edit && !stale && matches!(fit, Fit::Differs(_)))
                .then_some(history::bridge::Cause::Differs);
            let why = match fit {
                Fit::Matches(_) => continue,
                Fit::Differs(why) if edit || wall || removed.is_some() => {
                    format!("{why_prefix} is not the body the source recorded after it: {why}")
                }
                Fit::Differs(why) => format!("{why_prefix} does not rebuild it: {why}"),
                Fit::Exhausted(why) => format!("{why_prefix} could not be checked: {why}"),
                Fit::Unknown => format!("{why_prefix} could not be checked in SolidCraft"),
            };
            return Some((source, why, cause));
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
        verify::not_only_removed(
            &before,
            &after,
            gone.volume,
            gone.bound,
            gone.faces,
            gone.merged,
        )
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
        let finished = final_state
            .then(|| self.finished(model, prefix, step).ok().flatten())
            .flatten();
        let prefix = finished.as_ref().unwrap_or(prefix);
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
        let (outcome, mut bodies) = verify::replay(cli.as_ref(), self.timeout, &design);
        if let Some(bodies) = &mut bodies {
            if !verify::joined::recount(cli.as_ref(), self.timeout, &design, stored, bodies) {
                return Fit::Unknown;
            }
        }
        // Keeps the design of a refused step in the folder the environment names.
        let refused = |why: String| {
            if let Some(folder) = std::env::var_os("DUTCHMAN_REFUSED") {
                use std::hash::{Hash, Hasher};
                let mut hash = std::collections::hash_map::DefaultHasher::new();
                design.hash(&mut hash);
                let file = format!("{:016x}.sc", hash.finish());
                let _ = std::fs::write(std::path::Path::new(&folder).join(file), &design);
            }
            Fit::Differs(why)
        };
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
                    Some(why) => refused(why),
                }
            }
            (verify::Outcome::Differs(why), _) => refused(why),
            _ => Fit::Unknown,
        }
    }

    /// SolidCraft's `sketch.inspect` of a written sketch.
    fn inspect_sketch(
        &self,
        model: &Model,
        prefix: &history::History,
        step: &str,
        sketch: u64,
        budget: Duration,
    ) -> Option<Value> {
        if self.memory_refusal().is_some() {
            return None;
        }
        let cli = self.selected_evaluator(&self.verification).ok()?;
        let cli = evaluator::Budgeted::new(cli, budget);
        let design = self
            .history_design(model, prefix, step, Live::History, false)
            .ok()?;
        let script = [json!({"command": "sketch.inspect", "params": {"sketch": sketch}})];
        cli.run(&design, &script, self.timeout, "sketch regions")
            .ok()?
            .into_iter()
            .next()
    }

    /// Takes the source's stored states for a history [`Self::partial`] is about to check.
    fn measure_states(
        &self,
        mapping: &mut history::Mapping,
        checked: Option<&verify::Outcome>,
        stored: &DesignStates<'_>,
        part: &Model,
    ) {
        let partial = matches!(checked, Some(verify::Outcome::Differs(_)))
            || mapping
                .result
                .as_ref()
                .is_ok_and(|history| history.stop.is_some());
        if partial && self.selected_evaluator(&self.verification).is_ok() {
            history::stored_states::measure(mapping, stored, part);
            self.measure_stored(mapping, part);
        }
    }

    /// Measures the stored bodies the reader does not know well enough to compare, such as
    /// those with free-form faces.
    fn measure_stored(&self, mapping: &mut history::Mapping, part: &Model) {
        let history::Mapping {
            result, features, ..
        } = mapping;
        let Ok(history) = result else {
            return;
        };
        let states = OnceLock::new();
        let mut known = BTreeMap::new();
        for (row, step) in &mut history.stored_states {
            let source = features.get(*row).and_then(|row| row.source_id.as_deref());
            let Some(source) = source else {
                continue;
            };
            if self.measure_step(part, &states, &mut known, source, step) {
                history.measured_alone.insert(*row);
            }
        }
    }

    /// Measures each body of `step`, the state stored after the feature `source`, whose box,
    /// volume or center of mass the reader does not know: alone, from the state's own shape and
    /// in the way the replayed one is measured. `known` keeps the shapes measured already.
    /// Whether it learned anything.
    fn measure_step<'m>(
        &self,
        part: &'m Model,
        states: &OnceLock<dutchman_core::design_history::states::StateIndex<'m>>,
        known: &mut BTreeMap<String, Option<verify::states::Replayed>>,
        source: &str,
        step: &mut StoredStep,
    ) -> bool {
        const MOST: usize = 256;
        if !step.bodies.iter().any(verify::states::unmeasured) {
            return false;
        }
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return false;
        };
        let states =
            states.get_or_init(|| dutchman_core::design_history::states::StateIndex::new(&part.ir));
        let Some(records) = states.bodies_after(source) else {
            return false;
        };
        let mut learned = false;
        for body in &mut step.bodies {
            if !verify::states::unmeasured(body) {
                continue;
            }
            let record = records.iter().find(|record| record.id == body.id);
            let text = record.and_then(|record| history::base::recorded_alone(part, record));
            let Some(text) = text else {
                continue;
            };
            if !known.contains_key(&text) {
                if known.len() >= MOST || self.memory_refusal().is_some() {
                    return learned;
                }
                let found = self
                    .history_design(part, &Self::alone(&text), "", Live::History, false)
                    .ok()
                    .and_then(|design| {
                        let cli = cli.as_ref();
                        let mut found =
                            verify::checkpoints::states(cli, self.timeout, &design, &[1])?;
                        let [body] = found.remove(&1)?.try_into().ok()?;
                        Some(body)
                    });
                known.insert(text.clone(), found);
            }
            if let Some(found) = known.get(&text).copied().flatten() {
                verify::states::measured_alone(body, &found);
                learned = true;
            }
        }
        learned
    }

    /// Keeps the prefix before SolidCraft's first error or a measured geometry difference,
    /// and says which kept features nothing compared with the source.
    fn partial(
        &self,
        model: &Model,
        mapping: &mut history::Mapping,
        step: &str,
        why: Option<String>,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Result<Check, Error> {
        // Every body of a history kept in part is taken away before the original.
        if let Ok(history) = &mut mapping.result {
            history.put_back();
        }
        let mut compared = Compared::default();
        let check =
            self.partial_prefix(model, mapping, step, why, report, progress, &mut compared)?;
        let Check::Partial(message) = check else {
            return Ok(check);
        };
        let unchecked = history::mark_unchecked(mapping, &compared.confirmed);
        let message = compared.unsure.iter().fold(message, |message, why| {
            format!(
                "{message}; {why}, but the state the source stores there can lack its last changes"
            )
        });
        let alone = mapping.result.as_ref().map_or(0, |history| {
            let confirmed = &compared.confirmed;
            history.measured_alone.intersection(confirmed).count()
        });
        let message = match alone {
            0 => message,
            1 => format!(
                "{message}; the body the original stores after 1 confirmed feature was measured \
                 by SolidCraft too, because its volume cannot be worked out from the file"
            ),
            n => format!(
                "{message}; the bodies the original stores after {n} confirmed features were \
                 measured by SolidCraft too, because their volume cannot be worked out from the \
                 file"
            ),
        };
        Ok(Check::Partial(match unchecked {
            // Said only here: a count of 0 without a comparison proves nothing.
            0 if !compared.confirmed.is_empty() => format!(
                "{message}; the bodies they make match the ones the original stores at that point"
            ),
            0 => message,
            1 => format!(
                "{message}; the position and shape of 1 rebuilt feature could not be confirmed \
                 against the original"
            ),
            n => format!(
                "{message}; the position and shape of {n} rebuilt features could not be \
                 confirmed against the original"
            ),
        }))
    }

    /// [`Self::partial`]'s check. `compared` takes the source rows whose bodies were measured
    /// against the source's: each step that matches the state stored after it, and all kept ones
    /// when every body they make matches the ones stored at that point. Replaying successfully
    /// cannot establish that a differing body is correct.
    #[allow(clippy::too_many_arguments)]
    fn partial_prefix(
        &self,
        model: &Model,
        mapping: &mut history::Mapping,
        step: &str,
        why: Option<String>,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
        compared: &mut Compared,
    ) -> Result<Check, Error> {
        let calls = work::Budget::calls(self.timeout, "partial-prefix evaluator calls");
        let mut checkpoint_verified = false;
        // The source's own states are compared with the replay once: cutting the history
        // afterwards changes none of the steps before the cut.
        let mut walked: Option<StateWalk> = None;
        // Whether a confirmed last step was given up for the whole replay: once is enough to
        // tell whether that step was the reason.
        let mut stepped_back = false;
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
                let walk = mapping
                    .result
                    .as_ref()
                    .ok()
                    .map(|history| self.state_walk(model, history, step))
                    .unwrap_or_default();
                let stop = walk.stop.clone();
                walked = Some(walk);
                if let Some((source, reason)) = stop {
                    report.push_coded(
                        Severity::Degraded,
                        model.name.as_str(),
                        "history/body-mismatch",
                        &reason,
                    );
                    let cause = walk_cause(&reason);
                    history::shorten_for(mapping, source, reason, cause);
                } else if Self::stop_after_confirmed(mapping, walked.as_ref(), &why) {
                    // The steps up to there were each compared with the source's own state.
                } else {
                    // Localize a complete replay mismatch before removing any history.
                    // Removing the first body here loses the checkpoints that can prove
                    // an earlier prefix and identify a later failing extent.
                    let stop = self
                        .selected_evaluator(&self.verification)
                        .ok()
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
                    if let Some(Some((source, reason))) = stop {
                        let cause = walk_cause(&reason);
                        history::shorten_for(mapping, source, reason, cause);
                        checkpoint_verified = true;
                    } else if Self::stop_before_last(mapping, walked.as_ref(), &why) {
                        stepped_back = true;
                    } else {
                        Self::stop_geometry_difference(mapping, why);
                    }
                }
            } else if !identified && !unconfirmed_stop(mapping, &Default::default()) {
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
            // Where pieces of split bodies are named, each step is compared once more when the
            // part stands in the assembly: one replay then measures them all.
            let stepwise = (cli.supports_measured_rollbacks()
                && history.names_pieces()
                && calls.charge().is_ok())
            .then(|| history.last_step(self.steps(model, history, step)))
            .flatten()
            .map(|bodies| {
                let (names, placed) = bodies.into_iter().unzip();
                (verify::Outcome::Matches, Some(placed), Some(names))
            });
            let (outcome, mut bodies, names) =
                stepwise.unwrap_or_else(|| verify::replay_named(&counted, remaining, &design));
            if let Some(why) = calls.refusal() {
                mapping.result = Err(why.clone());
                return Ok(Check::Flattened(format!(
                    "no replayable prefix remains: {why}"
                )));
            }
            match outcome {
                verify::Outcome::Matches => {
                    if walked.is_none() {
                        let walk = self.state_walk(model, history, step);
                        let stop = walk.stop.clone();
                        walked = Some(walk);
                        if let Some((source, reason)) = stop {
                            report.push_coded(
                                Severity::Degraded,
                                model.name.as_str(),
                                "history/body-mismatch",
                                &reason,
                            );
                            let cause = walk_cause(&reason);
                            history::shorten_for(mapping, source, reason, cause);
                            continue;
                        }
                    }
                    // The bodies at the end don't show what a profile recovered earlier
                    // built: each is compared where the source recorded its body.
                    if self.confirm_recovered(model, mapping, step, report, progress) {
                        continue;
                    }
                    let Ok(history) = &mapping.result else { break };
                    let stored = history.stored_bodies_at_end();
                    // A replay with more bodies than the source lists may have split one off.
                    if stored
                        .zip(bodies.as_deref())
                        .is_some_and(|(stored, held)| held.len() > stored.len())
                    {
                        let steps = self.steps(model, history, step);
                        if let Some((source, reason)) = history.splits_off(&steps) {
                            let name = mapping
                                .features
                                .get(source)
                                .and_then(|row| row.name.as_deref());
                            report.push_coded(
                                Severity::Degraded,
                                model.name.as_str(),
                                "history/body-mismatch",
                                format!("{}: {reason}", name.unwrap_or("unnamed feature")),
                            );
                            history::shorten_for(
                                mapping,
                                source,
                                reason,
                                history::bridge::Cause::Differs,
                            );
                            continue;
                        }
                    }
                    if let Some((stored, bodies)) = stored.zip(bodies.as_deref_mut()) {
                        // Without an answer the walk over the steps below asks for each.
                        let _ =
                            verify::joined::recount(&counted, remaining, &design, stored, bodies);
                    }
                    let differs = verify::profile_bodies_differ(stored, bodies.as_deref());
                    // A whole-sketch profile of several stays only when the source's bodies
                    // at this point are known and the replay holds them.
                    let confirmed = differs.is_none() && stored.is_some() && bodies.is_some();
                    // Equal centers prove no shape: a filled hole can keep them.
                    let whole = verify::whole_shape_matches(stored, bodies.as_deref());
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
                    // A Fusion design states the bodies step by step, so each step stands on
                    // its own: a later one that agrees says nothing about a region before it.
                    let rows = walked.as_ref().map(|walk| walk.confirmed.clone());
                    if !confirmed && unconfirmed_stop(mapping, &rows.unwrap_or_default()) {
                        continue;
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
                            let Some((source, mut reason)) = stop else {
                                continue;
                            };
                            // Failure to localize a checkpoint must not hide a
                            // measured difference already found in the full replay.
                            if let Some(why) = differs
                                .as_ref()
                                .filter(|_| reason.starts_with(CHECKPOINT_UNVERIFIED))
                            {
                                reason.push_str("; full replay differs: ");
                                reason.push_str(why);
                            }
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
                            let cause = walk_cause(&reason);
                            history::shorten_for(mapping, source, reason, cause);
                            continue;
                        }
                    }
                    if let Some(why) = differs.or(conflict) {
                        report.push_coded(
                            Severity::Degraded,
                            model.name.as_str(),
                            "history/body-mismatch",
                            &why,
                        );
                        let why = format!("replay differs ({why})");
                        if Self::stop_after_confirmed(mapping, walked.as_ref(), &why) {
                            continue;
                        }
                        if !stepped_back && Self::stop_before_last(mapping, walked.as_ref(), &why) {
                            stepped_back = true;
                            continue;
                        }
                        Self::stop_geometry_difference(mapping, why);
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
                    if let Ok(history) = &mapping.result {
                        *compared = Compared::of(history, walked.as_ref(), whole);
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

    /// Compares the replay after each step with the bodies the source stores there, where it
    /// stores any the reader vouches for, and says where the history has to stop ([`cut`]).
    ///
    /// [`cut`]: verify::states::cut
    fn state_walk(&self, model: &Model, history: &history::History, step: &str) -> StateWalk {
        use verify::states::Agreement;
        let mut walk = StateWalk::default();
        if history.stored_states.is_empty() || self.memory_refusal().is_some() {
            return walk;
        }
        let Ok(cli) = self.selected_evaluator(&self.verification) else {
            return walk;
        };
        // Calls of its own: running out here leaves steps unknown, not the history unproven.
        let work = work::Budget::calls(self.timeout, "stored state checks");
        let cli = evaluator::Counted {
            evaluator: cli.as_ref(),
            work: &work,
        };
        let steps = history::stored_states::steps(history);
        let (mut agreements, mut replays) =
            self.compared_states(model, history, step, &cli, &steps);
        self.recount_states(
            model,
            history,
            step,
            &cli,
            &steps,
            &mut agreements,
            &mut replays,
        );
        walk.confirmed = steps
            .iter()
            .zip(&agreements)
            .filter(|(_, agreement)| matches!(agreement, Agreement::Matches { shape: true }))
            .map(|((_, row), _)| *row)
            .collect();
        let import = |at: usize| {
            steps.get(at).is_some_and(|(id, _)| {
                history.features.iter().any(|feature| {
                    feature.get("id").and_then(Value::as_u64) == Some(*id)
                        && feature.get("type").and_then(Value::as_str) == Some("import")
                })
            })
        };
        let short = |at: usize| {
            let row = steps.get(at).map(|(_, row)| row);
            row.and_then(|row| history.stored_states.get(row))
                .is_some_and(|stored| stored.may_be_short)
        };
        walk.unsure = steps
            .iter()
            .zip(&agreements)
            .enumerate()
            .filter(|(at, _)| short(*at))
            .filter_map(|(_, ((id, row), agreement))| match agreement {
                Agreement::Differs(why) => {
                    Some((*row, format!("{}: {why}", step_name(history, *id))))
                }
                _ => None,
            })
            .collect();
        let cut = verify::states::cut(&agreements, short, import);
        // The states on both sides of a step prove more than the one after it: which step went
        // wrong. An earlier difference still comes first.
        let idle = idle_boolean(history, &steps, &replays)
            .filter(|(at, _)| cut.is_none_or(|cut| *at <= cut.differs));
        if let Some((at, reason)) = idle {
            walk.stop = steps.get(at).map(|(_, row)| (*row, reason));
            return walk;
        }
        let Some(cut) = cut else {
            return walk;
        };
        let (Some((first, row)), Some((id, _)), Some(Agreement::Differs(why))) = (
            steps.get(cut.before),
            steps.get(cut.differs),
            agreements.get(cut.differs),
        ) else {
            return walk;
        };
        let mut reason = format!(
            "{}: body differs from the source after this feature: {why}",
            step_name(history, *id)
        );
        if cut.before != cut.differs {
            reason.push_str(&format!(
                "; the steps from {} on could not be checked",
                step_name(history, *first)
            ));
        }
        walk.stop = Some((*row, reason));
        walk
    }

    /// Compares those of `steps` again that differ from the stored state in nothing but how many
    /// faces a body shows, with the faces counted as those of the record are.
    #[allow(clippy::too_many_arguments)]
    fn recount_states(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        steps: &[(u64, usize)],
        agreements: &mut [verify::states::Agreement],
        replays: &mut [Option<Replay>],
    ) {
        let miscounted: Vec<(usize, u64, &StoredStep)> = steps
            .iter()
            .zip(replays.iter())
            .enumerate()
            .filter_map(|(at, ((id, row), replay))| {
                let stored = history.stored_states.get(row)?;
                let replay = replay.as_deref()?;
                verify::states::only_miscounted(stored, replay).then_some((at, *id, stored))
            })
            .collect();
        for chunk in miscounted.chunks(verify::checkpoints::LIMIT) {
            let ids: Vec<u64> = chunk.iter().map(|(_, id, _)| *id).collect();
            let Some(last) = ids.last().filter(|_| cli.supports_measured_rollbacks()) else {
                return;
            };
            let prefix = through_last(history, &[*last]);
            let prefix = prefix.as_ref().unwrap_or(history);
            let Ok(design) = self.history_design(model, prefix, step, Live::History, false) else {
                return;
            };
            let counts = verify::joined::after_steps(cli, self.timeout, &design, &ids);
            for ((at, _, stored), counts) in chunk.iter().zip(counts) {
                let (Some(agreement), Some(Some(replay)), Some(counts)) =
                    (agreements.get_mut(*at), replays.get_mut(*at), counts)
                else {
                    continue;
                };
                if counts.len() != replay.len() {
                    continue;
                }
                for (body, joined) in replay.iter_mut().zip(counts) {
                    body.joined = joined;
                }
                *agreement = verify::states::compare(stored, replay);
            }
        }
    }

    /// How the replay after each of `steps` compares with the state the source stores there: many
    /// to a launch where SolidCraft rolls its timeline between measurements. Where each step
    /// takes a launch, at most [`STATE_LAUNCHES`] of them are compared ([`search`]). Also the
    /// replay's bodies after each step that was measured.
    ///
    /// [`search`]: verify::states::search
    fn compared_states(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        steps: &[(u64, usize)],
    ) -> (Vec<verify::states::Agreement>, Vec<Option<Replay>>) {
        use verify::states::Agreement;
        let design = |last: u64| {
            let prefix = through_last(history, &[last]);
            self.history_design(
                model,
                prefix.as_ref().unwrap_or(history),
                step,
                Live::History,
                false,
            )
            .ok()
        };
        let mut agreements = vec![Agreement::Unknown; steps.len()];
        let mut replays: Vec<Option<Replay>> = vec![None; steps.len()];
        // Each step with a stored state: its position, its feature's id and the state.
        let stated: Vec<_> = steps
            .iter()
            .enumerate()
            .filter_map(|(at, (id, row))| Some((at, *id, history.stored_states.get(row)?)))
            .collect();
        let mut alone = Vec::new();
        for chunk in stated.chunks(verify::checkpoints::LIMIT) {
            if self.memory_refusal().is_some() {
                return (agreements, replays);
            }
            let ids: Vec<u64> = chunk.iter().map(|(_, id, _)| *id).collect();
            let batch = ids
                .last()
                .filter(|_| cli.supports_measured_rollbacks())
                .and_then(|last| design(*last))
                .and_then(|design| verify::checkpoints::states(cli, self.timeout, &design, &ids));
            let Some(batch) = batch else {
                alone.extend_from_slice(chunk);
                continue;
            };
            for (at, id, stored) in chunk {
                if let (Some(entry), Some(bodies)) = (agreements.get_mut(*at), batch.get(id)) {
                    *entry = verify::states::compare(stored, bodies);
                    if let Some(entry) = replays.get_mut(*at) {
                        *entry = Some(bodies.clone());
                    }
                }
            }
        }
        // One launch that runs out of time says how slow the design is: the rest would too.
        let expired = std::cell::Cell::new(false);
        let measure = |id: u64, stored: &StoredStep| {
            if expired.get() || self.memory_refusal().is_some() {
                return None;
            }
            let design = design(id)?;
            let started = dutchman_core::time::Instant::now();
            let bodies = verify::states::replay(cli, self.timeout, &design);
            expired.set(bodies.is_none() && started.elapsed() >= self.timeout);
            let bodies = bodies?;
            Some((verify::states::compare(stored, &bodies), bodies))
        };
        let launched = verify::states::search(
            alone.len(),
            STATE_LAUNCHES,
            |index| {
                let step = alone.get(index);
                step.is_some_and(|(_, _, stored)| stored.may_be_short)
            },
            |index| {
                let Some((at, id, stored)) = alone.get(index) else {
                    return Agreement::Unknown;
                };
                let Some((agreement, bodies)) = measure(*id, stored) else {
                    return Agreement::Unknown;
                };
                if let Some(entry) = replays.get_mut(*at) {
                    *entry = Some(bodies);
                }
                agreement
            },
        );
        let mut left = STATE_LAUNCHES.saturating_sub(launched.len());
        for (index, agreement) in launched {
            let entry = alone
                .get(index)
                .and_then(|(at, _, _)| agreements.get_mut(*at));
            if let Some(entry) = entry {
                *entry = agreement;
            }
        }
        // The search skips steps. A Boolean before the first difference that changes the source
        // may be where it began, which only the replays on both sides of it can tell.
        let differs = agreements
            .iter()
            .position(|agreement| matches!(agreement, Agreement::Differs(_)));
        for at in (1..=differs.unwrap_or(0)).rev() {
            if boolean_change(history, steps, at).is_none() {
                continue;
            }
            for side in [at.saturating_sub(1), at] {
                let missing = replays.get(side).is_some_and(Option::is_none);
                let Some((_, id, stored)) =
                    alone.iter().find(|(step, ..)| missing && *step == side)
                else {
                    continue;
                };
                if left == 0 {
                    return (agreements, replays);
                }
                left = left.saturating_sub(1);
                let Some((agreement, bodies)) = measure(*id, stored) else {
                    continue;
                };
                if let (Some(compared), Some(replay)) =
                    (agreements.get_mut(side), replays.get_mut(side))
                {
                    *compared = agreement;
                    *replay = Some(bodies);
                }
            }
        }
        (agreements, replays)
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
        stored: &DesignStates<'_>,
        report: &mut Report,
    ) -> Check {
        const NO_STATE: &str =
            "the source stores no body state after it to compare the rebuilt bodies with";
        self.complete_stored(model, mapping, stored);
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
                    let cause = walk_cause(&reason);
                    history::shorten_for(mapping, source, reason, cause);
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
                let rebuilt = history.counted();
                let uncompared = match history.uncompared() {
                    0 => String::new(),
                    n => format!("; {n} kept features were not compared by volume or face count"),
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
        self.checkpoint_walk(
            model,
            history,
            step,
            cli,
            budget,
            report,
            Walk::Strict,
            compared,
        )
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
        let batch = if walk == Walk::Measures {
            Some(self.measured_steps(model, history, step, cli, budget, compared))
        } else {
            self.checkpoint_batch(model, history, step, cli, budget)
        };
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
            let unverified_because =
                |cause: &str| (source, format!("{CHECKPOINT_UNVERIFIED}; {cause}"));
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
            let (outcome, bodies) =
                if let Some(bodies) = batch.as_ref().and_then(|batch| batch.get(&id)) {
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
                    let names = source_names(history, id, feature);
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
            if let verify::Outcome::Differs(why) = &outcome {
                return Some(Some((
                    source,
                    format!("body differs from the source after this feature: {why}"),
                )));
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
                return Some(Some((source, format!("{}{why}", history::CONTRADICTED))));
            }
            if !verify::bodies_match(Some(stored), bodies.as_deref()) {
                if past_unchecked {
                    continue;
                }
                return Some(Some(unverified_because(
                    "a rebuilt body has no center or box to compare",
                )));
            }
            compared.insert(id, verify::merged_joints(Some(stored), bodies.as_deref()));
        }
        Some(None)
    }

    /// The bodies after each step not in `compared` whose source records a volume or face count,
    /// measured in one replay rolled from step to step. Only of steps that match the record in
    /// every measure: any other keeps the replay of its own that decides whether it differs.
    fn measured_steps(
        &self,
        model: &Model,
        history: &history::History,
        step: &str,
        cli: &(impl SolidCraftEvaluator + ?Sized),
        budget: Duration,
        compared: &std::collections::BTreeMap<u64, u64>,
    ) -> std::collections::BTreeMap<u64, Vec<verify::Placed>> {
        let mut found = std::collections::BTreeMap::new();
        let open: Vec<(u64, &[verify::StoredBody])> = history
            .features
            .iter()
            .filter(|feature| feature.get("type").and_then(Value::as_str) != Some("sketch"))
            .filter_map(|feature| feature.get("id").and_then(Value::as_u64))
            .filter(|id| !compared.contains_key(id) && history.records_measures_after(*id))
            .filter_map(|id| Some((id, history.stored_bodies.get(&id)?.as_slice())))
            .collect();
        if open.len() < 2 || !cli.supports_measured_rollbacks() || self.memory_refusal().is_some() {
            return found;
        }
        let Ok(design) = self.history_design(model, history, step, Live::History, false) else {
            return found;
        };
        let ids: Vec<u64> = open.iter().map(|(id, _)| *id).collect();
        let mut steps = verify::checkpoints::named(cli, budget, &design, &ids);
        let mut placed: Vec<(u64, &[verify::StoredBody], Vec<verify::Placed>)> = open
            .into_iter()
            .filter_map(|(id, stored)| {
                let bodies = steps.remove(&id)?;
                Some((
                    id,
                    stored,
                    bodies.into_iter().map(|(_, body)| body).collect(),
                ))
            })
            .collect();
        verify::joined::recount_steps(cli, budget, &design, &mut placed);
        found.extend(
            placed
                .into_iter()
                .filter(|(_, stored, bodies)| {
                    verify::profile_bodies_differ(Some(stored), Some(bodies)).is_none()
                        && verify::bodies_match(Some(stored), Some(bodies))
                })
                .map(|(id, _, bodies)| (id, bodies)),
        );
        found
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

    /// Stops a history whose whole replay differs after the last of its steps that `walk` found
    /// to match the source's stored bodies. False when it confirmed none, or the last step.
    fn stop_after_confirmed(
        mapping: &mut history::Mapping,
        walk: Option<&StateWalk>,
        why: &str,
    ) -> bool {
        let (Some(walk), Ok(history)) = (walk, &mapping.result) else {
            return false;
        };
        let steps = history::stored_states::steps(history);
        let Some(last) = steps
            .iter()
            .rposition(|(_, row)| walk.confirmed.contains(row))
        else {
            return false;
        };
        let (Some((confirmed, _)), Some((_, row))) =
            (steps.get(last), steps.get(last.saturating_add(1)))
        else {
            return false;
        };
        let reason = format!(
            "{why}; {} is the last step that matches the bodies the source stores",
            step_name(history, *confirmed)
        );
        history::shorten(mapping, *row, reason);
        true
    }

    /// Gives up the last step of a history whose whole replay differs although `walk` confirmed
    /// that step: the whole is compared more closely. The history stops after the last confirmed
    /// step before it. False when there is none, or the last step isn't confirmed.
    fn stop_before_last(
        mapping: &mut history::Mapping,
        walk: Option<&StateWalk>,
        why: &str,
    ) -> bool {
        let (Some(walk), Ok(history)) = (walk, &mapping.result) else {
            return false;
        };
        let steps = history::stored_states::steps(history);
        let Some(((last, row), before)) = steps.split_last() else {
            return false;
        };
        if !walk.confirmed.contains(row) {
            return false;
        }
        let Some(kept) = before
            .iter()
            .rposition(|(_, row)| walk.confirmed.contains(row))
        else {
            return false;
        };
        let (Some((confirmed, _)), Some((_, row))) =
            (steps.get(kept), steps.get(kept.saturating_add(1)))
        else {
            return false;
        };
        let reason = format!(
            "{why}; {} matches the bodies the source stores, but the whole is compared more \
             closely, so the history stops after {}, the last step before it that matches",
            step_name(history, *last),
            step_name(history, *confirmed)
        );
        history::shorten(mapping, *row, reason);
        true
    }

    /// A final-body difference does not identify the operation that introduced it.
    /// Keep source imports before the first unconfirmed body edit, and independent
    /// sketches; a replayable but unproven edited body must not survive in the file.
    fn stop_geometry_difference(mapping: &mut history::Mapping, reason: String) {
        // The removal boundary is conservative, not evidence that this step caused
        // the final difference. Keep that distinction in every copied feature reason.
        let reason = format!("{reason}; difference in the whole history; no step identified");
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
                    if let Some(marker) = history.marker.as_mut() {
                        if at < *marker {
                            *marker -= 1;
                        }
                    }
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
                if repaired {
                    history::shorten(mapping, source, why.to_owned());
                } else {
                    let cause = history::bridge::Cause::Refused;
                    history::shorten_for(mapping, source, why.to_owned(), cause);
                }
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
        _model: &Model,
        _step: &str,
        _progress: Option<&dutchman_core::Progress<'_>>,
        _source_losses: &[dutchman_core::Loss],
    ) -> Option<(history::Mapping, Report)> {
        // The retained loop subsets of a decoded face are not stated in the design layer, so
        // there is no candidate to retry.
        None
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
        stored: &DesignStates<'_>,
    ) -> Option<(history::Mapping, Report)> {
        if matches!(self.verification, Verification::Off) || self.memory_refusal().is_some() {
            return None;
        }
        let mut document = dutchman_core::ir_wire::to_value(&model.ir).ok()?;
        if !fillet_merge::apply(document.get_mut("model")?) {
            return None;
        }
        let mut writer = self.clone();
        writer.merge_fillets = true;
        writer.timeout = self.timeout.min(Duration::from_secs(120));
        let mut notes = Report::default();
        let mut mapping = history::map_with_source_profile_check(
            model,
            &mut notes,
            self.resolved_version(),
            self.sketches,
            &mut Measuring {
                writer: &writer,
                model,
                step,
                progress,
                stored,
                known: BTreeMap::new(),
                recorded: BTreeMap::new(),
                refusal: None,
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
        writer
            .prove_blends(model, &mut mapping, step, progress)
            .ok()?;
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
                surfaced: 0,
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
                surfaced: 0,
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

/// The body names whose measurement errors a checkpoint at the feature `id` accepts: those
/// of the source's own imports up to it. A body a bridge imported is checked like any other.
fn source_names(history: &history::History, id: u64, feature: &Value) -> Vec<Value> {
    let mut names: Vec<Value> = Vec::new();
    let earlier = history
        .features
        .iter()
        .take_while(|earlier| earlier.get("id").and_then(Value::as_u64) != Some(id))
        .chain(std::iter::once(feature));
    for import in earlier {
        if import.get("type").and_then(Value::as_str) != Some("import") {
            continue;
        }
        let own = import.get("body_names").and_then(Value::as_array);
        let own = own.into_iter().flatten().cloned();
        let id = import.get("id").and_then(Value::as_u64);
        if id.is_some_and(|id| history.bridged.contains(&id)) {
            for body in own {
                names.retain(|name| *name != body);
            }
        } else {
            names.extend(own);
        }
    }
    names
}

/// The writer's SolidCraft measurements, as measured inference asks for them.
pub(crate) struct Measuring<'a, 'p> {
    pub(crate) writer: &'a SolidCraftWriter,
    pub(crate) model: &'a Model,
    pub(crate) step: &'a str,
    pub(crate) progress: Option<&'a dutchman_core::Progress<'p>>,
    /// The states the design stores, `model`'s own or those of the design it is a slice of.
    pub(crate) stored: &'a DesignStates<'a>,
    /// The stored shapes SolidCraft measured for this inference.
    pub(crate) known: BTreeMap<String, Option<verify::states::Replayed>>,
    /// The recorded bodies SolidCraft measured, by source feature.
    pub(crate) recorded: BTreeMap<String, Vec<verify::Placed>>,
    /// The last refusal of a replay asked for its bodies.
    pub(crate) refusal: Option<String>,
}

/// [`Measuring`] for a part with no geometry of its own: an inferred selection is measured
/// against the bodies the source stored after the feature. There is no final solid to compare
/// with, so a selection that only the final solid could confirm stays unknown.
pub(crate) struct MeasuringStored<H>(pub(crate) H);

impl<H: history::infer::Host> history::infer::Host for MeasuringStored<H> {
    fn step(&mut self, feature: &str) -> Option<StoredStep> {
        self.0.step(feature)
    }

    fn stored(&mut self, feature: &str) -> Option<Vec<verify::StoredBody>> {
        self.0.stored(feature)
    }

    fn contradicted(&self, id: &str) -> bool {
        self.0.contradicted(id)
    }

    fn operand_shapes(&mut self, part: &Model) -> history::infer::OperandShapes {
        self.0.operand_shapes(part)
    }

    fn bridges(&self) -> std::collections::BTreeMap<String, history::bridge::Bridge> {
        self.0.bridges()
    }

    fn left_out(&self) -> Option<&std::collections::BTreeSet<String>> {
        self.0.left_out()
    }

    fn unchains(&self, id: &str) -> bool {
        self.0.unchains(id)
    }

    fn arrangement(&self, id: &str) -> Option<usize> {
        self.0.arrangement(id)
    }

    fn refuses(&mut self, prefix: &history::History) -> Option<String> {
        self.0.refuses(prefix)
    }

    fn refused(&mut self) -> Option<String> {
        self.0.refused()
    }

    fn recorded_bodies(&mut self, feature: &str) -> Vec<verify::Placed> {
        self.0.recorded_bodies(feature)
    }

    fn recorded_body(&mut self, feature: &str, id: &str) -> Option<verify::Placed> {
        self.0.recorded_body(feature, id)
    }

    fn bodies(
        &mut self,
        prefix: &history::History,
        stored: &[verify::StoredBody],
    ) -> Option<Vec<(String, verify::Placed)>> {
        self.0.bodies(prefix, stored)
    }

    fn solved(&mut self, prefix: &history::History, sketch: u64) -> Option<Value> {
        self.0.solved(prefix, sketch)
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
    fn operand_shapes(&mut self, part: &Model) -> history::infer::OperandShapes {
        self.stored.operand_shapes(part)
    }

    fn step(&mut self, feature: &str) -> Option<StoredStep> {
        let mut step = self.stored.after(self.model, feature)?;
        // One body without a box would leave the whole state unusable.
        if step.bodies.iter().any(verify::states::unplaced) {
            let states = OnceLock::new();
            let known = &mut self.known;
            self.writer
                .measure_step(self.model, &states, known, feature, &mut step);
        }
        Some(step)
    }

    fn stored(&mut self, feature: &str) -> Option<Vec<verify::StoredBody>> {
        history::stored_states::exact(&self.step(feature)?)
    }

    fn contradicted(&self, id: &str) -> bool {
        self.writer.contradicted.contains(id)
    }

    fn bridges(&self) -> std::collections::BTreeMap<String, history::bridge::Bridge> {
        self.writer.bridges.as_ref().clone()
    }

    fn left_out(&self) -> Option<&std::collections::BTreeSet<String>> {
        Some(&self.writer.survey.as_ref()?.left_out)
    }

    fn merges_fillets(&self) -> bool {
        self.writer.merge_fillets
    }

    fn unchains(&self, id: &str) -> bool {
        self.writer.unchained.contains_key(id) && self.arrangement(id).is_none()
    }

    fn arrangement(&self, id: &str) -> Option<usize> {
        let way = self.writer.arranged.get(id).copied();
        way.filter(|way| *way != history::bridge::AS_STATED)
    }

    fn refuses(&mut self, prefix: &history::History) -> Option<String> {
        let cli = self
            .writer
            .selected_evaluator(&self.writer.verification)
            .ok()?;
        let design = self
            .writer
            .history_design(self.model, prefix, self.step, Live::History, false)
            .ok()?;
        match verify::replay(cli.as_ref(), self.writer.timeout, &design).0 {
            verify::Outcome::Differs(why) => Some(why),
            _ => None,
        }
    }

    fn refused(&mut self) -> Option<String> {
        self.refusal.take()
    }

    fn recorded_body(&mut self, feature: &str, id: &str) -> Option<verify::Placed> {
        let (writer, model) = (self.writer, self.model);
        self.recorded
            .entry(format!("{feature}\n{id}"))
            .or_insert_with(|| {
                writer
                    .recorded_body(model, feature, id)
                    .into_iter()
                    .collect()
            })
            .first()
            .copied()
    }

    fn recorded_bodies(&mut self, feature: &str) -> Vec<verify::Placed> {
        let (writer, model) = (self.writer, self.model);
        self.recorded
            .entry(feature.to_owned())
            .or_insert_with(|| writer.recorded_bodies(model, feature))
            .clone()
    }

    fn extent_fit(&mut self, prefix: &history::History, budget: Duration) -> history::infer::Fit {
        use history::infer::{Fit, Measure};
        let Ok(cli) = self.writer.selected_evaluator(&self.writer.verification) else {
            return Fit::Unknown;
        };
        let mut writer = self.writer.clone();
        writer.timeout = writer.timeout.min(budget);
        let bounded = std::sync::Arc::new(evaluator::Budgeted::new(cli, budget));
        writer.evaluator = Some(bounded.clone());
        let finished = writer.finished(self.model, prefix, self.step);
        let finished = finished.ok().flatten();
        let prefix = finished.as_ref().unwrap_or(prefix);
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

    fn bodies(
        &mut self,
        prefix: &history::History,
        stored: &[verify::StoredBody],
    ) -> Option<Vec<(String, verify::Placed)>> {
        let writer = self.writer;
        if writer.memory_refusal().is_some() {
            return None;
        }
        let cli = writer.selected_evaluator(&writer.verification).ok()?;
        let design = writer
            .history_design(self.model, prefix, self.step, Live::History, false)
            .ok()?;
        match verify::replay_named(cli.as_ref(), writer.timeout, &design) {
            (verify::Outcome::Matches, Some(mut placed), Some(names))
                if placed.len() == names.len() =>
            {
                let (cli, timeout) = (cli.as_ref(), writer.timeout);
                verify::joined::recount_each(cli, timeout, &design, stored, &mut placed)
                    .then(|| names.into_iter().zip(placed).collect())
            }
            (verify::Outcome::Differs(why), ..) => {
                self.refusal = Some(why);
                None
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
        // The centroids it supplies do not prove interior selections, so these regions cannot yet
        // be inferred.
        let found = self
            .writer
            .inspect_sketch(self.model, prefix, self.step, sketch, budget)?;
        Some(found.get("profiles")?.as_array()?.len())
    }

    fn solved(&mut self, prefix: &history::History, sketch: u64) -> Option<Value> {
        self.writer
            .inspect_sketch(self.model, prefix, self.step, sketch, self.writer.timeout)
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

/// The most launches of SolidCraft that check one step each, where it can't check many in one.
const STATE_LAUNCHES: usize = 16;

/// The bodies of a replay rolled to one step.
type Replay = Vec<verify::states::Replayed>;

/// The first of `steps` that joins, cuts or intersects, changes nothing in the replay and changes
/// a body in the source, and why the history has to stop there: it was given the wrong body, or
/// lies in the wrong place. A step that changes nothing in the source either is right as it is.
fn idle_boolean(
    history: &history::History,
    steps: &[(u64, usize)],
    replays: &[Option<Replay>],
) -> Option<(usize, String)> {
    steps.iter().enumerate().find_map(|(at, (id, _))| {
        let (what, before, after) = boolean_change(history, steps, at)?;
        let replayed = |at: usize| replays.get(at)?.as_deref();
        let (old, new) = verify::states::idle(
            verify::states::Side {
                stored: before,
                replayed: replayed(at.checked_sub(1)?)?,
            },
            verify::states::Side {
                stored: after,
                replayed: replayed(at)?,
            },
        )?;
        let reason = format!(
            "{}: this {what} changes nothing in the rebuilt design, but in the source it changes \
             a body's volume from {old:.6} mm³ to {new:.6} mm³",
            step_name(history, *id)
        );
        Some((at, reason))
    })
}

/// What kind of Boolean step `at` of `steps` is and the states the source stores before and
/// after it, when it is one and changes a body there for certain.
fn boolean_change<'a>(
    history: &'a history::History,
    steps: &[(u64, usize)],
    at: usize,
) -> Option<(&'static str, &'a StoredStep, &'a StoredStep)> {
    let (_, row) = steps.get(at)?;
    let (_, earlier) = steps.get(at.checked_sub(1)?)?;
    let what = history.boolean_of(*row)?;
    let before = history.stored_states.get(earlier)?;
    let after = history.stored_states.get(row)?;
    verify::states::changed(before, after).next()?;
    Some((what, before, after))
}

/// What comparing a history with the source's stored states found.
#[derive(Clone, Debug, Default)]
struct StateWalk {
    /// The source row to stop before, and why, when a step differs.
    stop: Option<(usize, String)>,
    /// The source rows after which every stored body agreed in place and in shape. A step that
    /// was merely compared without conflict confirms nothing.
    confirmed: history::Confirmed,
    /// The source rows whose step differs from a stored state that may be short of the step's
    /// last changes, and how. Such a difference confirms nothing.
    unsure: Vec<(usize, String)>,
}

/// What the check of a partial history found out about the steps it keeps.
#[derive(Debug, Default)]
struct Compared {
    /// The kept source rows whose bodies match the source's.
    confirmed: history::Confirmed,
    /// The differences found at kept steps whose stored state may be short.
    unsure: Vec<String>,
}

impl Compared {
    /// What `walk` says about the steps `history` keeps. `end`: every body they make has the
    /// shape of the ones the source stores where the history stops, which confirms all of them
    /// but those that differ from their own state.
    fn of(history: &history::History, walk: Option<&StateWalk>, end: bool) -> Self {
        // `sources` still lists the features that were cut off.
        let kept: history::Confirmed = history
            .features
            .iter()
            .filter_map(|feature| history.sources.get(&feature.get("id")?.as_u64()?).copied())
            .collect();
        let unsure: Vec<&(usize, String)> = walk
            .iter()
            .flat_map(|walk| &walk.unsure)
            .filter(|(row, _)| kept.contains(row))
            .collect();
        let confirmed = kept
            .iter()
            .filter(|row| end || walk.is_some_and(|walk| walk.confirmed.contains(row)))
            .filter(|row| unsure.iter().all(|(differs, _)| differs != *row))
            .copied()
            .collect();
        Self {
            confirmed,
            unsure: unsure.into_iter().map(|(_, why)| why.clone()).collect(),
        }
    }
}

/// What a feature's result proves when only the design's own states record it. `agrees` compares
/// it with the state the design stores there, if it stores one. An outside cut has another
/// proof, `contained`, which needs no state: it decides wherever no state agrees, because a state
/// that disagrees may itself be misplaced.
fn result_proof(
    agrees: Option<Result<(), String>>,
    outside: bool,
    contained: impl FnOnce() -> Result<history::infer::Fit, String>,
) -> Result<history::infer::Fit, String> {
    match agrees {
        Some(Ok(())) => Ok(history::infer::Fit::Matches(history::infer::Measure {
            against: dutchman_core::InferredAgainst::StoredBodies,
            deviation: None,
        })),
        _ if outside => contained(),
        Some(Err(why)) => Err(why),
        None => Err("no recorded result body at this step".to_owned()),
    }
}

/// The name of the feature with this id, for a reason.
fn step_name(history: &history::History, id: u64) -> &str {
    history
        .features
        .iter()
        .find(|feature| feature.get("id").and_then(Value::as_u64) == Some(id))
        .and_then(|feature| feature.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("Unnamed step")
}

/// The reason a checkpoint walk stops at a feature whose checkpoint it could not check.
const CHECKPOINT_UNVERIFIED: &str = "source checkpoint could not be verified after this feature";

/// What a stored-state comparison that stops at a step says about it.
fn walk_cause(reason: &str) -> history::bridge::Cause {
    if reason.starts_with(CHECKPOINT_UNVERIFIED) {
        history::bridge::Cause::Incomplete
    } else {
        history::bridge::Cause::Differs
    }
}

/// Cuts the history before its first selection needing complete replay confirmation.
/// False when it has none.
///
/// `confirmed`: see [`history::History::first_unconfirmed`].
fn unconfirmed_stop(
    mapping: &mut history::Mapping,
    confirmed: &std::collections::BTreeSet<usize>,
) -> bool {
    let Some((source, why)) = mapping
        .result
        .as_ref()
        .ok()
        .and_then(|history| history.first_unconfirmed(confirmed))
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
                format!(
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
        "history stopped at {} ({}); the rest is the imported final shape",
        history.stop.as_deref().unwrap_or("a replay difference"),
        history.counted()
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

/// Whether `model` states a feature history in its design layer that the projection into
/// the mappers' rows declines as a whole: the same test `history::map_into` refuses on.
pub(crate) fn design_only_history(model: &Model) -> bool {
    states_design_history(model)
        && dutchman_core::design_history::project(&model.ir, &mut Report::default()).is_none()
}

/// Whether the design layer of `model` states a feature history of its own.
pub(crate) fn states_design_history(model: &Model) -> bool {
    !model.ir.design.features.is_empty()
        && !dutchman_core::design_history::without_design_history(&model.ir)
}

/// Whether a design-only history (see [`design_only_history`]) holds anything to rebuild. A
/// layer of stored solids alone (a base body), or of joints and component inserts, builds
/// nothing a history could: that is a design without history, not a stop.
pub(crate) fn design_history_to_rebuild(model: &Model) -> bool {
    design_only_history(model) && states_steps(model)
}

/// Whether the design layer of `model` states a step that changes a shape or draws a sketch,
/// not only stored solids and placements.
pub(crate) fn states_steps(model: &Model) -> bool {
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
        && model.ir.design.sketches.is_empty()
        && !model.ir.design.parameters.is_empty()
        && model.ir.design.features.is_empty()
        && matches!(step::restatable(model), Err(Error::NoGeometry(_)))
}

/// A neutral timeline that builds sketches and no solids or surfaces needs no STEP fallback.
/// Use the STEP planner: stored sketch geometry can include a sheet whose faces have no
/// writable bounds, as well as wire bodies. Neither supplies an imported body.
fn sketches_only(model: &Model) -> bool {
    let Ok(features) = serde_json::to_value(&model.ir.design.features) else {
        return false;
    };
    let onshape_sketches = onshape_rows::rows(model, "sketches");
    let onshape_features = onshape_rows::rows(model, "features");
    model.assembly.is_none()
        && model.source_step.is_none()
        && (!model.ir.design.sketches.is_empty() || !onshape_sketches.is_empty())
        && features.as_array().into_iter().flatten().all(|feature| {
            feature
                .pointer("/suppressed/value")
                .and_then(Value::as_bool)
                == Some(true)
                || matches!(
                    feature
                        .pointer("/definition/operation/kind")
                        .and_then(Value::as_str),
                    Some(
                        "sketch"
                            | "spatial_sketch"
                            | "spreadsheet"
                            | "datum"
                            | "native"
                            | "reference_image"
                    )
                )
        })
        && onshape_features.iter().all(|feature| {
            feature.get("suppressed").and_then(Value::as_bool) == Some(true)
                || matches!(
                    feature
                        .pointer("/definition/value/kind")
                        .and_then(Value::as_str),
                    Some(
                        "sketch"
                            | "tree_node"
                            | "datum_principal_plane"
                            | "datum_plane"
                            | "datum_offset_plane"
                            | "native"
                            | "reference_image"
                    )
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
            count(model.ir.design.parameters.len(), "parameter", "parameters")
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
        surfaced: 0,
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
    /// that is wrong but opens would otherwise go unnoticed. Returns the design rewritten,
    /// when it held a body without any geometry ([`empty_bodies`]).
    fn check_import(
        &self,
        model: &Model,
        design: &[u8],
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
        evaluator: Option<&std::sync::Arc<dyn SolidCraftEvaluator>>,
    ) -> Option<Vec<u8>> {
        let expected = expected_bodies(model);
        let mut notes = Report::default();
        let mut opened = self.check_geometry(
            design,
            expected,
            &mut notes,
            progress,
            &model.name,
            evaluator,
        );
        let filled = evaluator
            .filter(|_| opened.as_ref().is_some_and(|opened| opened.empty > 0))
            .and_then(|cli| empty_bodies::fill(cli.as_ref(), self.opening_budget(), design));
        match filled
            .as_ref()
            .and_then(|filled| Some((filled, filled.bytes.as_ref()?)))
        {
            // What was said of the empty bodies no longer holds: check the design again.
            Some((filled, bytes)) => {
                filled.report(report);
                let expected = verify::Expected {
                    surfaced: filled.surfaced_solids(),
                    ..expected
                };
                opened =
                    self.check_geometry(bytes, expected, report, progress, &model.name, evaluator);
            }
            None => {
                report.append(notes);
                if let Some(filled) = &filled {
                    filled.report(report);
                }
            }
        }
        match opened {
            Some(opened) => missing::opened(model, &opened, report),
            None => missing::unchecked(model, report),
        }
        filled.and_then(|filled| filled.bytes)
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
                    let limit = self.timeout.min(remaining);
                    let mut opened = verify::opened(cli.as_ref(), limit, &design);
                    // Measure the part as it is written: without empty bodies.
                    if opened.as_ref().is_some_and(|opened| opened.empty > 0) {
                        let filled = empty_bodies::fill(cli.as_ref(), limit, &design);
                        if let Some(bytes) = filled.and_then(|filled| filled.bytes) {
                            opened = verify::opened(cli.as_ref(), limit, &bytes);
                        }
                    }
                    match opened {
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

/// The picture of a finished design, where one is made.
#[cfg(not(target_family = "wasm"))]
type Picture = Option<Result<Vec<u8>, String>>;

impl SolidCraftWriter {
    /// `bytes` with the faces its sketches lie on and the names of its picks, as far as they
    /// can be had. `likely` is given each design tried.
    fn with_names(&self, bytes: Vec<u8>, likely: &mut dyn FnMut(&[u8])) -> Vec<u8> {
        let Ok(cli) = self.selected_evaluator(&self.replay) else {
            return bytes;
        };
        let named = verify::construction(|| {
            let budget = self.opening_budget();
            let attached = face_planes::attached(cli.as_ref(), &bytes, budget);
            let design = attached.as_deref().unwrap_or(&bytes);
            picks::named(cli.as_ref(), design, budget, likely).or(attached)
        });
        named.unwrap_or(bytes)
    }

    /// Names the picks of the design `builder` made, checks it as it is written and makes its
    /// picture. The check of the design with names starts while its bodies are still compared
    /// with those without, and counts only where that design is the one written.
    #[cfg(not(target_family = "wasm"))]
    fn finish_design(
        &self,
        builder: &Self,
        model: &Model,
        bytes: Vec<u8>,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> (Vec<u8>, Picture) {
        // The picture belongs to the document as it is written, and changes nothing in it.
        let check = |bytes: &[u8], report: &mut Report| -> Picture {
            std::thread::scope(|scope| {
                let picture = scope.spawn(|| builder.picture(bytes));
                self.verify_written(model, bytes, report, progress);
                picture.join().ok().flatten()
            })
        };
        let check = &check;
        std::thread::scope(|scope| {
            let mut early = None;
            let bytes = builder.with_names(bytes, &mut |likely| {
                if early.is_none() {
                    let (likely, mut report) = (likely.to_vec(), report.clone());
                    early = Some(scope.spawn(move || {
                        let picture = check(&likely, &mut report);
                        (likely, report, picture)
                    }));
                }
            });
            answers::tell("while building");
            session::finish();
            let checked = early.and_then(|check| check.join().ok());
            let picture = match checked {
                Some((checked, own, picture)) if checked == bytes => {
                    *report = own;
                    picture
                }
                _ => check(&bytes, report),
            };
            (bytes, picture)
        })
    }

    /// Links the sketches an assembly's finished `design` can give a source
    /// ([`history::crosslink`]).
    fn link_across(
        &self,
        design: Vec<u8>,
        unlinked: Vec<history::crosslink::Unlinked>,
        report: &mut Report,
    ) -> Result<Vec<u8>, Error> {
        if unlinked.is_empty() {
            return Ok(design);
        }
        let cli = self.selected_evaluator(&self.replay).ok();
        let Some(cli) = cli.filter(|_| self.memory_refusal().is_none()) else {
            for sketch in &unlinked {
                history::crosslink::note(report, sketch);
            }
            return Ok(design);
        };
        let mut document = container::document(&design)?;
        let before = document.clone();
        let left = history::crosslink::link(&mut document, unlinked, &|document, script| {
            let tried = container::with_document(&design, document).map_err(|e| e.to_string())?;
            cli.run(&tried, script, self.timeout, "projection")
        });
        for sketch in &left {
            history::crosslink::note(report, sketch);
        }
        if document == before {
            Ok(design)
        } else {
            container::with_document(&design, &document)
        }
    }

    /// One run over the history of a part written alone, with every check and retry it gets.
    fn single_attempt(
        &self,
        model: &Model,
        step: &str,
        losses: &[dutchman_core::Loss],
        stored: &DesignStates<'_>,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Result<bridged::Tried, Error> {
        let mut history_report = Report::default();
        let mut notes = Report::default();
        let mut mapping = history::map_with_source_profile_check(
            model,
            &mut history_report,
            self.resolved_version(),
            self.sketches,
            &mut Measuring {
                writer: self,
                model,
                step,
                progress,
                stored,
                known: BTreeMap::new(),
                recorded: BTreeMap::new(),
                refusal: None,
            },
            progress,
            losses,
        );
        if let Ok(history) = &mut mapping.result {
            if let Err(why) = history::base::restate(history, model) {
                mapping.result = Err(why);
            }
        }
        let unmapped = history::bridge::unmapped(&mapping);
        self.prove_blends(model, &mut mapping, step, progress)?;
        self.confirm_recovered(model, &mut mapping, step, &mut history_report, progress);
        let mut checked = None;
        if let Ok(history) = &mapping.result {
            if history.stop.is_none() && !only_stored_geometry(&mapping.features) {
                let written = self.history_design(model, history, step, Live::History, false)?;
                checked = Some(self.check(model, history, step, &written, progress, &mut notes)?);
            }
        }
        if checked.is_none() || matches!(&checked, Some(verify::Outcome::Differs(_))) {
            if let Some((confirmed, notes)) =
                self.confirm_historical_profile(model, step, progress, losses)
            {
                mapping = confirmed;
                history_report = notes;
                checked = Some(verify::Outcome::Matches);
                if self.confirm_recovered(model, &mut mapping, step, &mut history_report, progress)
                {
                    checked = None;
                }
            }
        }
        if checked.is_none() || matches!(&checked, Some(verify::Outcome::Differs(_))) {
            if let Some((merged, notes)) =
                self.confirm_merged_fillets(model, step, progress, losses, stored)
            {
                mapping = merged;
                history_report = notes;
                checked = Some(verify::Outcome::Matches);
            }
        }
        self.measure_states(&mut mapping, checked.as_ref(), stored, model);
        let partial_check = if let Some(verify::Outcome::Differs(why)) = &checked {
            Some(self.partial(
                model,
                &mut mapping,
                step,
                Some(format!("replay differs ({why})")),
                &mut notes,
                progress,
            )?)
        } else if mapping.result.as_ref().is_ok_and(|h| h.stop.is_some()) {
            Some(self.partial(model, &mut mapping, step, None, &mut notes, progress)?)
        } else {
            None
        };

        Ok(bridged::Tried {
            mapping,
            history_report,
            checked,
            partial_check,
            notes,
            unmapped,
        })
    }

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
            let bytes =
                self.check_opening_recording(bytes, report, final_evaluator.as_ref(), false)?;
            // Each part is placed any number of times, so only SolidCraft's own warnings count.
            let expected = verify::Expected {
                sheets: placed_sheets(assembly, 0),
                surfaced: empty_bodies::surfaced(report),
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
            if let Some(p) = progress {
                // Keep the root design outstanding through final checks and output writing.
                p.finish_work((model.ir.design.features.len() as u64).max(1));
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
                if let Some(surfaces) = model.source_open_surfaces() {
                    report.record_open_surfaces(surfaces);
                }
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
            let losses = report.losses().to_vec();
            let stored = DesignStates::new(model, &losses, true);
            if self.surveyed(model, &step, &losses, &stored, progress)? {
                return self.import_design(model, &step, None, report);
            }
            let (writer, replays) = self.remembering();
            let first = writer.single_attempt(model, &step, &losses, &stored, progress)?;
            let bridged::Tried {
                mut mapping,
                history_report,
                checked,
                partial_check,
                notes,
                ..
            } = history::bridge::run(
                &history::bridge::recorded(model, &stored),
                &replays,
                first,
                |retries| {
                    writer
                        .retrying(retries)
                        .single_attempt(model, &step, &losses, &stored, progress)
                },
                |retries| {
                    writer
                        .retrying(retries)
                        .bridge_probe(model, &step, &losses, &stored, progress)
                },
            )?;
            report.append(notes);
            history::bridge::note(&mapping, report);

            report.append(std::mem::take(&mut mapping.notes));
            if let Ok(history) = &mapping.result {
                for sketch in &history.unlinked {
                    history::crosslink::note(report, sketch);
                }
            }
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
                    // The written design embeds the same original, which the final check
                    // rewrites the same way when it holds an empty body.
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
        let mut bytes = bytes;
        if outcome.mode == Mode::Import {
            if let Some(filled) =
                self.check_import(model, &bytes, report, progress, final_evaluator.as_ref())
            {
                bytes = filled;
            }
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
        self.check_opening(bytes, report, final_evaluator.as_ref())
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
        #[cfg(not(target_family = "wasm"))]
        let bytes = if self.construction {
            let bytes = builder.with_thumbnail(bytes, report);
            answers::tell("while building");
            bytes
        } else {
            let (bytes, picture) = self.finish_design(&builder, model, bytes, report, progress);
            answers::tell("while checking the written design");
            thumbnail::pictured(bytes, picture, report)
        };
        #[cfg(target_family = "wasm")]
        let bytes = if self.construction {
            builder.with_thumbnail(bytes, report)
        } else {
            builder.with_names(bytes, &mut |_| {})
        };
        #[cfg(target_family = "wasm")]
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
        |_, _, _, _| Ok(history::infer::Fit::Unknown),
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
        assert!(matches!(
            host.fit(&history, None, true, false),
            Fit::Unknown
        ));
        let budget = std::time::Duration::from_secs(1);
        assert!(matches!(
            host.fit_bounded(&history, None, true, budget),
            Fit::Unknown
        ));
        assert_eq!(host.0 .0, 1);
    }
}
