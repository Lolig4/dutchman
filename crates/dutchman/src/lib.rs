//! What the `dutchman` command and the `dutchman-mcp` server share: how a conversion is set
//! up, and the reports of converting, inspecting and listing formats, as the JSON documents
//! `docs/json.md` describes. Both front ends print or send these; neither builds its own.
//!
//! This is the front ends' shared code, not a stable library API.

/// The version of this build as the apps show and compare it (`X.Y.Z`, `X.Y.Z-rc.N` for a release
/// candidate, a nightly's own version): see [`dutchman_launcher::BUILD_VERSION`].
pub use dutchman_launcher::BUILD_VERSION;

pub mod addins;
pub mod anon;
pub mod batch;
pub mod batch_report;
pub mod choices;
pub mod counts;
pub mod diagnose;
pub mod diagnostics;
pub mod doctor;
pub mod drawings;
pub mod dxf;
pub mod features;
pub mod formats;
pub mod fusion_advice;
pub mod identity;
pub mod inputs;
pub mod investigate;
pub mod issue;
pub mod json;
pub mod link;
pub mod mark;
pub mod mcp;
pub mod numeric_options;
pub mod onshape;
pub mod preflight;
pub mod present;
pub mod progress;
pub mod report_policy;
pub mod report_send;
pub mod repro;
pub mod saved_report;
pub(crate) mod schedule;
pub mod share_links;
pub mod shutdown;
pub mod stop;
pub mod sync;
pub mod sync_state;
pub mod tool_library;
pub mod watch;
pub mod worker;

pub mod telemetry;

use std::path::{Path, PathBuf};
use std::time::Duration;

pub use dutchman_core::PartSearch;
use dutchman_core::{Error, Format, Model, Report, Writer};
use dutchman_solidcraft::{SolidCraftVersion, SolidCraftWriter, Verification, DEFAULT_TIMEOUT};
use serde_json::{json, Value};

/// The format written by a conversion; independent of FreeCAD input support.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum OutputFormat {
    /// A SolidCraft design (`.sc`).
    #[default]
    Solidcraft,
    /// A FreeCAD rebuild macro (`.FCMacro`). Experimental.
    Freecad,
    /// A native FreeCAD document (`.FCStd`). Experimental; requires FreeCAD.
    Fcstd,
    /// FreeCAD TechDraw pages as ASCII DXF (convert command).
    Dxf,
    /// A SolidWorks rebuild macro (`.swb`). Not supported yet.
    #[value(hide = true)]
    Solidworks,
}

impl OutputFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Solidcraft => SolidCraftVersion::default().extension(),
            Self::Freecad => "FCMacro",
            Self::Fcstd => "FCStd",
            Self::Dxf => "dxf",
            Self::Solidworks => "swb",
        }
    }
}

/// The selected output adapter.
// One adapter per conversion; retain the public variant construction API.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum OutputWriter {
    /// Retains options so the batch runner can prepare each input's memory budget.
    Configured {
        writer: Box<OutputWriter>,
        options: Box<ConvertOptions>,
    },
    SolidCraft(SolidCraftWriter),
    FreeCad(dutchman_freecad::run::FreeCadRunner),
    Dxf,
    SolidWorks(dutchman_solidworks::SolidWorksWriter),
}

impl Writer for OutputWriter {
    fn companion_files(
        &self,
        encoded: &[u8],
    ) -> Result<Vec<(String, Vec<u8>)>, dutchman_core::Error> {
        match self {
            Self::Configured { writer, .. } => writer.companion_files(encoded),
            Self::SolidCraft(writer) => writer.companion_files(encoded),
            Self::FreeCad(writer) => writer.companion_files(encoded),
            Self::Dxf => Ok(Vec::new()),
            Self::SolidWorks(writer) => writer.companion_files(encoded),
        }
    }

    fn extension(&self) -> &'static str {
        match self {
            Self::Configured { writer, .. } => writer.extension(),
            Self::SolidCraft(writer) => writer.extension(),
            Self::FreeCad(writer) => writer.extension(),
            Self::Dxf => "dxf",
            Self::SolidWorks(writer) => writer.extension(),
        }
    }

    fn accepts_extension(&self, extension: &str) -> bool {
        match self {
            Self::Configured { writer, .. } => writer.accepts_extension(extension),
            Self::SolidCraft(writer) => writer.accepts_extension(extension),
            Self::FreeCad(writer) => writer.accepts_extension(extension),
            Self::Dxf => extension.eq_ignore_ascii_case(self.extension()),
            Self::SolidWorks(writer) => writer.accepts_extension(extension),
        }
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
        // Tests make the writer fail on one named part, to see the rest carry on; release
        // builds have no such switch.
        #[cfg(debug_assertions)]
        if std::env::var("DUTCHMAN_TEST_FAIL_MODEL").is_ok_and(|name| name == model.name) {
            return Err(Error::Restate("injected failure".into()));
        }
        match self {
            Self::Configured { writer, .. } => writer.write_with_progress(model, out, report, progress),
            Self::SolidCraft(writer) => writer.write_with_progress(model, out, report, progress),
            Self::FreeCad(writer) => {
                if let Some(refusal) = dutchman_core::mesh_only_refusal(&model.ir) {
                    return Err(refusal);
                }
                writer.write_with_progress(model, out, report, progress)
            }
            Self::Dxf => Err(Error::Encode("DXF page output uses dutchman convert --to dxf; convert-all and the single-file Writer are not supported yet".into())),
            Self::SolidWorks(writer) => {
                if !crate::features::solidworks_macro() {
                    return Err(Error::Encode("SolidWorks macro output is not supported yet; convert to SolidCraft or FreeCAD instead".into()));
                }
                if let Some(refusal) = dutchman_core::mesh_only_refusal(&model.ir) {
                    return Err(refusal);
                }
                writer.write_with_progress(model, out, report, progress)
            }
        }
    }
}

/// How a design is converted.
#[derive(Clone, Debug, clap::Args)]
pub struct ConvertOptions {
    #[arg(skip)]
    pub telemetry_entry: Option<telemetry::EntryPoint>,
    #[arg(skip)]
    pub telemetry_fusion_inputs: Vec<PathBuf>,
    /// Part positions: smart, last-shown, or first-placed.
    #[arg(long, value_name = "MODE", default_value_t = dutchman_core::PartPositions::Smart)]
    #[arg(verbatim_doc_comment)]
    pub part_positions: dutchman_core::PartPositions,
    /// Maximum assembly part workers (0: automatic, at most two; 1: serial), capped by available CPU cores and free memory.
    #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::threads, long, value_name = "N", default_value_t = 0)]
    #[arg(verbatim_doc_comment)]
    pub threads: usize,
    /// Append an anonymous live diagnostic log, including progress while a conversion runs.
    #[arg(long, value_name = "PATH")]
    #[arg(verbatim_doc_comment)]
    pub diagnostics: Option<PathBuf>,
    /// Save a diagnostic log in the platform's default folder, keeping the newest 50.
    #[arg(long, conflicts_with = "diagnostics")]
    #[arg(verbatim_doc_comment)]
    pub diagnostics_default: bool,
    /// Private salt shared with an anonymous report when one is requested.
    #[arg(skip)]
    pub diagnostics_salt: Option<anon::Salt>,
    /// Concurrent conversions selected by the front end.
    #[arg(skip = 1_usize)]
    pub diagnostics_threads: usize,
    /// Output format: SolidCraft (default), a FreeCAD macro/document (experimental),
    /// or partial TechDraw DXF pages (convert command only).
    #[arg(long, value_enum, default_value = "solidcraft")]
    #[arg(verbatim_doc_comment)]
    pub to: OutputFormat,
    /// What to keep: fast (the shape only), standard (history, sketches and joints, with
    /// history left out when it would not fit in free memory) or full.
    #[arg(long, value_enum, default_value = "standard")]
    #[arg(verbatim_doc_comment)]
    pub preset: choices::Preset,
    /// Leave feature history out; keep geometry and the preset's reference sketches.
    #[arg(long, visible_alias = "no-history")]
    #[arg(verbatim_doc_comment)]
    pub import_only: bool,
    /// Leave sketches out.
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub no_sketches: bool,
    /// Leave assembly joints out.
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub no_joints: bool,
    /// Place parts where they were first placed, ignoring later moves.
    #[arg(long, conflicts_with = "part_positions")]
    #[arg(verbatim_doc_comment)]
    pub stored_placements: bool,
    /// Convert and check history even when their estimates exceed free memory.
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub no_memory_check: bool,
    /// The SolidCraft CLI that checks a written history against the original geometry
    /// (default: `$SOLIDCRAFT_CLI`, else `solidcraft-cli` on `PATH`, beside this program, or inside an
    /// installed SolidCraft app).
    #[arg(long, value_name = "PATH", conflicts_with = "no_verify")]
    #[arg(verbatim_doc_comment)]
    pub solidcraft: Option<PathBuf>,
    /// Made for the current SolidCraft (any release from the last two weeks); older
    /// versions get simplified features, or pass --solidcraft-version x.y.z (at least
    /// 0.18.2). Defaults to the found CLI's version, else the newest known at build time,
    /// even with --no-verify. Default output uses .sc from 0.25.1, else .solidcraft.
    #[arg(long, value_name = "x.y.z")]
    #[arg(verbatim_doc_comment)]
    pub solidcraft_version: Option<SolidCraftVersion>,
    /// Write history without checking it in SolidCraft.
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub no_verify: bool,
    /// Also write `<design>.replay.json` beside a SolidCraft design: the command script that
    /// rebuilds its history step by step, for `solidcraft-cli run`.
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub write_replay: bool,
    /// Do not write `<design>.link.json` beside the output (the record of which source file, and
    /// which of its bytes, the output was converted from; `dutchman sync` and SolidCraft read it).
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub no_link_record: bool,
    /// Check FreeCAD macro output by running FreeCAD headlessly.
    #[arg(long, conflicts_with = "no_verify")]
    #[arg(verbatim_doc_comment)]
    pub verify: bool,
    /// Seconds FreeCAD may run before it is killed.
    #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::freecad_timeout, long, value_name = "SECONDS", default_value_t = 300)]
    #[arg(verbatim_doc_comment)]
    pub freecad_timeout: u64,
    /// Replace an existing output file. Without it a conversion never replaces a file: when the
    /// name is taken, the design gets the next free one, `name (2).sc`.
    #[arg(long, conflicts_with = "no_clobber")]
    #[arg(verbatim_doc_comment)]
    pub replace: bool,
    /// Does nothing: not replacing existing files is the default (the old name for it).
    #[arg(long, hide = true)]
    #[arg(verbatim_doc_comment)]
    pub no_clobber: bool,
    /// Seconds each SolidCraft check may run before the history is written unverified.
    #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::verify_timeout, long, value_name = "SECONDS", default_value_t = DEFAULT_TIMEOUT.as_secs())]
    #[arg(verbatim_doc_comment)]
    pub verify_timeout: u64,
    /// Rotate the design so its +Y axis becomes SolidCraft's +Z axis, whatever its source says.
    /// By default a design is stood up only when its source states that it is Y-up (a Fusion
    /// export's manifest does); one that is Z-up or says nothing keeps its axes.
    #[arg(long, conflicts_with = "no_stand_up")]
    #[arg(verbatim_doc_comment)]
    pub stand_up: bool,
    /// Keep the file's axes, never rotating, even for a design its source says is Y-up.
    /// `--no-stand-up` is the same option.
    #[arg(long = "keep-axes", alias = "no-stand-up", conflicts_with = "stand_up")]
    #[arg(verbatim_doc_comment)]
    pub no_stand_up: bool,
    /// The project folder an assembly's part files are searched in when they are not at their
    /// stored paths (default: the nearest folder above the assembly holding an Inventor .ipj,
    /// else two folders up; for convert-all, each folder given).
    #[arg(long, value_name = "DIR")]
    #[arg(verbatim_doc_comment)]
    pub project: Option<PathBuf>,
    /// Another folder to search, with its subfolders, for part files the project folder does
    /// not hold; may be given more than once.
    #[arg(long = "search", value_name = "DIR")]
    #[arg(verbatim_doc_comment)]
    pub search: Vec<PathBuf>,
    /// Which copper layers a circuit board is read with: outer (top and bottom only) or all
    /// (inner copper layers too, when the electronics module supports `--copper all`).
    #[arg(long, value_name = "LAYERS", default_value_t = dutchman_core::CopperLayers::Outer)]
    #[arg(verbatim_doc_comment)]
    pub copper: dutchman_core::CopperLayers,
    /// Map a board source layer to a drawing role (repeatable SOURCE=ROLE).
    #[arg(long = "layer", value_name = "SOURCE=ROLE")]
    #[arg(verbatim_doc_comment)]
    pub layers: Vec<dutchman_core::module::LayerMapping>,
    /// Per-file desktop layer choices.
    #[arg(skip)]
    pub file_layers: std::collections::HashMap<PathBuf, Vec<dutchman_core::module::LayerMapping>>,
    /// Circuit board part bodies: file (default), standard packages, or none (needs module support).
    #[arg(long, value_name = "MODE", default_value_t = dutchman_core::BoardBodies::File)]
    #[arg(verbatim_doc_comment)]
    pub board_bodies: dutchman_core::BoardBodies,
    /// Whether the desktop user explicitly selected a bodies mode.
    #[arg(skip)]
    pub board_bodies_explicit: bool,
    /// Solder mask shape: conformal or flat.
    #[arg(long, value_name = "MODE", default_value_t = dutchman_core::BoardMask::Conformal)]
    #[arg(verbatim_doc_comment)]
    pub board_mask: dutchman_core::BoardMask,
    /// Convert a named circuit board variant.
    #[arg(long, value_name = "NAME")]
    #[arg(verbatim_doc_comment)]
    pub board_variant: Option<String>,
    /// Folder containing circuit board 3D models.
    #[arg(long, value_name = "DIR")]
    #[arg(verbatim_doc_comment)]
    pub models_dir: Option<std::path::PathBuf>,
    /// Convert only this part of the design (set by `convert --part`).
    #[arg(skip)]
    pub part: Option<dutchman_core::PartSelection>,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            telemetry_entry: None,
            telemetry_fusion_inputs: Vec::new(),
            threads: 0,
            diagnostics: None,
            diagnostics_default: false,
            diagnostics_salt: None,
            diagnostics_threads: 1,
            to: OutputFormat::default(),
            preset: choices::Preset::default(),
            import_only: false,
            no_sketches: false,
            no_joints: false,
            stored_placements: false,
            part_positions: dutchman_core::PartPositions::Smart,
            no_memory_check: false,
            solidcraft: None,
            solidcraft_version: None,
            no_verify: false,
            write_replay: false,
            no_link_record: false,
            verify: false,
            freecad_timeout: 300,
            replace: false,
            no_clobber: false,
            verify_timeout: DEFAULT_TIMEOUT.as_secs(),
            stand_up: false,
            no_stand_up: false,
            project: None,
            search: Vec::new(),
            copper: dutchman_core::CopperLayers::Outer,
            board_bodies: Default::default(),
            layers: Default::default(),
            file_layers: Default::default(),
            board_bodies_explicit: false,
            board_mask: Default::default(),
            board_variant: None,
            models_dir: None,
            part: None,
        }
    }
}

impl ConvertOptions {
    /// How these options check written designs in SolidCraft.
    pub fn verification(&self) -> Verification {
        match (self.no_verify, &self.solidcraft) {
            (true, _) => Verification::Off,
            (false, Some(path)) => Verification::With(path.clone()),
            (false, None) => Verification::Auto,
        }
    }

    /// The CLI version for reports, avoiding discovery for an explicit unchecked target.
    pub(crate) fn reported_solidcraft_version(&self) -> Option<String> {
        let detection = self
            .solidcraft
            .as_ref()
            .map_or(Verification::Auto, |path| Verification::With(path.clone()));
        if self.solidcraft_version.is_some() {
            dutchman_solidcraft::cached_solidcraft_version(&detection)
        } else {
            dutchman_solidcraft::solidcraft_version(&detection)
        }
    }

    /// Whether reports look for SolidCraft at all: not when verification is off and the target
    /// release is given, since then nothing may run solidcraft-cli.
    pub(crate) fn searches_for_solidcraft(&self) -> bool {
        !(self.no_verify && self.solidcraft_version.is_some())
    }

    /// How the SolidCraft CLI search went, for reports; `with_paths` adds the local paths.
    pub(crate) fn solidcraft_search(&self, with_paths: bool) -> Value {
        let detection = self
            .solidcraft
            .as_ref()
            .map_or(Verification::Auto, |path| Verification::With(path.clone()));
        dutchman_solidcraft::search_report(&detection, with_paths)
    }

    /// The default output suffix, respecting the writer's target release.
    pub fn output_extension(&self) -> &'static str {
        if self.to == OutputFormat::Solidcraft {
            self.output_writer().extension()
        } else {
            self.to.extension()
        }
    }

    /// What these options keep: their preset, narrowed by the per-choice switches.
    pub fn choices(&self) -> choices::Choices {
        let mut choices = choices::Choices::of(self.preset);
        choices.history &= !self.import_only;
        choices.sketches &= !self.no_sketches;
        choices.joints &= !self.no_joints;
        choices
    }

    /// User's explicit choice for standing up Y-up models; `None` leaves it to the source's
    /// stated up axis.
    pub fn stand_up_choice(&self) -> Option<bool> {
        if self.stand_up {
            Some(true)
        } else if self.no_stand_up {
            Some(false)
        } else {
            None
        }
    }

    /// The legacy switch is an alias of first-placed.
    pub fn effective_part_positions(&self) -> dutchman_core::PartPositions {
        if self.stored_placements {
            dutchman_core::PartPositions::FirstPlaced
        } else {
            self.part_positions
        }
    }

    /// Where these options say to look for an assembly's part files.
    pub fn part_search(&self) -> PartSearch {
        PartSearch {
            threads: self.threads,
            part_positions: self.effective_part_positions(),
            project: self.project.clone(),
            also: self.search.clone(),
            copper: self.copper,
            board_bodies: self.board_bodies,
            layers: self.layers.clone(),
            board_mask: self.board_mask,
            board_variant: self.board_variant.clone(),
            models_dir: self.models_dir.clone(),
        }
    }

    /// The writer these options describe, retaining options for per-input batch preparation.
    pub fn writer(&self) -> OutputWriter {
        OutputWriter::Configured {
            writer: Box::new(self.output_writer()),
            options: Box::new(self.clone()),
        }
    }

    fn output_writer(&self) -> OutputWriter {
        match self.to {
            OutputFormat::Dxf => OutputWriter::Dxf,
            OutputFormat::Solidworks => {
                OutputWriter::SolidWorks(dutchman_solidworks::SolidWorksWriter::new())
            }
            OutputFormat::Solidcraft => OutputWriter::SolidCraft(
                SolidCraftWriter::new()
                    .threads(self.threads)
                    .import_only(!self.choices().history)
                    .sketches(self.choices().sketches)
                    .joints(self.choices().joints)
                    .verification(self.verification())
                    .target_version(self.solidcraft_version)
                    .stand_up(self.stand_up_choice())
                    .timeout(Duration::from_secs(self.verify_timeout)),
            ),
            OutputFormat::Freecad | OutputFormat::Fcstd => {
                OutputWriter::FreeCad(dutchman_freecad::run::FreeCadRunner::new(
                    dutchman_freecad::FreeCadWriter::new().import_only(!self.choices().history),
                    self.to == OutputFormat::Fcstd,
                    self.verify,
                    Duration::from_secs(self.freecad_timeout),
                ))
            }
        }
    }
}

/// A writer with the history decision fixed before decoding.
#[derive(Clone, Debug)]
pub struct PreparedWriter {
    usual_stages: Vec<(dutchman_core::StepKind, u64)>,
    writer: OutputWriter,
    /// Geometry only, for Standard when what the read really took leaves no room for history.
    without_history: Option<OutputWriter>,
    memory_note: Option<String>,
    solidcraft: Option<Value>,
    /// Whether to stop, once the design is read, when the machine cannot finish converting it.
    memory_stop: bool,
    check_history_memory: bool,
    history_check_bytes: Option<u64>,
    /// The source and options the "made by Dutchman" record of a `.sc` names.
    made: Option<(PathBuf, Value, String)>,
}

impl PreparedWriter {
    /// Writes the design, then adds the mark to it when it is a SolidCraft design: a stamp that
    /// cannot be added leaves the design as written (it is then simply not marked).
    fn write_marked(
        &self,
        model: &Model,
        out: &mut dyn std::io::Write,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Result<(), Error> {
        let Some((input, options, target)) = &self.made else {
            return self.write_unmarked(model, out, report, progress);
        };
        let mut bytes = Vec::new();
        self.write_unmarked(model, &mut bytes, report, progress)?;
        let stamped = mark::Made::of(input, options.clone(), target.clone())
            .and_then(|made| mark::stamp(&bytes, &made).ok());
        out.write_all(stamped.as_deref().unwrap_or(&bytes))
            .map_err(|source| Error::Io {
                path: PathBuf::new(),
                source,
            })
    }
}

impl Writer for PreparedWriter {
    fn companion_files(
        &self,
        encoded: &[u8],
    ) -> Result<Vec<(String, Vec<u8>)>, dutchman_core::Error> {
        self.writer.companion_files(encoded)
    }

    fn extension(&self) -> &'static str {
        self.writer.extension()
    }

    fn accepts_extension(&self, extension: &str) -> bool {
        self.writer.accepts_extension(extension)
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
        self.write_marked(model, out, report, progress)
    }
}

impl PreparedWriter {
    fn write_unmarked(
        &self,
        model: &Model,
        out: &mut dyn std::io::Write,
        report: &mut Report,
        progress: Option<&dutchman_core::Progress<'_>>,
    ) -> Result<(), Error> {
        dutchman_solidcraft::watch_check_memory(self.check_history_memory);
        let (held, available) = if self.memory_stop || self.check_history_memory {
            measured_memory()
        } else {
            (None, None)
        };
        if self.memory_stop {
            if let Some(message) = stop::check(model, held, available) {
                let Some(writer) = &self.without_history else {
                    return Err(Error::MemoryBudget(message));
                };
                report.push(
                    dutchman_core::Severity::Info,
                    "history",
                    format!("feature history left out: {message}; use the full preset to keep it"),
                );
                return writer.write_with_progress(model, out, report, progress);
            }
        }
        if let Some(note) = &self.memory_note {
            report.push(dutchman_core::Severity::Info, "memory", note.clone());
        }
        if self.check_history_memory {
            if let (OutputWriter::SolidCraft(writer), Some(needed)) =
                (&self.writer, self.history_check_bytes)
            {
                let writer = writer.clone().history_check_memory(needed, available);
                writer.write_with_progress(model, out, report, progress)?;
                if let Some((needed, available)) = writer.history_check_skipped() {
                    record_history_check_skip(report, needed, available);
                }
                return Ok(());
            }
        }
        self.writer
            .write_with_progress(model, out, report, progress)
    }
}

fn record_history_check_skip(report: &mut Report, needed: u64, available: u64) {
    report.skip_history_check(needed, available);
    let message = stop::history_check_message(needed, available);
    if let Some(outcome) = report.outcome_mut() {
        if outcome.check == dutchman_core::Check::Verified {
            outcome.check = dutchman_core::Check::Unverified(message.clone());
        }
    }
    if !report
        .losses()
        .iter()
        .any(|loss| loss.subject == "history" && loss.detail == message)
    {
        report.push(dutchman_core::Severity::Info, "history", message);
    }
}

/// What this process holds and what is still free, in bytes. Tests set both with
/// `DUTCHMAN_TEST_MEMORY=held,available`; release builds always measure.
fn measured_memory() -> (Option<u64>, Option<u64>) {
    #[cfg(debug_assertions)]
    if let Some((held, available)) = std::env::var("DUTCHMAN_TEST_MEMORY").ok().and_then(|text| {
        let (held, available) = text.split_once(',')?;
        Some((held.parse().ok()?, available.parse().ok()?))
    }) {
        return (Some(held), Some(available));
    }
    (
        worker::resident_bytes(std::process::id()),
        choices::available_memory(),
    )
}

impl ConvertOptions {
    /// Prepare the history choice from the pre-read estimate, without decoding.
    pub fn writer_for_input(&self, input: &Path) -> PreparedWriter {
        self.prepare_writer(input, None)
    }

    fn prepare_writer(&self, input: &Path, memory_note: Option<String>) -> PreparedWriter {
        // The report's target is a display-only minor. Keep the typed release, including
        // its patch, for writer gates and the default file extension.
        let options = self.clone();
        let solidcraft = json::solidcraft_info(self);
        let memory_stop = !self.no_memory_check
            && self.preset != choices::Preset::Fast
            && self.part.is_none()
            && self.diagnostics_threads <= 1
            && self.to == OutputFormat::Solidcraft;
        let without_history = (memory_stop
            && self.choices().history
            && self.choices().history_within_budget)
            .then(|| {
                ConvertOptions {
                    import_only: true,
                    ..options.clone()
                }
                .output_writer()
            });
        let estimates = choices::read_sizes(input)
            .and_then(|sizes| choices::desktop_estimate_parts(sizes, &options, !options.no_verify));
        let mut usual_stages = Vec::new();
        if let Some(estimates) = estimates {
            if let Some(split) = estimates.split {
                usual_stages.push((
                    dutchman_core::StepKind::Reading,
                    split.read.seconds.saturating_mul(1000),
                ));
                if options.part.is_none() {
                    usual_stages.push((
                        dutchman_core::StepKind::Preparing,
                        split.convert.seconds.saturating_mul(1000),
                    ));
                }
            }
            if let Some(check) = estimates.check {
                usual_stages.push((
                    dutchman_core::StepKind::Checking,
                    check.seconds.saturating_mul(1000),
                ));
            }
        }
        let mark_target = solidcraft
            .as_ref()
            .and_then(|info| info.get("target"))
            .map(|target| {
                target
                    .as_str()
                    .map_or_else(|| target.to_string(), str::to_owned)
            })
            .unwrap_or_default();
        PreparedWriter {
            usual_stages,
            writer: options.output_writer(),
            without_history,
            memory_note,
            solidcraft,
            history_check_bytes: (!self.no_memory_check
                && !self.no_verify
                && self.to == OutputFormat::Solidcraft)
                .then(|| stop::history_check_bytes(input, &options))
                .flatten(),
            check_history_memory: !self.no_memory_check
                && !self.no_verify
                && self.to == OutputFormat::Solidcraft,
            memory_stop,
            made: (self.to == OutputFormat::Solidcraft)
                .then(|| (input.to_path_buf(), self.mark_options(), mark_target)),
        }
    }

    /// The options of this conversion that the mark records.
    fn mark_options(&self) -> Value {
        json!({
            "preset": format!("{:?}", self.preset).to_lowercase(),
            "import_only": self.import_only,
            "no_sketches": self.no_sketches,
            "no_joints": self.no_joints,
            "verify": !self.no_verify,
            "stand_up": self.stand_up,
            "part_positions": format!("{:?}", self.effective_part_positions()).to_lowercase(),
            "stored_placements": self.stored_placements,
        })
    }

    fn preflight(&self, input: &Path, available: Option<u64>) -> PreparedWriter {
        let note = if self.part.is_some() {
            None
        } else {
            choices::memory_check_with(input, self, available).warning()
        };
        self.prepare_writer(input, note)
    }
}

/// Sends a file a conversion replaces to the trash or recycle bin with the system's own tool
/// (`gio trash`, NSFileManager on macOS, the Recycle Bin through PowerShell); if it fails,
/// keeps the file beside the new one as `name.replaced-<time>.sc`. Set `DUTCHMAN_NO_TRASH` to
/// always keep it beside. The file is never deleted.
fn retire_to_trash(path: &Path) -> std::io::Result<()> {
    if std::env::var_os("DUTCHMAN_NO_TRASH").is_none() && move_to_trash(path) && !path.exists() {
        return Ok(());
    }
    dutchman_core::safe_output::keep_as_replaced(path)
}

/// Uses Foundation directly: no Apple Events or Finder Automation permission.
#[cfg(target_os = "macos")]
fn move_to_trash(path: &Path) -> bool {
    use objc2_foundation::{NSFileManager, NSURL};
    let Ok(path) = std::path::absolute(path) else {
        return false;
    };
    let Some(url) = NSURL::from_file_path(path) else {
        return false;
    };
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .is_ok()
}

/// Paths are passed as arguments or environment data, never interpolated into scripts.
#[cfg(not(target_os = "macos"))]
fn move_to_trash(path: &Path) -> bool {
    use std::process::Stdio;
    let mut command = if cfg!(windows) {
        let mut command = dutchman_core::background_command("powershell");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($env:DUTCHMAN_TRASH_PATH, 'OnlyErrorDialogs', 'SendToRecycleBin')",
        ]);
        command
    } else {
        let mut command = dutchman_core::background_command("gio");
        command.args(["trash", "--"]).arg(path);
        command
    };
    command
        .env("DUTCHMAN_TRASH_PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    dutchman_core::activity::status(&mut command, "move a replaced file to the trash")
        .is_ok_and(|status| status.success())
}

/// Where to write the design `output`: itself when `replace` is set or nothing is in its slot
/// (the design and the reports beside it), else the next free `name (2).sc`. Nothing Dutchman
/// did not write in the same slot is replaced.
pub fn resolve_output(output: &Path, replace: bool) -> PathBuf {
    if replace {
        output.to_path_buf()
    } else {
        dutchman_core::safe_output::free_slot(output)
    }
}

/// Where to write the log or report file `path`: itself when `replace` is set or nothing is
/// there, else the next free numbered name.
pub fn resolve_file(path: PathBuf, replace: bool) -> PathBuf {
    if replace {
        path
    } else {
        dutchman_core::safe_output::next_free(&path, &dutchman_core::safe_output::present)
    }
}

/// Writes a log or report file at `path`, making its folder, without replacing a file unless
/// `replace` is set (a taken name gets the next free number); returns where it was written.
pub fn write_file(path: &Path, bytes: &[u8], replace: bool) -> std::io::Result<PathBuf> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    dutchman_core::safe_output::write_new(path, bytes, replace)
}

/// Refuse a destination that names the source, including aliases through symlinks.
pub fn check_output_is_not_input(input: &Path, output: &Path) -> Result<(), String> {
    if dutchman_core::safe_output::same_file(input, output) {
        return Err(format!(
            "output {} is the input file; the input will not be overwritten; choose another output path",
            output.display()
        ));
    }
    Ok(())
}

/// Convert with the shared memory policy, prepared writer, and estimate/choice report fields.
pub fn convert_options_with_progress(
    input: &Path,
    output: &Path,
    options: &ConvertOptions,
    replace: bool,
    search: &PartSearch,
    on_progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
) -> Value {
    telemetry::conversion(input, telemetry::entry(input, options), || {
        convert_options_with_observer(input, output, options, replace, search, on_progress, None)
    })
}

/// Describe a dangling input link without replacing the user's spelling of its path.
pub(crate) fn missing_link(input: &Path) -> Option<String> {
    let target = std::fs::read_link(input).ok()?;
    let error = std::fs::metadata(input).err()?;
    if error.kind() != std::io::ErrorKind::NotFound {
        return None;
    }
    Some(format!(
        "symbolic link {} points to missing target {}; restore the target or choose another input",
        input.display(),
        target.display()
    ))
}

pub(crate) fn convert_options_with_observer(
    input: &Path,
    output: &Path,
    options: &ConvertOptions,
    replace: bool,
    search: &PartSearch,
    on_progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
    observer: Option<std::sync::Arc<dyn dutchman_core::MemberObserver>>,
) -> Value {
    if let Err(message) = check_output_is_not_input(input, output) {
        return json::failure(json::CONVERT, json::input(input), &message);
    }
    if let Some(message) = missing_link(input) {
        return json::failure(json::CONVERT, json::input(input), &message);
    }
    dutchman_core::activity::record(&dutchman_core::activity::Event::Read { path: input });
    if tool_library::is_library(input) {
        return tool_library::convert(input, output, replace);
    }
    // Every drawing file gets a report, even when nothing in it can be read yet.
    if dutchman_core::Format::from_path(input).is_some_and(dutchman_core::Format::is_drawing) {
        return drawings::convert_unread(input);
    }
    if options.diagnostics.as_ref().is_some_and(|path| {
        path == output
            || std::fs::canonicalize(path)
                .ok()
                .zip(std::fs::canonicalize(output).ok())
                .is_some_and(|(a, b)| a == b)
    }) {
        return json::failure(
            json::CONVERT,
            json::input(input),
            "the diagnostic log would be replaced by the output; choose another --diagnostics path",
        );
    }
    diagnostics::run(input, options, on_progress, |callback, log| {
        let available = if options.no_memory_check || options.preset == choices::Preset::Fast {
            None
        } else {
            choices::available_memory()
        };
        let prepared = options.preflight(input, available);
        let progress = dutchman_core::Progress::new(callback)
            .with_stage_estimates(&prepared.usual_stages)
            .with_members(log.map(diagnostics::Log::observer).or(observer));
        convert_prepared(input, output, options, replace, search, &progress, prepared)
    })
}

fn convert_prepared(
    input: &Path,
    output: &Path,
    options: &ConvertOptions,
    replace: bool,
    search: &PartSearch,
    progress: &dutchman_core::Progress<'_>,
    writer: PreparedWriter,
) -> Value {
    let source = link::snapshot(input, options);
    dutchman_core::safe_output::set_retire(retire_to_trash);
    let converted = match options.part {
        Some(part) => dutchman_core::convert_part_with_progress(
            input, output, &writer, replace, search, part, progress,
        ),
        None => {
            dutchman_core::convert_with_progress(input, output, &writer, replace, search, progress)
        }
    };
    let refused = converted
        .as_ref()
        .ok()
        .and_then(|report| report.refused_command().cloned());
    let mut report = match converted {
        Ok(report) => convert_success(input, output, &report),
        Err(err) => {
            let missing_folder = output.parent().filter(|parent| {
                !parent.as_os_str().is_empty()
                    && matches!(parent.try_exists(), Ok(false))
                    && matches!(&err, dutchman_core::Error::Io { path, source }
                        if path == output && source.kind() == std::io::ErrorKind::NotFound)
            });
            let mut report = json::error(json::CONVERT, json::input(input), &err);
            if let Some(folder) = missing_folder {
                if let Some(message) = report.pointer_mut("/error/message") {
                    *message = Value::String(format!(
                        "output folder {} does not exist; Dutchman does not create it. Create the folder and try again.",
                        folder.display()
                    ));
                }
            }
            report
        }
    };
    if options.write_replay && report.get("ok").and_then(Value::as_bool) == Some(true) {
        write_replay_script(output, replace, refused, &mut report);
    }
    if let (Some(solidcraft), Some(fields)) = (writer.solidcraft, report.as_object_mut()) {
        fields.insert("solidcraft".to_owned(), solidcraft);
    }
    json::conversion_choices(&mut report, input, options);
    if !options.no_link_record {
        link::write_for_report(input, output, options, source.as_ref(), &mut report);
    }
    drawings::attach(input, options, &mut report);
    report
}

/// Writes the command script that rebuilds the history of the SolidCraft design `output` to
/// `<output>.replay.json` (the file name with `.replay.json` in place of its suffix), and
/// names it in `report` as `replay_script`; a script that cannot be written is reported as
/// `replay_script_error`. A feature SolidCraft refused on the verified replay is not in the
/// design, so `refused` (its command, with a note naming the refusal) is the script's last step.
fn write_replay_script(output: &Path, replace: bool, refused: Option<Value>, report: &mut Value) {
    let result = (|| {
        let design =
            std::fs::read(output).map_err(|err| format!("cannot read the design: {err}"))?;
        let mut script = dutchman_solidcraft::replay_script(&design)?;
        script.extend(refused);
        let text = serde_json::to_string_pretty(&script).map_err(|err| err.to_string())?;
        let path = output.with_extension("replay.json");
        dutchman_core::safe_output::write_new(&path, text.as_bytes(), replace)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))
    })();
    if let Some(fields) = report.as_object_mut() {
        match result {
            Ok(path) => fields.insert(
                "replay_script".to_owned(),
                json!(path.display().to_string()),
            ),
            Err(why) => fields.insert("replay_script_error".to_owned(), json!(why)),
        };
    }
}

/// Converts `input` into `output`, writing nothing else, and returns the `dutchman.convert/1`
/// report, failed or not. An existing `output` is replaced only when `replace` is set. An
/// assembly's part files are looked for as `search` says (see [`dutchman_core::read_in`]).
pub fn convert(
    input: &Path,
    output: &Path,
    writer: &dyn Writer,
    replace: bool,
    search: &PartSearch,
) -> Value {
    if dutchman_core::Format::from_path(input).is_some_and(dutchman_core::Format::is_drawing) {
        return drawings::convert_unread(input);
    }
    dutchman_core::safe_output::set_retire(retire_to_trash);
    match dutchman_core::convert_traced(input, output, writer, replace, search, &mut |_| {}) {
        Ok(report) => convert_success(input, output, &report),
        Err(err) => json::error(json::CONVERT, json::input(input), &err),
    }
}

/// Converts with ordered progress snapshots and a five-second heartbeat.
pub fn convert_with_progress(
    input: &Path,
    output: &Path,
    writer: &dyn Writer,
    replace: bool,
    search: &PartSearch,
    on_progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
) -> Value {
    dutchman_core::safe_output::set_retire(retire_to_trash);
    let progress = dutchman_core::Progress::new(on_progress);
    if dutchman_core::Format::from_path(input).is_some_and(dutchman_core::Format::is_drawing) {
        return drawings::convert_unread(input);
    }
    match dutchman_core::convert_with_progress(input, output, writer, replace, search, &progress) {
        Ok(report) => convert_success(input, output, &report),
        Err(err) => json::error(json::CONVERT, json::input(input), &err),
    }
}

/// The `dutchman.convert/1` report of a conversion that succeeded.
pub fn convert_success(input: &Path, output: &Path, report: &Report) -> Value {
    let mut out = json::success(json::CONVERT, json::input(input), report);
    let format = if output
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("FCMacro"))
    {
        dutchman_freecad::FORMAT
    } else if output
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("FCStd"))
    {
        dutchman_freecad::run::DOCUMENT_FORMAT
    } else if output
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("swb"))
    {
        dutchman_solidworks::FORMAT
    } else {
        dutchman_solidcraft::FORMAT
    };
    out.insert(
        "output".to_owned(),
        json!({"path": output.display().to_string(), "format": format}),
    );
    let mut report = Value::Object(out);
    fusion_advice::annotate(&mut report);
    report
}

/// What converting a file would carry across, found without writing anything.
pub struct Inspection {
    /// The losses, with the outcome converting would have.
    pub report: Report,
    /// The design's bodies and faces.
    pub bodies: usize,
    pub faces: usize,
    /// For an assembly: how many part files it reads, and how many placements it makes.
    pub assembly: Option<(usize, usize)>,
    /// Whether converting it would succeed: `Err` with why it would fail.
    pub conversion: Result<(), String>,
}

/// Reads `input`, looking for an assembly's part files as `search` says, and works out what
/// converting it would do, without writing anything.
pub fn inspect(input: &Path, search: &PartSearch) -> Result<Inspection, Error> {
    inspect_inner(input, search, None)
}

/// Inspects with read progress and a five-second heartbeat.
pub fn inspect_with_progress(
    input: &Path,
    search: &PartSearch,
    on_progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
) -> Result<Inspection, Error> {
    let progress = dutchman_core::Progress::new(on_progress);
    progress.run(|| inspect_inner(input, search, Some(&progress)))
}

fn inspect_inner(
    input: &Path,
    search: &PartSearch,
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<Inspection, Error> {
    if let Some(progress) = progress {
        progress.stage(dutchman_core::Stage::Input);
    }
    let mut report = Report::default();
    let format = Format::from_path(input).ok_or_else(|| Error::UnknownFormat {
        path: input.to_path_buf(),
    })?;
    let model = dutchman_core::read_with_progress(format, input, search, &mut report, progress)?;
    if let Some(progress) = progress {
        progress.stage(dutchman_core::Stage::Map);
    }
    let writer = SolidCraftWriter::new();
    let conversion = writer.convertible(&model);
    let outcome = writer.plan(&model, &mut report);
    report.set_outcome(outcome);
    Ok(Inspection {
        conversion,
        report,
        bodies: model.ir.geometry.bodies.len(),
        faces: model.ir.geometry.faces.len(),
        assembly: model
            .assembly
            .as_ref()
            .map(|assembly| (assembly.parts.len(), assembly.placements.len())),
    })
}

/// The `dutchman.inspect/1` report of inspecting `input`, failed or not.
pub fn inspect_report(input: &Path, search: &PartSearch) -> Value {
    match inspect(input, search) {
        Ok(inspection) => inspection.json(input),
        Err(err) => json::error(json::INSPECT, json::input(input), &err),
    }
}

/// Reads `input` and lists its bodies, its feature timeline with what Dutchman can map of each
/// feature, and its parameters: the `dutchman.contents/1` report. Nothing is written and
/// SolidCraft is not run; steps only SolidCraft can confirm are named as such.
pub fn contents(input: &Path, search: &PartSearch) -> Result<Value, Error> {
    contents_inner(input, search, None)
}

/// Lists contents with read progress and a five-second heartbeat.
pub fn contents_with_progress(
    input: &Path,
    search: &PartSearch,
    on_progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
) -> Result<Value, Error> {
    let progress = dutchman_core::Progress::new(on_progress);
    progress.run(|| contents_inner(input, search, Some(&progress)))
}

fn contents_inner(
    input: &Path,
    search: &PartSearch,
    progress: Option<&dutchman_core::Progress<'_>>,
) -> Result<Value, Error> {
    if let Some(progress) = progress {
        progress.stage(dutchman_core::Stage::Input);
    }
    let mut report = Report::default();
    let format = Format::from_path(input).ok_or_else(|| Error::UnknownFormat {
        path: input.to_path_buf(),
    })?;
    let model = dutchman_core::read_with_progress(format, input, search, &mut report, progress)?;
    if let Some(progress) = progress {
        progress.stage(dutchman_core::Stage::Map);
    }
    let writer = SolidCraftWriter::new()
        .target_version(Some(dutchman_solidcraft::SolidCraftVersion::default()));
    let parts = writer.verdicts(&model);
    Ok(json::contents(
        input,
        &report,
        &parts,
        &writer.resolved_version().to_string(),
        model
            .assembly
            .as_ref()
            .map(|assembly| (assembly.parts.len(), assembly.placements.len())),
    ))
}

/// The `dutchman.contents/1` report of listing `input`, failed or not.
pub fn contents_report(input: &Path, search: &PartSearch) -> Value {
    contents(input, search)
        .unwrap_or_else(|err| json::error(json::CONTENTS, json::input(input), &err))
}

impl Inspection {
    /// The `dutchman.inspect/1` report.
    pub fn json(&self, input: &Path) -> Value {
        let mut out = json::success(json::INSPECT, json::input(input), &self.report);
        out.insert(
            "geometry".to_owned(),
            json!({"bodies": self.bodies, "faces": self.faces}),
        );
        out.insert(
            "conversion".to_owned(),
            match &self.conversion {
                Ok(()) => json!({"possible": true, "reason": null}),
                Err(reason) => json!({"possible": false, "reason": reason}),
            },
        );
        if let Some((parts, placements)) = self.assembly {
            out.insert(
                "assembly".to_owned(),
                json!({"parts": parts, "placements": placements}),
            );
        }
        Value::Object(out)
    }
}

#[cfg(test)]
mod option_tests {
    use super::*;

    #[test]
    fn prepared_writer_keeps_the_explicit_target_and_patch() {
        for version in ["0.25.1", "0.44.1"] {
            let target: SolidCraftVersion = version.parse().unwrap();
            let options = ConvertOptions {
                solidcraft_version: Some(target),
                no_verify: true,
                no_memory_check: true,
                ..Default::default()
            };
            let prepared = options.prepare_writer(Path::new("synthetic.onshape-bundle"), None);
            assert_eq!(prepared.solidcraft.unwrap()["target"], target.minor());
            let OutputWriter::SolidCraft(writer) = prepared.writer else {
                panic!("Expected the SolidCraft writer");
            };
            assert_eq!(writer.resolved_version(), target);
        }
    }

    #[test]
    fn a_skipped_final_assembly_check_cannot_claim_overall_verification() {
        use dutchman_core::{Check, Mode, Outcome};
        for (before, after) in [
            (
                Check::Verified,
                Check::Unverified(stop::history_check_message(9_000_000_000, 2_000_000_000)),
            ),
            (
                Check::Partial("retained prefix unverified".into()),
                Check::Partial("retained prefix unverified".into()),
            ),
        ] {
            let mut report = Report::default();
            report.set_outcome(Outcome {
                mode: Mode::PartialHistory,
                check: before,
                features: Vec::new(),
            });
            record_history_check_skip(&mut report, 9_000_000_000, 2_000_000_000);
            assert_eq!(report.outcome().unwrap().check, after);
            assert_eq!(
                report.history_check_skipped(),
                Some((9_000_000_000, 2_000_000_000))
            );
        }
    }

    #[test]
    fn prepared_writers_preserve_explicit_patch_targets() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("synthetic.ipt");
        std::fs::write(&input, b"synthetic").unwrap();
        for release in ["0.18.2", "0.25.1", "0.44.1"] {
            let target: SolidCraftVersion = release.parse().unwrap();
            let options = ConvertOptions {
                no_verify: true,
                solidcraft: Some(dir.path().join("missing-solidcraft-cli")),
                solidcraft_version: Some(target),
                ..Default::default()
            };
            let prepared = options.prepare_writer(&input, None);
            let OutputWriter::SolidCraft(writer) = &prepared.writer else {
                panic!("expected the SolidCraft writer");
            };
            assert_eq!(writer.resolved_version(), target);
            assert_eq!(prepared.extension(), target.extension());
            assert_eq!(
                prepared.solidcraft.as_ref().unwrap()["target"],
                target.minor()
            );
            let Some(OutputWriter::SolidCraft(fallback)) = &prepared.without_history else {
                panic!("expected the geometry-only fallback");
            };
            assert_eq!(fallback.resolved_version(), target);
        }
    }

    #[test]
    fn memory_policy_never_enables_a_check_the_user_disabled() {
        let input = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
        for (no_verify, no_memory_check, guarded) in [
            (false, false, true),
            (true, false, false),
            (false, true, false),
            (true, true, false),
        ] {
            let options = ConvertOptions {
                no_verify,
                no_memory_check,
                ..Default::default()
            };
            let prepared = options.prepare_writer(&input, None);
            assert_eq!(prepared.check_history_memory, guarded);
            assert_eq!(prepared.history_check_bytes.is_some(), guarded);
        }
    }

    #[test]
    fn standard_can_fall_back_to_geometry_and_the_others_cannot() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("synthetic.ipt");
        std::fs::write(&input, b"synthetic").unwrap();
        let writer = |preset| {
            ConvertOptions {
                preset,
                ..Default::default()
            }
            .preflight(&input, None)
        };
        let standard = writer(choices::Preset::Standard);
        assert!(standard.memory_stop && standard.without_history.is_some());
        let full = writer(choices::Preset::Full);
        assert!(full.memory_stop && full.without_history.is_none());
        let fast = writer(choices::Preset::Fast);
        assert!(!fast.memory_stop && fast.without_history.is_none());
    }

    #[test]
    fn solidworks_output_stays_hidden_and_off_until_enabled() {
        use clap::ValueEnum;
        let hidden = OutputFormat::Solidworks.to_possible_value().unwrap();
        assert!(hidden.is_hide_set());
        assert_eq!(
            OutputFormat::from_str("solidworks", true),
            Ok(OutputFormat::Solidworks)
        );
        let model = Model {
            ir: cadmpeg_ir::examples::unit_cube().unwrap(),
            fidelity: None,
            name: "Synthetic".to_owned(),
            source_file: None,
            source_step: None,
            configuration_geometry: Default::default(),
            merge_bodies: false,
            openscad: None,
            assembly: None,
        };
        let writer = ConvertOptions {
            to: OutputFormat::Solidworks,
            ..Default::default()
        }
        .writer();
        assert_eq!(writer.extension(), "swb");
        let gate = "SolidWorks macro output is not supported yet";
        let write = || {
            let mut out = Vec::new();
            writer.write(&model, &mut out, &mut Report::default())
        };
        let off = crate::features::with_solidworks_macro(false, write).unwrap_err();
        assert!(off.to_string().contains(gate), "{off}");
        // Enabled, the writer itself runs: the cube has no history for it to rebuild.
        let on = crate::features::with_solidworks_macro(true, write).unwrap_err();
        assert!(!on.to_string().contains(gate), "{on}");
        assert!(on.to_string().contains("SolidWorks"), "{on}");
        let report = convert_success(
            Path::new("in.f3d"),
            Path::new("out.swb"),
            &Report::default(),
        );
        assert_eq!(report["output"]["format"], dutchman_solidworks::FORMAT);
    }
}

#[cfg(test)]
#[path = "../tests/support/net.rs"]
mod test_support;

pub mod from_solidcraft;

/// Locate the macOS desktop executable in its bundle or standard install folders.
pub fn macos_desktop(
    exe: &std::path::Path,
    home: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    let bundled = exe
        .ancestors()
        .find(|path| path.extension().is_some_and(|ext| ext == "app"))
        .map(|app| app.join("Contents/MacOS/Dutchman"));
    let user =
        home.map(|home| home.join("Applications/Dutchman Convert.app/Contents/MacOS/Dutchman"));
    [
        bundled,
        user,
        Some(std::path::PathBuf::from(
            "/Applications/Dutchman Convert.app/Contents/MacOS/Dutchman",
        )),
    ]
    .into_iter()
    .flatten()
    .find(|path| path.is_file())
}

#[cfg(test)]
mod macos_desktop_tests {
    #[test]
    fn finds_user_install_and_prefers_running_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir
            .path()
            .join("Applications/Dutchman Convert.app/Contents/MacOS/Dutchman");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, b"synthetic").unwrap();
        assert_eq!(
            super::macos_desktop(&dir.path().join("bin/dutchman"), Some(dir.path())),
            Some(user)
        );
        let bundle = dir.path().join("Elsewhere.app/Contents");
        std::fs::create_dir_all(bundle.join("MacOS")).unwrap();
        let app = bundle.join("MacOS/Dutchman");
        std::fs::write(&app, b"synthetic").unwrap();
        assert_eq!(
            super::macos_desktop(&bundle.join("Helpers/dutchman"), Some(dir.path())),
            Some(app)
        );
    }
}

#[cfg(all(test, target_os = "macos"))]
mod macos_retirement_tests {
    #[test]
    fn missing_file_falls_back_without_creating_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing ' \" design.sc");
        assert!(!super::move_to_trash(&path));
        assert!(super::retire_to_trash(&path).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

/// Command-line program entry point.
pub mod cli;
mod exit_codes;
/// Stdio server program entry point.
pub mod mcp_entry;

mod share_scratch;
