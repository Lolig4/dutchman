//! Plain presentation data for conversion reports, shared by graphical front ends.
//!
//! Builders accept the stable JSON reports, so serialized reports and freshly converted
//! reports follow the same rules. They never change the report or add text to JSON output.

use crate::report_policy::ReportPolicy;
use crate::{anon, issue, json};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Progress of a file, including files that have no conversion report yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Waiting,
    Converting,
    Converted,
    Failed,
    /// Stopped at a limit and resumable: not a failure.
    Stopped,
    NotStarted,
    Skipped,
}

/// The result of a file, independently of any UI's colors or icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Waiting,
    Converting,
    Converted,
    ConvertedWithLosses,
    Flattened,
    Incomplete,
    Failed,
    /// A drawing file that is recognized but whose sheets are not read yet: not a failure.
    NotSupported,
    /// Stopped at a limit and resumable: not a failure.
    Stopped,
    NotStarted,
    Skipped,
}

/// A loss's two separately drawn strings, plus its complete text for other renderers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LossLine {
    pub level: String,
    /// What the default view shows: the note's plain sentence when
    /// `dutchman_core::PLAIN_NOTES` covers it, else its subject and message.
    pub text: String,
    pub full_text: String,
}

/// Losses at one level, in their original order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LossGroup {
    pub level: String,
    pub count: usize,
    pub lines: Vec<LossLine>,
}

/// A component's losses in the CLI's shared severity order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentView {
    pub heading: String,
    pub severity_rank: u8,
    pub lines: Vec<LossLine>,
}

/// Everything a front end needs to describe a file's conversion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileView {
    pub name: String,
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub status: Status,
    pub status_word: &'static str,
    /// Smaller ranks need attention first. Equal ranks retain input order.
    pub severity_rank: u8,
    pub outcome: String,
    pub capability: Option<String>,
    pub error: Option<String>,
    pub incomplete: bool,
    /// None means there is no missing-parts recovery; Some(empty) means none were found.
    pub missing_parts: Option<Vec<String>>,
    pub missing_summary: Option<String>,
    pub assembly: Option<String>,
    pub assembly_causes: Vec<String>,
    /// What "unverified" means, when this file's editable history was not checked.
    pub unverified_note: Option<String>,
    /// Counts of the notes the default view lists.
    pub loss_summary: String,
    pub losses: Vec<LossGroup>,
    /// The notes the default view lists, by component, each leading with its plain sentence.
    /// Notes that change nothing the person sees are left out.
    pub components: Vec<ComponentView>,
    /// The raw subject, code and message of the notes the card lists that lead with a plain
    /// sentence, for the "Details" toggle. A note with no plain sentence that changes nothing
    /// the person sees is in neither list.
    pub details: Vec<LossLine>,
    pub developer_details: Vec<LossLine>,
    /// Whether the report has any note, so the full log is worth saving.
    pub has_log: bool,
    pub can_report: bool,
    /// Converted reports start collapsed; failed reports offer help immediately.
    pub report_case: Option<ReportCase>,
}

/// Why reporting is offered for this file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportCase {
    Failed,
    Converted,
}

pub const REPORT_CONVERTED: &str = "Something wrong? Report this file";
pub const SEND_CONVERTED_INTRO: &str =
    "If the converted result has lost features, wrong placement, or missing colors, help us fix it:";

/// The third card's note for a Fusion tool library.
pub const SEND_TOOLS_STEP_NOTE: &str =
    "The other export of the same library lets us check every tool's sizes.";

/// The panel's intro for a Fusion tool library.
pub const SEND_TOOLS_INTRO: &str = "If tools are missing or their sizes are wrong, help us fix it:";

pub const REPORT_HELP: &str = "Opens a prefilled GitHub issue under your GitHub username.";
pub const MISSING_HELP: &str =
    "Choose the folder that holds them, or one of them, to convert this file again \
             searching there too.";
pub const REPORT_COPIED: &str =
    "The anonymous report is copied: paste it into the form's \"Anonymous report for this \
     file\" box.";

/// A pure issue-form action. Anonymization and random salt creation happen at the caller.
#[derive(Clone, Debug, PartialEq)]
pub struct ReportLink {
    pub issue: issue::Issue,
    /// What to tell the reporter once the anonymous report is on the clipboard.
    pub copy_notice: &'static str,
}

impl ReportLink {
    pub fn new(issue: issue::Issue) -> Self {
        Self {
            issue,
            copy_notice: REPORT_COPIED,
        }
    }
}

pub fn report_link(report: &Value, anonymous: &Value) -> ReportLink {
    let issue = issue::fill(report, anonymous);
    ReportLink::new(issue)
}

/// The secondary way to report a failed file: nothing of the file, no names.
pub const REPORT_BUTTON: &str = "File a GitHub issue ↗";
/// The folded section of a failed card that holds the other ways to send the file.
pub const SEND_FOLD: &str = "Help us fix it";
pub const SEND_INTRO: &str =
    "If this file opens in the app that made it, it's a bug in Dutchman. Help us fix it:";
pub const SEND_JOIN_TITLE: &str = "Join our Discord";
pub const SEND_JOIN_BUTTON: &str = "Open invite";
pub const SEND_JOIN_NOTE: &str = "Already in? Skip this step.";
pub const SEND_DM_TITLE: &str = "DM Dutchy";
pub const SEND_DM_BUTTON: &str = "Copy and open DM";
pub const SEND_STEP_TITLE: &str = "Please add a STEP export";
pub const SEND_STEP_TEXT: &str = "Strongly recommended: a STEP export of the exact same design \
     (same version, part positions, and state) lets us check every part. It really helps us fix it.";
/// The third card for a drawing, which has no STEP export: the same drawing as a PDF or DXF.
pub const SEND_DRAWING_TITLE: &str = "Please add a PDF or DXF export";
pub const SEND_DRAWING_TEXT: &str = "If you have one, a PDF or DXF export of the same drawing \
     lets us check what the sheets should show. It really helps us fix it.";
pub const SEND_SMALL_PRINT: &str = "Only the Dutchman team sees it. It's never published or \
     used in public tests, and we delete it on request.";
pub const SEND_COPIED: &str = "The message is copied: paste it into the DM with Dutchy.";

/// Which app shows the steps, as they say where the file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Desktop,
    Web,
}

/// The steps that vary on the "send the file privately" path, from the policy and the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendSteps {
    /// What to do in the DM.
    pub dm_text: String,
    pub intro: String,
    /// Whether the file goes in by hand, so the desktop app shows its folder.
    pub drag: bool,
    /// Whether to ask for a STEP export too.
    pub step_card: bool,
    /// The third card's title and note: a STEP export of the design, or for a Fusion tool library
    /// the same library exported the other way.
    pub step_title: String,
    pub step_note: Option<&'static str>,
}

impl SendSteps {
    pub fn new(
        policy: &ReportPolicy,
        size_bytes: Option<u64>,
        report: &Value,
        surface: Surface,
    ) -> Self {
        let drag = policy.fits_discord(size_bytes);
        let dm_text = match (drag, surface) {
            (true, Surface::Desktop) => "Drag the file in (its folder is open).".to_owned(),
            (true, Surface::Web) => "Drag the file in (the file you picked).".to_owned(),
            (false, _) if crate::tool_library::is_report(report) => format!(
                "Paste the message. Dutchy replies with a private upload link for the tool library ({} hours).",
                policy.private_link.hours
            ),
            (false, _) => format!(
                "Paste the message. Dutchy replies with a private upload link (up to {}).",
                policy.link_limits()
            ),
        };
        Self {
            dm_text,
            intro: if crate::tool_library::is_report(report) {
                SEND_TOOLS_INTRO.to_owned()
            } else if let Some(intro) = drawing_intro(report) {
                intro
            } else if report.get("ok").and_then(Value::as_bool) == Some(true) {
                SEND_CONVERTED_INTRO.to_owned()
            } else {
                SEND_INTRO.to_owned()
            },
            drag,
            step_card: !source_is_step(report),
            step_title: if crate::tool_library::is_report(report) {
                crate::tool_library::other_export_title(report)
            } else if not_supported_yet(report) {
                SEND_DRAWING_TITLE.to_owned()
            } else {
                SEND_STEP_TITLE.to_owned()
            },
            step_note: if crate::tool_library::is_report(report) {
                Some(SEND_TOOLS_STEP_NOTE)
            } else if not_supported_yet(report) {
                Some(SEND_DRAWING_TEXT)
            } else {
                None
            },
        }
    }
}

/// Whether `report` is of a drawing file that is recognized but whose sheets are not read yet.
pub fn not_supported_yet(report: &Value) -> bool {
    report.pointer("/drawing/status").and_then(Value::as_str) == Some("not_decoded")
}

/// The panel's intro for a drawing that is not read yet, naming the app from the file's format.
fn drawing_intro(report: &Value) -> Option<String> {
    if !not_supported_yet(report) {
        return None;
    }
    let id = report.pointer("/input/format").and_then(Value::as_str)?;
    let format = dutchman_core::Format::ALL
        .into_iter()
        .find(|f| f.id() == id)?;
    Some(format!(
        "Dutchman doesn't read {} drawings yet. If you can share the file, these steps send it privately; you don't have to:",
        format.family()
    ))
}

/// Whether the file of `report` is itself a STEP file.
fn source_is_step(report: &Value) -> bool {
    report.pointer("/input/format").and_then(Value::as_str) == Some("step")
}

/// Whether a STEP of the file of `report` is known to be at hand.
pub fn step_known(report: &Value) -> Option<bool> {
    source_is_step(report).then_some(true)
}

/// The fixed word for the failure in `report`, if it has one.
pub fn error_code(report: &Value) -> Option<&str> {
    ["/error/code", "/error/kind", "/reason/code"]
        .into_iter()
        .find_map(|key| report.pointer(key).and_then(Value::as_str))
}

/// The anonymous report of the file `report` is of, and the file's id in it, under the run's
/// `salt`: the same id the run's diagnostic log gives the file.
pub fn anonymous_report(
    report: &Value,
    out_dir: &Path,
    salt: &anon::Salt,
    run: &anon::Run,
) -> (Value, String) {
    let input = report
        .pointer("/input/path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_default();
    let id = salt.file_id(&input);
    let batch = json!({"results": [report]});
    let (anonymous, _) = anon::report(&batch, &[input], out_dir, salt, run);
    (anonymous, id)
}

/// A loss as the default view shows it: its plain sentence when there is one.
pub fn loss_line(loss: &Value) -> LossLine {
    let view = json::plain_view(loss);
    if view.rewritten {
        return LossLine {
            text: view.summary,
            ..raw_loss_line(loss)
        };
    }
    raw_loss_line(loss)
}

/// A loss as the Details view shows it: its subject and message, whatever the table says.
pub fn raw_loss_line(loss: &Value) -> LossLine {
    let field = |key: &str| loss.get(key).and_then(Value::as_str).unwrap_or("");
    LossLine {
        level: field("level").to_owned(),
        text: format!("{}: {}", field("subject"), field("message")),
        full_text: json::loss_line(loss, true).0,
    }
}

impl FileView {
    /// Present a report using its paths and final result.
    pub fn from_report(report: &Value) -> Self {
        let path = |key| {
            report
                .pointer(key)
                .and_then(Value::as_str)
                .map(PathBuf::from)
        };
        let input = path("/input/path").unwrap_or_default();
        let progress = if crate::saved_report::output_written(report)
            || (json::incomplete_message(report).is_some() && report.get("error").is_none())
        {
            Progress::Converted
        } else {
            Progress::Failed
        };
        Self::new(
            &input,
            path("/output/path").as_deref(),
            progress,
            Some(report),
        )
    }

    /// Present a file during a run. Paths are supplied separately for queued files.
    pub fn new(
        input: &Path,
        output: Option<&Path>,
        progress: Progress,
        report: Option<&Value>,
    ) -> Self {
        let incomplete = report.is_some_and(incomplete);
        let missing_parts = report.and_then(missing_parts);
        let missing_summary = missing_parts.as_deref().map(missing_summary);
        let every_note: Vec<&Value> = report
            .and_then(|r| r.get("losses"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect();
        // Notes that change nothing the person sees stay in the details only.
        let raw: Vec<&Value> = every_note
            .iter()
            .copied()
            .filter(|loss| {
                json::is_shown(loss)
                    && (!json::developer_detail(loss) || json::plain_view(loss).rewritten)
            })
            .collect();
        let flattened = report
            .and_then(|r| r.pointer("/verification/status"))
            .and_then(Value::as_str)
            == Some("flattened");
        let status = match progress {
            Progress::Waiting => Status::Waiting,
            Progress::Converting => Status::Converting,
            Progress::Failed if report.is_some_and(not_supported_yet) => Status::NotSupported,
            Progress::Failed => Status::Failed,
            Progress::Stopped => Status::Stopped,
            Progress::NotStarted => Status::NotStarted,
            Progress::Skipped => Status::Skipped,
            Progress::Converted if incomplete => Status::Incomplete,
            Progress::Converted if flattened => Status::Flattened,
            Progress::Converted if !raw.is_empty() => Status::ConvertedWithLosses,
            Progress::Converted => Status::Converted,
        };
        let (status_word, severity_rank) = match status {
            Status::Failed => ("Failed", 0),
            Status::NotSupported => ("Not supported yet", 1),
            Status::Incomplete => ("Incomplete", 0),
            Status::Flattened => ("Converted, no history", 1),
            Status::Converted | Status::ConvertedWithLosses
                if report.is_some_and(is_board_report) =>
            {
                ("Converted", if status == Status::Converted { 2 } else { 1 })
            }
            Status::Converted | Status::ConvertedWithLosses
                if report.is_some_and(crate::tool_library::is_report) =>
            {
                let left = report
                    .and_then(|r| r.pointer("/tools/not_written"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if left == 0 {
                    ("Converted", 2)
                } else {
                    ("Converted, some tools left out", 1)
                }
            }
            Status::Converted | Status::ConvertedWithLosses => {
                let word = match report.and_then(|r| r.get("mode")).and_then(Value::as_str) {
                    Some("partial_history") => "Partly converted",
                    Some("history") => "Converted",
                    _ => "Converted, no history",
                };
                (word, if status == Status::Converted { 2 } else { 1 })
            }
            Status::Stopped => ("Stopped", 3),
            Status::Waiting => ("Waiting", 3),
            Status::Converting => ("Converting", 3),
            Status::NotStarted => ("Not started", 3),
            Status::Skipped => ("Skipped", 3),
        };
        let losses = ["Info", "Degraded", "Dropped"]
            .into_iter()
            .filter_map(|level| {
                let lines: Vec<_> = raw
                    .iter()
                    .filter(|l| l.get("level").and_then(Value::as_str) == Some(level))
                    .map(|l| loss_line(l))
                    .collect();
                (!lines.is_empty()).then(|| LossGroup {
                    level: level.to_owned(),
                    count: lines.len(),
                    lines,
                })
            })
            .collect();
        let components = report
            .map(json::shown_components)
            .unwrap_or_default()
            .into_iter()
            .map(|c| ComponentView {
                heading: format!(
                    "{}: {}",
                    c.file.as_deref().unwrap_or("The design"),
                    c.summary()
                ),
                severity_rank: if c.dropped > 0 {
                    0
                } else if c.degraded > 0 || c.flattened.is_some() {
                    1
                } else {
                    2
                },
                lines: c.losses.into_iter().map(loss_line).collect(),
            })
            .collect();
        let error = report
            .and_then(|r| r.pointer("/error/message"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let assembly_lines = report.map(json::completeness_lines).unwrap_or_default();
        let report_case =
            if missing_parts.is_some() || report.and_then(error_code) == Some("output_exists") {
                None
            } else if progress == Progress::Converted && report.is_some() {
                Some(ReportCase::Converted)
            } else if error.is_some() && progress != Progress::Stopped {
                Some(ReportCase::Failed)
            } else {
                None
            };
        Self {
            name: input
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| input.display().to_string()),
            input: input.to_path_buf(),
            output: output.map(Path::to_path_buf),
            status,
            status_word,
            severity_rank,
            outcome: error.clone().unwrap_or_else(|| {
                if progress == Progress::Converted {
                    report.map(outcome).unwrap_or_default()
                } else {
                    String::new()
                }
            }),
            capability: report.and_then(json::status_line),
            can_report: report_case.is_some(),
            report_case,
            error,
            incomplete,
            missing_parts,
            missing_summary,
            assembly: report
                .and_then(json::assembly_line)
                .filter(|_| !assembly_lines.is_empty()),
            unverified_note: report
                .filter(|r| !unchecked_missing(r))
                .and_then(|r| json::unverified_history(r, false)),
            assembly_causes: assembly_lines
                .into_iter()
                .skip(1)
                .map(|s| s.trim().to_owned())
                .collect(),
            loss_summary: loss_counts(&raw),
            losses,
            components,
            details: raw
                .iter()
                .filter(|loss| json::plain_view(loss).rewritten && !json::developer_detail(loss))
                .map(|loss| raw_loss_line(loss))
                .collect(),
            developer_details: every_note
                .iter()
                .filter(|loss| json::developer_detail(loss))
                .map(|loss| raw_loss_line(loss))
                .collect(),
            has_log: !every_note.is_empty(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub converted: usize,
    pub incomplete: usize,
    pub failed: usize,
    /// Drawing files that are recognized but not read yet.
    pub not_supported: usize,
    pub stopped: usize,
    pub not_started: usize,
    pub skipped: usize,
}

/// Files sorted by severity; source indices allow front ends to preserve input order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunView {
    pub files: Vec<(usize, FileView)>,
    pub counts: Counts,
    pub invitation: Option<String>,
    pub summary: Option<String>,
    pub first_to_show: usize,
}

impl RunView {
    /// Present files in a live run, with one invitation derived from all available reports.
    pub fn from_files<'a>(
        files: Vec<FileView>,
        reports: impl IntoIterator<Item = &'a Value>,
        running: bool,
    ) -> Self {
        Self::new(files, json::fixtures_pitch(reports), running)
    }

    pub fn new(files: Vec<FileView>, invitation: Option<String>, running: bool) -> Self {
        let mut counts = Counts::default();
        for file in &files {
            match file.status {
                Status::Converted
                | Status::ConvertedWithLosses
                | Status::Flattened
                | Status::Incomplete => counts.converted += 1,
                Status::Failed => counts.failed += 1,
                Status::NotSupported => counts.not_supported += 1,
                Status::Stopped => counts.stopped += 1,
                Status::NotStarted => counts.not_started += 1,
                Status::Skipped => counts.skipped += 1,
                _ => {}
            }
            counts.incomplete += usize::from(file.status == Status::Incomplete);
        }
        let first_to_show = files
            .iter()
            .position(|f| {
                matches!(
                    f.status,
                    Status::Failed | Status::NotSupported | Status::Incomplete
                )
            })
            .unwrap_or(0);
        let summary = (!files.is_empty()).then(|| {
            if running {
                return format!(
                    "{} of {} done",
                    counts.converted + counts.failed + counts.not_supported + counts.stopped,
                    files.len()
                );
            }
            // A stop is resumable and a drawing not read yet is not a failure: neither is
            // counted as one.
            let mut tail = Vec::new();
            if counts.failed > 0 || (counts.stopped == 0 && counts.not_supported == 0) {
                tail.push(format!("{} failed", counts.failed));
            }
            if counts.not_supported > 0 {
                tail.push(format!("{} not supported yet", counts.not_supported));
            }
            if counts.stopped > 0 {
                tail.push(format!("{} stopped", counts.stopped));
            }
            let failed_or_stopped = tail.join(", ");
            let mut text = if counts.incomplete > 0 {
                format!(
                    "{} converted ({} incomplete), {failed_or_stopped}",
                    counts.converted, counts.incomplete
                )
            } else {
                format!("{} converted, {failed_or_stopped}", counts.converted)
            };
            if counts.not_started > 0 {
                text.push_str(&format!(", {} not started", counts.not_started));
            }
            text
        });
        let mut files: Vec<_> = files.into_iter().enumerate().collect();
        files.sort_by_key(|(_, file)| file.severity_rank);
        Self {
            files,
            counts,
            invitation: if running { None } else { invitation },
            summary,
            first_to_show,
        }
    }

    /// Present either a convert report or a convert-all report. JSON remains untouched.
    pub fn from_report(report: &Value) -> Self {
        let reports: Vec<&Value> = match report.get("results").and_then(Value::as_array) {
            Some(results) => results.iter().collect(),
            None => vec![report],
        };
        let mut view = Self::new(
            reports.iter().map(|r| FileView::from_report(r)).collect(),
            json::fixtures_pitch(reports.iter().copied()),
            false,
        );
        view.counts.skipped = report
            .get("skipped")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        view
    }
}

/// Whether an assembly converted with placements left out or placed empty, or with linked
/// components the file doesn't contain.
pub fn incomplete(report: &Value) -> bool {
    if report.pointer("/reason/kind").and_then(Value::as_str) == Some("incomplete")
        || json::incomplete_message(report).is_some()
        || json::missing_links_message(report).is_some()
    {
        return true;
    }
    report
        .pointer("/completeness/placed_empty")
        .and_then(Value::as_u64)
        .is_some_and(|n| n > 0)
        || report
            .pointer("/completeness/left_out")
            .and_then(Value::as_array)
            .is_some_and(|causes| !causes.is_empty())
}

/// What marks a part file an assembly places as not found, in its loss.
const NOT_FOUND: &str = ": not found at its stored path";

/// The part files an assembly's conversion could not find, by name, when it missed any; an
/// empty list when it failed for want of all of them, without naming them.
pub fn missing_parts(report: &Value) -> Option<Vec<String>> {
    let mut names: Vec<String> = report
        .get("losses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|loss| loss.get("message").and_then(Value::as_str))
        .filter_map(|message| message.find(NOT_FOUND).map(|at| message.get(..at)))
        .flatten()
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    let none_found = report
        .pointer("/error/message")
        .and_then(Value::as_str)
        .is_some_and(|message| message.contains("parts could be found or read"));
    (!names.is_empty() || none_found).then_some(names)
}

/// A missing-parts recovery summary, with at most five names.
pub fn missing_summary(missing: &[String]) -> String {
    const SHOWN: usize = 5;
    let text = match missing.len() {
        0 => "Its part files were not found.".to_owned(),
        n => {
            let mut shown = missing.iter().take(SHOWN).cloned().collect::<Vec<_>>();
            let names = if n > SHOWN {
                shown.push(format!("{} more", n - SHOWN));
                dutchman_core::join_list(&shown, dutchman_core::Conjunction::And)
            } else {
                shown.join(", ")
            };
            let text = format!(
                "{n} part file{} not found: {}",
                if n == 1 { " was" } else { "s were" },
                names
            );
            text
        }
    };
    text
}

/// The missing-design warning, before other result details, with a bounded list of names.
pub fn linked_components_headline(report: &Value) -> Option<String> {
    let missing = report.get("missing_linked_components")?;
    let count = missing.get("count")?.as_u64()?;
    if count == 0 {
        return None;
    }
    let mut text = format!(
        "{count} linked component{} {} in this file. In Fusion, export the assembly as .f3z, or put the linked designs' .f3d files next to it.",
        if count == 1 { "" } else { "s" },
        if count == 1 { "isn't" } else { "aren't" },
    );
    let mut designs = Vec::<(String, u64)>::new();
    if let Some(rows) = missing.get("designs").and_then(Value::as_array) {
        for row in rows.iter().take(200) {
            if let (Some(name), Some(copies)) = (
                row.get("name").and_then(Value::as_str),
                row.get("copies").and_then(Value::as_u64),
            ) {
                designs.push((name.to_owned(), copies));
            }
        }
    } else {
        // Older saved reports only contain a capped list of occurrences.
        for name in missing
            .get("names")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|name| !name.is_empty())
        {
            if let Some((_, copies)) = designs.iter_mut().find(|(design, _)| design == name) {
                *copies = copies.saturating_add(1);
            } else {
                designs.push((name.to_owned(), 1));
            }
        }
    }
    let names: Vec<String> = designs
        .iter()
        .take(10)
        .map(|(name, copies)| {
            if *copies > 1 {
                format!("{name} ({copies} copies)")
            } else {
                name.clone()
            }
        })
        .collect();
    if !names.is_empty() {
        text.push_str("\nMissing: ");
        text.push_str(&names.join(", "));
        let total = missing
            .get("design_count")
            .and_then(Value::as_u64)
            .unwrap_or(u64::try_from(designs.len()).unwrap_or(0));
        let incomplete_names = missing.get("design_count").is_none()
            && count
                > missing
                    .get("names")
                    .and_then(Value::as_array)
                    .map_or(0, |rows| u64::try_from(rows.len()).unwrap_or(0));
        let remaining = total.saturating_sub(u64::try_from(names.len()).unwrap_or(0));
        if remaining > 0 && incomplete_names {
            text.push_str(&format!(" … and at least {remaining} more designs"));
        } else if remaining > 0 {
            text.push_str(&format!(" … and {remaining} more"));
        } else if missing.get("design_count").is_none()
            && count
                > missing
                    .get("names")
                    .and_then(Value::as_array)
                    .map_or(0, |rows| u64::try_from(rows.len()).unwrap_or(0))
        {
            text.push_str(" … (more designs may be missing)");
        }
    }
    Some(text)
}

/// Whether the input uses the electronics module board format.
pub fn is_board_report(report: &Value) -> bool {
    report.pointer("/input/format").and_then(Value::as_str) == Some("module_board")
}

pub const INCOMPLETE_WRITTEN: &str = "The design was written, but it is incomplete.";
pub const UNCHECKED_MISSING: &str =
    "SolidCraft hasn't opened this design yet, so more can be missing than listed here.";

/// Missing items are known from reading alone until SolidCraft opens the design.
fn unchecked_missing(report: &Value) -> bool {
    if !incomplete(report) || !crate::saved_report::output_written(report) {
        return false;
    }
    let checked_geometry = report
        .pointer("/missing_geometry/parts")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts
                .iter()
                .any(|part| part.get("checked") == Some(&Value::Bool(true)))
        });
    let checked = matches!(
        report
            .pointer("/verification/status")
            .and_then(Value::as_str),
        Some("verified" | "differs" | "flattened")
    ) || report
        .get("verification_checks")
        .and_then(Value::as_array)
        .is_some_and(|checks| {
            checks.iter().any(|check| {
                check
                    .get("status")
                    .and_then(Value::as_str)
                    .is_some_and(|status| {
                        matches!(status, "complete" | "checked" | "pass" | "fail")
                    })
                    || matches!(
                        check
                            .pointer("/geometry/body_count/status")
                            .and_then(Value::as_str),
                        Some("pass" | "fail")
                    )
                    || check
                        .pointer("/geometry/bodies")
                        .and_then(Value::as_array)
                        .is_some_and(|bodies| !bodies.is_empty())
            })
        })
        || report
            .pointer("/verification/reason")
            .and_then(Value::as_str)
            .is_some_and(|reason| reason.contains("retained features replay in SolidCraft"));
    !checked_geometry && !checked
}

/// Why a design was written without its history, where the conversion states it.
pub(crate) fn flat_reason(report: &Value) -> Option<&str> {
    report
        .get("losses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|loss| loss.get("subject").and_then(Value::as_str) == Some("history"))
        .filter_map(|loss| loss.get("message").and_then(Value::as_str))
        .find_map(|message| message.strip_prefix("flattened: "))
}

/// What was written, in a sentence.
pub fn outcome(report: &Value) -> String {
    if crate::tool_library::is_report(report) {
        return crate::tool_library::outcome(report);
    }
    let note = report.get("note").and_then(Value::as_str);
    let mut text = outcome_without_memory_note(report);
    if text == "Geometry without history." {
        if let Some(reason) = flat_reason(report) {
            text = format!("Geometry without history: {reason}.");
        }
    }
    if let Some(note) = note.filter(|note| !text.contains(note)) {
        text.push(' ');
        text.push_str(note);
    }
    if let Some(message) = json::missing_links_message(report) {
        if !text.contains(&message) {
            text.push_str(&format!(" {message}"));
        }
    }
    if let Some(message) = json::incomplete_message(report) {
        text.push_str(&format!(" {message}"));
    }
    if report.get("retried_after_low_memory") == Some(&Value::Bool(true))
        && report.get("ok") == Some(&Value::Bool(true))
    {
        text.push_str(" Converted on its own after running out of memory alongside other files.");
    }
    if let Some(message) = report
        .pointer("/source_errors/message")
        .and_then(Value::as_str)
    {
        text.push(' ');
        text.push_str(message);
    }
    if let Some(reason) = report
        .pointer("/history_check_skipped/reason")
        .and_then(Value::as_str)
    {
        if !text.contains(reason) {
            text.push(' ');
            text.push_str(reason);
            text.push('.');
        }
        if report
            .pointer("/history/rebuilt")
            .or_else(|| report.pointer("/history/mapped"))
            .and_then(Value::as_u64)
            .is_some_and(|count| count > 0)
            && !text.contains("unverified")
        {
            text.push_str(" Retained history unverified.");
        }
    }
    if let Some(note) = unchecked_note(report) {
        text.push(' ');
        text.push_str(&note);
    }
    if let Some(note) = region_note(report) {
        text.push(' ');
        text.push_str(&note);
    }
    if let Some(note) = body_note(report) {
        text.push(' ');
        text.push_str(&note);
    }
    if let Some(note) = final_body_note(report) {
        text.push(' ');
        text.push_str(&note);
    }
    if let Some(note) = identity_note(report) {
        text.push(' ');
        text.push_str(&note);
    }
    if incomplete(report) && crate::saved_report::output_written(report) {
        // Keep the result's limits beside the missing items, rather than in later details.
        text = format!("{INCOMPLETE_WRITTEN} {text}");
        if unchecked_missing(report) {
            text = text.replace("; SolidCraft didn't check the result", "");
            if !text.contains(UNCHECKED_MISSING) {
                text.push_str(&format!(" {UNCHECKED_MISSING}"));
            }
        }
    }
    text
}

/// The base features written with their bodies as the design ends, which later joins and cuts
/// re-apply to: those are kept, but editing them may not change the shape.
fn final_body_note(report: &Value) -> Option<String> {
    let names: Vec<&str> = report
        .pointer("/history/features")?
        .as_array()?
        .iter()
        .filter(|feature| feature.get("final_body") == Some(&Value::Bool(true)))
        .map(|feature| {
            feature
                .get("name")
                .and_then(Value::as_str)
                .map_or("A base feature", |name| {
                    name.rsplit(": ").next().unwrap_or(name)
                })
        })
        .collect();
    match names.as_slice() {
        [] => None,
        [name] => Some(format!(
            "{name} holds the body as the design ends. The features after it are kept but \
             re-apply to that body, so editing them may not change the shape."
        )),
        all => Some(format!(
            "{} base features hold their bodies as the design ends. The features after them are \
             kept but re-apply to those bodies, so editing them may not change the shape.",
            all.len()
        )),
    }
}

/// The rebuilt features of a partial history whose bodies nothing confirmed against the
/// source's: they may be in the wrong place, so the card counts them apart from the others,
/// names up to five of them, and says what to do.
fn unchecked_note(report: &Value) -> Option<String> {
    const SHOWN: usize = 5;
    let count = report.pointer("/history/unchecked")?.as_u64()?;
    if count == 0 {
        return None;
    }
    let names: Vec<String> = report
        .pointer("/history/features")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|feature| {
            feature.get("body_unchecked") == Some(&Value::Bool(true))
                && feature.get("status").and_then(Value::as_str) == Some("mapped")
                && feature.get("reapplied") != Some(&Value::Bool(true))
        })
        .filter_map(|feature| feature.get("name").and_then(Value::as_str))
        .map(|name| name.rsplit(": ").next().unwrap_or(name).to_owned())
        .collect();
    let named = if names.len() <= SHOWN && u64::try_from(names.len()) == Ok(count) {
        format!(
            " ({})",
            dutchman_core::join_list(&names, dutchman_core::Conjunction::And)
        )
    } else {
        String::new()
    };
    let (subject, those, them) = if count == 1 {
        ("1 rebuilt feature".to_owned(), "that feature", "it")
    } else {
        (
            format!("{count} rebuilt features"),
            "those features",
            "them",
        )
    };
    let what = if final_shape_is_the_original(report) {
        format!(
            "The finished shape is the original; compare {those} with it before you edit {them}."
        )
    } else {
        format!("Compare {those} with the original before you edit {them}.")
    };
    Some(format!(
        "The position and shape of {subject}{named} couldn't be checked against the original. \
         {what}"
    ))
}

/// Whether what a partial history ends in is the source's own geometry, whole and in place:
/// nothing is missing, no position was assumed, and no feature was re-applied to it.
fn final_shape_is_the_original(report: &Value) -> bool {
    report.get("ok") == Some(&Value::Bool(true))
        && report.get("mode").and_then(Value::as_str) == Some("partial_history")
        && report
            .pointer("/history/reapplied")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            == 0
        && report.pointer("/source_errors/message").is_none()
        && json::missing_links_message(report).is_none()
        && json::incomplete_message(report).is_none()
        && json::missing_parts_message(report).is_none()
        && identity_note(report).is_none()
}

/// The rebuilt extrudes whose sketch region nothing checked against the source. They replay,
/// but one could sweep the wrong region, so the card says how many rather than leave it to
/// the JSON report.
fn region_note(report: &Value) -> Option<String> {
    let count = report
        .pointer("/history/features")?
        .as_array()?
        .iter()
        .filter(|feature| feature.get("profile_unverified") == Some(&Value::Bool(true)))
        .count();
    match count {
        0 => None,
        1 => Some(
            "1 rebuilt extrude may use the wrong sketch region; it couldn't be checked against \
             the source."
                .to_owned(),
        ),
        n => Some(format!(
            "{n} rebuilt extrudes may use the wrong sketch region; it couldn't be checked against \
             the source."
        )),
    }
}

/// The partial histories whose replay doesn't hold the bodies the source stores where the
/// history stops (`history/body-mismatch`). The imported final shape is still right, but the
/// rebuilt features are not the source's, so the card says so, and what to do, rather than
/// leave it to the JSON report.
fn body_note(report: &Value) -> Option<String> {
    const ADVICE: &str =
        "The final shape is correct; check the rebuilt features before editing them.";
    let found: Vec<&str> = report
        .get("losses")?
        .as_array()?
        .iter()
        .filter(|loss| loss.get("code").and_then(Value::as_str) == Some("history/body-mismatch"))
        .map(|loss| loss.get("message").and_then(Value::as_str).unwrap_or(""))
        .collect();
    match found.as_slice() {
        [] => None,
        [why] => Some(match body_difference(why) {
            Some(short) => format!(
                "The rebuilt features don't match the original where the history stops ({short}). {ADVICE}"
            ),
            None => format!(
                "The rebuilt features don't match the original where the history stops. {ADVICE}"
            ),
        }),
        all => Some(format!(
            "In {} parts, the rebuilt features don't match the original where the history stops. {ADVICE}",
            all.len()
        )),
    }
}

/// A body-mismatch message in a few plain words: "0 bodies where it has 1", or "a rebuilt
/// body is 12.6 mm from where it has it". `None` for a message of another form.
fn body_difference(message: &str) -> Option<String> {
    if let Some(rest) = message.strip_prefix("the retained features give ") {
        let (rebuilt, source) = rest.split_once(" where the source has ")?;
        let count = source.split_whitespace().next()?;
        return Some(format!("{rebuilt} where it has {count}"));
    }
    let rest = message.strip_prefix("a retained body sits ")?;
    let distance = rest.strip_suffix(" from where the source has it at the same point")?;
    Some(format!("a rebuilt body is {distance} from where it has it"))
}

/// The parts at their design's origin because their placement could not be read. Among
/// hundreds of losses a warning goes unseen, so this one stays in the sentence always shown.
fn identity_note(report: &Value) -> Option<String> {
    const SHOWN: usize = 3;
    let parts: Vec<&str> = report
        .pointer("/part_positions/assumed")?
        .as_array()?
        .iter()
        .filter(|part| part.get("reason").and_then(Value::as_str) == Some("identity"))
        .filter_map(|part| part.get("part").and_then(Value::as_str))
        .collect();
    let mut shown = parts
        .iter()
        .take(SHOWN)
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    let names = if parts.len() > SHOWN {
        shown.push(format!("{} more", parts.len() - SHOWN));
        dutchman_core::join_list(&shown, dutchman_core::Conjunction::And)
    } else {
        shown.join(", ")
    };
    match parts.len() {
        0 => None,
        1 => Some(format!(
            "1 part may not be where the source has it, because its placement could not be read: {names}."
        )),
        n => Some(format!(
            "{n} parts may not be where the source has them, because their placement could not be read: {names}."
        )),
    }
}

/// Where the editable features of a partial history end and the imported body begins, from the
/// report's feature rows.
fn rest_imported(report: &Value) -> Option<dutchman_core::RestImported> {
    use dutchman_core::FeatureStatus;
    // "Features 1-7 are editable" would count the imported ones: the counts say it instead.
    if report
        .pointer("/history/imported")
        .and_then(Value::as_u64)
        .is_some_and(|count| count > 0)
    {
        return None;
    }
    let rows = report.pointer("/history/features")?.as_array()?;
    dutchman_core::RestImported::find(rows.iter().filter_map(|row| {
        let status = match row.get("status")?.as_str()? {
            "mapped" => FeatureStatus::Mapped,
            "not_needed" => FeatureStatus::NotNeeded,
            "left_out" => FeatureStatus::LeftOut,
            "blocked" => FeatureStatus::Blocked,
            _ => return None,
        };
        Some((
            status,
            row.get("name").and_then(Value::as_str),
            row.get("reason").and_then(Value::as_str),
        ))
    }))
}

fn outcome_without_memory_note(report: &Value) -> String {
    if is_board_report(report) {
        if let Some(text) = board_model_text(report) {
            return text;
        }
        return report
            .get("board_summary")
            .and_then(Value::as_str)
            .unwrap_or("Circuit board converted.")
            .to_owned();
    }
    let field = |pointer: &str| report.pointer(pointer).and_then(Value::as_str);
    // Features kept but re-applied to a base body as the design ends are not rebuilt.
    let reapplied = report
        .pointer("/history/reapplied")
        .and_then(Value::as_u64)
        .filter(|count| *count > 0)
        .map_or(String::new(), |count| {
            format!(", {count} kept and re-applied to the final body")
        });
    // Nor are those whose recorded result was imported.
    let imported = report
        .pointer("/history/imported")
        .and_then(Value::as_u64)
        .filter(|count| *count > 0)
        .map_or(String::new(), |count| format!(", {count} imported"));
    let history = |rebuilt: u64, needing: u64| {
        format!("{rebuilt} of {needing} features rebuilt{imported}{reapplied}")
    };
    // A report saved by an older version has only the counts with features that need none.
    let count = |new: &str, old: &str| {
        report
            .pointer(new)
            .or_else(|| report.pointer(old))
            .and_then(Value::as_u64)
    };
    let counts = (
        count("/history/rebuilt", "/history/mapped"),
        count("/history/needing", "/history/total"),
    );
    match field("/mode") {
        Some("partial_history") => match (rest_imported(report), counts) {
            (Some(rest), _) => rest.sentence(),
            (None, (Some(m), Some(t))) => format!(
                "Partial editable history, {}; the rest is one imported body.",
                history(m, t)
            ),
            _ => "Partial editable history; the rest is one imported body.".to_owned(),
        },
        Some("history") => {
            let check = match (field("/verification/status"), field("/verification/reason")) {
                (Some("verified"), _) => {
                    if field("/output/format").is_some_and(|format| format.starts_with("freecad-"))
                    {
                        "verified in FreeCAD".to_owned()
                    } else {
                        "verified in SolidCraft".to_owned()
                    }
                }
                (Some("differs"), Some(reason)) => format!("rebuild differs: {reason}"),
                (_, Some(reason)) => format!("unverified: {reason}"),
                _ => "unverified".to_owned(),
            };
            match counts {
                (Some(m), Some(t)) => format!("Editable history, {}; {check}.", history(m, t)),
                _ => format!("Editable history; {check}."),
            }
        }
        _ => match (field("/verification/status"), field("/verification/reason")) {
            (Some("flattened"), Some(reason)) => {
                format!("Geometry without history (flattened: {reason}).")
            }
            _ => "Geometry without history.".to_owned(),
        },
    }
}

pub fn loss_counts(losses: &[&Value]) -> String {
    let count = |level: &str| {
        losses
            .iter()
            .filter(|l| l.get("level").and_then(Value::as_str) == Some(level))
            .count()
    };
    let parts: Vec<String> = ["Info", "Degraded", "Dropped"]
        .into_iter()
        .map(|level| (level, count(level)))
        .filter(|(_, n)| *n > 0)
        .map(|(level, n)| format!("{n} {level}"))
        .collect();
    format!("Losses: {}", parts.join(", "))
}

/// Compact result words for a whole-folder report, using the same status policy as cards.
pub fn batch_outcome(report: &Value) -> String {
    let view = FileView::from_report(report);
    if view.status == Status::Failed {
        return view.status_word.to_owned();
    }
    if report
        .pointer("/verification/status")
        .and_then(Value::as_str)
        == Some("flattened")
    {
        return "Geometry only".to_owned();
    }
    match report.get("mode").and_then(Value::as_str) {
        Some("history") => "Full history".to_owned(),
        Some("partial_history") => {
            let count = |new, old| {
                report
                    .pointer(new)
                    .or_else(|| report.pointer(old))
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            };
            format!(
                "Partial {} of {}",
                count("/history/rebuilt", "/history/mapped"),
                count("/history/needing", "/history/total")
            )
        }
        _ => "Geometry only".to_owned(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {

    fn drawing_report() -> Value {
        json!({
            "ok": false,
            "error": {"kind": "not_supported_yet", "message": "Inventor drawing (.idw): no drawing was written"},
            "input": {"format": "inventor_drawing"},
            "drawing": {"status": "not_decoded"},
        })
    }

    #[test]
    fn a_drawing_not_read_yet_is_not_supported_not_failed() {
        let report = drawing_report();
        let view = FileView::from_report(&report);
        assert_eq!(view.status, Status::NotSupported);
        assert_eq!(view.status_word, "Not supported yet");
        let failed = FileView::from_report(&json!({"ok": false, "error": {"message": "x"}}));
        assert_eq!(failed.status, Status::Failed);
        let run = RunView::new(vec![view.clone()], None, false);
        assert_eq!(run.counts.not_supported, 1);
        assert_eq!(run.counts.failed, 0);
        assert_eq!(
            run.summary.as_deref(),
            Some("0 converted, 1 not supported yet")
        );
        let mixed = RunView::new(vec![view.clone(), failed], None, false);
        assert_eq!(
            mixed.summary.as_deref(),
            Some("0 converted, 1 failed, 1 not supported yet")
        );
        let running = RunView::new(vec![view], None, true);
        assert_eq!(running.summary.as_deref(), Some("1 of 1 done"));
    }

    #[test]
    fn a_drawing_asks_for_a_pdf_or_dxf_export_not_a_step() {
        let steps = SendSteps::new(
            crate::report_policy::ReportPolicy::bundled(),
            Some(1000),
            &drawing_report(),
            Surface::Desktop,
        );
        assert_eq!(
            steps.intro,
            "Dutchman doesn't read Inventor drawings yet. If you can share the file, these steps send it privately; you don't have to:"
        );
        assert_eq!(steps.step_title, SEND_DRAWING_TITLE);
        assert_eq!(steps.step_note, Some(SEND_DRAWING_TEXT));
        assert!(!SEND_DRAWING_TITLE.contains("STEP") && !SEND_DRAWING_TEXT.contains("STEP"));
        let model = SendSteps::new(
            crate::report_policy::ReportPolicy::bundled(),
            Some(1000),
            &json!({"ok": false}),
            Surface::Desktop,
        );
        assert_eq!(model.step_title, SEND_STEP_TITLE);
    }
    use super::*;

    #[test]
    fn the_card_says_when_rebuilt_features_do_not_match_the_source() {
        let report = |messages: &[&str]| {
            let losses: Vec<Value> = messages
                .iter()
                .map(|message| {
                    serde_json::json!({"code": "history/body-mismatch", "level": "Degraded",
                        "message": message})
                })
                .chain([serde_json::json!({"code": "f3d/other", "message": "unrelated"})])
                .collect();
            serde_json::json!({"ok": true, "mode": "partial_history",
                "history": {"rebuilt": 3, "needing": 4}, "losses": losses})
        };
        let advice = "The final shape is correct; check the rebuilt features before editing them.";
        assert!(!outcome(&report(&[])).contains("don't match"));
        assert!(outcome(&report(&["the retained features give 0 bodies where the source has 1 body at the same point"]))
            .ends_with(&format!("The rebuilt features don't match the original where the history stops (0 bodies where it has 1). {advice}")));
        assert!(outcome(&report(&["a retained body sits 12.6 mm from where the source has it at the same point"]))
            .ends_with(&format!("The rebuilt features don't match the original where the history stops (a rebuilt body is 12.6 mm from where it has it). {advice}")));
        assert!(outcome(&report(&["something else"])).ends_with(&format!(
            "The rebuilt features don't match the original where the history stops. {advice}"
        )));
        assert!(outcome(&report(&["a", "b"]))
            .ends_with(&format!("In 2 parts, the rebuilt features don't match the original where the history stops. {advice}")));
    }

    #[test]
    fn the_card_says_which_features_re_apply_to_a_final_base_body() {
        let report = serde_json::json!({"ok": true, "mode": "partial_history",
        "history": {"rebuilt": 43, "needing": 235, "reapplied": 76, "features": [
            {"name": "part.f3d: Base Feature 1", "kind": "base_feature", "status": "mapped",
                "final_body": true},
            {"name": "part.f3d: Extrude 1", "kind": "extrude", "status": "mapped", "reapplied": true}
        ]}});
        let text = outcome(&report);
        assert!(text.starts_with("Partial editable history, 43 of 235 features rebuilt, 76 kept and re-applied to the final body; the rest is one imported body."), "{text}");
        assert!(text.ends_with("Base Feature 1 holds the body as the design ends. The features after it are kept but re-apply to that body, so editing them may not change the shape."), "{text}");
        let plain = serde_json::json!({"ok": true, "mode": "partial_history",
            "history": {"rebuilt": 3, "needing": 4, "reapplied": 0, "features": []}});
        assert_eq!(
            outcome(&plain),
            "Partial editable history, 3 of 4 features rebuilt; the rest is one imported body."
        );
    }

    #[test]
    fn the_card_says_which_features_are_editable_and_where_the_imported_body_starts() {
        let report = serde_json::json!({"ok": true, "mode": "partial_history",
        "history": {"rebuilt": 2, "needing": 4, "rest_imported_from": "Hole 1", "features": [
            {"name": "Sketch 1", "kind": "sketch", "status": "mapped"},
            {"name": "Extrude 1", "kind": "extrude", "status": "mapped"},
            {"name": "Hole 1", "kind": "hole", "status": "blocked",
                "reason": "its entry is not resolved"},
            {"name": "Hole 2", "kind": "hole", "status": "blocked",
                "reason": "after the first blocking feature"}
        ]}});
        assert_eq!(
            outcome(&report),
            "Features 1\u{2013}2 are editable; from Hole 1 on, the part is one imported body. \
             Hole 1: its entry is not resolved."
        );
    }

    #[test]
    fn the_card_counts_extrudes_whose_region_was_not_checked() {
        let report = |flags: &[bool]| {
            let features: Vec<Value> = flags
                .iter()
                .map(|flag| {
                    let mut row = serde_json::json!({"kind": "extrude", "status": "mapped"});
                    if *flag {
                        row["profile_unverified"] = Value::Bool(true);
                    }
                    row
                })
                .collect();
            serde_json::json!({"ok": true, "mode": "partial_history",
                "history": {"rebuilt": 3, "needing": 4, "features": features}})
        };
        assert!(!outcome(&report(&[false, false])).contains("sketch region"));
        assert!(outcome(&report(&[true, false]))
            .ends_with("1 rebuilt extrude may use the wrong sketch region; it couldn't be checked against the source."));
        assert!(outcome(&report(&[true, true]))
            .ends_with("2 rebuilt extrudes may use the wrong sketch region; it couldn't be checked against the source."));
    }

    #[test]
    fn the_card_counts_rebuilt_features_not_confirmed_against_the_original() {
        let report = |unchecked: u64, named: usize| {
            let features: Vec<Value> = (1..=named)
                .map(|i| {
                    json!({"name": format!("Part: Extrude {i}"), "kind": "extrude",
                        "status": "mapped", "body_unchecked": true})
                })
                .collect();
            json!({"ok": true, "mode": "partial_history",
                "verification": {"status": "partial", "reason": "x"},
                "history": {"rebuilt": 8, "needing": 9, "unchecked": unchecked,
                    "features": features}})
        };
        let none = outcome(&report(0, 0));
        assert!(!none.contains("checked against"), "{none}");
        let one = outcome(&report(1, 1));
        assert!(one.contains("The position and shape of 1 rebuilt feature (Extrude 1) couldn't be checked against the original. The finished shape is the original; compare that feature with it before you edit it."), "{one}");
        let two = outcome(&report(2, 2));
        assert!(two.contains("The position and shape of 2 rebuilt features (Extrude 1 and Extrude 2) couldn't be checked against the original. The finished shape is the original; compare those features with it before you edit them."), "{two}");
        // More than five, or names that don't add up to the count, stay a count.
        for text in [outcome(&report(6, 6)), outcome(&report(3, 2))] {
            assert!(text.contains("rebuilt features couldn't be"), "{text}");
        }
        // Where the end shape is not the source's own, the card doesn't say it is.
        let mut reapplied = report(1, 1);
        reapplied["history"]["reapplied"] = json!(1);
        let mut broken = report(1, 1);
        broken["source_errors"] = json!({"message": "The source has errors."});
        for text in [outcome(&reapplied), outcome(&broken)] {
            assert!(!text.contains("finished shape"), "{text}");
            assert!(
                text.contains("Compare that feature with the original before you edit it."),
                "{text}"
            );
        }
    }

    #[test]
    fn the_card_counts_features_rebuilt_and_an_older_report_still_reads() {
        let now = serde_json::json!({"ok": true, "mode": "partial_history",
            "history": {"mapped": 8, "total": 12, "rebuilt": 2, "needing": 6}});
        assert!(
            outcome(&now).contains("2 of 6 features rebuilt"),
            "{}",
            outcome(&now)
        );
        let older = serde_json::json!({"ok": true, "mode": "partial_history",
            "history": {"mapped": 8, "total": 12}});
        assert!(outcome(&older).contains("8 of 12 features rebuilt"));
    }

    #[test]
    fn parts_at_identity_stay_in_the_sentence_always_shown() {
        let part = |name: &str, reason: &str| serde_json::json!({"part": name, "reason": reason});
        let report = |assumed: Value| serde_json::json!({"ok": true, "mode": "import", "part_positions": {"assumed": assumed}});
        let one = outcome(&report(serde_json::json!([part("Lid", "identity")])));
        assert!(
            one.contains("1 part may not be where the source has it"),
            "{one}"
        );
        assert!(one.contains(": Lid."), "{one}");
        let many = outcome(&report(serde_json::json!([
            part("A", "identity"),
            part("B", "identity"),
            part("C", "identity"),
            part("D", "identity"),
            part("E", "only_stored_pose")
        ])));
        assert!(many.contains("4 parts may not be"), "{many}");
        assert!(many.contains(": A, B, C, and 1 more."), "{many}");
        let stored = outcome(&report(serde_json::json!([part("E", "only_stored_pose")])));
        assert!(!stored.contains("may not be"), "{stored}");
    }

    #[test]
    fn a_retried_file_says_so_where_the_card_always_shows() {
        let report =
            serde_json::json!({"ok": true, "mode": "import", "retried_after_low_memory": true});
        assert!(outcome(&report).contains("Converted on its own"));
        let first_try = serde_json::json!({"ok": true, "mode": "import"});
        assert!(!outcome(&first_try).contains("Converted on its own"));
    }

    #[test]
    fn a_partial_history_card_shows_a_memory_skip() {
        let reason = "History check skipped: needs about 9.4 GB, 2.0 GB free";
        let report = serde_json::json!({"ok": true, "mode": "partial_history",
            "history": {"mapped": 2, "total": 3},
            "verification": {"status": "partial", "reason": "prefix unverified"},
            "history_check_skipped": {"reason": reason}});
        assert!(outcome(&report).contains(reason));
        assert!(outcome(&report).contains("unverified"));
    }

    use serde_json::json;

    #[test]
    fn partial_history_names_the_partial_success() {
        let view = FileView::from_report(&json!({"ok": true, "mode": "partial_history"}));
        assert_eq!(view.status_word, "Partly converted");
    }

    #[test]
    fn geometry_only_names_the_missing_history() {
        for report in [
            json!({"ok": true, "mode": "import"}),
            json!({"ok": true}),
            json!({"ok": true, "mode": "history", "verification": {"status": "flattened"}}),
        ] {
            assert_eq!(
                FileView::from_report(&report).status_word,
                "Converted, no history"
            );
        }
    }

    #[test]
    fn full_history_keeps_the_success_label() {
        let view = FileView::from_report(&json!({"ok": true, "mode": "history"}));
        assert_eq!(view.status_word, "Converted");
    }

    #[test]
    fn statuses_and_outcomes_preserve_desktop_words() {
        let cases = [
            (
                json!({"ok": true}),
                Status::Converted,
                "Geometry without history.",
            ),
            (
                json!({"ok": true, "mode": "import", "output": {"path": "result.sc"},
                    "completeness": {"placed": 1, "placed_empty": 0, "left_out": []}}),
                Status::Converted,
                "Geometry without history.",
            ),
            (
                json!({"ok": true, "losses": [{"level": "Info"}]}),
                Status::ConvertedWithLosses,
                "Geometry without history.",
            ),
            (
                json!({"ok": true, "verification": {"status": "flattened", "reason": "unsupported feature"}}),
                Status::Flattened,
                "Geometry without history (flattened: unsupported feature).",
            ),
            (
                json!({"ok": true, "mode": "history", "history": {"mapped": 2, "total": 3}, "verification": {"status": "verified"}}),
                Status::Converted,
                "Editable history, 2 of 3 features rebuilt; verified in SolidCraft.",
            ),
            (
                json!({"ok": true, "mode": "history", "output": {"format": "freecad-document/1"}, "verification": {"status": "verified"}}),
                Status::Converted,
                "Editable history; verified in FreeCAD.",
            ),
            (
                json!({"ok": true, "mode": "history", "verification": {"status": "differs", "reason": "volume"}}),
                Status::Converted,
                "Editable history; rebuild differs: volume.",
            ),
            (
                json!({"ok": true, "mode": "history", "verification": {"reason": "no CLI"}}),
                Status::Converted,
                "Editable history; unverified: no CLI.",
            ),
            (
                json!({"ok": true, "mode": "history"}),
                Status::Converted,
                "Editable history; unverified.",
            ),
            (
                json!({"ok": true, "completeness": {"left_out": [{"count": 1}]}}),
                Status::Incomplete,
                "The design was written, but it is incomplete. Geometry without history. SolidCraft hasn't opened this design yet, so more can be missing than listed here.",
            ),
            (
                json!({"ok": false, "error": {"message": "no geometry"}}),
                Status::Failed,
                "no geometry",
            ),
        ];
        for (report, status, outcome) in cases {
            let view = FileView::from_report(&report);
            assert_eq!(view.status, status);
            assert_eq!(view.outcome, outcome);
        }
        for (progress, status, word) in [
            (Progress::Waiting, Status::Waiting, "Waiting"),
            (Progress::Converting, Status::Converting, "Converting"),
            (Progress::Stopped, Status::Stopped, "Stopped"),
            (Progress::NotStarted, Status::NotStarted, "Not started"),
            (Progress::Skipped, Status::Skipped, "Skipped"),
        ] {
            let file = FileView::new(Path::new("part.f3d"), None, progress, None);
            assert_eq!((file.status, file.status_word), (status, word));
        }
    }

    #[test]
    fn reporting_distinguishes_converted_and_failed_files_and_excludes_missing_parts() {
        for report in [
            json!({"ok": true}),
            json!({"ok": true, "losses": [{"level": "Dropped", "message": "Color omitted"}]}),
            json!({"ok": true, "verification": {"status": "flattened"}}),
            json!({"ok": true, "completeness": {"placed_empty": 1}}),
        ] {
            let view = FileView::from_report(&report);
            assert!(view.can_report);
            assert_eq!(view.report_case, Some(ReportCase::Converted));
        }
        let collision = FileView::from_report(&json!({"ok": false,
            "error": {"kind": "output_exists", "message": "Already exists"}}));
        assert!(!collision.can_report);
        assert_eq!(collision.report_case, None);
        let failed = FileView::from_report(&json!({"ok": false, "error": {"message": "Stopped"}}));
        assert!(failed.can_report);
        assert_eq!(failed.report_case, Some(ReportCase::Failed));
        for ok in [true, false] {
            let view = FileView::from_report(&json!({"ok": ok, "error": {"message": "Stopped"},
                "losses": [{"message": "pin.ipt: not found at its stored path"}]}));
            assert!(!view.can_report);
            assert_eq!(view.report_case, None);
        }
        for progress in [
            Progress::Waiting,
            Progress::Converting,
            Progress::Stopped,
            Progress::NotStarted,
            Progress::Skipped,
            Progress::Converted,
        ] {
            let view = FileView::new(Path::new("part.f3d"), None, progress, None);
            assert!(!view.can_report);
            assert_eq!(view.report_case, None);
        }
    }

    #[test]
    fn run_order_and_reveal_keep_equal_severity_in_input_order() {
        let report = json!({"results": [
            {"ok": true},
            {"ok": true, "completeness": {"left_out": [{"count": 1}]}},
            {"ok": false}, {"ok": false},
            {"ok": true, "losses": [{"level": "Info"}]}
        ], "skipped": 4});
        let run = RunView::from_report(&report);
        assert_eq!(
            run.files.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            [1, 2, 3, 4, 0]
        );
        assert_eq!(run.first_to_show, 1);
        assert_eq!(
            run.counts,
            Counts {
                converted: 3,
                incomplete: 1,
                failed: 2,
                not_supported: 0,
                stopped: 0,
                skipped: 4,
                not_started: 0
            }
        );
        assert_eq!(
            run.summary.as_deref(),
            Some("3 converted (1 incomplete), 2 failed")
        );
        let stopped = vec![FileView::new(
            Path::new("a"),
            None,
            Progress::Stopped,
            Some(
                &json!({"ok": false, "error": {"message": "Stopped after 50 Onshape API calls."}}),
            ),
        )];
        let run = RunView::new(stopped, None, false);
        assert_eq!(run.summary.as_deref(), Some("0 converted, 1 stopped"));
        assert_eq!(run.first_to_show, 0);
        assert!(!run.files[0].1.can_report);
        assert_eq!(run.files[0].1.status_word, "Stopped");
        let files = vec![FileView::new(
            Path::new("a"),
            None,
            Progress::NotStarted,
            None,
        )];
        assert_eq!(
            RunView::new(files.clone(), None, false).summary.as_deref(),
            Some("0 converted, 0 failed, 1 not started")
        );
        assert_eq!(
            RunView::new(files, Some("invite".into()), true)
                .summary
                .as_deref(),
            Some("0 of 1 done")
        );
        assert!(RunView::new(vec![], None, false).summary.is_none());
        assert_eq!(RunView::new(vec![], None, false).first_to_show, 0);
    }

    #[test]
    fn losses_use_shared_component_order_and_full_messages() {
        let report = json!({"ok": true, "losses": [
            {"level": "Info", "subject": "a.ipt: sketch", "message": "First. Second."},
            {"level": "Dropped", "subject": "z.ipt: face", "message": "gone"},
            {"level": "Degraded", "subject": "history", "message": "flattened: feature"},
            {"level": "Info", "subject": "a.ipt: parameter", "message": "kept"}
        ]});
        let view = FileView::from_report(&report);
        assert_eq!(view.loss_summary, "Losses: 2 Info, 1 Degraded, 1 Dropped");
        assert_eq!(
            view.losses
                .iter()
                .map(|g| (g.level.as_str(), g.count))
                .collect::<Vec<_>>(),
            [("Info", 2), ("Degraded", 1), ("Dropped", 1)]
        );
        assert_eq!(
            view.losses[0].lines[0].text,
            "a.ipt: sketch: First. Second."
        );
        assert_eq!(
            view.losses[0].lines[0].full_text,
            "Info: a.ipt: sketch: First. Second."
        );
        assert_eq!(
            view.components
                .iter()
                .map(|c| c.heading.as_str())
                .collect::<Vec<_>>(),
            [
                "The design: history flattened (feature); 1 Degraded",
                "z.ipt: 1 Dropped",
                "a.ipt: 2 Info"
            ]
        );
    }

    #[test]
    fn missing_parts_are_unique_sorted_and_bounded_in_the_summary() {
        let report = json!({"ok": true, "losses": [
            {"message": "pin.ipt: not found at its stored path"},
            {"message": "base.ipt: not found at its stored path"},
            {"message": "pin.ipt: not found at its stored path"}
        ]});
        let view = FileView::from_report(&report);
        assert_eq!(view.missing_parts.unwrap(), ["base.ipt", "pin.ipt"]);
        assert_eq!(
            view.missing_summary.as_deref(),
            Some("2 part files were not found: base.ipt, pin.ipt")
        );
        let failed = FileView::from_report(
            &json!({"ok": false, "error": {"message": "none of the assembly's parts could be found or read"}}),
        );
        assert_eq!(failed.missing_parts, Some(vec![]));
        assert!(!failed.can_report);
        assert_eq!(
            failed.missing_summary.as_deref(),
            Some("Its part files were not found.")
        );
        assert_eq!(
            missing_summary(&(0..7).map(|n| n.to_string()).collect::<Vec<_>>()),
            "7 part files were not found: 0, 1, 2, 3, 4, and 2 more"
        );
        assert!(!incomplete(&json!({"completeness": {"left_out": []}})));
    }

    #[test]
    fn empty_placements_make_the_shared_card_incomplete() {
        let report = json!({"ok": true, "completeness": {"placed": 2, "placed_empty": 1,
            "placements": 3, "left_out": []}});
        let view = FileView::from_report(&report);
        assert!(view.incomplete);
        assert_eq!(view.status, Status::Incomplete);
        assert_eq!(
            view.assembly.as_deref(),
            Some("2 of 3 components placed; 1 placed empty, no joints")
        );
    }

    fn failed_on(format: &str) -> Value {
        json!({"ok": false, "input": {"path": "/tmp/part.x", "format": format},
               "error": {"message": "failed", "kind": "no_geometry"}})
    }

    #[test]
    fn the_steps_follow_the_size_and_the_surface() {
        let policy = ReportPolicy::bundled();
        let report = failed_on("fusion_archive");
        let small = SendSteps::new(policy, Some(1 << 20), &report, Surface::Desktop);
        assert_eq!(small.dm_text, "Drag the file in (its folder is open).");
        assert!(small.drag);
        let web = SendSteps::new(policy, Some(1 << 20), &report, Surface::Web);
        assert_eq!(web.dm_text, "Drag the file in (the file you picked).");
        let big = SendSteps::new(policy, Some(11 << 20), &report, Surface::Desktop);
        assert!(!big.drag);
        assert_eq!(
            big.dm_text,
            "Paste the message. Dutchy replies with a private upload link (up to 300 MB for \
             the design, 300 MB for its STEP, or a 1.5 GB zip, for 72 hours)."
        );
        assert!(!big.dm_text.contains("Drag"));
    }

    #[test]
    fn only_a_step_source_skips_the_step_card_and_counts_as_known() {
        let policy = ReportPolicy::bundled();
        let step = failed_on("step");
        assert!(!SendSteps::new(policy, None, &step, Surface::Web).step_card);
        assert_eq!(step_known(&step), Some(true));
        let other = failed_on("inventor_part");
        assert!(SendSteps::new(policy, None, &other, Surface::Web).step_card);
        assert_eq!(step_known(&other), None);
        assert_eq!(error_code(&other), Some("no_geometry"));
    }

    #[test]
    fn the_card_and_the_log_name_a_file_by_one_id() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("Secret Bracket.f3d");
        std::fs::write(&input, b"not a design").unwrap();
        let salt = anon::Salt::random().unwrap();
        let log_path = dir.path().join("log.jsonl");
        let options = crate::ConvertOptions {
            diagnostics_salt: Some(salt.clone()),
            ..crate::ConvertOptions::default()
        };
        drop(crate::diagnostics::Log::open(&log_path, &input, &options).unwrap());
        let log = std::fs::read_to_string(&log_path).unwrap();
        let first: Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
        let report = json!({"ok": false, "input": {"path": input},
                            "error": {"message": "failed"}});
        let run = anon::Run::default();
        let (anonymous, id) = anonymous_report(&report, dir.path(), &salt, &run);
        assert_eq!(first["file"], id.as_str());
        assert!(!anonymous.to_string().contains("Secret"));
        // A second link for the same file under the same salt says the same id.
        assert_eq!(anonymous_report(&report, dir.path(), &salt, &run).1, id);
    }

    #[test]
    fn issue_links_reuse_the_form_builder_and_explain_the_paste_fallback() {
        let report = json!({"ok": false, "input": {"format_name": "Fusion"}, "error": {"message": "private name"}});
        let anonymous = json!({"errors": [{"message": "no geometry", "stage": "decode", "upstream": "cadmpeg"}]});
        let link = report_link(&report, &anonymous);
        assert_eq!(link.issue, issue::fill(&report, &anonymous));
        for field in [
            "dutchman-version=",
            "os=",
            "what-happened=",
            "stage=stage%3A%20decode%2C%20upstream%3A%20cadmpeg",
            "report-anon=Paste",
        ] {
            assert!(link.issue.url.contains(field));
        }
        assert!(!link.issue.url.contains("private"));
        assert_eq!(link.copy_notice, REPORT_COPIED);
        let converted = report_link(
            &json!({"ok": true, "input": {"format_name": "Fusion"}}),
            &json!({"errors": []}),
        );
        assert!(converted.issue.url.contains("converted%20incorrectly"));
        assert!(converted.issue.url.contains("result%20is%20wrong"));
        assert!(!converted.issue.url.contains("failed"));
        let long = json!({"errors": [], "losses": [{"message": "x".repeat(issue::MAX_URL)}]});
        let link = report_link(&report, &long);
        assert_eq!(link.copy_notice, REPORT_COPIED);
        assert!(link.issue.url.len() <= issue::MAX_URL);
        assert!(!link.issue.url.contains("xxxx"));
    }

    #[test]
    fn invitations_are_once_per_finished_run_and_never_added_to_reports() {
        let report = json!({"schema": "dutchman.convert-all/1", "results": [
            {"ok": false, "input": {"program": "Inventor"}},
            {"ok": false, "input": {"program": "Inventor"}},
            {"ok": true, "input": {"program": "Fusion"}, "verification": {"status": "flattened"}}
        ]});
        let before = report.to_string();
        let view = RunView::from_report(&report);
        let invitation = view.invitation.unwrap();
        assert_eq!(invitation.matches("Want to help").count(), 1);
        assert!(invitation.contains("Fusion, Inventor"));
        assert_eq!(report.to_string(), before);
        assert!(!before.contains("Want to help"));
        assert!(RunView::new(vec![], Some(invitation), true)
            .invitation
            .is_none());
        assert!(RunView::from_report(&json!({"ok": true}))
            .invitation
            .is_none());
        assert!(
            RunView::from_report(&json!({"ok": false, "input": {"format": "iges"}}))
                .invitation
                .is_none()
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod plain_note_tests {
    use super::*;
    use serde_json::json;

    fn report() -> Value {
        json!({"ok": true, "mode": "import", "losses": [
            {"level": "Degraded", "code": "inventor/source.kernel-history-unclosed",
             "subject": "inventor/source.kernel-history-unclosed",
             "message": "The kernel carrier's delta_state chain does not frame or close."},
            {"level": "Degraded", "code": "inventor/rse.segment-pair-untyped",
             "subject": "inventor/rse.segment-pair-untyped",
             "message": "Retained 1 structurally paired RSe segment without record semantics."},
            {"level": "Info", "code": "step/native.source-record-omitted",
             "subject": "step/native.source-record-omitted",
             "message": "67 source-native records were not represented in STEP"},
        ]})
    }

    #[test]
    fn the_card_lists_plain_sentences_and_keeps_every_raw_note_under_details() {
        let view = FileView::from_report(&report());
        assert_eq!(view.loss_summary, "Losses: 1 Degraded");
        assert_eq!(view.components.len(), 1);
        let lines = &view.components[0].lines;
        assert_eq!(lines.len(), 1);
        assert!(lines[0]
            .text
            .starts_with("This part's feature history couldn't be read"));
        assert!(!lines[0].text.contains("delta_state"));
        // Raw decoder wording belongs under Developer details, including hidden notes.
        assert!(view.details.is_empty());
        assert_eq!(view.developer_details.len(), 3);
        assert!(view.developer_details[0].text.contains("delta_state"));
        assert!(view.has_log);
    }

    #[test]
    fn a_file_whose_only_notes_change_nothing_is_not_converted_with_losses() {
        let report = json!({"ok": true, "mode": "import", "losses": [
            {"level": "Info", "code": "step/native.source-record-omitted",
             "subject": "step/native.source-record-omitted", "message": "1 record"}]});
        let view = FileView::from_report(&report);
        assert_eq!(view.status, Status::Converted);
        assert!(view.components.is_empty());
        assert!(view.details.is_empty());
        assert!(view.has_log);
    }

    #[test]
    fn unknown_notes_show_as_before() {
        let report = json!({"ok": true, "losses": [
            {"level": "Info", "subject": "history", "message": "kept alongside"}]});
        let view = FileView::from_report(&report);
        assert_eq!(view.components[0].lines[0].text, "history: kept alongside");
    }

    #[test]
    fn written_incomplete_result_explains_missing_items_and_one_unchecked_notice() {
        let mut report = json!({"ok":false, "output":{"path":"result.sc"}, "mode":"history",
            "verify":false, "missing_geometry":{"message":"2 faces are missing; SolidCraft didn't check the result.",
            "parts":[{"checked":false}]}, "verification":{"status":"partial"},
            "reason":{"kind":"incomplete","code":"missing_geometry","stage":"write"}});
        let view = FileView::from_report(&report);
        assert_eq!(view.status, Status::Incomplete);
        assert!(view.error.is_none());
        assert!(view.outcome.starts_with(INCOMPLETE_WRITTEN));
        assert!(view.outcome.contains("2 faces are missing."));
        assert_eq!(view.outcome.matches(UNCHECKED_MISSING).count(), 1);
        assert!(!view.outcome.contains("SolidCraft didn't check"));
        assert!(view.unverified_note.is_none());
        report["note"] = json!(UNCHECKED_MISSING);
        assert_eq!(outcome(&report).matches(UNCHECKED_MISSING).count(), 1);
        report.as_object_mut().unwrap().remove("note");
        report["missing_geometry"]["parts"][0]["checked"] = json!(true);
        assert!(!outcome(&report).contains(UNCHECKED_MISSING));
        report["missing_geometry"]["parts"][0]["checked"] = json!(false);
        report["verification_checks"] =
            json!([{"kind":"saved_design_replay", "status":"complete"}]);
        assert!(!outcome(&report).contains(UNCHECKED_MISSING));
        assert!(!outcome(&json!({"ok":true,"mode":"import","verify":false}))
            .contains(UNCHECKED_MISSING));
    }

    #[test]
    fn an_unchecked_history_carries_the_explanation() {
        let view = FileView::from_report(&json!({"ok": true, "mode": "history", "verify": false}));
        assert!(view
            .unverified_note
            .unwrap()
            .contains("Check feature history in SolidCraft"));
        let view = FileView::from_report(&json!({"ok": true, "mode": "history", "verify": true}));
        assert!(!view.unverified_note.unwrap().contains("turn on"));
        let view = FileView::from_report(
            &json!({"ok": true, "mode": "history", "verification": {"status": "verified"}}),
        );
        assert!(view.unverified_note.is_none());
    }
}

/// Guidance for choosing the KiCad model library.
pub const BOARD_MODELS_HELP: &str = "Point it at the folder that holds your KiCad 3D models (KiCad shows it under Preferences > Configure Paths, as KICAD10_3DMODEL_DIR, KICAD9_3DMODEL_DIR, or KICAD8_3DMODEL_DIR).";

/// Shared board card wording for desktop and command-line consumers.
pub fn board_model_text(report: &Value) -> Option<String> {
    board_model_text_with(report, &str::to_owned)
}

/// Format the board card using translated message templates.
pub fn board_model_text_with(report: &Value, tr: &dyn Fn(&str) -> String) -> Option<String> {
    let sources = report.get("board_model_sources")?.as_object()?;
    let count = |key| sources.get(key).and_then(Value::as_u64).unwrap_or(0);
    let board_file = count("embedded").checked_add(count("file"))?;
    let mut groups = Vec::new();
    let mut total = 0u64;
    for (n, words) in [
        (count("kicad"), "from KiCad's own library"),
        (count("project"), "from your project"),
        (board_file, "from the board file"),
        (count("user"), "from your models folder"),
        (count("board"), "drawn from the board"),
    ] {
        if n > 0 {
            total = total.checked_add(n)?;
            groups.push(format!("{n} {}", tr(words)));
        }
    }
    let mut text = if total > 0 {
        let subject = if total == 1 {
            "part has a 3D model"
        } else {
            "parts have 3D models"
        };
        format!("{total} {}: {}.", tr(subject), groups.join(", "))
    } else {
        String::new()
    };
    let rows = report.get("board_missing_models").and_then(Value::as_array);
    for (key, fallback, singular, plural, detail) in [
        (
            "standard",
            Some("standard"),
            "part uses a stand-in body because its 3D model wasn't found",
            "parts use stand-in bodies because their 3D models weren't found",
            "stand-in body; KiCad model not found at",
        ),
        (
            "missing",
            None,
            "part was left out because its 3D model wasn't found",
            "parts were left out because their 3D models weren't found",
            "KiCad model not found at",
        ),
    ] {
        let count = sources.get(key).and_then(Value::as_u64).unwrap_or(0);
        if count == 0 {
            continue;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "{count} {}",
            tr(if count == 1 { singular } else { plural })
        ));
        if let Some(rows) = rows {
            let matching = rows
                .iter()
                .filter(|row| row.get("fallback").and_then(Value::as_str) == fallback);
            for row in matching.clone().take(5) {
                text.push_str(&format!(
                    "\n    {} ({}): {} {}",
                    row.get("designator").and_then(Value::as_str).unwrap_or(""),
                    row.get("footprint").and_then(Value::as_str).unwrap_or(""),
                    tr(detail),
                    row.get("link").and_then(Value::as_str).unwrap_or("")
                ));
            }
            let remaining = matching.count().saturating_sub(5);
            if remaining > 0 {
                text.push_str(&format!(
                    "\n    {}",
                    tr("and {count} more").replace("{count}", &remaining.to_string())
                ));
            }
        }
    }
    if text.is_empty() {
        text = report
            .get("board_summary")
            .and_then(Value::as_str)
            .unwrap_or("Circuit board converted.")
            .to_owned();
    }

    if board_models_need_folder(report) {
        text.push('\n');
        text.push_str(&tr(
            "This looks like a copy of the project without KiCad's 3D model library.",
        ));
        text.push('\n');
        text.push_str(&tr(BOARD_MODELS_HELP));
    }
    Some(text)
}

pub fn board_models_need_folder(report: &Value) -> bool {
    report
        .pointer("/board_model_sources/kicad")
        .and_then(Value::as_u64)
        == Some(0)
        && report
            .pointer("/board_model_sources/missing")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            > 0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod board_models_tests {
    use super::*;
    #[test]
    fn model_source_summary_has_a_subject_for_every_mix() {
        for (sources, expected) in [
            (serde_json::json!({"project":2,"embedded":1,"user":1}), "4 parts have 3D models: 2 from your project, 1 from the board file, 1 from your models folder."),
            (serde_json::json!({"kicad":2}), "2 parts have 3D models: 2 from KiCad's own library."),
            (serde_json::json!({"kicad":2,"project":2,"embedded":1,"file":1,"user":1,"standard":3,"missing":4}), "7 parts have 3D models: 2 from KiCad's own library, 2 from your project, 2 from the board file, 1 from your models folder."),
            (serde_json::json!({"project":1}), "1 part has a 3D model: 1 from your project."),
        ] {
            let report = serde_json::json!({"board_model_sources":sources});
            let card = board_model_text(&report).unwrap();
            assert_eq!(card.lines().next().unwrap(), expected);
        }
    }

    #[test]
    fn supplied_module_card() {
        let value: Value = serde_json::from_str(include_str!(
            "../../dutchman-core/tests/fixtures/electronics-0.1.4.json"
        ))
        .unwrap();
        let report = serde_json::json!({"board_model_sources":value["model_sources"],"board_missing_models":value["missing_models"],"kicad_install_found":value["kicad_install_found"]});
        assert_eq!(
            board_model_text(&report).unwrap(),
            "7 parts have 3D models: 7 from KiCad's own library."
        );
        let mut cli = report.clone();
        cli["ok"] = serde_json::json!(true);
        cli["input"] = serde_json::json!({"format":"module_board","path":"board.kicad_pcb"});
        cli["output"] = serde_json::json!({"path":"board.solidcraft"});
        assert!(crate::batch::line(&cli)
            .contains("7 parts have 3D models: 7 from KiCad's own library."));
        assert!(!board_models_need_folder(&report));
        let value: Value = serde_json::from_str(include_str!(
            "../../dutchman-core/tests/fixtures/electronics-0.1.4-missing.json"
        ))
        .unwrap();
        let report = serde_json::json!({"board_model_sources":value["model_sources"],"board_missing_models":value["missing_models"],"kicad_install_found":value["kicad_install_found"]});
        let text = board_model_text(&report).unwrap();
        assert!(text.contains("3 parts use stand-in bodies because their 3D models weren't found"));
        assert!(text.contains("R1 (R_0603_1608Metric): stand-in body; KiCad model not found at ${KICAD10_3DMODEL_DIR}/Resistor_SMD.3dshapes/R_0603_1608Metric.step"));
        assert!(board_models_need_folder(&report));
    }
    #[test]
    fn library_hint_requires_zero_kicad_models_and_missing_parts() {
        for (kicad, missing, standard, expected) in [
            (0, 1, 1, true),
            (3, 1, 1, false),
            (0, 0, 1, false),
            (0, 0, 0, false),
        ] {
            for found in [true, false] {
                let report = serde_json::json!({"board_model_sources":{"kicad":kicad,"missing":missing,"standard":standard},"kicad_install_found":found});
                assert_eq!(board_models_need_folder(&report), expected);
                assert_eq!(
                    board_model_text(&report)
                        .unwrap()
                        .contains(BOARD_MODELS_HELP),
                    expected
                );
            }
        }
        assert!(!board_models_need_folder(&serde_json::json!({})));
    }

    #[test]
    fn standins_and_left_out_parts_have_separate_lists_and_caps() {
        let mut report = serde_json::json!({"board_model_sources":{"kicad":3,"standard":1,"missing":1},"board_missing_models":[
            {"designator":"J1","footprint":"Connector","link":"connector.step"},
            {"designator":"U1","footprint":"QFN","link":"chip.step","fallback":"standard"}
        ]});
        let card = board_model_text(&report).unwrap();
        assert!(card.contains("1 part uses a stand-in body because its 3D model wasn't found\n    U1 (QFN): stand-in body; KiCad model not found at chip.step\n1 part was left out because its 3D model wasn't found\n    J1 (Connector): KiCad model not found at connector.step"));
        let standin = report["board_missing_models"][1].clone();
        let omitted = report["board_missing_models"][0].clone();
        let mut rows = vec![standin; 7];
        rows.extend(vec![omitted; 8]);
        report["board_missing_models"] = serde_json::json!(rows);
        report["board_model_sources"]["standard"] = serde_json::json!(7);
        report["board_model_sources"]["missing"] = serde_json::json!(8);
        let card = board_model_text(&report).unwrap();
        assert!(card.contains("7 parts use stand-in bodies because their 3D models weren't found"));
        assert!(card.contains("8 parts were left out because their 3D models weren't found"));
        assert_eq!(card.matches("    U1 (QFN):").count(), 5);
        assert_eq!(card.matches("    J1 (Connector):").count(), 5);
        assert!(card.contains("    and 2 more\n8 parts were left out"));
        assert!(card.ends_with("    and 3 more"));
        assert_eq!(report["board_missing_models"].as_array().unwrap().len(), 15);
    }

    #[test]
    fn old_and_mixed_cards() {
        assert!(board_model_text(&serde_json::json!({})).is_none());
        let report = serde_json::json!({"board_model_sources":{"kicad":2,"project":1,"standard":1,"missing":1},"board_missing_models":[{"designator":"U1","footprint":"QFN","link":"${KIPRJMOD}/3dmodels/Generic.3dshapes/chip.step","fallback":"standard"}],"kicad_install_found":false});
        let text = board_model_text(&report).unwrap();
        assert!(text.starts_with(
            "3 parts have 3D models: 2 from KiCad's own library, 1 from your project."
        ));
        assert!(text.contains("    U1 (QFN): stand-in body; KiCad model not found at ${KIPRJMOD}/3dmodels/Generic.3dshapes/chip.step"));
        assert!(!text.contains(BOARD_MODELS_HELP));
        assert!(text.contains("1 part uses a stand-in body because its 3D model wasn't found"));
        let no_standins = serde_json::json!({"board_model_sources":{"kicad":2,"standard":0}});
        assert!(!board_model_text(&no_standins).unwrap().contains("stand-in"));
        assert!(!board_models_need_folder(&report));
        let mut capped = report.clone();
        capped["board_missing_models"] =
            serde_json::json!(vec![report["board_missing_models"][0].clone(); 7]);
        let shown = board_model_text(&capped).unwrap();
        assert!(shown.contains("and 2 more"));
        assert_eq!(shown.matches("    U1 (QFN):").count(), 5);
        assert_eq!(capped["board_missing_models"].as_array().unwrap().len(), 7);
        let plural = serde_json::json!({"board_model_sources":{"standard":2}});
        assert_eq!(
            board_model_text(&plural).unwrap(),
            "2 parts use stand-in bodies because their 3D models weren't found"
        );
        let mut found = report.clone();
        found["kicad_install_found"] = serde_json::json!(true);
        assert!(!board_models_need_folder(&found));
        let chosen = serde_json::json!({"board_model_sources":{"user":7,"standard":0,"missing":0},"kicad_install_found":false});
        assert_eq!(
            board_model_text(&chosen).unwrap(),
            "7 parts have 3D models: 7 from your models folder."
        );
        assert!(!board_models_need_folder(&chosen));
    }
}

#[cfg(test)]
mod linked_headline_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn copies_are_grouped_and_complete_counts_survive_the_occurrence_cap() {
        let mut source = dutchman_core::Report::default();
        let mut names = vec!["Spacer".to_owned(); 205];
        names.push("Plate".to_owned());
        source.record_missing_links(&names);
        let report = Value::Object(crate::json::success(
            "dutchman.convert/1",
            json!({}),
            &source,
        ));
        let text = linked_components_headline(&report).unwrap();
        assert!(text.starts_with("206 linked components"));
        assert!(
            text.ends_with("Missing: Spacer (205 copies), Plate"),
            "{text}"
        );
        assert_eq!(source.missing_link_names().len(), 200);
        assert_eq!(source.missing_link_design_count(), 2);
    }

    #[test]
    fn one_or_no_missing_component() {
        let report = json!({"missing_linked_components":{"count":1,"names":["Spacer"]}});
        assert!(linked_components_headline(&report)
            .unwrap()
            .ends_with("Missing: Spacer"));
        assert!(linked_components_headline(&json!({})).is_none());
        assert!(
            linked_components_headline(&json!({"missing_linked_components":{"count":0}})).is_none()
        );
    }

    #[test]
    fn distinct_design_limit_is_honest_after_the_report_cap() {
        let mut source = dutchman_core::Report::default();
        source.record_missing_links(&(0..205).map(|i| format!("Part {i}")).collect::<Vec<_>>());
        let report = Value::Object(crate::json::success(
            "dutchman.convert/1",
            json!({}),
            &source,
        ));
        assert!(linked_components_headline(&report)
            .unwrap()
            .ends_with("… and 195 more"));
    }

    #[test]
    fn three_names_have_a_label_and_the_sentence_ends_with_a_period() {
        let report = json!({"missing_linked_components": {"count": 3,
            "names": ["Bracket", "Motor mount", "Plate"]}});
        assert_eq!(linked_components_headline(&report).unwrap(),
            "3 linked components aren't in this file. In Fusion, export the assembly as .f3z, or put the linked designs' .f3d files next to it.\nMissing: Bracket, Motor mount, Plate");
    }

    #[test]
    fn names_are_bounded_and_unknown_names_show_only_the_count() {
        let mut report = json!({"missing_linked_components": {"count": 12,
            "names": (0..12).map(|i| format!("Bracket {i}")).collect::<Vec<_>>()}});
        let text = linked_components_headline(&report).unwrap();
        assert!(text.starts_with("12 linked components aren't in this file. In Fusion,"));
        assert!(text.contains("next to it.\nMissing: Bracket 0, Bracket 1"));
        assert!(text.ends_with("Bracket 9 … and 2 more"));
        assert!(!text.contains("Bracket 10"));
        report["missing_linked_components"]["names"] = json!([]);
        assert!(!linked_components_headline(&report).unwrap().contains('\n'));
    }
}
