//! `dutchman sync`: keep converted designs up to date with their source files.
//!
//! Every conversion writes a link record beside its design (see [`crate::link`]). Sync finds the
//! records under a folder, compares each source's SHA-256 with the record, and converts again
//! only the sources that changed, with the options the record holds. The new design replaces the
//! old one atomically; a conversion that fails leaves the old design and record as they were.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use clap::Args;
use serde_json::Value;

use crate::{batch, inputs, link, watch, worker, ConvertOptions};

/// One line of sync output.
pub const SCHEMA: &str = "dutchman.sync-event/1";

/// Command-line settings for keeping a folder of designs up to date.
#[derive(Args)]
pub struct Command {
    /// Folder to search, with its subfolders, for link records (`<design>.link.json`).
    #[arg(verbatim_doc_comment)]
    pub folder: PathBuf,
    /// Keep running: wait for a source to be saved and settle, then convert it again.
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub watch: bool,
    /// With --watch: seconds between scans.
    #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::interval, long, default_value = "5")]
    #[arg(verbatim_doc_comment)]
    pub interval: std::num::NonZeroU64,
    /// With --watch: seconds a source's size and modification time must stay unchanged.
    #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::settle, long, default_value_t = 10)]
    #[arg(verbatim_doc_comment)]
    pub settle: u64,
    /// Seconds allowed per conversion.
    #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::timeout, long, default_value_t = worker::DEFAULT_TIMEOUT.as_secs())]
    #[arg(verbatim_doc_comment)]
    pub timeout: u64,
    /// Megabytes allowed per conversion (0: unlimited).
    #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::max_memory, long, default_value_t = worker::DEFAULT_MAX_MEMORY_MB)]
    #[arg(verbatim_doc_comment)]
    pub max_memory: u64,
    /// Write history without checking it in SolidCraft.
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub no_verify: bool,
    /// The SolidCraft CLI that checks a written history against the original geometry.
    #[arg(long, value_name = "PATH", conflicts_with = "no_verify")]
    #[arg(verbatim_doc_comment)]
    pub solidcraft: Option<PathBuf>,
    /// Print one JSON event per line.
    #[arg(long)]
    #[arg(verbatim_doc_comment)]
    pub json: bool,
}

/// How one design stands after a check.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Event {
    Unchanged,
    Updated,
    Failed,
    SourceMissing,
    /// The source changed and the design was not converted again (auto-update is off).
    Changed,
    /// Onshape sources are refreshed only by an explicit fetch.
    Onshape,
}

impl Event {
    /// The `event` of a JSON line, and the word that leads a text line.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Event::Unchanged => ("unchanged", "unchanged"),
            Event::Updated => ("updated", "updated"),
            Event::Failed => ("failed", "failed"),
            Event::SourceMissing => ("source_missing", "source missing"),
            Event::Changed => ("changed", "changed"),
            Event::Onshape => ("onshape", "Onshape source"),
        }
    }
}

struct Outcome {
    event: Event,
    message: String,
    report: Option<Value>,
}

impl Outcome {
    fn new(event: Event, message: impl Into<String>) -> Self {
        Self {
            event,
            message: message.into(),
            report: None,
        }
    }
}

/// A design whose record has been read.
struct Design {
    folder: PathBuf,
    record: Value,
    output: PathBuf,
    source: PathBuf,
}

/// What converting a design again needs besides the design.
pub struct Context {
    /// The program each conversion runs in, as a child within `limits`; `None` converts in
    /// this process, without limits.
    pub program: Option<PathBuf>,
    pub limits: worker::Limits,
    /// Write history without checking it in SolidCraft.
    pub no_verify: bool,
    /// The SolidCraft CLI that checks a written history.
    pub solidcraft: Option<PathBuf>,
}

/// Runs once over the folder, or until a signal with `--watch`. `Ok(false)` when a design
/// failed to update.
pub fn run(command: &Command) -> Result<bool, String> {
    let folder = std::path::absolute(&command.folder).map_err(|e| e.to_string())?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", command.folder.display()));
    }
    let context = Context {
        program: Some(
            batch::Settings::isolated()?
                .worker
                .ok_or("cannot find converter worker")?,
        ),
        limits: worker::Limits {
            timeout: Duration::from_secs(command.timeout.max(1)),
            max_memory: (command.max_memory > 0)
                .then_some(command.max_memory.saturating_mul(1 << 20)),
            design: Some(worker::DEFAULT_DESIGN_LIMIT),
        },
        no_verify: command.no_verify,
        solidcraft: command.solidcraft.clone(),
    };
    if command.watch {
        let stop = crate::shutdown::graceful_shutdown()?;
        let mut printer = Printer {
            command,
            folder: &folder,
        };
        return watch_folder(
            &Timing {
                settle: Duration::from_secs(command.settle),
                interval: Duration::from_secs(command.interval.get()),
            },
            &folder,
            &context,
            &stop,
            &mut printer,
        );
    }
    let records = find_records(&folder);
    if records.is_empty() && !command.json {
        eprintln!("dutchman: no link records under {}", folder.display());
    }
    let mut ok = true;
    for record in records {
        let started = Instant::now();
        let outcome = check_record(&record, &context, None, true, &|_| {});
        ok &= outcome.event != Event::Failed;
        emit(command, &folder, &record, started, &outcome)?;
    }
    Ok(ok)
}

/// The link records under `folder`, in path order. Hidden folders (conversions in progress,
/// version control) and symbolic links are not followed.
pub(crate) fn find_records(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !name.starts_with('.') {
                    pending.push(path);
                }
            } else if kind.is_file() && name.ends_with(".link.json") && !name.starts_with('.') {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn load(record_path: &Path) -> Result<Design, String> {
    use std::io::Read;
    let file =
        std::fs::File::open(record_path).map_err(|e| format!("cannot read the record: {e}"))?;
    let mut bytes = Vec::new();
    file.take((1 << 20) + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read the record: {e}"))?;
    if bytes.len() > 1 << 20 {
        return Err(
            "The link record is too large. Convert the source again to create a new record.".into(),
        );
    }
    let record: Value = serde_json::from_slice(&bytes).map_err(|e| {
        format!("The link record could not be read as JSON; convert the source again: {e}")
    })?;
    if record
        .get("schema")
        .and_then(Value::as_str)
        .is_none_or(|schema| !schema.starts_with("dutchman.link/"))
    {
        return Err("not a dutchman link record".to_owned());
    }
    let folder = record_path
        .parent()
        .map(Path::to_path_buf)
        .ok_or("the record has no folder")?;
    let file = record
        .pointer("/output/file")
        .and_then(Value::as_str)
        .filter(|file| {
            !file.is_empty() && Path::new(file).file_name() == Some(std::ffi::OsStr::new(file))
        })
        .ok_or("the record names no output file")?;
    let source = record
        .pointer("/source/path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .ok_or("the record names no source")?;
    let source = Path::new(source);
    let source = if source.is_absolute() {
        source.to_path_buf()
    } else {
        folder.join(source)
    };
    let mut candidates = vec![source.clone()];
    if let Some(original) = record
        .pointer("/source/original_path")
        .and_then(Value::as_str)
    {
        let original = PathBuf::from(original);
        if original.is_absolute() {
            candidates.push(original);
        }
    }
    let folders = crate::sync_state::read()
        .folders
        .into_iter()
        .map(|f| f.output)
        .chain(crate::from_solidcraft::remembered_folders());
    for output in folders {
        if let Ok(relative) = record_path.strip_prefix(&folder) {
            let other_record = output.join(relative);
            if other_record != record_path {
                if let Ok(bytes) = std::fs::File::open(&other_record).and_then(|file| {
                    let mut bytes = Vec::new();
                    file.take((1 << 20) + 1).read_to_end(&mut bytes)?;
                    Ok(bytes)
                }) {
                    if bytes.len() > 1 << 20 {
                        continue;
                    }
                    if let Ok(other) = serde_json::from_slice::<Value>(&bytes) {
                        if other.get("source") == record.get("source") {
                            if let Some(path) =
                                other.pointer("/source/path").and_then(Value::as_str)
                            {
                                candidates.push(output.join(path));
                            }
                        }
                    }
                }
            }
        }
    }
    let source = if is_onshape(&source) {
        // A missing Onshape snapshot still requires an explicit fetch.
        source
    } else {
        candidates
            .iter()
            .find(|p| p.is_file())
            .cloned()
            .unwrap_or(source)
    };
    Ok(Design {
        output: folder.join(file),
        folder,
        record,
        source,
    })
}

/// How a design's source stands against its record.
enum Standing {
    Onshape,
    /// The source has the recorded bytes.
    Current,
    /// The source differs; what it is now.
    Changed(link::Source, Option<inputs::Change>),
    Missing,
    /// The source could not be read.
    Unreadable(String),
}

/// Compares a design's source with its record, converting nothing.
fn inspect(design: &Design) -> Standing {
    if is_onshape(&design.source) {
        return Standing::Onshape;
    }
    let meta = match std::fs::metadata(&design.source) {
        Ok(meta) if meta.is_file() => meta,
        Ok(_) => return Standing::Missing,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Standing::Missing,
        Err(e) => {
            return Standing::Unreadable(format!(
                "Cannot read source {}: {e}. Check its permissions and try sync again.",
                design.source.display()
            ));
        }
    };
    // Metadata alone can still match after read permission is removed.
    if let Err(e) = std::fs::File::open(&design.source) {
        return Standing::Unreadable(format!(
            "Cannot read source {}: {e}. Check its permissions and try sync again.",
            design.source.display()
        ));
    }
    let has_output = design.output.is_file();
    // A board is also built from other files; one that changed or went missing counts as a
    // change even when the chosen file did not.
    let input = inputs::changed(&design.record, &design.source);
    if has_output && input.is_none() && link::stamp_unchanged(&design.record, &meta) {
        return Standing::Current;
    }
    let digest = match watch::hash(&design.source) {
        Ok(digest) => digest,
        Err(e) => {
            return Standing::Unreadable(format!(
                "Cannot read source {}: {e}. Check its permissions and try sync again.",
                design.source.display()
            ));
        }
    };
    let recorded = design
        .record
        .pointer("/source/sha256")
        .and_then(Value::as_str);
    if has_output && input.is_none() && recorded == Some(digest.as_str()) {
        return Standing::Current;
    }
    Standing::Changed(link::Source::with_metadata(digest, &meta), input)
}

/// Looks at one design and converts it again when its source changed.
fn check_record(
    record_path: &Path,
    context: &Context,
    stop: Option<&AtomicBool>,
    convert: bool,
    progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
) -> Outcome {
    let design = match load(record_path) {
        Ok(design) => design,
        Err(why) => return Outcome::new(Event::Failed, why),
    };
    match inspect(&design) {
        Standing::Onshape => Outcome::new(Event::Onshape, ONSHAPE_STATUS),
        Standing::Current => Outcome::new(Event::Unchanged, ""),
        Standing::Missing => missing(&design),
        Standing::Unreadable(why) => Outcome::new(Event::Failed, why),
        Standing::Changed(_, input) if !convert => Outcome::new(
            Event::Changed,
            input.map(|change| change.to_string()).unwrap_or_default(),
        ),
        Standing::Changed(source, _) => {
            match reconvert(&design, &source, context, stop, progress) {
                Ok(report) => Outcome {
                    event: Event::Updated,
                    message: String::new(),
                    report: Some(report),
                },
                Err((message, report)) => Outcome {
                    event: Event::Failed,
                    message,
                    report,
                },
            }
        }
    }
}

/// How a design found by [`scan`] stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanStatus {
    /// The source has the recorded bytes.
    Current,
    /// The source changed since the design was converted.
    Changed,
    /// Onshape sources are refreshed only by an explicit fetch.
    Onshape,
    /// The source file is not there.
    Missing,
    /// The record or the source could not be read, and why.
    Unreadable(String),
}

/// One design with a link record.
#[derive(Clone, Debug)]
pub struct Entry {
    /// The link record (`<design>.link.json`).
    pub record: PathBuf,
    /// The converted design, when the record names it; else the record.
    pub output: PathBuf,
    /// The source file the design was converted from; empty when the record is unreadable.
    pub source: PathBuf,
    /// The program the source comes from (Fusion, Inventor, ...); empty when not known.
    pub program: String,
    pub status: ScanStatus,
    /// When `status` is `Changed` because another file the design was built from (not the source
    /// file itself) changed or went missing: which one.
    pub input_change: Option<inputs::Change>,
}

/// Looks at every design with a link record under `folder`, in path order, and says how it
/// stands. Converts nothing and writes nothing.
pub fn scan(folder: &Path) -> Vec<Entry> {
    find_records(folder)
        .into_iter()
        .map(|record| {
            read_entry(&record).unwrap_or_else(|why| Entry {
                output: record.clone(),
                record,
                source: PathBuf::new(),
                program: String::new(),
                status: ScanStatus::Unreadable(why),
                input_change: None,
            })
        })
        .collect()
}

/// Inspect one record using the same source comparison as a folder scan.
pub(crate) fn read_entry(record: &Path) -> Result<Entry, String> {
    let design = load(record)?;
    let mut input_change = None;
    let status = match inspect(&design) {
        Standing::Onshape => ScanStatus::Onshape,
        Standing::Current => ScanStatus::Current,
        Standing::Changed(_, change) => {
            input_change = change;
            ScanStatus::Changed
        }
        Standing::Missing => ScanStatus::Missing,
        Standing::Unreadable(why) => ScanStatus::Unreadable(why),
    };
    Ok(Entry {
        program: dutchman_core::Format::from_path(&design.source)
            .map(|format| format.family().to_owned())
            .unwrap_or_default(),
        output: design.output,
        source: design.source,
        record: record.to_path_buf(),
        status,
        input_change,
    })
}

/// Converts the source of `entry` again and replaces its design and record, with the options the
/// record holds. Returns the conversion's `dutchman.convert/1` report, naming the design. On
/// failure the design and record are as they were; the message says why, with the conversion's
/// report when it made one.
pub fn update(
    entry: &Entry,
    context: &Context,
    stop: Option<&AtomicBool>,
    on_progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
) -> Result<Value, (String, Option<Value>)> {
    let design = load(&entry.record).map_err(|why| (why, None))?;
    if is_onshape(&design.source) {
        return Err((ONSHAPE_STATUS.to_owned(), None));
    }
    let meta = std::fs::metadata(&design.source)
        .ok()
        .filter(std::fs::Metadata::is_file)
        .ok_or_else(|| (format!("Source unavailable. Looked for {}. Restore the source there or convert it again to create a new link record.", design.source.display()), None))?;
    let digest = watch::hash(&design.source).map_err(|e| {
        (
            format!(
                "Cannot read source {}: {e}. Check its permissions and try sync again.",
                design.source.display()
            ),
            None,
        )
    })?;
    let source = link::Source::with_metadata(digest, &meta);
    reconvert(&design, &source, context, stop, on_progress)
}

fn missing(design: &Design) -> Outcome {
    Outcome::new(
        Event::SourceMissing,
        format!(
            "Source unavailable. Looked for {}. Restore the source there or convert it again to create a new link record.",
            design.source.display()
        ),
    )
}

/// Converts the source again and replaces the design and its record. On failure the design and
/// record are as they were, and the message (with the conversion's report, when it made one)
/// says why.
fn reconvert(
    design: &Design,
    source: &link::Source,
    context: &Context,
    stop: Option<&AtomicBool>,
    on_progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
) -> Result<Value, (String, Option<Value>)> {
    let fail = |message: String| (message, None);
    if std::fs::symlink_metadata(&design.output).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(fail(
            "The output is a symbolic link. Choose another output or convert again explicitly."
                .into(),
        ));
    }
    if !matches!(
        crate::mark::slot(&design.output, &design.source),
        crate::mark::Slot::Ours | crate::mark::Slot::Free
    ) {
        return Err(fail(format!(
            "Cannot update {}: the destination design has been edited or belongs to another source. Neither copy was overwritten. To keep the destination, convert the source to a different output path. To use the source instead, back up the destination, then convert the source again to this output path with --replace.",
            design.output.display()
        )));
    }
    let mut options = link::options_from_record(&design.record, &design.folder).map_err(fail)?;
    options.telemetry_entry = Some(crate::telemetry::EntryPoint::Sync);
    options.no_verify = context.no_verify;
    options.solidcraft.clone_from(&context.solidcraft);
    // The record names the published design, so it is written after publishing.
    options.no_link_record = true;
    let stage = tempfile::Builder::new()
        .prefix(".dutchman-sync-")
        .tempdir_in(&design.folder)
        .map_err(|e| fail(format!("cannot stage the conversion: {e}")))?;
    let staged = stage
        .path()
        .join("result")
        .with_extension(design.output.extension().unwrap_or_default());
    let mut job = batch::Job {
        requested: None,
        planned_output: None,
        checked_output: None,
        project_files: None,
        fallback: None,
        input: design.source.clone(),
        output: design.output.clone(),
        replace: false,
        search: crate::PartSearch::default(),
    };
    batch::prepare(std::slice::from_mut(&mut job), &options);
    job.output.clone_from(&staged);
    job.replace = false;
    let report =
        crate::telemetry::conversion(&job.input, crate::telemetry::EntryPoint::Sync, || {
            match (&context.program, options.part) {
                (None, _) => crate::convert_options_with_progress(
                    &job.input,
                    &job.output,
                    &options,
                    false,
                    &job.search,
                    on_progress,
                ),
                (Some(program), Some(part)) => {
                    convert_part(program, &job, &options, part, on_progress)
                }
                (Some(program), None) => batch::convert_isolated_job_with_progress(
                    program,
                    &job,
                    &options,
                    &context.limits,
                    stop,
                    on_progress,
                ),
            }
        });
    if report.get("ok").and_then(Value::as_bool) != Some(true) {
        let message = report
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("the conversion failed")
            .to_owned();
        return Err((message, Some(report)));
    }
    if !staged.is_file() {
        return Err(("the conversion wrote no design".to_owned(), Some(report)));
    }
    std::fs::read(&staged)
        .and_then(|bytes| dutchman_core::safe_output::write_own(&design.output, &bytes))
        .map_err(|e| {
            (
                format!("cannot replace {}: {e}", design.output.display()),
                Some(report.clone()),
            )
        })?;
    let written = link::record(&design.source, &design.output, &options, &report, source)
        .and_then(|record| link::write_file(&link::path_for(&design.output), &record));
    let mut report = report;
    // The conversion wrote to its staging file; the design is where the record says.
    if let Some(path) = report.pointer_mut("/output/path") {
        *path = Value::String(design.output.display().to_string());
    }
    match written {
        Ok(()) => Ok(report),
        Err(why) => Err((
            format!("converted, but the link record is not updated: {why}"),
            Some(report),
        )),
    }
}

/// One part of a design is converted by `dutchman convert --part`, in a child of its own.
fn convert_part(
    program: &Path,
    job: &batch::Job,
    options: &ConvertOptions,
    part: dutchman_core::PartSelection,
    progress: &(dyn Fn(dutchman_core::ProgressEvent) + Send + Sync),
) -> Value {
    let failure = |message: &str| {
        crate::json::failure(
            crate::json::CONVERT,
            crate::json::input(&job.input),
            message,
        )
    };
    let mut command = dutchman_core::background_command(program);
    command.env("DUTCHMAN_INTERNAL_TELEMETRY_PARENT", "1");
    command.args(["convert", "--json"]);
    command.args(options.to_args());
    command.args(worker::search_args(&job.search));
    command.args(["--part", &part.number.to_string()]);
    if part.children {
        command.arg("--with-children");
    }
    if let Some(feature) = part.stop_at_feature {
        command.args(["--stop-at-feature", &feature.to_string()]);
    }
    command.arg(&job.input).arg(&job.output);
    command.stdin(std::process::Stdio::null());
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    dutchman_core::activity::pass_on(&mut command);
    let result = dutchman_core::activity::spawn(&mut command, "convert a synced design").and_then(
        |mut child| {
            let stderr = child.stderr.take();
            std::thread::scope(|scope| {
                scope.spawn(move || {
                    use std::io::{BufRead, Read};
                    if let Some(mut stderr) = stderr {
                        // Bound progress records, then drain any remaining diagnostics.
                        for line in std::io::BufReader::new((&mut stderr).take(4 * 1024 * 1024))
                            .lines()
                            .map_while(Result::ok)
                        {
                            if let Ok(value) = serde_json::from_str::<Value>(&line) {
                                if let Some(event) = crate::json::parse_progress(&value) {
                                    progress(event);
                                }
                            }
                        }
                        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
                    }
                });
                child.wait_with_output()
            })
        },
    );
    match result {
        Ok(output) => serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            failure(&format!(
                "the conversion printed no report: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }),
        Err(e) => failure(&format!("cannot start the converter: {e}")),
    }
}

fn emit(
    command: &Command,
    folder: &Path,
    record: &Path,
    started: Instant,
    outcome: &Outcome,
) -> Result<(), String> {
    // The design (the record without its `.link.json`), as the folder given names it; a record
    // that cannot be read is named by itself.
    let path = load(record).map_or_else(|_| record.to_path_buf(), |design| design.output);
    let path = path.strip_prefix(folder).unwrap_or(&path);
    watch::write_event(
        SCHEMA,
        command.json,
        outcome.event.names(),
        path,
        started,
        &outcome.message,
        outcome.report.as_ref(),
    )
}

/// What a source (or record) looked like when last seen.
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
    digest: Option<String>,
    /// For a design source: the recorded input files' sizes and times (`None` when gone).
    inputs: Vec<inputs::Stamp>,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
    Some(Stamp {
        size: meta.len(),
        modified: meta.modified().ok()?,
        digest: path
            .file_name()
            .filter(|n| meta.len() <= 1 << 20 && n.to_string_lossy().ends_with(".link.json"))
            .and_then(|_| watch::hash(path).ok()),
        inputs: Vec::new(),
    })
}

/// What the watch knows of one record.
#[derive(Default)]
struct Seen {
    /// The source as last observed, and since when it has been unchanged.
    source: Option<(Stamp, Instant)>,
    /// The source and record as they were when last checked.
    handled: Option<(Stamp, Option<Stamp>)>,
    /// The record as it was when it was last reported unreadable.
    broken: Option<Option<Stamp>>,
    /// Whether the source is reported missing.
    missing: bool,
    /// Whether the source changed and was left alone because auto-update was off.
    held: bool,
}

/// How often the watch scans and how long a source must rest before it counts as saved.
struct Timing {
    settle: Duration,
    interval: Duration,
}

/// What the watch loop tells its caller, and asks of it.
trait Sink {
    /// Whether a changed source is converted again; read at every check, so it can change
    /// while the watch runs. When it is off, a change is only reported (`Event::Changed`) and
    /// converted once this turns on.
    fn auto_update(&self) -> bool {
        true
    }
    /// One design's outcome.
    fn event(&mut self, record: &Path, started: Instant, outcome: &Outcome) -> Result<(), String>;
    /// Conversion stage progress, forwarded from the isolated converter.
    fn updating(&mut self, _design: &Path, _percent: u8) {}
    /// Whether this design has an explicit manual update request.
    fn requested(&self, _design: &Path) -> bool {
        false
    }
    /// A scan of the folder ended.
    fn scanned(&mut self) {}
}

/// Prints each event, as `dutchman sync --watch` does.
struct Printer<'a> {
    command: &'a Command,
    folder: &'a Path,
}

impl Sink for Printer<'_> {
    fn event(&mut self, record: &Path, started: Instant, outcome: &Outcome) -> Result<(), String> {
        emit(self.command, self.folder, record, started, outcome)
    }
}

fn watch_folder(
    timing: &Timing,
    folder: &Path,
    context: &Context,
    stop: &AtomicBool,
    sink: &mut dyn Sink,
) -> Result<bool, String> {
    let settle = timing.settle;
    let interval = timing.interval;
    let mut states: BTreeMap<PathBuf, Seen> = BTreeMap::new();
    let mut next_scan = Instant::now();
    let mut first_scan = true;
    let mut ok = true;
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() < next_scan {
            std::thread::sleep(Duration::from_millis(25));
            continue;
        }
        let records = find_records(folder);
        states.retain(|path, _| records.contains(path));
        for record in records {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let state = states.entry(record.clone()).or_default();
            let record_stamp = stamp(&record);
            let design = match load(&record) {
                Ok(design) => design,
                Err(why) => {
                    if state.broken.as_ref() != Some(&record_stamp) {
                        state.broken = Some(record_stamp);
                        sink.event(&record, Instant::now(), &Outcome::new(Event::Failed, why))?;
                        ok = false;
                    }
                    continue;
                }
            };
            if is_onshape(&design.source) {
                if state.broken.as_ref() != Some(&record_stamp) {
                    state.broken = Some(record_stamp);
                    sink.event(
                        &record,
                        Instant::now(),
                        &Outcome::new(Event::Onshape, ONSHAPE_STATUS),
                    )?;
                }
                continue;
            }
            state.broken = None;
            let Some(mut current) = stamp(&design.source) else {
                state.source = None;
                state.handled = None;
                if !state.missing {
                    state.missing = true;
                    sink.event(&record, Instant::now(), &missing(&design))?;
                }
                continue;
            };
            state.missing = false;
            // The other files the design was built from count as part of its source: an edit
            // to one starts the same settle period, and a repeat check waits for another.
            let (input_stamps, newest) = inputs::stamps(&design.record, &design.source);
            current.inputs = input_stamps;
            if let Some(newest) = newest {
                current.modified = current.modified.max(newest);
            }
            let converting = sink.auto_update() || sink.requested(&design.output);
            if state.handled.as_ref() == Some(&(current.clone(), record_stamp.clone()))
                && !(state.held && converting)
            {
                continue;
            }
            let observation = state.source.get_or_insert_with(|| {
                // Copies can keep their source's modification time, so a watch waits a whole
                // settle period from first seeing a file; at startup a file's own age counts.
                let since = if first_scan {
                    let age = SystemTime::now()
                        .duration_since(current.modified)
                        .unwrap_or_default();
                    Instant::now()
                        .checked_sub(age.min(settle))
                        .unwrap_or_else(Instant::now)
                } else {
                    Instant::now()
                };
                (current.clone(), since)
            });
            if observation.0 != current {
                *observation = (current.clone(), Instant::now());
                state.handled = None;
                state.held = false;
            }
            // Settle by elapsed observation time. A network or cloud file can carry a
            // future timestamp from another clock; waiting for that date can stall forever.
            if observation.1.elapsed() < settle {
                continue;
            }
            let started = Instant::now();
            if converting
                && check_record(&record, context, Some(stop), false, &|_| {}).event
                    == Event::Changed
            {
                sink.updating(&design.output, 0);
            }
            let outcome = std::thread::scope(|scope| {
                let (tx, rx) = std::sync::mpsc::channel();
                let record = &record;
                let worker = scope.spawn(move || {
                    check_record(record, context, Some(stop), converting, &|event| {
                        let _ = tx.send(event);
                    })
                });
                let mut percent = 0;
                for event in rx {
                    percent = percent.max(progress_percent(event.stage));
                    sink.updating(&design.output, percent);
                }
                worker.join().unwrap_or_else(|_| {
                    Outcome::new(
                        Event::Failed,
                        "The conversion worker stopped. Try updating again.",
                    )
                })
            });
            state.held = outcome.event == Event::Changed;
            // Remember the source as it was before converting: a save during the conversion
            // makes it differ, and so settles and converts again.
            state.handled = Some((current, stamp(&record)));
            ok &= outcome.event != Event::Failed;
            // The handled stamp suppresses repeats. Publish every newly checked state,
            // including a repaired source matching its last successful conversion.
            sink.event(&record, started, &outcome)?;
        }
        sink.scanned();
        first_scan = false;
        next_scan = Instant::now()
            .checked_add(interval)
            .ok_or("polling interval is too large; choose fewer seconds")?;
    }
    Ok(ok)
}

/// How a design stands, as [`watch`] reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The design matches its source.
    Unchanged,
    /// The source changed and the design was converted again.
    Updated,
    /// The design could not be updated; the previous design is kept.
    Failed,
    /// The source file is gone.
    SourceMissing,
    /// The source changed and the design was left alone, as auto-update is off.
    Changed,
    /// Onshape sources are refreshed only by an explicit fetch.
    Onshape,
}

/// One design's outcome, from [`watch`].
#[derive(Clone, Debug)]
pub struct Observed {
    /// The design (`.sc`) the link record belongs to; the record path when it cannot be read.
    pub design: PathBuf,
    pub status: Status,
    /// Why, for a failure or a missing source; empty otherwise.
    pub message: String,
    /// The conversion's report, when one was made.
    pub report: Option<Value>,
}

/// What [`watch`] asks of its caller, and tells it.
pub trait Observer {
    /// Whether a changed source is converted again. Read at every check, so it can change
    /// while the watch runs: off reports `Status::Changed` and leaves the design as it is.
    fn auto_update(&self) -> bool {
        true
    }
    /// A design's outcome. An unchanged design is reported once, then only when it changes.
    fn event(&mut self, observed: Observed);
    /// Conversion stage progress, forwarded from the isolated converter.
    fn updating(&mut self, _design: &Path, _percent: u8) {}
    /// Whether this design has an explicit manual update request.
    fn requested(&self, _design: &Path) -> bool {
        false
    }
    /// A scan of the folder ended.
    fn scanned(&mut self) {}
}

/// Settings for [`watch`], for a program other than the command line.
#[derive(Clone, Debug)]
pub struct WatchSettings {
    /// The program that converts in a child process: `dutchman` itself, or a program that
    /// calls `dutchman::worker::run_if_worker` first.
    pub program: PathBuf,
    /// Time between scans.
    pub interval: Duration,
    /// How long a source's size and modification time must stay unchanged.
    pub settle: Duration,
    /// Time allowed per conversion.
    pub timeout: Duration,
    /// Megabytes allowed per conversion (0: unlimited).
    pub max_memory_mb: u64,
    /// Write history without checking it in SolidCraft.
    pub no_verify: bool,
    /// The SolidCraft CLI that checks a written history.
    pub solidcraft: Option<PathBuf>,
}

impl WatchSettings {
    /// The command line's defaults, converting with `program`.
    pub fn new(program: PathBuf) -> Self {
        Self {
            program,
            interval: Duration::from_secs(5),
            settle: Duration::from_secs(10),
            timeout: worker::DEFAULT_TIMEOUT,
            max_memory_mb: worker::DEFAULT_MAX_MEMORY_MB,
            no_verify: false,
            solidcraft: None,
        }
    }
}

struct Forward<'a>(&'a mut dyn Observer);

impl Sink for Forward<'_> {
    fn auto_update(&self) -> bool {
        self.0.auto_update()
    }
    fn updating(&mut self, design: &Path, percent: u8) {
        self.0.updating(design, percent);
    }
    fn requested(&self, design: &Path) -> bool {
        self.0.requested(design)
    }
    fn event(&mut self, record: &Path, _started: Instant, outcome: &Outcome) -> Result<(), String> {
        let design = load(record).map_or_else(|_| record.to_path_buf(), |design| design.output);
        self.0.event(Observed {
            design,
            status: match outcome.event {
                Event::Unchanged => Status::Unchanged,
                Event::Updated => Status::Updated,
                Event::Failed => Status::Failed,
                Event::SourceMissing => Status::SourceMissing,
                Event::Changed => Status::Changed,
                Event::Onshape => Status::Onshape,
            },
            message: outcome.message.clone(),
            report: outcome.report.clone(),
        });
        Ok(())
    }
    fn scanned(&mut self) {
        self.0.scanned();
    }
}

/// Watches `folder` as `dutchman sync --watch` does, until `stop` is set, reporting to
/// `observer` instead of printing. `Err` when the folder is not one or the interval cannot
/// be waited.
pub fn watch(
    folder: &Path,
    settings: &WatchSettings,
    stop: &AtomicBool,
    observer: &mut dyn Observer,
) -> Result<(), String> {
    let folder = std::path::absolute(folder).map_err(|e| e.to_string())?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let context = Context {
        program: Some(settings.program.clone()),
        limits: worker::Limits {
            timeout: settings.timeout.max(Duration::from_secs(1)),
            max_memory: (settings.max_memory_mb > 0)
                .then_some(settings.max_memory_mb.saturating_mul(1 << 20)),
            design: Some(worker::DEFAULT_DESIGN_LIMIT),
        },
        no_verify: settings.no_verify,
        solidcraft: settings.solidcraft.clone(),
    };
    let timing = Timing {
        settle: settings.settle,
        interval: settings.interval.max(Duration::from_millis(100)),
    };
    watch_folder(&timing, &folder, &context, stop, &mut Forward(observer)).map(|_| ())
}

/// Stage boundaries from the same events used by desktop result cards.
fn progress_percent(stage: dutchman_core::Stage) -> u8 {
    use dutchman_core::Stage;
    match stage {
        Stage::Input => 0,
        Stage::Decode => 10,
        Stage::Map => 60,
        Stage::Project => 40,
        Stage::SolidCraft => 95,
        Stage::Write => 80,
    }
}

/// Status shared by Sync surfaces; checking never spends Onshape API calls.
pub const ONSHAPE_STATUS: &str = "Onshape source: refresh it by fetching again";

/// Whether a local snapshot comes from Onshape.
pub fn is_onshape(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("onshape-bundle"))
}

/// The saved fetch link, without opening or decoding the native snapshot.
pub fn fetch_link(record: &Path) -> Option<String> {
    let design = load(record).ok()?;
    design
        .record
        .pointer("/source/url")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[cfg(test)]
mod progress_tests {
    #[test]
    fn conversion_stages_report_intermediate_progress() {
        use dutchman_core::Stage;
        let values = [
            Stage::Input,
            Stage::Decode,
            Stage::Project,
            Stage::Map,
            Stage::Write,
            Stage::SolidCraft,
        ]
        .map(super::progress_percent);
        assert_eq!(values, [0, 10, 40, 60, 80, 95]);
    }
}

#[cfg(test)]
mod windows_acceptance_tests {
    use super::*;

    #[test]
    fn copied_record_uses_original_source_and_detects_record_edits() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("part.sldprt");
        std::fs::write(&source, b"synthetic").unwrap();
        let record = dir.path().join("copy.link.json");
        let value = serde_json::json!({
            "schema": link::SCHEMA,
            "source": {"path": "missing/part.sldprt", "original_path": source},
            "output": {"file": "copy.sc"}
        });
        std::fs::write(&record, value.to_string()).unwrap();
        assert_eq!(load(&record).unwrap().source, source);
        let before = stamp(&record);
        let mut changed = value;
        changed["output"]["file"] = serde_json::json!("next.sc");
        std::fs::write(&record, changed.to_string()).unwrap();
        assert!(before != stamp(&record));
    }

    #[test]
    fn malformed_records_reach_the_observer() {
        let dir = tempfile::tempdir().unwrap();
        let record = dir.path().join("x.link.json");
        struct Rows(usize);
        impl Observer for Rows {
            fn event(&mut self, event: Observed) {
                assert_eq!(event.status, Status::Failed);
                assert!(event.design.ends_with("x.link.json"));
                assert_eq!(event.message, "Cannot read record");
                self.0 += 1;
            }
        }
        let mut rows = Rows(0);
        for bytes in [
            "{}",
            "{ not json",
            "",
            r#"{"schema":"dutchman.link/1","source":{}}"#,
        ] {
            std::fs::write(&record, bytes).unwrap();
            assert!(read_entry(&record).is_err());
            Forward(&mut rows)
                .event(
                    &record,
                    Instant::now(),
                    &Outcome::new(Event::Failed, "Cannot read record"),
                )
                .unwrap();
        }
        assert_eq!(rows.0, 4);
    }

    #[test]
    fn future_source_timestamps_settle_by_observation_time() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("future.sldprt");
        std::fs::write(&source, b"synthetic").unwrap();
        let future = SystemTime::now() + Duration::from_secs(86400);
        std::fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(future))
            .unwrap();
        let record = dir.path().join("future.link.json");
        std::fs::write(
            &record,
            serde_json::json!({
                "schema": link::SCHEMA,
                "source": {"path": source},
                "output": {"file": "future.sc"}
            })
            .to_string(),
        )
        .unwrap();
        let stop = AtomicBool::new(false);
        struct Rows<'a> {
            stop: &'a AtomicBool,
            started: Instant,
            events: usize,
        }
        impl Sink for Rows<'_> {
            fn auto_update(&self) -> bool {
                false
            }
            fn event(&mut self, _: &Path, _: Instant, outcome: &Outcome) -> Result<(), String> {
                assert_eq!(outcome.event.names().0, "changed");
                assert!(self.started.elapsed() >= Duration::from_millis(30));
                self.events += 1;
                self.stop.store(true, Ordering::Relaxed);
                Ok(())
            }
            fn scanned(&mut self) {
                // Bound a regression without leaving a watch thread behind. A passing run
                // stops at its first event; the bound only has to outlast a busy machine.
                if self.started.elapsed() > Duration::from_secs(30) {
                    self.stop.store(true, Ordering::Relaxed);
                }
            }
        }
        let mut rows = Rows {
            stop: &stop,
            started: Instant::now(),
            events: 0,
        };
        let context = Context {
            program: None,
            limits: worker::Limits::default(),
            no_verify: true,
            solidcraft: None,
        };
        watch_folder(
            &Timing {
                settle: Duration::from_millis(30),
                interval: Duration::from_millis(5),
            },
            dir.path(),
            &context,
            &stop,
            &mut rows,
        )
        .unwrap();
        assert_eq!(rows.events, 1);
    }

    #[test]
    fn sync_keeps_each_source_in_a_mixed_folder() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["fusion.f3d", "part.sldprt", "assembly.sldasm", "free.FCStd"] {
            std::fs::write(dir.path().join(name), b"synthetic").unwrap();
        }
        let plan = batch::plan_sync(&[dir.path().to_path_buf()], &dir.path().join("out"));
        assert_eq!(plan.jobs.len(), 4);
        assert_eq!(
            plan.jobs
                .iter()
                .map(|j| &j.output)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            4
        );
    }
}
