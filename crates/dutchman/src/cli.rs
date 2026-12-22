//! `dutchman`: the command-line converter.
//!
//! Exit codes: 0 when the design was converted (or inspected), 1 when it could not be, 2 for a
//! usage error or memory-budget refusal. See `docs/json.md` for the `--json` reports.

use crate as dutchman;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use dutchman::{anon, batch, formats, json, worker, ConvertOptions};
use dutchman_core::{Check, FeatureStatus, Format, Mode};
use serde_json::Value;

use crate::share_scratch;

/// Convert CAD files: dutchman part.f3d writes part.sc.
#[derive(Parser)]
#[command(
    name = "dutchman",
    version = dutchman::BUILD_VERSION,
    about,
    verbatim_doc_comment,
    allow_external_subcommands = true,
    term_width = 100,
    after_help = "Examples:\n  dutchman part.f3d\n  dutchman part.f3d out.sc\n  dutchman convert part.f3d out.sc"
)]
struct Cli {
    /// Append process, file, and network activity to this file.
    #[arg(long, global = true)]
    #[arg(verbatim_doc_comment)]
    activity_log: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
    /// Print each loss note in full (the text reports cut them to their first sentence).
    #[arg(long, global = true)]
    #[arg(verbatim_doc_comment)]
    verbose: bool,
    /// Hide conversion progress and the volunteer invitation after conversion results.
    #[arg(short = 'q', long, global = true)]
    #[arg(verbatim_doc_comment)]
    quiet: bool,
    /// Never prompt to switch presets; refuse a conversion that exceeds free memory.
    /// With report --send-summary, explicitly consent to sending the reviewed summary.
    #[arg(long, global = true)]
    #[arg(verbatim_doc_comment)]
    yes: bool,
}

/// Return the CLI definition for documentation checks and command integrations.
pub fn command() -> clap::Command {
    Cli::command()
}

#[derive(Subcommand)]
enum OnshapeCommand {
    /// Connect your Onshape account: asks for your API keys, tests them and saves them.
    #[command(verbatim_doc_comment)]
    Login {
        /// Company Onshape host or HTTPS address (Enterprise only).
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        host: Option<String>,
    },
    /// Forget the saved Onshape API keys.
    #[command(verbatim_doc_comment)]
    Logout,
    /// Show whether Onshape is connected, and as whom. Never shows keys.
    #[command(verbatim_doc_comment)]
    Status,
    /// Save raw API responses in an offline .onshape-bundle.
    #[command(verbatim_doc_comment)]
    Fetch(dutchman::onshape::FetchOptions),
}

#[derive(Subcommand)]
enum Command {
    /// Print build identity and supported report schemas and input formats.
    #[command(verbatim_doc_comment)]
    Version {
        /// Print one machine-readable result on stdout.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
    /// Open a design received from SolidCraft in the desktop app.
    #[command(verbatim_doc_comment)]
    FromSolidcraft {
        /// The design file received from SolidCraft.
        #[arg(verbatim_doc_comment)]
        file: PathBuf,
    },
    /// Write Markdown and CSV summaries from saved per-file reports in an output folder.
    #[command(verbatim_doc_comment)]
    BatchReport {
        /// Output folder holding the saved per-file reports.
        #[arg(verbatim_doc_comment)]
        folder: PathBuf,
    },
    /// Scan and plan within budgets without writing a design.
    #[command(verbatim_doc_comment)]
    Preflight {
        /// The design file, folder, or project ZIP to scan.
        #[arg(verbatim_doc_comment)]
        input: PathBuf,
        /// Source-read and per-decode resource ceiling, in bytes.
        #[arg(long, default_value_t = 64 * 1024 * 1024)]
        #[arg(verbatim_doc_comment)]
        byte_limit: u64,
        /// Cooperative work deadline, in milliseconds.
        #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::preflight_time_limit, long, default_value_t = 750)]
        #[arg(verbatim_doc_comment)]
        time_limit: u64,
        /// Maximum observed feature count.
        #[arg(long, default_value_t = 10_000)]
        #[arg(verbatim_doc_comment)]
        feature_limit: usize,
        /// Print one machine-readable result on stdout.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
    /// Fetch a private snapshot of your own Onshape document.
    #[command(verbatim_doc_comment)]
    Onshape {
        #[command(subcommand)]
        command: OnshapeCommand,
    },
    /// Review a local problem report, including a file that converted with a wrong result.
    #[command(verbatim_doc_comment)]
    Report {
        /// Folder holding prepared.json, or a fresh folder for a summary-only report.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        folder: PathBuf,
        /// Reuse the anonymous file id from the diagnostic log or report key.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        report_id: Option<String>,
        /// Source CAD format for a new summary-only report.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        source_format: Option<String>,
        /// Use converted-with-problem for a converted file with a wrong result.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        signature: Option<String>,
        /// Send only the anonymous summary after reviewing it; also requires --yes.
        #[arg(long, requires = "yes")]
        #[arg(verbatim_doc_comment)]
        send_summary: bool,
        /// Allow this report to be used in a public test case.
        #[arg(long, requires = "send_summary")]
        #[arg(verbatim_doc_comment)]
        public_test: bool,
        /// Print one machine-readable result on stdout.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
    /// Check a folder or project ZIP locally, resuming completed checks on the next run.
    #[command(verbatim_doc_comment)]
    Doctor {
        /// The project folder or ZIP to check.
        #[arg(verbatim_doc_comment)]
        input: PathBuf,
        /// Folder for check results and resumable progress.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        out: Option<PathBuf>,
        /// Maximum concurrent designs, capped by available CPUs.
        #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::jobs, long)]
        #[arg(verbatim_doc_comment)]
        jobs: Option<std::num::NonZeroUsize>,
        /// Total converter memory budget in MiB, shared across jobs.
        #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::memory_mb, long, default_value_t = 8192)]
        #[arg(verbatim_doc_comment)]
        memory_mb: u64,
        /// Longest one part may take.
        #[arg(allow_hyphen_values = true, long, value_parser = dutchman::diagnose::parse_duration)]
        #[arg(verbatim_doc_comment)]
        time_limit: Option<std::time::Duration>,
        /// Matching STEP for a project with one design; otherwise discovered beside each file.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        step: Option<PathBuf>,
        /// Anonymous part number to target in the report.
        #[arg(long, value_parser = clap::value_parser!(usize))]
        #[arg(verbatim_doc_comment)]
        part: Option<usize>,
        /// Print one machine-readable result on stdout.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
        #[command(flatten)]
        options: ConvertOptions,
    },
    /// Investigate a conversion problem and prepare a shareable summary.
    ///
    /// Read the report beside the design (or convert once), narrow the failure for your AI,
    /// and write summary.md. Ask once whether to send it to the Dutchman team.
    #[command(verbatim_doc_comment)]
    Investigate {
        /// The design file the conversion was made from.
        #[arg(verbatim_doc_comment)]
        input: PathBuf,
        /// Private folder for everything it makes (default: <design>.investigate beside it).
        #[arg(long, value_name = "FOLDER")]
        #[arg(verbatim_doc_comment)]
        out: Option<PathBuf>,
        /// A saved conversion report to use instead of the one beside the design.
        #[arg(long, value_name = "FILE")]
        #[arg(verbatim_doc_comment)]
        report: Option<PathBuf>,
        /// Don't send the summary and don't ask; with --yes (the user already agreed) it is sent
        /// without asking.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        no_send: bool,
        /// Start again even when the folder holds a summary of this design.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        fresh: bool,
        /// The longest narrowing a failed conversion may take in all.
        #[arg(allow_hyphen_values = true, long, value_name = "TIME", value_parser = dutchman::diagnose::parse_duration)]
        #[arg(verbatim_doc_comment)]
        step_time_limit: Option<std::time::Duration>,
        /// Don't download the newest nightly and candidate builds to compare with.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        no_compare: bool,
        /// The longest one newer build may take to convert the design (default 30m).
        #[arg(allow_hyphen_values = true, long, value_name = "TIME", value_parser = dutchman::diagnose::parse_duration)]
        #[arg(verbatim_doc_comment)]
        compare_time_limit: Option<std::time::Duration>,
        /// Print one machine-readable result on stdout instead of the summary.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
        #[command(flatten)]
        options: ConvertOptions,
    },
    /// Make a private local reproduction kit; only kit/anonymous.json is safe to share.
    #[command(verbatim_doc_comment)]
    Repro {
        /// The native design file to reproduce the problem from.
        #[arg(verbatim_doc_comment)]
        input: PathBuf,
        /// Fresh folder for the kit and temporary local trials. A `dutchman diagnose` report
        /// already in it (its `diagnose` folder) sends the kit straight to the failing part.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        out: PathBuf,
        /// Use the report `dutchman diagnose` wrote to this folder (its --out folder) instead.
        #[arg(long, value_name = "FOLDER")]
        #[arg(verbatim_doc_comment)]
        from_diagnose: Option<PathBuf>,
        /// Print one machine-readable result on stdout.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
    /// Find parts that fail, run slowly, or use the most memory.
    ///
    /// Write a ranked local report with part numbers only. Nothing leaves this machine.
    #[command(verbatim_doc_comment)]
    Diagnose {
        /// Matching STEP export; a same-name export beside the file is found automatically.
        #[arg(long, requires = "input")]
        #[arg(verbatim_doc_comment)]
        step: Option<PathBuf>,
        /// Make this anonymous part number the report target.
        #[arg(long, requires = "input")]
        #[arg(verbatim_doc_comment)]
        part: Option<usize>,
        /// The native design file to read.
        #[arg(required_unless_present_any = ["same_failure", "make_report"])]
        #[arg(verbatim_doc_comment)]
        input: Option<PathBuf>,
        /// Run the whole narrowing: rank the parts, isolate a failing part, find the first
        /// feature it fails at and record the failure's signature. Run it again with the same
        /// --out to carry on after a stop.
        #[arg(long, requires = "input", conflicts_with_all = ["same_failure", "make_report"])]
        #[arg(verbatim_doc_comment)]
        narrow: bool,
        /// Cut and prove a private reproduction bundle without narrowing. Nothing is sent.
        #[arg(long, requires = "input", conflicts_with_all = ["narrow", "same_failure", "make_report"])]
        #[arg(verbatim_doc_comment)]
        bundle: bool,
        /// Convert this small rebuilt file and say whether it fails the way the design narrowed
        /// into --out did.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["input", "make_report"])]
        #[arg(verbatim_doc_comment)]
        same_failure: Option<PathBuf>,
        /// Make the report for this small rebuilt file: one zip and a prefilled issue link, in
        /// the --out folder. Nothing is sent.
        #[arg(long, value_name = "FILE", conflicts_with = "input")]
        #[arg(verbatim_doc_comment)]
        make_report: Option<PathBuf>,
        /// With --narrow or --same-failure: the longest isolating or bisecting may take in all.
        #[arg(allow_hyphen_values = true, long, value_name = "TIME", value_parser = dutchman::diagnose::parse_duration)]
        #[arg(verbatim_doc_comment)]
        step_time_limit: Option<std::time::Duration>,
        /// Fresh folder to write `diagnose/report.json`, `report.txt` and `local-key.json` in
        /// (default: the current folder).
        #[arg(long, value_name = "FOLDER")]
        #[arg(verbatim_doc_comment)]
        out: Option<PathBuf>,
        /// The longest one part may take: seconds, or a number with s, m or h.
        #[arg(allow_hyphen_values = true, long, value_name = "TIME", value_parser = dutchman::diagnose::parse_duration)]
        #[arg(verbatim_doc_comment)]
        time_limit: Option<std::time::Duration>,
        /// The most memory, in gigabytes, the converter may hold while it works on one part
        /// (default: four fifths of what is free).
        #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::memory_limit, long, value_name = "GB")]
        #[arg(verbatim_doc_comment)]
        memory_limit: Option<f64>,
        /// The project folder an assembly's part files are searched in when they are not at
        /// their stored paths.
        #[arg(long, value_name = "DIR")]
        #[arg(verbatim_doc_comment)]
        project: Option<PathBuf>,
        /// Another folder to search, with its subfolders, for part files; may be given more
        /// than once.
        #[arg(long = "search", value_name = "DIR")]
        #[arg(verbatim_doc_comment)]
        search: Vec<PathBuf>,
        /// Print one machine-readable result on stdout instead of the summary.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
    /// Convert files dropped into an inbox, polling until shutdown.
    #[command(verbatim_doc_comment)]
    Watch(dutchman::watch::Command),
    /// Convert designs again when their source files change, using the link records beside them.
    #[command(verbatim_doc_comment)]
    Sync(dutchman::sync::Command),
    /// Install the export add-ins that run inside Fusion and Inventor.
    #[command(verbatim_doc_comment)]
    Addin(dutchman::addins::Command),
    #[command(external_subcommand)]
    External(Vec<OsString>),
    /// Drive SolidCraft from plain-language requests with Pilot.
    #[cfg(feature = "pilot")]
    #[command(name = "pilot")]
    #[command(verbatim_doc_comment)]
    Pilot(dutchman_pilot::cli::Command),
    /// Convert CAD files, a folder or a project ZIP into SolidCraft designs or other output.
    #[command(verbatim_doc_comment)]
    Convert {
        /// A design file, folder, project ZIP, or public Fusion or Google Drive file share URL.
        #[arg(verbatim_doc_comment)]
        input: PathBuf,
        /// The output file to write, matching --to; DXF also accepts an existing directory.
        /// Omit to write beside the input (URLs use the current folder); folders and ZIPs get a new (SolidCraft) folder.
        /// An existing file is never replaced unless --replace: the design gets the next free name, `name (2).sc`.
        #[arg(conflicts_with = "output_flag")]
        #[arg(verbatim_doc_comment)]
        output: Option<PathBuf>,
        /// Output path (an alternative to the positional output).
        #[arg(short = 'o', long = "output", value_name = "FILE")]
        #[arg(verbatim_doc_comment)]
        output_flag: Option<PathBuf>,
        /// The same as --replace (the old name for it when the output is the default).
        #[arg(long, conflicts_with = "no_clobber")]
        #[arg(verbatim_doc_comment)]
        force: bool,
        #[command(flatten)]
        options: ConvertOptions,
        /// Select one TechDraw page by object name (requires --to dxf).
        #[arg(long, value_name = "NAME")]
        #[arg(verbatim_doc_comment)]
        page: Option<String>,
        /// Convert only this part of the design, by the number `dutchman diagnose` gave it.
        #[arg(long, value_name = "N")]
        #[arg(verbatim_doc_comment)]
        part: Option<usize>,
        /// With --part: also convert the parts inside it, when it is a sub-assembly.
        #[arg(long, requires = "part")]
        #[arg(verbatim_doc_comment)]
        with_children: bool,
        /// With --part: cut the part's history after this feature (0: no history), counting
        /// the features not suppressed, in timeline order.
        #[arg(long, value_name = "N", requires = "part")]
        #[arg(verbatim_doc_comment)]
        stop_at_feature: Option<usize>,
        /// Also write the whole text report, every loss in full, to FILE.
        #[arg(long, value_name = "FILE")]
        #[arg(verbatim_doc_comment)]
        log: Option<PathBuf>,
        /// Also write an anonymous report to FILE: counts, causes and timings with no file
        /// names, paths or geometry, safe to share (see docs/report-anon.md).
        #[arg(long, value_name = "FILE")]
        #[arg(verbatim_doc_comment)]
        report_anon: Option<PathBuf>,
        /// Write only counts and fixed categories to --report-anon.
        #[arg(long, requires = "report_anon", conflicts_with_all = ["report_salt", "report_key"])]
        #[arg(verbatim_doc_comment)]
        report_counts: bool,
        /// The salt for the anonymous report's file ids (32 hex digits), to get the same ids as
        /// an earlier run (default: a new one, printed when the run ends).
        #[arg(long, value_name = "HEX", requires = "report_anon")]
        #[arg(verbatim_doc_comment)]
        report_salt: Option<String>,
        /// Write the key from the anonymous id to the file's path to FILE. Keep it private.
        #[arg(long, value_name = "FILE", requires = "report_anon")]
        #[arg(verbatim_doc_comment)]
        report_key: Option<PathBuf>,
        /// Print one machine-readable report on stdout instead of the text report.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
    /// Convert CAD files, folders and project ZIPs into designs under one output folder.
    #[command(verbatim_doc_comment)]
    ConvertAll {
        /// Write dutchman-batch-report.md and .csv in the output folder after conversion.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        batch_report: bool,
        /// Design files, project ZIPs, and folders to search with their subfolders. Every
        /// positional argument is an input file or folder; use --out-dir for the output folder.
        #[arg(required = true)]
        #[arg(verbatim_doc_comment)]
        inputs: Vec<PathBuf>,
        /// Output folder, keeping each project's layout (default: a new (SolidCraft) folder
        /// beside the first input). Existing designs are never replaced unless --replace; a new design gets the next free name.
        #[arg(long, value_name = "DIR")]
        #[arg(verbatim_doc_comment)]
        out_dir: Option<PathBuf>,
        /// How many files to convert at once (default: the machine's cores, at most 8).
        #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::jobs, long, value_name = "N")]
        #[arg(verbatim_doc_comment)]
        jobs: Option<std::num::NonZeroUsize>,
        /// Seconds one file may take before it is stopped and reported as failed.
        #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::timeout, long, value_name = "SECONDS", default_value_t = worker::DEFAULT_TIMEOUT.as_secs())]
        #[arg(verbatim_doc_comment)]
        timeout: u64,
        /// Megabytes of memory one file may hold before it is stopped and reported as failed
        /// (0: no limit).
        #[arg(allow_hyphen_values = true, value_parser = crate::numeric_options::max_memory, long, value_name = "MB", default_value_t = worker::DEFAULT_MAX_MEMORY_MB)]
        #[arg(verbatim_doc_comment)]
        max_memory: u64,
        /// Record each file's result in FILE as it finishes; files already recorded there,
        /// unchanged since, are not converted again, so a stopped run carries on.
        #[arg(long, value_name = "FILE")]
        #[arg(verbatim_doc_comment)]
        journal: Option<PathBuf>,
        /// Also write an anonymous report to FILE: counts, causes and timings with no file
        /// names, paths or geometry, safe to share (see docs/report-anon.md).
        #[arg(long, value_name = "FILE")]
        #[arg(verbatim_doc_comment)]
        report_anon: Option<PathBuf>,
        /// Write only counts and fixed categories to --report-anon.
        #[arg(long, requires = "report_anon", conflicts_with_all = ["report_salt", "report_key"])]
        #[arg(verbatim_doc_comment)]
        report_counts: bool,
        /// The salt for the anonymous report's file ids (32 hex digits), to get the same ids as
        /// an earlier run (default: a new one, printed when the run ends).
        #[arg(long, value_name = "HEX", requires = "report_anon")]
        #[arg(verbatim_doc_comment)]
        report_salt: Option<String>,
        /// Write the key from each anonymous id to its file's path to FILE. Keep it private.
        #[arg(long, value_name = "FILE", requires = "report_anon")]
        #[arg(verbatim_doc_comment)]
        report_key: Option<PathBuf>,
        #[command(flatten)]
        options: ConvertOptions,
        /// Write the whole text report, every loss of every file in full, to FILE (default:
        /// dutchman.log in the output folder).
        #[arg(long, value_name = "FILE")]
        #[arg(verbatim_doc_comment)]
        log: Option<PathBuf>,
        /// Print one machine-readable report on stdout instead of the text report.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
    /// List the native formats Dutchman knows and what converts from each.
    #[command(verbatim_doc_comment)]
    Formats {
        /// Print one machine-readable report on stdout instead of the text listing.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
        /// Print the listing as a Markdown table, as the README and docs/formats.md show it.
        #[arg(long, conflicts_with = "json")]
        #[arg(verbatim_doc_comment)]
        markdown: bool,
    },
    /// List board source layers and their default drawing roles.
    #[command(verbatim_doc_comment)]
    Layers {
        /// The circuit board file to read.
        #[arg(verbatim_doc_comment)]
        file: PathBuf,
        /// Print the module report as pretty-printed JSON for scripts.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
        /// Select a named circuit board from the file.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        board: Option<String>,
    },
    /// List bodies, features, parameters, and what can convert.
    ///
    /// Read the native CAD file without converting or writing anything.
    #[command(verbatim_doc_comment)]
    Contents {
        /// The native design file to read.
        #[arg(verbatim_doc_comment)]
        input: PathBuf,
        /// The project folder an assembly's part files are searched in when they are not at
        /// their stored paths (default: the nearest folder above the assembly holding an
        /// Inventor .ipj, else two folders up).
        #[arg(long, value_name = "DIR")]
        #[arg(verbatim_doc_comment)]
        project: Option<PathBuf>,
        /// Another folder to search, with its subfolders, for part files the project folder
        /// does not hold; may be given more than once.
        #[arg(long = "search", value_name = "DIR")]
        #[arg(verbatim_doc_comment)]
        search: Vec<PathBuf>,
        /// Print one machine-readable report on stdout instead of the text listing.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
    /// Show what converting a native CAD file would carry across, without writing anything.
    #[command(verbatim_doc_comment)]
    Inspect {
        /// The native design file to read.
        #[arg(verbatim_doc_comment)]
        input: PathBuf,
        /// The project folder an assembly's part files are searched in when they are not at
        /// their stored paths (default: the nearest folder above the assembly holding an
        /// Inventor .ipj, else two folders up).
        #[arg(long, value_name = "DIR")]
        #[arg(verbatim_doc_comment)]
        project: Option<PathBuf>,
        /// Another folder to search, with its subfolders, for part files the project folder
        /// does not hold; may be given more than once.
        #[arg(long = "search", value_name = "DIR")]
        #[arg(verbatim_doc_comment)]
        search: Vec<PathBuf>,
        /// Print one machine-readable report on stdout instead of the text report.
        #[arg(long)]
        #[arg(verbatim_doc_comment)]
        json: bool,
    },
}

/// `--json` is each command's own flag; written before the command (`dutchman --json convert
/// …`, as the global `--quiet` may be), it is moved after it so every command reads it the
/// same way.
fn json_after_command(args: &mut Vec<OsString>) {
    let Some(command) = args
        .iter()
        .skip(1)
        .position(|arg| !arg.to_string_lossy().starts_with('-'))
        .map(|at| at + 1)
    else {
        return;
    };
    if let Some(at) = args
        .get(1..command)
        .and_then(|before| before.iter().position(|arg| arg == "--json"))
    {
        let flag = args.remove(at + 1);
        args.push(flag);
    }
}

/// Whether a panic message is the standard library's report that stdout's reader went away.
fn is_closed_stdout(message: &str) -> bool {
    message.contains("failed printing to stdout")
        && (message.contains("Broken pipe")
            || cfg!(windows)
                && (message.contains("(os error 109)") || message.contains("(os error 232)")))
}

/// When whatever reads stdout stops early (`dutchman … | head`), end quietly with the usual
/// status for that instead of a panic message; every other panic is reported as before.
pub(crate) fn quiet_when_stdout_closes() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("");
        if is_closed_stdout(message) {
            share_scratch::exit(i32::from(crate::exit_codes::READER_CLOSED));
        }
        eprintln!("{}", dutchman::identity::header(&serde_json::Value::Null));
        report(info);
    }));
}

/// Stack for the thread that runs the command line. Windows gives a program's main thread
/// 1 MiB, which parsing the command line, building the help and a conversion's deepest
/// recursion can exceed (`0xC0000409`); other platforms give 8 MiB. Every platform gets the same.
const CLI_STACK: usize = 64 * 1024 * 1024;

pub fn run(args: Vec<OsString>) -> ExitCode {
    match std::thread::Builder::new()
        .name("dutchman".into())
        .stack_size(CLI_STACK)
        .spawn({
            let args = args.clone();
            move || run_cli(args)
        }) {
        // A panic was already reported by the panic hook; exit as Rust does for one.
        Ok(thread) => thread
            .join()
            .unwrap_or(ExitCode::from(crate::exit_codes::PANIC)),
        Err(_) => run_cli(args),
    }
}

/// `--version --verbose`, in either order: the line `--version` prints, then the commit the
/// program was built from. The parser answers `--version` before it reads anything else, so
/// this is answered first; every other command line is left to the parser.
fn verbose_version(args: &[OsString]) -> Option<String> {
    let mut version = false;
    let mut verbose = false;
    for arg in args {
        match arg.to_str() {
            Some("--version" | "-V") => version = true,
            Some("--verbose") => verbose = true,
            _ => return None,
        }
    }
    (version && verbose).then(|| {
        format!(
            "dutchman {}\ncommit {}",
            dutchman::BUILD_VERSION,
            dutchman::identity::stated_commit().unwrap_or("unknown")
        )
    })
}

// Keep CLI paths accepted by --solidcraft, and accept a release as a target shortcut.
fn solidcraft_version_alias(args: &mut [OsString]) {
    for index in 0..args.len() {
        if !args.get(index).is_some_and(|arg| arg == "--solidcraft") {
            continue;
        }
        let Some(next) = index.checked_add(1) else {
            continue;
        };
        let Some(value) = args.get(next).and_then(|arg| arg.to_str()) else {
            continue;
        };
        let normalized = if value.split('.').count() == 2 {
            format!("{value}.0")
        } else {
            value.to_owned()
        };
        if normalized
            .parse::<dutchman_solidcraft::SolidCraftVersion>()
            .is_ok()
        {
            if let Some(arg) = args.get_mut(index) {
                *arg = "--solidcraft-version".into();
            }
            if let Some(arg) = args.get_mut(next) {
                *arg = normalized.into();
            }
        }
    }
}

fn run_cli(mut args: Vec<OsString>) -> ExitCode {
    if let Err(error) = share_scratch::install_handler() {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    if let Some(code) = worker::run_if_worker() {
        return code;
    }
    quiet_when_stdout_closes();
    if let Some(text) = verbose_version(args.get(1..).unwrap_or_default()) {
        println!("{text}");
        return ExitCode::SUCCESS;
    }
    let cli_args = args.clone();
    solidcraft_version_alias(&mut args);
    json_after_command(&mut args);
    if let Some((index, arg)) = args.iter().enumerate().skip(1).find(|(_, arg)| {
        *arg != "--verbose" && *arg != "--quiet" && *arg != "-q" && *arg != "--yes"
    }) {
        let name = arg.to_str().unwrap_or("");
        let builtin = Cli::command()
            .get_subcommands()
            .any(|cmd| cmd.get_name() == name)
            || matches!(name, "pilot" | "help");
        if name == "pilot" || !builtin && !name.starts_with('-') {
            if let Some(path) =
                dutchman_launcher::find_tool(if name == "printers" { "print" } else { name })
            {
                let mut rest: Vec<_> = args.iter().skip(index + 1).cloned().collect();
                if matches!(name, "printers" | "print") {
                    rest.insert(0, OsString::from(name));
                }
                return run_tool(&path, &rest);
            }
        }
        if !builtin && (!name.starts_with('-') || name.is_empty()) && is_input(Path::new(arg)) {
            args.insert(index, OsString::from("convert"));
        }
    }
    // Name the command `dutchman` in every usage line, also where argv[0] is `dutchman.exe`.
    let mut command = Cli::command().bin_name("dutchman");
    if args.len() == 1
        || args
            .iter()
            .any(|arg| arg == "--help" || arg == "-h" || arg == "help")
    {
        let listing = dutchman_launcher::tools_listing();
        if !listing.is_empty() {
            let examples = command
                .get_after_help()
                .map(ToString::to_string)
                .unwrap_or_default();
            command = command.after_help(format!("{examples}\n\n{listing}"));
        }
    }
    #[cfg(feature = "pilot")]
    let mut command = command.mut_subcommand("pilot", |c| {
        dutchman_pilot::cli::with_bin_name(c, "dutchman pilot")
    });
    if args.len() == 1 {
        let _ = command.print_help();
        println!();
        return ExitCode::SUCCESS;
    }
    let suggestion_command = command
        .clone()
        .external_subcommand_value_parser(None::<clap::builder::ValueParser>)
        .allow_external_subcommands(false);
    let matches = command.get_matches_from(&args);
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(err) => err.exit(),
    };
    if let Some(path) = cli.activity_log.clone() {
        dutchman_core::activity::set_default(path);
    }
    let verbose = cli.verbose;
    let quiet = cli.quiet;
    let yes = cli.yes;
    // `contents` runs out of line from a reference: this function's frame is already near
    // Windows' 1 MiB main-thread stack in debug builds, and must not grow.
    if matches!(cli.command, Command::Contents { .. }) {
        return contents_command(&cli.command, quiet, verbose);
    }
    match cli.command {
        Command::Version { json: as_json } => {
            if as_json {
                print_json(&json::version());
            } else {
                println!(
                    "dutchman {} ({})",
                    dutchman::BUILD_VERSION,
                    dutchman::identity::commit()
                );
            }
            ExitCode::SUCCESS
        }
        Command::Layers { file, board, json } => {
            let result = dutchman_core::module::find()
                .ok_or_else(dutchman_core::module::missing_message)
                .and_then(|program| {
                    dutchman_core::module::layers(
                        &program,
                        &file,
                        board.as_deref(),
                        &Default::default(),
                    )
                    .map_err(|e| e.to_string())
                });
            match result {
                Ok(value) => {
                    match layers_output(&value, json) {
                        Ok(output) => print!("{output}"),
                        Err(error) => {
                            eprintln!("Could not format the layer listing: {error}");
                            return ExitCode::FAILURE;
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("{message}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::FromSolidcraft { file } => {
            let program = dutchman_launcher::find_tool("gui").or_else(|| {
                let executable = std::env::current_exe().ok()?;
                if !cfg!(target_os = "macos") {
                    return None;
                }
                let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
                dutchman::macos_desktop(&executable, home.as_deref())
            });
            let Some(program) = program else {
                eprintln!("Install the Dutchman desktop app, then try again.");
                return ExitCode::FAILURE;
            };
            // visible: Open the app, file, folder or installer requested by the user.
            match dutchman_launcher::visible_command(program)
                .arg("from-solidcraft")
                .arg(file)
                .spawn()
            {
                Ok(_) => ExitCode::SUCCESS,
                Err(why) => {
                    eprintln!("Cannot open Dutchman: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::BatchReport { folder } => match dutchman::batch_report::write_folder(&folder) {
            Ok(count) => {
                println!(
                    "Batch report: {count} files. Written dutchman-batch-report.md and dutchman-batch-report.csv."
                );
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("dutchman: {error}");
                ExitCode::FAILURE
            }
        },
        Command::Preflight {
            input,
            byte_limit,
            time_limit,
            feature_limit,
            json: as_json,
        } => {
            let forecast = dutchman::preflight::preflight(
                &input,
                dutchman_core::preflight::Budget {
                    max_bytes: byte_limit,
                    max_time: std::time::Duration::from_millis(time_limit),
                    max_features: feature_limit,
                },
            );
            let scan = &forecast.scan;
            if as_json {
                println!("{}", json::preflight(&forecast));
            } else {
                let status = match scan.readable {
                    dutchman_core::preflight::Readability::Readable => "readable",
                    dutchman_core::preflight::Readability::NotReadable => "not readable",
                    dutchman_core::preflight::Readability::Unknown => "unknown",
                };
                println!("Preflight: {status}. {}", scan.reason.message());
                if let Some(detail) = &forecast.detail {
                    println!("Reason: {detail}");
                }
                for prediction in &forecast.targets {
                    use dutchman_core::preflight::Prediction;
                    let outcome = match prediction.outcome {
                        Prediction::FullHistory => "full history",
                        Prediction::Partial => "partial history",
                        Prediction::SolidOnly => "solid only",
                        Prediction::Refused => "refused",
                        Prediction::Unknown => "unknown",
                    };
                    println!(
                        "{}: {outcome} ({} of {} features)",
                        prediction.target,
                        prediction
                            .mapped_features
                            .map_or_else(|| "unknown".to_owned(), |n| n.to_string()),
                        prediction
                            .total_features
                            .map_or_else(|| "unknown".to_owned(), |n| n.to_string())
                    );
                    if let Some(blocker) = &prediction.first_blocking_feature {
                        println!("  {}: {}", blocker.kind, blocker.reason);
                    } else if let Some(detail) = &prediction.detail {
                        println!("  {detail}");
                    }
                }
            }
            if scan.readable == dutchman_core::preflight::Readability::NotReadable {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }

        Command::Onshape {
            command: OnshapeCommand::Login { host },
        } => onshape_login(host.as_deref()),
        Command::Onshape {
            command: OnshapeCommand::Logout,
        } => onshape_logout(),
        Command::Onshape {
            command: OnshapeCommand::Status,
        } => onshape_status(),
        Command::Onshape {
            command: OnshapeCommand::Fetch(options),
        } => {
            let report = onshape_fetch_report(&options);
            if options.json {
                println!("{report}");
            } else {
                let calls = report.get("calls").and_then(Value::as_u64).unwrap_or(0);
                if report.get("ok").and_then(Value::as_bool) == Some(true) {
                    println!(
                        "Saved {} ({calls} API calls)",
                        report
                            .get("output")
                            .and_then(Value::as_str)
                            .unwrap_or("Onshape bundle")
                    );
                } else {
                    let message = report
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("Onshape fetch could not finish; check the document and retry.");
                    if report.pointer("/error/code").and_then(Value::as_str)
                        == Some("onshape/budget")
                    {
                        let estimate = report
                            .get("estimated_calls")
                            .and_then(Value::as_u64)
                            .and_then(|calls| u32::try_from(calls).ok());
                        eprintln!(
                            "{}",
                            dutchman::onshape::budget_stop_text(
                                u32::try_from(calls).unwrap_or(u32::MAX),
                                estimate
                            )
                        );
                    } else if calls == 0 {
                        eprintln!("{message}");
                    } else {
                        eprintln!("{message} ({calls} API calls)");
                    }
                }
            }
            if report.get("ok").and_then(Value::as_bool) == Some(true) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Command::Report {
            folder,
            report_id,
            source_format,
            signature,
            send_summary,
            public_test,
            json: as_json,
        } => {
            let result = (|| {
                let prepared = if folder.join("prepared.json").exists() {
                    dutchman::report_send::Prepared::load(&folder)?
                } else {
                    dutchman::report_send::Prepared::new(
                        report_id
                            .as_deref()
                            .ok_or("A new report needs --report-id.")?,
                        source_format
                            .as_deref()
                            .ok_or("A new report needs --source-format.")?,
                        signature
                            .as_deref()
                            .ok_or("A new report needs --signature.")?,
                        None,
                        &folder,
                    )?
                };
                if send_summary {
                    dutchman::report_send::submit(
                        &prepared,
                        &folder,
                        "summary",
                        public_test,
                        yes,
                        dutchman::report_send::endpoint().as_deref(),
                    )
                } else {
                    Ok(prepared.preview())
                }
            })();
            match result {
                Ok(report) => {
                    print_json(&report);
                    exit(&report)
                }
                Err(message) => {
                    if as_json {
                        print_json(
                            &serde_json::json!({"schema": dutchman::report_send::SCHEMA, "ok": false, "summary": message}),
                        );
                    } else {
                        eprintln!("dutchman: {message}");
                    }
                    ExitCode::FAILURE
                }
            }
        }
        Command::Doctor {
            input,
            out,
            jobs,
            memory_mb,
            time_limit,
            step,
            part,
            json: as_json,
            options,
        } => {
            if !quiet && !as_json {
                let verification = options
                    .solidcraft
                    .as_ref()
                    .map_or(dutchman_solidcraft::Verification::Auto, |path| {
                        dutchman_solidcraft::Verification::With(path.clone())
                    });
                if let Ok(cli) = dutchman_solidcraft::find_cli(&verification) {
                    if let Some(id) = dutchman_solidcraft::flatpak_app_of(&cli) {
                        eprintln!("dutchman: SolidCraft Flatpak ({id})");
                    }
                }
            }
            let out = out.unwrap_or_else(|| dutchman::doctor::default_output(&input));
            let mut settings = dutchman::doctor::Settings {
                jobs,
                memory: memory_mb.saturating_mul(1 << 20),
                diagnose: dutchman::diagnose::Settings {
                    options,
                    step_path: step,
                    target_part: part,
                    ..dutchman::diagnose::Settings::default()
                },
            };
            if let Some(time) = time_limit {
                settings.diagnose.time_limit = time;
            }
            narrow_outcome(
                dutchman::doctor::SCHEMA,
                &input,
                dutchman::doctor::run(&input, &out, &settings, &|done, total| {
                    if !quiet && !as_json {
                        eprintln!("dutchman: checked {done} of {total} designs");
                    }
                }),
                as_json,
                &|r| r.get("ok") == Some(&Value::Bool(true)),
            )
        }
        Command::Diagnose {
            step,
            part,
            input,
            narrow,
            bundle,
            same_failure,
            make_report,
            step_time_limit,
            out,
            time_limit,
            memory_limit,
            project,
            search,
            json,
        } => {
            let job = match (input, same_failure, make_report) {
                (Some(input), _, _) if bundle => DiagnoseJob::Bundle(input),
                (Some(input), _, _) if narrow => DiagnoseJob::Narrow(input),
                (Some(input), _, _) => DiagnoseJob::Rank(input),
                (_, Some(small), _) => DiagnoseJob::SameFailure(small),
                (_, _, Some(small)) => DiagnoseJob::MakeReport(small),
                // clap requires one of them.
                (None, None, None) => return ExitCode::from(2),
            };
            diagnose(
                &job,
                step,
                part,
                out.as_deref().unwrap_or(Path::new(".")),
                time_limit,
                memory_limit,
                step_time_limit,
                ConvertOptions {
                    project,
                    search,
                    ..ConvertOptions::default()
                },
                json,
                quiet,
            )
        }
        Command::Investigate {
            input,
            out,
            report,
            no_send,
            fresh,
            step_time_limit,
            no_compare,
            compare_time_limit,
            json: as_json,
            options,
        } => {
            use dutchman::investigate::{self, Consent};
            if no_send && yes {
                eprintln!(
                    "dutchman: --yes and --no-send answer the same question two ways; give one"
                );
                return ExitCode::from(2);
            }
            let settings = investigate::Settings {
                out,
                report,
                send: if yes {
                    Consent::Yes
                } else if no_send {
                    Consent::No
                } else {
                    Consent::Ask
                },
                fresh,
                step_time_limit,
                compare: !no_compare,
                compare_time_limit: compare_time_limit
                    .unwrap_or(investigate::compare::DEFAULT_TIME_LIMIT),
                options,
            };
            let progress = |text: &str| {
                if !quiet && !as_json {
                    eprintln!("dutchman: {text}");
                }
            };
            match investigate::run(&input, &settings, &investigate::ask_on_terminal, &progress) {
                Ok(result) => {
                    if as_json {
                        print_json(&result);
                    } else {
                        if let Some(path) = result.get("summary_path").and_then(Value::as_str) {
                            println!("The summary to share: {path}");
                        }
                        println!(
                            "{}",
                            result
                                .get("summary")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    if as_json {
                        print_json(&json::failure(
                            investigate::SCHEMA,
                            json::input(&input),
                            &error,
                        ));
                    } else {
                        eprintln!("dutchman: {error}");
                    }
                    ExitCode::FAILURE
                }
            }
        }
        Command::Repro {
            input,
            out,
            from_diagnose,
            json,
        } => match dutchman::repro::run_from(&input, &out, false, from_diagnose.as_deref()) {
            Ok(report) => {
                if json {
                    println!("{report}");
                } else {
                    println!(
                        "{}",
                        report
                            .get("summary")
                            .and_then(Value::as_str)
                            .unwrap_or("Reproduction kit written.")
                    );
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                if json {
                    println!(
                        "{}",
                        json::failure(dutchman::repro::SCHEMA, json::input(&input), &error)
                    );
                } else {
                    eprintln!("dutchman: {error}");
                }
                ExitCode::FAILURE
            }
        },
        Command::Watch(command) => match dutchman::watch::run_with_progress(command, quiet) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(err) => {
                eprintln!("dutchman: {err}");
                ExitCode::FAILURE
            }
        },
        Command::Addin(command) => match dutchman::addins::run(&command) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(err) => {
                eprintln!("dutchman: {err}");
                ExitCode::FAILURE
            }
        },
        Command::Sync(command) => match dutchman::sync::run(&command) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(err) => {
                eprintln!("dutchman: {err}");
                ExitCode::FAILURE
            }
        },
        Command::External(args) => {
            let mut args = args.into_iter();
            let name = args.next().unwrap_or_default();
            let name = name.to_str().unwrap_or("");
            if let Some(path) =
                dutchman_launcher::find_tool(if name == "printers" { "print" } else { name })
            {
                let mut rest: Vec<_> = args.collect();
                if matches!(name, "printers" | "print") {
                    rest.insert(0, OsString::from(name));
                }
                return run_tool(&path, &rest);
            }
            // A known Dutchman CAD tool that isn't installed says so, rather than suggesting a
            // built-in command with a similar name (`pilot` is close to `report`).
            let known_tool = matches!(name, "pilot" | "fixtures" | "print" | "printers");
            if known_tool {
                eprintln!("{}", dutchman_launcher::not_installed_message(name));
                return ExitCode::FAILURE;
            }
            if let Err(error) = suggestion_command.try_get_matches_from(cli_args.clone()) {
                if error
                    .get(clap::error::ContextKind::SuggestedSubcommand)
                    .is_some()
                {
                    error.exit();
                }
            }
            eprintln!("{}", dutchman_launcher::not_installed_message(name));
            ExitCode::FAILURE
        }
        #[cfg(feature = "pilot")]
        Command::Pilot(cmd) => match dutchman_pilot::cli::run_named(cmd, "dutchman pilot") {
            Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Err(err) => {
                eprintln!("dutchman: {err}");
                ExitCode::FAILURE
            }
        },
        Command::Convert {
            input,
            output,
            output_flag,
            force,
            mut options,
            page,
            part,
            with_children,
            stop_at_feature,
            log,
            report_anon,
            report_counts,
            report_salt,
            report_key,
            json,
        } => {
            let explicit = output.or(output_flag);
            // Register the parent before starting any network work. It remains owned through
            // conversion and reporting, including errors and intentional process exits.
            let scratch = if dutchman::share_links::is_url(&input.to_string_lossy()) {
                match share_scratch::Scratch::new() {
                    Ok(scratch) => Some(scratch),
                    Err(message) => return share_failure(&message, json),
                }
            } else {
                None
            };
            let downloaded = if let Some(scratch) = scratch.as_ref() {
                match dutchman::share_links::download_in(&input.to_string_lossy(), scratch.path()) {
                    Ok(file) => Some(file),
                    Err(message) => return share_failure(&message, json),
                }
            } else {
                None
            };
            let input = downloaded
                .as_ref()
                .map_or(input, |file| file.path().to_path_buf());
            let default_input = if downloaded.is_some() {
                PathBuf::from(input.file_name().unwrap_or_default())
            } else {
                input.clone()
            };
            if let Some(output) = explicit.as_ref() {
                if let Err(message) = dutchman::check_output_is_not_input(&input, output) {
                    if json {
                        print_json(&json::failure(json::CONVERT, json::input(&input), &message));
                    } else {
                        eprintln!("dutchman: {message}");
                    }
                    return ExitCode::from(2);
                }
            }
            options.replace |= force;
            options.part = part.map(|number| dutchman_core::PartSelection {
                number,
                children: with_children,
                stop_at_feature,
            });
            if part.is_some() && options.to == dutchman::OutputFormat::Dxf {
                eprintln!("dutchman: --part does not apply to --to dxf");
                return ExitCode::from(2);
            }
            if page.is_some() && options.to != dutchman::OutputFormat::Dxf {
                eprintln!("dutchman: --page requires --to dxf");
                return ExitCode::from(2);
            }
            let mut anon = match anon_request(
                report_anon,
                report_salt,
                report_key,
                report_counts,
                &mut options,
            ) {
                Ok(anon) => anon,
                Err(code) => return code,
            };
            if input.is_dir() {
                eprintln!(
                    "dutchman: {} is a folder. Converting it as a project. You can also use dutchman convert-all with the same input and options; use --out-dir instead of -o, --output, or a positional output folder.",
                    input.display()
                );
            }
            if input.is_dir()
                || (batch::extension_of(&input) == "zip"
                    && !dutchman_core::module::zip_is_board(&input))
            {
                let out_dir = explicit.unwrap_or_else(|| batch::default_output(&default_input));
                if let Err(code) = check_output_folder(&out_dir, batch::SCHEMA, &input, json) {
                    return code;
                }
                let settings = match batch::Settings::isolated() {
                    Ok(settings) => settings,
                    Err(err) => {
                        eprintln!("dutchman: {err}");
                        return ExitCode::FAILURE;
                    }
                };
                if !json && !quiet {
                    println!(
                        "{}",
                        batch::plan(std::slice::from_ref(&input), &out_dir).description
                    );
                }
                activity_next_to(log.as_deref(), &out_dir);
                let report = match batch::convert_all(
                    std::slice::from_ref(&input),
                    &out_dir,
                    &options,
                    &settings,
                ) {
                    Ok(report) => report,
                    Err(err) => {
                        eprintln!("dutchman: {err}");
                        return ExitCode::FAILURE;
                    }
                };
                if json {
                    print_json(&report);
                } else {
                    print!("{}", batch::text(&report, verbose));
                }
                if let Some(hint) = dutchman::fusion_advice::hint(
                    report
                        .get("results")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                    json,
                    quiet,
                ) {
                    eprintln!("dutchman: {hint}");
                }
                let log = log.unwrap_or_else(|| out_dir.join(batch::LOG_NAME));
                if let Err(err) =
                    dutchman::write_file(&log, batch::full_log(&report).as_bytes(), options.replace)
                {
                    eprintln!("dutchman: cannot write {}: {err}", log.display());
                }
                if let Some(request) = anon.take() {
                    let written = anon::write(
                        &request,
                        &report,
                        std::slice::from_ref(&input),
                        &out_dir,
                        &options,
                        &settings,
                    );
                    if let Err(code) = anon_notice(&request, written) {
                        return code;
                    }
                }
                return exit(&report);
            }
            if options.to == dutchman::OutputFormat::Dxf {
                let output = explicit.unwrap_or_else(|| {
                    default_input
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or(Path::new("."))
                        .to_path_buf()
                });
                // DXF accepts either a folder or a file; probe the containing
                // folder for file outputs, including an existing selected page.
                let folder = if output.is_dir() {
                    output.as_path()
                } else {
                    output.parent().unwrap_or(Path::new("."))
                };
                if let Err(code) = check_output_folder(folder, json::CONVERT, &input, json) {
                    return code;
                }
                let report = dutchman::dxf::convert_with_diagnostics(
                    &input,
                    &output,
                    page.as_deref(),
                    options.replace,
                    &options,
                );
                if let Some(log) = log {
                    if let Err(err) = dutchman::write_file(
                        &log,
                        json::full_log(&report, &batch::line(&report)).as_bytes(),
                        options.replace,
                    ) {
                        eprintln!("dutchman: cannot write {}: {err}", log.display());
                    }
                }
                if let Some(request) = anon.take() {
                    let written = anon::write_one(&request, &report, &input, &output, &options);
                    if let Err(code) = anon_notice(&request, written) {
                        return code;
                    }
                }
                if json {
                    print_json(&report);
                } else if let Some(message) =
                    report.pointer("/error/message").and_then(Value::as_str)
                {
                    eprintln!("dutchman: {message}");
                } else {
                    if let Some(pages) = report.get("pages").and_then(Value::as_array) {
                        for page in pages {
                            println!(
                                "Converted {} → {}",
                                input.display(),
                                page.get("path").and_then(Value::as_str).unwrap_or_default()
                            );
                        }
                    }
                    if let Some(losses) = report.get("losses").and_then(Value::as_array) {
                        print_losses(losses, verbose);
                    }
                }
                return exit(&report);
            }
            let library = dutchman::tool_library::is_library(&input);
            let output = explicit.unwrap_or_else(|| {
                dutchman_core::Format::part_revision(&default_input)
                    .map_or_else(|| default_input.clone(), |(part, _)| part)
                    .with_extension(if library {
                        dutchman_core::camtools::EXTENSION
                    } else {
                        options.output_extension()
                    })
            });
            let folder = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            if let Err(code) = check_output_folder(folder, json::CONVERT, &input, json) {
                return code;
            }
            let requested = output.clone();
            if let Err(message) = dutchman::check_output_is_not_input(&input, &output) {
                eprintln!("dutchman: {message}");
                return ExitCode::from(2);
            }
            let (output, replaces) = dutchman::mark::place(&input, &output, options.replace);
            if !json && output != requested {
                eprintln!(
                    "dutchman: {}. {} was left untouched; to replace it, run again with --force, or write elsewhere with -o PATH",
                    dutchman::mark::numbered_note(&requested, &output),
                    requested
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                );
            }
            if !json {
                if let Some(status) =
                    json::status_line(&serde_json::json!({"input": json::input(&input)}))
                {
                    println!("{status}");
                }
            }
            if options.part.is_none() {
                memory_cli(&input, &options, json, quiet);
            }
            convert(
                &input,
                &output,
                &options,
                options.replace || replaces,
                log.as_deref(),
                anon.as_ref(),
                Output {
                    json,
                    verbose,
                    quiet,
                },
            )
        }
        Command::ConvertAll {
            batch_report,
            inputs,
            out_dir,
            jobs,
            timeout,
            max_memory,
            journal,
            report_anon,
            report_counts,
            report_salt,
            report_key,
            mut options,
            log,
            json,
        } => {
            let _resume = share_scratch::BatchResume::new(journal.as_deref());
            let out_dir = out_dir.unwrap_or_else(|| {
                inputs
                    .first()
                    .map(|input| batch::default_output(input))
                    .unwrap_or_else(|| PathBuf::from("SolidCraft"))
            });
            if let Err(code) = check_output_folder(
                &out_dir,
                batch::SCHEMA,
                inputs.first().map_or(Path::new("."), PathBuf::as_path),
                json,
            ) {
                return code;
            }
            warn_missing_inputs(&inputs);
            let preview = batch::plan(&inputs, &out_dir);
            if !json && !quiet {
                println!("{}", preview.description);
            }
            for job in preview.jobs {
                memory_cli(&job.input, &options, json, quiet);
            }
            let anon = match anon_request(
                report_anon,
                report_salt,
                report_key,
                report_counts,
                &mut options,
            ) {
                Ok(anon) => anon,
                Err(code) => return code,
            };
            let settings = match batch::Settings::isolated() {
                Ok(settings) => batch::Settings {
                    jobs,
                    journal,
                    limits: worker::Limits {
                        timeout: std::time::Duration::from_secs(timeout.max(1)),
                        max_memory: (max_memory > 0).then_some(max_memory.saturating_mul(1 << 20)),
                        design: Some(worker::DEFAULT_DESIGN_LIMIT),
                    },
                    ..settings
                },
                Err(err) => {
                    eprintln!("dutchman: {err}");
                    return ExitCode::FAILURE;
                }
            };
            activity_next_to(log.as_deref(), &out_dir);
            let progress = dutchman::progress::StderrProgress::new(quiet, json, verbose);
            let report = match batch::convert_all_with_progress(
                &inputs,
                &out_dir,
                &options,
                &settings,
                &|input, event| progress.report(input, event),
            ) {
                Ok(report) => report,
                Err(err) => {
                    progress.finish();
                    eprintln!("dutchman: {err}");
                    return ExitCode::FAILURE;
                }
            };
            progress.finish();
            if let Some(message) = report.pointer("/error/message").and_then(Value::as_str) {
                if json {
                    print_json(&report);
                } else {
                    eprintln!("dutchman: {message}");
                }
                return exit(&report);
            }
            if json {
                print_json(&report);
            } else {
                print!("{}", batch::text(&report, verbose));
                if !quiet {
                    if let Some(pitch) = json::fixtures_pitch(
                        report
                            .get("results")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten(),
                    ) {
                        println!("{pitch}");
                    }
                }
            }
            if let Some(hint) = dutchman::fusion_advice::hint(
                report
                    .get("results")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
                json,
                quiet,
            ) {
                eprintln!("dutchman: {hint}");
            }
            if batch_report {
                let results = report
                    .get("results")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if let Err(error) = dutchman::batch_report::write_reports(results, &out_dir) {
                    eprintln!("dutchman: {error}");
                    return ExitCode::FAILURE;
                }
            }
            let log = log.unwrap_or_else(|| out_dir.join(batch::LOG_NAME));
            let written =
                dutchman::write_file(&log, batch::full_log(&report).as_bytes(), options.replace);
            match written {
                Ok(log) if !json => eprintln!("dutchman: every loss, in full: {}", log.display()),
                Ok(_) => {}
                Err(err) => log_failure(&log, &err),
            }
            if let Some(request) = anon {
                let written =
                    anon::write(&request, &report, &inputs, &out_dir, &options, &settings);
                if let Err(code) = anon_notice(&request, written) {
                    return code;
                }
            }
            exit(&report)
        }
        Command::Inspect {
            input,
            project,
            search,
            json,
        } => inspect(
            &input,
            &dutchman::PartSearch {
                threads: 0,
                part_positions: dutchman_core::PartPositions::Smart,
                project,
                also: search,
                copper: Default::default(),
                board_bodies: Default::default(),
                layers: Default::default(),
                board_mask: Default::default(),
                board_variant: None,
                models_dir: None,
            },
            json,
            verbose,
            quiet,
        ),
        // Handled before this match, by reference (see above).
        Command::Contents { .. } => ExitCode::from(2),
        Command::Formats { json, markdown } => {
            if json {
                print_json(&formats::json());
            } else if markdown {
                print!("{}", formats::markdown());
            } else {
                print!("{}", formats::text());
            }
            ExitCode::SUCCESS
        }
    }
}

/// Recognize files, folders and known CAD suffixes for the conversion shorthand.
fn is_input(path: &Path) -> bool {
    path.is_file() || path.is_dir() || Format::from_path(path).is_some()
}

fn run_tool(path: &Path, args: &[OsString]) -> ExitCode {
    match dutchman_launcher::exec(path, args) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(err) => {
            eprintln!("dutchman: cannot run {}: {err}", path.display());
            ExitCode::FAILURE
        }
    }
}

/// What `dutchman diagnose` was asked to do.
enum DiagnoseJob {
    Rank(PathBuf),
    Bundle(PathBuf),
    Narrow(PathBuf),
    SameFailure(PathBuf),
    MakeReport(PathBuf),
}

/// The settings every diagnose job shares, or the message for a bad `--memory-limit`.
fn diagnose_settings(
    time_limit: Option<std::time::Duration>,
    memory_limit: Option<f64>,
    options: ConvertOptions,
) -> Result<dutchman::diagnose::Settings, String> {
    let mut settings = dutchman::diagnose::Settings {
        options,
        ..dutchman::diagnose::Settings::default()
    };
    if let Some(limit) = time_limit {
        settings.time_limit = limit;
    }
    if let Some(gb) = memory_limit {
        if !gb.is_finite() || gb <= 0.0 {
            return Err("--memory-limit must be finite and above zero (gigabytes)".into());
        }
        let bytes = gb * 1e9;
        if bytes < 1.0 || bytes >= u64::MAX as f64 {
            return Err("--memory-limit must allow at least one byte and fit in 64 bits".into());
        }
        settings.memory_limit = Some(bytes as u64);
    }
    Ok(settings)
}

/// Prints what a `--narrow`, `--same-failure` or `--make-report` job came to.
fn narrow_outcome(
    schema: &str,
    file: &Path,
    result: Result<Value, String>,
    as_json: bool,
    good: &dyn Fn(&Value) -> bool,
) -> ExitCode {
    match result {
        Ok(result) => {
            if as_json {
                print_json(&result);
            } else {
                println!(
                    "{}",
                    result
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                );
                if let Some(link) = result.get("issue_url").and_then(Value::as_str) {
                    let line = |key: &str, field: &str| {
                        result
                            .pointer(&format!("/{key}/{field}"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned()
                    };
                    println!(
                        "\nThe zip: {}\nOpen a prefilled issue: {link}\n{} {}",
                        line("paths", "zip"),
                        line("private_send", "text"),
                        line("private_send", "url"),
                    );
                } else if let Some(steps) =
                    result.pointer("/paths/next_steps").and_then(Value::as_str)
                {
                    println!("\nWhat to do next: {steps}");
                }
            }
            if good(&result) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            if as_json {
                print_json(&json::failure(schema, json::input(file), &error));
            } else {
                eprintln!("dutchman: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn diagnose(
    job: &DiagnoseJob,
    step_path: Option<PathBuf>,
    target_part: Option<usize>,
    out: &Path,
    time_limit: Option<std::time::Duration>,
    memory_limit: Option<f64>,
    step_time_limit: Option<std::time::Duration>,
    options: ConvertOptions,
    as_json: bool,
    quiet: bool,
) -> ExitCode {
    use dutchman::diagnose::{self, narrow, Event};
    let settings = match diagnose_settings(time_limit, memory_limit, options) {
        Ok(mut settings) => {
            settings.step_path = step_path;
            settings.target_part = target_part;
            settings
        }
        Err(message) => {
            eprintln!("dutchman: {message}");
            return ExitCode::from(2);
        }
    };
    let on_progress = move |progress: narrow::Progress| {
        if !as_json && !quiet {
            eprintln!("dutchman: {progress}");
        }
    };
    let steps = narrow::NarrowSettings::new(settings.clone(), step_time_limit);
    let input = match job {
        DiagnoseJob::Rank(input) => input,
        DiagnoseJob::Bundle(input) => {
            return narrow_outcome(
                diagnose::bundle::SCHEMA,
                input,
                diagnose::bundle::extract(input, out, &settings, None, None, &|| false),
                as_json,
                &|_| true,
            );
        }
        DiagnoseJob::Narrow(input) => {
            return narrow_outcome(
                json::NARROW,
                input,
                narrow::run(input, out, &steps, &on_progress),
                as_json,
                &|result| {
                    !matches!(
                        result.get("status").and_then(Value::as_str),
                        Some("stopped" | "not_repeated")
                    )
                },
            );
        }
        DiagnoseJob::SameFailure(small) => {
            return narrow_outcome(
                json::SAME_FAILURE,
                small,
                narrow::same_failure(small, out, &steps, &on_progress),
                as_json,
                &|result| result.get("same") == Some(&Value::Bool(true)),
            );
        }
        DiagnoseJob::MakeReport(small) => {
            return narrow_outcome(
                json::MADE_REPORT,
                small,
                narrow::make_report(small, out),
                as_json,
                &|_| true,
            );
        }
    };
    let show = !as_json && !quiet;
    let on_event = move |event: Event| {
        // A failed read is an error, not progress: --quiet keeps it on stderr.
        if matches!(event, Event::ReadFailed { .. }) && !as_json {
            eprintln!("dutchman: the design could not be read");
            return;
        }
        if !show {
            return;
        }
        match event {
            Event::Reading => eprintln!("dutchman: reading the design..."),
            Event::Read { parts, ms } => eprintln!(
                "dutchman: read {parts} part{} in {}",
                if parts == 1 { "" } else { "s" },
                dutchman_core::elapsed(ms / 1000)
            ),
            Event::ReadFailed { .. } => {}
            Event::Part {
                done,
                total,
                number,
                outcome,
                ms,
            } => {
                if outcome != "ok" && outcome != "container" {
                    eprintln!(
                        "dutchman: part {number}: {} ({} ms)",
                        outcome.replace('_', " "),
                        ms
                    );
                } else if done % 25 == 0 {
                    eprintln!("dutchman: {done} of {total} parts done");
                }
            }
            Event::Restarted => eprintln!("dutchman: reading the design again for the next part"),
        }
    };
    match diagnose::run(input, out, &settings, &on_event) {
        Ok(result) => {
            if as_json {
                print_json(&result);
            } else {
                let path = |key: &str| {
                    result
                        .pointer(&format!("/paths/{key}"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                println!(
                    "{}\n\nSafe to share: {} and {}\nPrivate, do not share: {}",
                    result
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    path("report"),
                    path("text"),
                    path("local_key"),
                );
            }
            if result.get("status") == Some(&Value::from("complete")) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            if as_json {
                print_json(&json::failure(diagnose::SCHEMA, json::input(input), &error));
            } else {
                eprintln!("dutchman: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Shows the estimate. It comes from the file's size and can be far off, so it never stops a
/// conversion: memory is measured while the conversion runs.
fn memory_cli(input: &Path, options: &ConvertOptions, as_json: bool, quiet: bool) {
    use dutchman::choices::{self, MemoryCheck};
    let check = choices::memory_check(input, options);
    if as_json || quiet {
        return;
    }
    match check {
        MemoryCheck::Ok(estimate) => {
            if let Some(estimate) = estimate {
                println!(
                    "Estimate: {}",
                    choices::conversion_estimate_text(input, options, estimate)
                );
            }
        }
        MemoryCheck::TooBig { conversion, .. } => {
            println!(
                "Estimate: {}",
                choices::conversion_estimate_text(input, options, conversion)
            );
            if let Some(message) = check.warning() {
                eprintln!("dutchman: {message}");
            }
        }
    }
}

/// Reads `--report-anon`, `--report-salt` and `--report-key` into a request, choosing the salt
/// (a new one unless given) and handing it to `options` so diagnostics use the same ids.
fn anon_request(
    report_anon: Option<PathBuf>,
    report_salt: Option<String>,
    report_key: Option<PathBuf>,
    counts: bool,
    options: &mut ConvertOptions,
) -> Result<Option<anon::Request>, ExitCode> {
    let salt = match report_salt.as_deref().map(anon::Salt::parse).transpose() {
        Ok(salt) => salt,
        Err(err) => {
            eprintln!("dutchman: --report-salt: {err}");
            return Err(ExitCode::from(2));
        }
    };
    let Some(path) = report_anon else {
        return Ok(None);
    };
    let salt = match salt.map_or_else(anon::Salt::random, Ok) {
        Ok(salt) => salt,
        Err(err) => {
            eprintln!("dutchman: {err}");
            return Err(ExitCode::from(2));
        }
    };
    options.diagnostics_salt = Some(salt.clone());
    let replace = options.replace;
    Ok(Some(anon::Request {
        path: dutchman::resolve_file(path, replace),
        salt: Some(salt),
        key: report_key.map(|key| dutchman::resolve_file(key, replace)),
        counts,
    }))
}

/// Says where the anonymous report went and which salt its ids use, or why it was not written.
fn anon_notice(
    request: &anon::Request,
    written: Result<anon::Salt, String>,
) -> Result<(), ExitCode> {
    match written {
        Ok(_) if request.counts => {
            eprintln!(
                "dutchman: counts report written to {}. Review it before sharing.",
                request.path.display()
            );
            Ok(())
        }
        Ok(salt) => {
            eprintln!(
                "dutchman: anonymous report written to {}. Its file ids use the salt {}: \
                 keep the salt to yourself, and give --report-salt {} to get the same ids \
                 next time.",
                request.path.display(),
                salt.hex(),
                salt.hex()
            );
            Ok(())
        }
        Err(err) => {
            eprintln!("dutchman: cannot write the anonymous report: {err}");
            Err(ExitCode::FAILURE)
        }
    }
}

/// Output extensions a mistaken positional argument of convert-all is likely to carry.
const OUTPUT_EXTENSIONS: [&str; 6] = ["sc", "solidcraft", "step", "stp", "fcstd", "fcmacro"];

/// Warns, before anything is converted, about a positional argument of convert-all that does
/// not exist and looks like an output path: every positional argument is an input.
fn warn_missing_inputs(inputs: &[PathBuf]) {
    for input in inputs {
        if input.try_exists().unwrap_or(true) {
            continue;
        }
        let extension = batch::extension_of(input);
        let looks_like_output = extension.is_empty()
            || OUTPUT_EXTENSIONS.contains(&extension.as_str())
            || (input
                .parent()
                .is_some_and(|parent| parent.as_os_str().is_empty() || parent.is_dir())
                && dutchman_core::Format::from_path(input).is_none());
        if looks_like_output {
            eprintln!(
                "dutchman: {} does not exist; every positional argument is an input \u{2014} to choose the output folder use --out-dir",
                input.display()
            );
        }
    }
}

/// How a command prints: JSON or text, and how much of it.
#[derive(Clone, Copy)]
struct Output {
    json: bool,
    verbose: bool,
    quiet: bool,
}

fn share_failure(message: &str, as_json: bool) -> ExitCode {
    if as_json {
        print_json(&json::failure(
            "dutchman.convert/1",
            json::input(Path::new("Shared file")),
            message,
        ));
    } else {
        eprintln!("dutchman: {message}");
    }
    ExitCode::FAILURE
}

fn log_failure(path: &Path, error: &std::io::Error) {
    eprintln!("dutchman: cannot write {}: {error}", path.display());
}

// Probe the nearest existing ancestor without creating the requested folder. Checking
// permissions as well also respects a read-only folder when running with elevated rights.
fn check_output_folder(
    folder: &Path,
    schema: &str,
    input: &Path,
    as_json: bool,
) -> Result<(), ExitCode> {
    let result = (|| -> std::io::Result<()> {
        let mut existing = folder;
        loop {
            if existing.as_os_str().is_empty() {
                existing = Path::new(".");
            }
            match std::fs::metadata(existing) {
                Ok(_metadata) => {
                    #[cfg(unix)]
                    if _metadata.permissions().readonly() {
                        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
                    }
                    let probe = tempfile::Builder::new()
                        .prefix(".dutchman-write-check-")
                        .tempfile_in(existing)?;
                    probe.close()?;
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    existing = existing.parent().unwrap_or(Path::new("."));
                }
                Err(error) => return Err(error),
            }
        }
    })();
    if let Err(error) = result {
        let message = format!(
            "cannot write to output folder {}: {error}; choose a writable output folder or enable write access to this folder or volume",
            folder.display()
        );
        if as_json {
            print_json(&json::failure(schema, json::input(input), &message));
        } else {
            eprintln!("dutchman: {message}");
        }
        return Err(ExitCode::FAILURE);
    }
    Ok(())
}

/// Writes the full text report to `log` and returns where it went. Without `replace` an
/// existing file is kept and the report goes to the next free numbered name, which is said, so
/// nobody reads an earlier run's file for this one.
fn written_log(log: &Path, text: &str, replace: bool) -> Option<PathBuf> {
    match dutchman::write_file(log, text.as_bytes(), replace) {
        Ok(written) => {
            if written != log {
                eprintln!(
                    "dutchman: {} exists, so the report was written to {} (--replace overwrites)",
                    log.display(),
                    written.display()
                );
            }
            Some(written)
        }
        Err(err) => {
            log_failure(log, &err);
            None
        }
    }
}

fn convert(
    input: &Path,
    output: &Path,
    options: &ConvertOptions,
    replace: bool,
    log: Option<&Path>,
    anon: Option<&anon::Request>,
    printing: Output,
) -> ExitCode {
    let Output {
        json: as_json,
        verbose,
        quiet,
    } = printing;
    let progress = dutchman::progress::StderrProgress::new(quiet, as_json, verbose);
    if !options.no_memory_check {
        let (failed_input, failed_options) = (input.to_owned(), options.clone());
        dutchman::worker::watch_own_memory(move |message| {
            if as_json {
                print_json(&json::memory_failure(
                    json::CONVERT,
                    &failed_input,
                    &failed_options,
                    &message,
                ));
            } else {
                eprintln!("dutchman: {message}");
            }
            share_scratch::exit(2);
        });
    }
    let mut report = dutchman::convert_options_with_progress(
        input,
        output,
        options,
        replace,
        &options.part_search(),
        &|event| progress.report(input, event),
    );
    progress.finish();
    // Clarify the existing filename errors without introducing stream conversion.
    let kind = report.pointer("/error/kind").and_then(Value::as_str);
    let message = if output == Path::new("-") && kind == Some("wrong_output_extension") {
        Some("Writing a design to stdout with '-' is not supported yet. Choose an output file such as design.sc instead.")
    } else if input == Path::new("-") && kind == Some("unknown_format") {
        Some("Reading a design from stdin with '-' is not supported yet. Save it to a file with its original extension and pass that path instead.")
    } else {
        None
    };
    if let (Some(message), Some(field)) = (message, report.pointer_mut("/error/message")) {
        *field = Value::String(message.to_owned());
    }
    // From here on, `log` is the file that holds this report: none when it was not written.
    let written = log.and_then(|log| {
        let text = json::full_log(&report, &batch::line(&report));
        written_log(log, &text, options.replace)
    });
    let log = written.as_deref();
    if let Some(request) = anon {
        let written = anon::write_one(request, &report, input, output, options);
        if let Err(code) = anon_notice(request, written) {
            return code;
        }
    }
    if !as_json {
        if let Some(line) = json::solidcraft_line(&report) {
            println!("{line}");
            if let Some(notice) = json::solidcraft_notice(&report) {
                if report.pointer("/solidcraft/status").and_then(Value::as_str) == Some("too_old") {
                    println!("{notice} {}", json::SOLIDCRAFT_DOWNLOAD);
                } else {
                    println!("{notice}");
                }
            }
        }
    }
    if as_json {
        print_json(&report);
    } else if let Some(message) = report.pointer("/error/message").and_then(Value::as_str) {
        eprintln!("dutchman: {message}");
    } else {
        if let Some(headline) = dutchman::present::linked_components_headline(&report) {
            println!("{headline}");
        }
        // What was written, then what it could not carry across.
        println!("{}", batch::line(&report));
        for line in json::completeness_lines(&report) {
            println!("{line}");
        }
        if let Some(meaning) = json::unverified_history(&report, true) {
            println!("{meaning}");
        }
        // Notes that change nothing the person sees wait for --verbose.
        let developer_count = json::developer_details(&report).len();
        let losses = json::listed_losses(&report, verbose);
        if verbose || losses.len() <= json::LISTED {
            print_losses(&losses, verbose);
        } else {
            for line in json::grouped_lines(&report) {
                eprintln!("dutchman: {line}");
            }
            match log {
                Some(log) => eprintln!("dutchman: every loss, in full: {}", log.display()),
                None => eprintln!(
                    "dutchman: (--verbose prints every loss; --log FILE writes them to FILE)"
                ),
            }
        }
        if !verbose && developer_count > 0 {
            eprintln!("Developer details ({developer_count})");
        }
    }
    if !as_json && !quiet && message.is_none() {
        if let Some(pitch) = json::fixtures_pitch([&report]) {
            println!("{pitch}");
        }
    }
    if let Some(hint) = dutchman::fusion_advice::hint([&report], as_json, quiet) {
        eprintln!("dutchman: {hint}");
    }
    // The report names the missing files of the whole assembly. One part converted alone lacks
    // none of them; a sub-assembly converted with the parts inside it can.
    let alone = options.part.is_some_and(|part| !part.children);
    if alone && report.get("ok") == Some(&Value::Bool(true)) {
        return ExitCode::from(crate::exit_codes::SUCCESS);
    }
    exit(&report)
}

fn inspect(
    input: &Path,
    search: &dutchman::PartSearch,
    as_json: bool,
    verbose: bool,
    quiet: bool,
) -> ExitCode {
    let progress = dutchman::progress::StderrProgress::new(quiet, as_json, verbose);
    let result =
        dutchman::inspect_with_progress(input, search, &|event| progress.report(input, event));
    progress.finish();
    let inspection = match result {
        Ok(inspection) => inspection,
        Err(err) => {
            if as_json {
                print_json(&json::error(json::INSPECT, json::input(input), &err));
            } else {
                match &err {
                    dutchman_core::Error::NotSupportedYet { format } => eprintln!(
                        "dutchman: {}: not supported yet. {err} See `dutchman formats` or docs/formats.md for supported formats.",
                        format.name()
                    ),
                    dutchman_core::Error::UnknownFormat { .. } => eprintln!(
                        "dutchman: {}: this file type is not supported yet. See `dutchman formats` or docs/formats.md for supported formats.",
                        input.display()
                    ),
                    _ => eprintln!("dutchman: {err}"),
                }
            }
            return ExitCode::FAILURE;
        }
    };
    if as_json {
        print_json(&inspection.json(input));
        return ExitCode::SUCCESS;
    }
    let format = Format::from_path(input).map_or("design", Format::name);
    let count =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    match inspection.assembly {
        Some((parts, placements)) => println!(
            "{format}: {} placed, from {}",
            count(placements, "part", "parts"),
            count(parts, "part file", "part files")
        ),
        None => println!(
            "{format}: {}, {}",
            count(inspection.bodies, "body", "bodies"),
            count(inspection.faces, "face", "faces")
        ),
    }
    if let Some(outcome) = inspection.report.outcome() {
        match (&inspection.conversion, &outcome.mode, &outcome.check) {
            (Err(reason), _, _) => println!("would write: nothing; converting it fails: {reason}"),
            (Ok(()), Mode::PartialHistory, _) => {
                println!(
                    "would write: partial editable history, then the rest as one imported body"
                )
            }
            (Ok(()), Mode::History, _) => println!("would write: editable history"),
            (Ok(()), Mode::Import, Check::Flattened(reason) | Check::NotApplicable(reason)) => {
                println!("would write: geometry without history ({reason})");
            }
            (Ok(()), Mode::Import, _) => println!("would write: geometry without history"),
        }
        for feature in &outcome.features {
            let status = match feature.status {
                FeatureStatus::Mapped => "mapped",
                FeatureStatus::NotNeeded => "not needed",
                FeatureStatus::LeftOut => "left out",
                FeatureStatus::Blocked => "blocked",
            };
            let name = feature.name.as_deref().unwrap_or("(unnamed)");
            match &feature.reason {
                Some(reason) => println!("  {status:<10} {} \"{name}\": {reason}", feature.kind),
                None => println!("  {status:<10} {} \"{name}\"", feature.kind),
            }
        }
    }
    if let Some(completeness) = inspection.report.completeness() {
        let lines = json::completeness_lines(&serde_json::json!({
            "completeness": json::completeness_json(completeness),
        }));
        for line in lines {
            println!("would place: {}", line.trim_start_matches("assembly: "));
        }
    }
    let losses = json::losses(&inspection.report);
    print_losses(losses.as_array().map_or(&[][..], Vec::as_slice), verbose);
    ExitCode::SUCCESS
}

/// Runs `dutchman contents`; any other command is a usage error.
#[inline(never)]
fn contents_command(command: &Command, quiet: bool, verbose: bool) -> ExitCode {
    let Command::Contents {
        input,
        project,
        search,
        json,
    } = command
    else {
        return ExitCode::from(2);
    };
    let search = dutchman::PartSearch {
        threads: 0,
        part_positions: dutchman_core::PartPositions::Smart,
        project: project.clone(),
        also: search.clone(),
        copper: Default::default(),
        board_bodies: Default::default(),
        layers: Default::default(),
        board_mask: Default::default(),
        board_variant: None,
        models_dir: None,
    };
    contents(input, &search, *json, quiet, verbose)
}

fn contents(
    input: &Path,
    search: &dutchman::PartSearch,
    as_json: bool,
    quiet: bool,
    verbose: bool,
) -> ExitCode {
    let progress = dutchman::progress::StderrProgress::new(quiet, as_json, verbose);
    let result =
        dutchman::contents_with_progress(input, search, &|event| progress.report(input, event));
    progress.finish();
    let report = match result {
        Ok(report) => report,
        Err(err) => {
            if as_json {
                print_json(&json::error(json::CONTENTS, json::input(input), &err));
            } else {
                eprintln!("dutchman: {err}");
            }
            return ExitCode::FAILURE;
        }
    };
    if as_json {
        print_json(&report);
        return ExitCode::SUCCESS;
    }
    for line in json::contents_lines(&report) {
        println!("{line}");
    }
    let losses = report.get("losses").and_then(Value::as_array);
    print_losses(losses.map_or(&[][..], Vec::as_slice), verbose);
    ExitCode::SUCCESS
}

/// A written design is partial when linked parts are missing, even if `ok` stays true.
fn exit(report: &Value) -> ExitCode {
    if report.get("ok") == Some(&Value::Bool(true)) {
        if json::has_missing_linked_parts(report)
            || report
                .get("results")
                .and_then(Value::as_array)
                .is_some_and(|results| results.iter().any(json::has_missing_linked_parts))
        {
            ExitCode::from(crate::exit_codes::PARTIAL)
        } else {
            ExitCode::from(crate::exit_codes::SUCCESS)
        }
    } else if report
        .pointer("/verification/status")
        .and_then(Value::as_str)
        == Some("partial")
    {
        ExitCode::from(crate::exit_codes::PARTIAL)
    } else if memory_refusal(report)
        || report
            .get("results")
            .and_then(Value::as_array)
            .is_some_and(|results| results.iter().any(memory_refusal))
    {
        ExitCode::from(crate::exit_codes::USAGE)
    } else {
        ExitCode::from(crate::exit_codes::FAILURE)
    }
}

fn memory_refusal(report: &Value) -> bool {
    report
        .pointer("/error/message")
        .and_then(Value::as_str)
        .is_some_and(|message| message.starts_with("this conversion needs about "))
}

/// Puts a folder run's activity log, when it is recorded, next to its `dutchman.log`.
fn activity_next_to(log: Option<&std::path::Path>, out_dir: &std::path::Path) {
    if std::env::var(dutchman_core::activity::FLAG).as_deref() != Ok("1") {
        return;
    }
    let folder = log.map_or(out_dir, |log| {
        log.parent().unwrap_or(std::path::Path::new(""))
    });
    dutchman_core::activity::set_default(folder.join(dutchman_core::activity::FILE_NAME));
}

fn print_json(value: &Value) {
    println!("{value}");
}

/// Losses as the text reports print them, one line each on stderr, then once a note on how
/// to see the ones cut short in full.
fn print_losses(losses: &[Value], verbose: bool) {
    let mut cut = false;
    for (line, shortened) in json::loss_lines(losses, verbose) {
        cut |= shortened;
        eprintln!("dutchman: {line}");
    }
    if cut {
        eprintln!("dutchman: ({})", json::CUT_NOTE);
    }
}

/// The error's own words, with the system's reason when it has one. Never the keys.
/// Estimates, shows the estimate, asks on a terminal when it is above 50 calls and `--yes` was
/// not given, then fetches. An explicit `--max-calls` is both ceiling and consent.
fn onshape_fetch_report(options: &dutchman::onshape::FetchOptions) -> Value {
    use dutchman::onshape as onshape_api;
    use std::io::IsTerminal;
    if options.max_calls.is_some() {
        return onshape_api::run(options);
    }
    let estimate = match onshape_api::estimate(options) {
        Ok(estimate) => estimate,
        Err(error) => return json::onshape_fetch(&Err(error)),
    };
    if !options.json {
        eprintln!(
            "Estimated Onshape API calls: about {} ({} already used to list the document; replies already cached cost none).",
            onshape_api::calls_text(estimate.calls),
            onshape_api::calls_text(estimate.listing_calls)
        );
    }
    let interactive =
        !options.json && std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let allowed = onshape_api::approval(&estimate, options.yes, interactive, |estimate| {
        eprint!("{} [y/N] ", estimate.question());
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).is_ok()
            && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    });
    match allowed {
        Ok(()) => onshape_api::run_after(options, &estimate),
        Err(error) => json::onshape_fetch(&Err(error)),
    }
}

fn onshape_reason(error: &dutchman::onshape::Error) -> String {
    match &error.detail {
        Some(detail) => format!("{} ({detail})", error.message),
        None => error.message.to_owned(),
    }
}

fn onshape_login(host: Option<&str>) -> ExitCode {
    use std::io::{BufRead, Write};
    let mut err = std::io::stderr();
    let _ = writeln!(
        err,
        "Create API keys in Onshape: My account > Developer > API keys, ticking read your profile information and read your documents."
    );
    let _ = write!(err, "Access key: ");
    let _ = err.flush();
    let mut access = String::new();
    if std::io::stdin().lock().read_line(&mut access).is_err() {
        eprintln!("Could not read the access key.");
        return ExitCode::FAILURE;
    }
    let Ok(secret) = rpassword::prompt_password("Secret key (not shown): ") else {
        eprintln!("Could not read the secret key.");
        return ExitCode::FAILURE;
    };
    let store = dutchman::onshape::Store::system();
    match dutchman::onshape::login(
        &store,
        &mut dutchman::onshape::NetworkClient::default(),
        access.trim().to_owned(),
        secret.trim().to_owned(),
        host,
    ) {
        Ok((user, source)) => {
            println!("Connected as {user}. Keys saved in {}.", source.label());
            if store.environment_overrides() {
                println!(
                    "ONSHAPE_ACCESS_KEY and ONSHAPE_SECRET_KEY are set and take precedence over saved keys."
                );
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{} Nothing was saved.", onshape_reason(&error));
            ExitCode::FAILURE
        }
    }
}

fn onshape_logout() -> ExitCode {
    let store = dutchman::onshape::Store::system();
    match store.forget() {
        Ok(()) => {
            println!("Saved Onshape keys removed.");
            if store.environment_overrides() {
                println!(
                    "ONSHAPE_ACCESS_KEY and ONSHAPE_SECRET_KEY are still set in your environment; remove them to disconnect fully."
                );
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", onshape_reason(&error));
            ExitCode::FAILURE
        }
    }
}

fn onshape_status() -> ExitCode {
    use dutchman::onshape::Connection;
    let store = dutchman::onshape::Store::system();
    match dutchman::onshape::status(&store, &mut dutchman::onshape::NetworkClient::default()) {
        Ok(Connection::Connected { user, source, host }) => {
            if host != dutchman::onshape::DEFAULT_HOST {
                println!("Onshape host: {host}");
            }
            println!("Connected as {user} (keys from {}).", source.label());
            ExitCode::SUCCESS
        }
        Ok(Connection::NotConnected) => {
            println!("Not connected. Run `dutchman onshape login`.");
            ExitCode::FAILURE
        }
        Ok(Connection::Unchecked {
            source,
            error,
            host,
        }) => {
            if host != dutchman::onshape::DEFAULT_HOST {
                println!("Onshape host: {host}");
            }
            println!(
                "Keys are saved in {}, but Onshape could not confirm them: {}",
                source.label(),
                onshape_reason(&error)
            );
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{}", onshape_reason(&error));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;

    #[test]
    fn disk_full_during_convert_and_convert_all_design_writes() {
        use dutchman_core::safe_output::with_write_failure;
        let input = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
        let writer = dutchman_solidcraft::SolidCraftWriter::default();
        for batch in [false, true] {
            for existing in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let output = dir.path().join("design.sc");
                if existing {
                    std::fs::write(&output, b"previous design").unwrap();
                }
                let report = with_write_failure(&output, 17, || {
                    if batch {
                        dutchman::batch::convert_job(
                            &dutchman::batch::Job {
                                checked_output: None,
                                project_files: None,
                                fallback: None,
                                input: input.clone(),
                                output: output.clone(),
                                planned_output: None,
                                replace: existing,
                                requested: None,
                                search: dutchman::PartSearch::default(),
                            },
                            &writer,
                        )
                    } else {
                        dutchman::convert(
                            &input,
                            &output,
                            &writer,
                            existing,
                            &dutchman::PartSearch::default(),
                        )
                    }
                });
                let message = report
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap();
                assert!(message.contains("is full; free up space"), "{report}");
                assert!(message.contains(&*output.to_string_lossy()), "{report}");
                assert_eq!(exit(&report), ExitCode::FAILURE);
                if batch {
                    assert_eq!(
                        exit(&serde_json::json!({"ok": false, "results": [report]})),
                        ExitCode::FAILURE
                    );
                }
                if existing {
                    assert_eq!(std::fs::read(&output).unwrap(), b"previous design");
                } else {
                    assert!(!output.exists());
                }
                assert_eq!(
                    std::fs::read_dir(dir.path()).unwrap().count(),
                    usize::from(existing)
                );
            }
        }
    }

    #[test]
    fn disk_full_during_convert_and_convert_all_report_writes() {
        for name in ["convert.log", dutchman::batch::LOG_NAME] {
            for existing in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let output = dir.path().join(name);
                if existing {
                    std::fs::write(&output, b"previous report").unwrap();
                }
                let error = dutchman_core::safe_output::with_write_failure(&output, 7, || {
                    dutchman::write_file(&output, b"a complete conversion report", existing)
                })
                .unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
                assert!(error.to_string().contains("disk is full"));
                assert!(error.to_string().contains(&*output.to_string_lossy()));
                log_failure(&output, &error);
                if existing {
                    assert_eq!(std::fs::read(&output).unwrap(), b"previous report");
                } else {
                    assert!(!output.exists());
                }
                assert_eq!(
                    std::fs::read_dir(dir.path()).unwrap().count(),
                    usize::from(existing)
                );
            }
        }
    }

    #[test]
    fn disk_full_during_convert_log_preserves_conversion_exit_code() {
        let dir = tempfile::tempdir().unwrap();
        let input = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dutchman-core/tests/fixtures/generated_unit_cube.f3d");
        let output = dir.path().join("design.sc");
        let log = dir.path().join("convert.log");
        let options = ConvertOptions {
            no_memory_check: true,
            no_verify: true,
            no_link_record: true,
            ..ConvertOptions::default()
        };
        let baseline = convert(
            &input,
            &dir.path().join("baseline.sc"),
            &options,
            false,
            None,
            None,
            Output {
                json: false,
                verbose: false,
                quiet: true,
            },
        );
        let code = dutchman_core::safe_output::with_write_failure(&log, 7, || {
            convert(
                &input,
                &output,
                &options,
                false,
                Some(&log),
                None,
                Output {
                    json: false,
                    verbose: false,
                    quiet: true,
                },
            )
        });
        assert_eq!(baseline, ExitCode::SUCCESS);
        assert_eq!(code, baseline);
        assert!(output.exists());
        assert!(!log.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn memory_limit_rejects_unrepresentable_gigabytes() {
        for gb in [0.0, -1.0, 1e-12, f64::MAX, f64::INFINITY, f64::NAN] {
            let error = diagnose_settings(None, Some(gb), ConvertOptions::default())
                .err()
                .unwrap();
            assert!(error.contains("--memory-limit"));
        }
        let settings = diagnose_settings(None, Some(0.0000015), ConvertOptions::default()).unwrap();
        assert_eq!(settings.memory_limit, Some(1500));
        // A ceiling above installed RAM does not reserve or allocate that memory.
        let settings = diagnose_settings(None, Some(1e10), ConvertOptions::default()).unwrap();
        assert_eq!(settings.memory_limit, Some(10_000_000_000_000_000_000));
    }

    #[test]
    fn subcommand_help_preserves_option_descriptions() {
        fn normalized(text: &str) -> String {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        }

        fn check(command: &mut clap::Command) {
            for long in [false, true] {
                let help = if long {
                    command.render_long_help()
                } else {
                    command.render_help()
                }
                .to_string();
                let help = normalized(&help);
                for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
                    let description = if long {
                        arg.get_long_help().or_else(|| arg.get_help())
                    } else {
                        arg.get_help()
                    };
                    if let Some(description) = description {
                        let description = normalized(&description.to_string());
                        assert!(
                            help.contains(&description),
                            "{}: description for {} was cut off: {description}\n{help}",
                            command.get_name(),
                            arg.get_id(),
                        );
                    }
                }
            }
            for subcommand in command.get_subcommands_mut() {
                // Pilot prints its own, separately versioned help.
                if subcommand.get_name() != "pilot" {
                    check(subcommand);
                }
            }
        }

        let mut command = Cli::command();
        command.build();
        check(&mut command);
    }

    #[test]
    fn thread_boundaries_parse_on_all_conversion_commands() {
        let huge = usize::MAX.to_string();
        let overflow = format!("{huge}0");
        for command in ["convert", "convert-all", "watch"] {
            let base = match command {
                "convert" => vec!["dutchman", command, "in.f3d", "out.sc"],
                _ => vec!["dutchman", command, "input", "--out-dir", "output"],
            };
            for value in ["0", "1", huge.as_str()] {
                let args = base.iter().copied().chain(["--threads", value]);
                assert!(Cli::try_parse_from(args).is_ok(), "{command}: {value}");
            }
            for value in ["many", "1.5", "-1", overflow.as_str()] {
                let args = base.iter().copied().chain(["--threads", value]);
                assert!(Cli::try_parse_from(args).is_err(), "{command}: {value}");
            }
        }
    }

    #[test]
    fn from_solidcraft_parses_one_design_path() {
        let cli =
            Cli::try_parse_from(["dutchman", "from-solidcraft", "design with spaces.sc"]).unwrap();
        assert!(
            matches!(cli.command, Command::FromSolidcraft { file } if file == Path::new("design with spaces.sc"))
        );
        assert!(Cli::try_parse_from(["dutchman", "from-solidcraft"]).is_err());
        assert!(Cli::try_parse_from(["dutchman", "from-solidcraft", "a.sc", "b.sc"]).is_err());
    }

    #[test]
    fn json_before_the_command_reads_as_the_commands_own_flag() {
        let os = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        for (given, expected) in [
            (
                &["dutchman", "--json", "convert", "in.f3d", "out.sc"][..],
                &["dutchman", "convert", "in.f3d", "out.sc", "--json"][..],
            ),
            (
                &["dutchman", "--quiet", "--json", "inspect", "in.f3d"][..],
                &["dutchman", "--quiet", "inspect", "in.f3d", "--json"][..],
            ),
            (
                &["dutchman", "convert", "in.f3d", "--json"][..],
                &["dutchman", "convert", "in.f3d", "--json"][..],
            ),
            (&["dutchman", "--json"][..], &["dutchman", "--json"][..]),
        ] {
            let mut args = os(given);
            json_after_command(&mut args);
            assert_eq!(args, os(expected), "{given:?}");
        }
        let mut args = os(&["dutchman", "--json", "convert", "in.f3d", "out.sc"]);
        json_after_command(&mut args);
        assert!(Cli::try_parse_from(args).is_ok());
    }

    #[test]
    fn only_the_closed_stdout_panic_is_quieted() {
        assert!(is_closed_stdout(
            "failed printing to stdout: Broken pipe (os error 32)"
        ));
        assert!(!is_closed_stdout(
            "failed printing to stderr: Broken pipe (os error 32)"
        ));
        assert!(!is_closed_stdout("index out of bounds"));
        assert_eq!(
            is_closed_stdout("failed printing to stdout: The pipe has been ended. (os error 109)"),
            cfg!(windows)
        );
        assert_eq!(
            is_closed_stdout("failed printing to stdout: The pipe is being closed. (os error 232)"),
            cfg!(windows)
        );
    }

    #[test]
    fn report_summary_requires_explicit_consent_and_accepts_converted_signature() {
        let args = [
            "dutchman",
            "report",
            "--folder",
            "report",
            "--report-id",
            "f0123456789abcdef",
            "--source-format",
            "f3d",
            "--signature",
            "converted-with-problem",
        ];
        assert!(matches!(
            Cli::try_parse_from(args).unwrap().command,
            Command::Report {
                send_summary: false,
                ..
            }
        ));
        assert!(Cli::try_parse_from(args.into_iter().chain(["--send-summary"])).is_err());
        assert!(matches!(
            Cli::try_parse_from(args.into_iter().chain(["--send-summary", "--yes"]))
                .unwrap()
                .command,
            Command::Report {
                send_summary: true,
                ..
            }
        ));
    }

    #[test]
    fn memory_refusals_exit_two_in_single_and_batch_reports() {
        let refusal = serde_json::json!({"ok": false, "error": {"message": "this conversion needs about 2.0 GB and 1.0 GB are free; try --preset fast (or --no-memory-check to run anyway)"}});
        assert_eq!(exit(&refusal), ExitCode::from(2));
        assert_eq!(
            exit(&serde_json::json!({"ok": false, "results": [refusal]})),
            ExitCode::from(2)
        );
        assert_eq!(exit(&serde_json::json!({"ok": false})), ExitCode::FAILURE);
    }

    #[test]
    fn solidcraft_target_versions_parse_and_reach_workers() {
        for command in ["convert", "convert-all", "watch"] {
            let mut args = vec!["dutchman", command, "in.f3d"];
            if command != "convert" {
                args.extend(["--out-dir", "out"]);
            }
            for version in [
                "0.18.2", "0.25.1", "0.50.0", "0.53.2", "0.54.1", "0.55.0", "0.56.0", "0.57.0",
                "0.58.0", "0.59.0", "0.60.0", "0.61.0", "0.62.0", "0.63.0", "0.64.0", "0.65.0",
                "0.66.0", "0.67.0", "0.68.0", "0.69.0", "0.70.0", "0.71.0", "0.72.0", "0.73.0",
                "0.74.0",
            ] {
                let mut valid = args.clone();
                valid.extend(["--solidcraft-version", version, "--no-verify"]);
                let cli = Cli::try_parse_from(valid).unwrap();
                let options = match cli.command {
                    Command::Convert { options, .. } | Command::ConvertAll { options, .. } => {
                        options
                    }
                    Command::Watch(command) => command.options,
                    _ => panic!("expected conversion command"),
                };
                assert_eq!(options.solidcraft_version.unwrap().to_string(), version);
                let mut worker = vec![
                    std::ffi::OsString::from("dutchman"),
                    "convert".into(),
                    "in.f3d".into(),
                ];
                worker.extend(options.to_args());
                let Command::Convert {
                    options: forwarded, ..
                } = Cli::try_parse_from(worker).unwrap().command
                else {
                    panic!("expected worker")
                };
                assert_eq!(forwarded.solidcraft_version, options.solidcraft_version);
            }
            for version in [
                "0.18.1",
                "0.17.9",
                "0.25",
                "0.25.1.0",
                "v0.25.1",
                "0.25.1-rc1",
                "a.b.c",
                "0.25.-1",
            ] {
                let mut malformed = args.clone();
                malformed.extend(["--solidcraft-version", version]);
                assert!(
                    Cli::try_parse_from(malformed).is_err(),
                    "{command}: {version}"
                );
            }
        }
    }

    #[test]
    fn freecad_output_accepts_short_output_flag_and_positional_output() {
        for args in [
            vec![
                "dutchman",
                "convert",
                "in.f3d",
                "--to",
                "freecad",
                "-o",
                "out.FCMacro",
            ],
            vec![
                "dutchman",
                "convert",
                "in.f3d",
                "out.FCMacro",
                "--to",
                "freecad",
            ],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            let Command::Convert {
                options,
                output,
                output_flag,
                ..
            } = cli.command
            else {
                panic!("expected convert");
            };
            assert_eq!(options.to, dutchman::OutputFormat::Freecad);
            assert_eq!(output.or(output_flag), Some(PathBuf::from("out.FCMacro")));
        }
    }

    #[test]
    fn models_dir_option_reaches_part_search() {
        let cli = Cli::try_parse_from([
            "dutchman",
            "convert",
            "board.kicad_pcb",
            "--models-dir",
            "/tmp/demo/KiCad models",
        ])
        .unwrap();
        let Command::Convert { options, .. } = cli.command else {
            panic!("expected convert");
        };
        assert_eq!(
            options.part_search().models_dir,
            Some(PathBuf::from("/tmp/demo/KiCad models"))
        );
        // Owner decision: a CLI invocation without --board-bodies preserves board models.
        assert_eq!(options.board_bodies, dutchman_core::BoardBodies::File);
    }

    #[test]
    fn output_path_is_optional_and_cannot_be_given_twice() {
        assert!(Cli::try_parse_from(["dutchman", "convert", "in.f3d", "--to", "freecad"]).is_ok());
        assert!(Cli::try_parse_from([
            "dutchman",
            "convert",
            "in.f3d",
            "a.FCMacro",
            "-o",
            "b.FCMacro",
        ])
        .is_err());
        assert!(Cli::try_parse_from([
            "dutchman",
            "convert",
            "in.f3d",
            "-o",
            "a.FCMacro",
            "--to",
            "unknown",
        ])
        .is_err());
    }

    #[test]
    fn freecad_native_and_verified_macro_flags_reach_batch_workers() {
        for (format, extension, verify) in [("fcstd", "FCStd", false), ("freecad", "FCMacro", true)]
        {
            let mut args = vec![
                "dutchman",
                "convert",
                "in.f3d",
                "-o",
                "out",
                "--to",
                format,
                "--freecad-timeout",
                "17",
            ];
            if verify {
                args.push("--verify");
            }
            let cli = Cli::try_parse_from(args).unwrap();
            let Command::Convert { options, .. } = cli.command else {
                panic!("expected convert");
            };
            assert_eq!(options.output_extension(), extension);
            assert_eq!(options.verify, verify);
            assert_eq!(options.freecad_timeout, 17);
            let mut worker_args = vec![
                std::ffi::OsString::from("dutchman"),
                "convert".into(),
                "in.f3d".into(),
                "out".into(),
            ];
            worker_args.extend(options.to_args());
            let worker = Cli::try_parse_from(worker_args).unwrap();
            let Command::Convert {
                options: forwarded, ..
            } = worker.command
            else {
                panic!("expected convert");
            };
            assert_eq!(forwarded.to, options.to);
            assert_eq!(forwarded.verify, options.verify);
            assert_eq!(forwarded.freecad_timeout, options.freecad_timeout);
        }
    }
}

#[cfg(test)]
mod layer_parsing_tests {
    use super::*;
    #[test]
    fn repeated_board_layers() {
        let cli = Cli::try_parse_from([
            "dutchman",
            "convert",
            "board.PcbDoc",
            "out.sc",
            "--layer",
            "Mechanical 10=silkscreen-top",
            "--layer",
            "purpose:CourtyardTop=none",
        ])
        .unwrap();
        let Command::Convert { options, .. } = cli.command else {
            panic!("convert expected")
        };
        assert_eq!(options.layers.len(), 2);
    }
}

/// Render the module report without changing its script-facing fields.
fn layers_output(value: &serde_json::Value, json: bool) -> Result<String, serde_json::Error> {
    use dutchman_core::module::layer_kind_label;
    use std::fmt::Write;

    if json {
        return serde_json::to_string_pretty(value).map(|text| format!("{text}\n"));
    }
    let layers = value.get("layers").and_then(serde_json::Value::as_array);
    let layers = layers.map(Vec::as_slice).unwrap_or_default();
    let gerber = layers.iter().any(|row| row.get("role_source").is_some());
    let mut rows = vec![[
        "Layer".to_owned(),
        if gerber { "Role from" } else { "Type" }.to_owned(),
        "Default drawing".to_owned(),
        "Side".to_owned(),
        "Holds".to_owned(),
    ]];
    for layer in layers {
        let field = |name| layer.get(name).and_then(serde_json::Value::as_str);
        // A Gerber artwork file shows where its role came from; a drill file has no role
        // source and shows its kind.
        let kind = if gerber && !dutchman_core::module::layer_is_drill(layer) {
            field("role_source").unwrap_or("—").to_owned()
        } else {
            dutchman_core::module::layer_row_kind_label(layer)
        };
        rows.push([
            field("name").unwrap_or("—").to_owned(),
            kind,
            dutchman_core::module::layer_drawing_label(layer),
            layer_kind_label(field("side")),
            dutchman_core::module::layer_counts_label(layer).unwrap_or_else(|| "—".to_owned()),
        ]);
    }
    let widths: [usize; 5] = std::array::from_fn(|column| {
        rows.iter()
            .filter_map(|row| row.get(column))
            .map(|cell| cell.chars().count())
            .max()
            .unwrap_or(0)
    });
    let mut output = String::new();
    for row in rows {
        for (column, cell) in row.iter().enumerate() {
            output.push_str(cell);
            if column < 4 {
                let width = widths.get(column).copied().unwrap_or_default();
                output.extend(std::iter::repeat_n(
                    ' ',
                    width.saturating_sub(cell.chars().count()).saturating_add(2),
                ));
            }
        }
        output.push('\n');
    }
    // The example maps a layer left out, with a role that layer can take: an artwork layer is
    // drawn as top silkscreen, a drill file's holes are plated. A typed mechanical layer (a
    // courtyard, a 3D body) is the likeliest to be wanted, so it comes first.
    let left_out = |row: &&serde_json::Value| {
        matches!(
            row.get("drawn_as").and_then(serde_json::Value::as_str),
            Some("left-out" | "none")
        )
    };
    let typed = |row: &&serde_json::Value| {
        row.get("kind")
            .and_then(serde_json::Value::as_str)
            .is_some()
    };
    let example = layers
        .iter()
        .filter(left_out)
        .filter(|row| !dutchman_core::module::layer_is_drill(row))
        .find(|row| typed(row))
        .or_else(|| {
            layers
                .iter()
                .filter(left_out)
                .find(|row| !dutchman_core::module::layer_is_drill(row))
        })
        .map(|row| (row, "silkscreen-top"))
        .or_else(|| {
            layers
                .iter()
                .find(|row| left_out(row))
                .map(|row| (row, "plated-holes"))
        });
    let name = example
        .and_then(|(row, _)| row.get("name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("LAYER");
    let role = example.map_or("silkscreen-top", |(_, role)| role);
    // Quote the example for a shell, including source names containing quotes or dollars.
    let mapping = format!("{name}={role}")
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$")
        .replace('`', "\\`");
    let _ = writeln!(
        output,
        "Map one with: dutchman convert <board> <out> --layer \"{mapping}\""
    );
    Ok(output)
}

#[cfg(test)]
mod layers_output_tests {
    use super::*;

    #[test]
    fn layers_table_mechanical_types() {
        let value = serde_json::from_str(include_str!(
            "../tests/fixtures/mech-layer-kinds.layers.json"
        ))
        .unwrap();
        assert_eq!(
            layers_output(&value, false).unwrap(),
            include_str!("../tests/fixtures/mech-layer-kinds.layers.txt")
        );
    }

    #[test]
    fn layers_table_counts_vias() {
        // The electronics module's listing of our CC0 Altium board vias-blind-buried: a through
        // via and four blind or buried vias, each counted on the copper layers of its span.
        let value = serde_json::from_str(include_str!(
            "../tests/fixtures/vias-blind-buried.layers.json"
        ))
        .unwrap();
        let output = layers_output(&value, false).unwrap();
        for (layer, holds) in [
            ("Top Layer ", "3 vias"),
            ("Layer 1 ", "1 line, 4 vias"),
            ("Layer 2 ", "1 line, 4 vias"),
            ("Bottom Layer ", "2 vias"),
            ("Multi-Layer ", "5 vias"),
        ] {
            let row = output
                .lines()
                .find(|l| l.starts_with(layer))
                .unwrap_or_else(|| panic!("{layer}"));
            assert!(row.trim_end().ends_with(holds), "{row}");
        }
    }

    #[test]
    fn layers_table_gerber_role_sources() {
        let value = serde_json::json!({"layers": [
            {"name":"top.gbr", "counts":{"lines":12,"arcs":3,"areas":1}, "kind":null, "role_source":"attribute", "drawn_as":"copper-1", "side":"top"},
            {"name":"mask.gbr", "kind":null, "role_source":"job file", "drawn_as":"mask-top", "side":"top"},
            {"name":"bottom.gbr", "kind":null, "role_source":"file name", "drawn_as":"silkscreen-bottom", "side":"bottom"},
            {"name":"board.drl", "counts":{"pads":2}, "kind":"drill", "role_source":null, "drawn_as":"left-out", "side":null}
        ]});
        let output = layers_output(&value, false).unwrap();
        // The only layer left out is the drill file, so the example plates its holes.
        assert_eq!(
            output,
            "Layer       Role from   Default drawing    Side    Holds\ntop.gbr     attribute   Copper (1)         Top     12 lines, 3 arcs, 1 area\nmask.gbr    job file    Solder mask top    Top     —\nbottom.gbr  file name   Silkscreen bottom  Bottom  —\nboard.drl   Drill file  Left out           —       2 holes\nMap one with: dutchman convert <board> <out> --layer \"board.drl=plated-holes\"\n"
        );
    }

    #[test]
    fn layers_json_passthrough() {
        let value: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/mech-layer-kinds.layers.json"
        ))
        .unwrap();
        let output = layers_output(&value, true).unwrap();
        assert_eq!(
            output,
            format!("{}\n", serde_json::to_string_pretty(&value).unwrap())
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&output).unwrap(),
            value
        );
        let cli = Cli::try_parse_from([
            "dutchman",
            "layers",
            "board.PcbDoc",
            "--json",
            "--board",
            "Main",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Layers {
                json: true,
                board: Some(_),
                ..
            }
        ));
        let cli = Cli::try_parse_from(["dutchman", "layers", "board.PcbDoc"]).unwrap();
        assert!(matches!(cli.command, Command::Layers { json: false, .. }));
    }
}

#[cfg(test)]
mod target_alias_tests {
    #[test]
    fn release_shortcut_preserves_cli_paths() {
        for (value, option) in [
            ("0.52", "--solidcraft-version"),
            ("0.60.1", "--solidcraft-version"),
            ("/bin/solidcraft-cli", "--solidcraft"),
        ] {
            let mut args = vec!["dutchman".into(), "--solidcraft".into(), value.into()];
            super::solidcraft_version_alias(&mut args);
            assert_eq!(args.get(1).unwrap(), option);
            if value == "0.52" {
                assert_eq!(args.get(2).unwrap(), "0.52.0");
            }
        }
    }
}

#[cfg(test)]
mod integration_exit_contract {
    #[test]
    fn pathless_parts_and_missing_files_return_three_while_complete_returns_zero() {
        use dutchman_core::{Completeness, LeftOutGroup, Report, Stage};
        use serde_json::{json, Value};

        for (without_file, missing_file, copies) in [
            (false, false, 1),
            (false, true, 1),
            (true, false, 1),
            (true, true, 1),
            (true, false, 3),
        ] {
            let mut counts = Completeness {
                placed: 1,
                ..Default::default()
            };
            if without_file {
                counts.left_out.push(LeftOutGroup {
                    file: None,
                    part_without_file: Some("Inside".into()),
                    // Classification comes from the field, not these words.
                    reason: "Synthetic omission".into(),
                    stage: Stage::Input,
                    count: copies,
                });
            }
            if missing_file {
                counts.left_out.push(LeftOutGroup {
                    file: Some("Missing.sldprt".into()),
                    part_without_file: None,
                    reason: "Synthetic omission".into(),
                    stage: Stage::Input,
                    count: 1,
                });
            }
            let mut report = Report::default();
            report.set_completeness(counts);
            let mut value = Value::Object(crate::json::success(
                crate::json::CONVERT,
                json!({}),
                &report,
            ));
            crate::json::ensure_reason(&mut value);
            assert_eq!(value["ok"], !without_file);
            assert_eq!(
                super::exit(&value),
                std::process::ExitCode::from(if without_file || missing_file { 3 } else { 0 })
            );
            if without_file {
                assert_eq!(value["verification"]["status"], "partial");
                assert_eq!(value["reason"]["code"], "parts_without_files");
                assert_eq!(
                    value["parts_without_files"]["parts"],
                    json!([{"name":"Inside", "placements":copies}])
                );
                let message = crate::json::incomplete_message(&value).unwrap();
                assert_eq!(Some(message.clone()), report.incomplete_message());
                assert!(message.contains("Inside"));
                assert_eq!(message.contains("Missing.sldprt"), missing_file);
                assert!(crate::present::incomplete(&value));
            } else if missing_file {
                assert!(value.get("parts_without_files").is_none());
                assert!(value.get("reason").is_none());
                assert!(value.get("verification").is_none());
                assert_eq!(
                    crate::json::missing_parts_message(&value).as_deref(),
                    Some("The assembly is missing 1 part: Missing.sldprt.")
                );
            } else {
                assert!(crate::json::missing_parts_message(&value).is_none());
            }
        }
    }

    #[test]
    fn missing_linked_parts_return_three_without_changing_json() {
        use dutchman_core::{Check, Completeness, Mode, Outcome, Report, Severity};
        use serde_json::{json, Value};

        for inserted in [false, true] {
            for (assembly, unplaced) in [(false, false), (true, false), (true, true)] {
                let mut report = Report::default();
                if assembly {
                    report.set_completeness(Completeness {
                        placed: 2,
                        unplaced: if unplaced {
                            [("Synthetic panel".into(), 1)].into()
                        } else {
                            Default::default()
                        },
                        ..Default::default()
                    });
                }
                let names = ["Synthetic peg".into(), String::new()];
                if inserted {
                    report.record_missing_inserted_designs(&names);
                } else {
                    report.record_missing_links(&names);
                }
                report.set_outcome(Outcome {
                    mode: Mode::Import,
                    check: Check::Verified,
                    features: vec![],
                });
                let mut value = Value::Object(crate::json::success(
                    crate::json::CONVERT,
                    json!({"path": "synthetic.f3d"}),
                    &report,
                ));
                crate::json::ensure_reason(&mut value);
                assert_eq!(value["ok"], !unplaced);
                assert_eq!(value["missing_linked_components"]["count"], 2);
                assert_eq!(value.get("completeness").is_some(), assembly);
                assert_eq!(
                    value["verification"]["status"],
                    if unplaced { "partial" } else { "unverified" }
                );
                let message = crate::json::missing_links_message(&value).unwrap();
                assert!(report
                    .losses()
                    .iter()
                    .any(|loss| { loss.severity == Severity::Dropped && loss.detail == message }));
                assert!(crate::batch::line(&value).starts_with("incomplete"));
                assert_eq!(super::exit(&value), std::process::ExitCode::from(3));
                let mut batch = json!({"ok": !unplaced, "results": [value]});
                assert_eq!(
                    super::exit(&batch),
                    std::process::ExitCode::from(if unplaced { 1 } else { 3 })
                );
                // A failed file still takes priority over missing links in another result.
                batch["ok"] = json!(false);
                assert_eq!(super::exit(&batch), std::process::ExitCode::FAILURE);
            }
        }
    }

    #[test]
    fn empty_placements_and_zero_missing_links_keep_exit_zero() {
        use dutchman_core::{Completeness, Report};
        use serde_json::{json, Value};

        let mut report = Report::default();
        report.record_missing_links(&[]);
        report.set_completeness(Completeness {
            placed: 2,
            placed_empty: 1,
            ..Default::default()
        });
        let mut value = Value::Object(crate::json::success(
            crate::json::CONVERT,
            json!({}),
            &report,
        ));
        assert_eq!(value["ok"], true);
        assert!(value.get("missing_linked_components").is_none());
        assert_eq!(super::exit(&value), std::process::ExitCode::SUCCESS);
        value["missing_linked_components"] = json!({"count": 0, "message": "No parts missing."});
        assert_eq!(super::exit(&value), std::process::ExitCode::SUCCESS);
    }

    #[test]
    fn partial_output_has_a_distinct_exit() {
        assert_eq!(
            super::exit(&serde_json::json!({"ok": false, "verification": {"status": "partial"}})),
            std::process::ExitCode::from(3)
        );
        assert_eq!(
            super::exit(&serde_json::json!({"ok": true, "losses": [{"level": "Degraded"}]})),
            std::process::ExitCode::SUCCESS
        );
        assert_eq!(
            super::exit(&serde_json::json!({"ok": false})),
            std::process::ExitCode::FAILURE
        );
    }
    #[test]
    fn version_discovery_has_build_and_capabilities() {
        let value = crate::json::version();
        assert!(value["version"].is_string());
        assert!(value["commit"].is_string());
        assert!(value["report_schemas"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("dutchman.convert/1")));
        assert!(value["formats"].is_array());
    }
}
#[cfg(test)]
mod command_line_docs_tests {
    use super::*;
    use std::collections::BTreeSet;

    fn flags(text: &str) -> BTreeSet<String> {
        text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .filter(|word| {
                word.strip_prefix("--")
                    .or_else(|| word.strip_prefix('-'))
                    .is_some_and(|name| name.starts_with(|c: char| c.is_ascii_alphabetic()))
            })
            .map(str::to_owned)
            .collect()
    }

    fn inventory(
        command: &clap::Command,
        path: &str,
        commands: &mut BTreeSet<String>,
        options: &mut BTreeSet<String>,
    ) {
        for arg in command.get_arguments() {
            if let Some(names) = arg.get_long_and_visible_aliases() {
                options.extend(names.into_iter().map(|name| format!("--{name}")));
            }
            if let Some(names) = arg.get_aliases() {
                options.extend(names.into_iter().map(|name| format!("--{name}")));
            }
            if let Some(names) = arg.get_short_and_visible_aliases() {
                options.extend(names.into_iter().map(|name| format!("-{name}")));
            }
        }
        for child in command.get_subcommands() {
            let name = format!("{path} {}", child.get_name());
            // clap adds a `help` subcommand under any command that has subcommands on this
            // platform; only the top-level one is documented.
            if child.get_name() == "help" && path != "dutchman" {
                continue;
            }
            commands.insert(name.clone());
            // Pilot's arguments belong to its separately versioned CLI, not cli.rs.
            // clap's generated help command mirrors the tree; do not walk it twice.
            if !matches!(child.get_name(), "pilot" | "help") {
                inventory(child, &name, commands, options);
            }
        }
    }

    #[test]
    fn command_line_docs_cover_commands_and_flags() {
        let docs = include_str!("../../../docs/command-line.md");
        let mut cli = Cli::command();
        cli.build();
        let mut commands = BTreeSet::new();
        let mut options = BTreeSet::new();
        inventory(&cli, "dutchman", &mut commands, &mut options);
        let documented_commands: BTreeSet<String> = docs
            .lines()
            .filter_map(|line| line.strip_prefix("| `dutchman "))
            .filter_map(|line| line.split_once('`'))
            .map(|(name, _)| format!("dutchman {name}"))
            // The dispatch command remains documented in builds without Pilot.
            .filter(|name| cfg!(feature = "pilot") || name != "dutchman pilot")
            .collect();
        assert_eq!(
            commands, documented_commands,
            "Update the command inventory in docs/command-line.md"
        );
        // Shell script options and installed external tools have their own references.
        let cli_docs = docs
            .replace("scripts/solidcraft-window.sh --print", "window script")
            .replace("--releases saved-releases.json", "saved release input")
            .replace("dutchman print FILE --printer ID", "external print command")
            // Other programs' options quoted in prose.
            .replace("`cp -p`", "copy command")
            .replace("`rsync -t`", "sync command");
        let documented_options = flags(&cli_docs);
        let missing: Vec<_> = options.difference(&documented_options).collect();
        let stale: Vec<_> = documented_options.difference(&options).collect();
        assert!(
            missing.is_empty() && stale.is_empty(),
            "Update docs/command-line.md: missing flags {missing:?}; unknown flags {stale:?}. CLI commands: {commands:?}; flags: {options:?}"
        );
    }

    #[test]
    fn flag_tokens_preserve_boundaries_and_short_options() {
        assert_eq!(
            flags("`--out-dir` --out --removed=FILE [-o FILE] -V -- -1"),
            BTreeSet::from_iter(["--out-dir", "--out", "--removed", "-o", "-V"].map(str::to_owned))
        );
    }
}

#[cfg(test)]
mod activity_option_tests {
    use super::*;

    #[test]
    fn an_existing_log_is_kept_and_the_new_report_is_named() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("losses.log");
        assert_eq!(written_log(&log, "first", false), Some(log.clone()));
        let second = written_log(&log, "second", false).unwrap();
        assert_ne!(second, log);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "first");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "second");
        assert_eq!(written_log(&log, "third", true), Some(log.clone()));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "third");
    }

    #[test]
    fn activity_log_selects_a_file() {
        let cli = Cli::try_parse_from([
            "dutchman",
            "convert",
            "synthetic.step",
            "--activity-log",
            "run-activity.log",
        ])
        .unwrap();
        assert_eq!(cli.activity_log, Some(PathBuf::from("run-activity.log")));
    }
}

#[cfg(test)]
mod partial_body_exit_tests {
    #[test]
    fn omitted_bodies_return_exit_code_three() {
        for code in ["body.check-failed", "body.voids-not-closed"] {
            let mut report = dutchman_core::Report::default();
            report.push_coded(
                dutchman_core::Severity::Dropped,
                "body Synthetic in part Synthetic",
                code,
                "left out; not supported yet",
            );
            report.set_outcome(dutchman_core::Outcome {
                mode: dutchman_core::Mode::Import,
                check: dutchman_core::Check::Verified,
                features: vec![],
            });
            assert!(matches!(
                report.outcome().map(|outcome| &outcome.check),
                Some(dutchman_core::Check::Partial(_))
            ));
            assert_partial(&report, "1 solid is left out; the report names it.");
        }
    }

    /// The report a person gets: not `ok`, partial, with a reason, and exit code 3.
    fn assert_partial(report: &dutchman_core::Report, message: &str) {
        let fields = crate::json::success("dutchman.convert/1", serde_json::json!({}), report);
        let mut json = serde_json::Value::Object(fields);
        crate::json::ensure_reason(&mut json);
        assert_eq!(json["ok"], false);
        assert_eq!(json["verification"]["status"], "partial");
        assert_eq!(json["verification"]["reason"], message);
        assert_eq!(json["missing_geometry"]["message"], message);
        assert_eq!(json["reason"]["code"], "missing_geometry");
        assert!(json.get("error").is_none());
        assert!(crate::present::incomplete(&json));
        assert_eq!(super::exit(&json), std::process::ExitCode::from(3));
    }

    #[test]
    fn missing_faces_return_exit_code_three_and_a_complete_result_zero() {
        let part = dutchman_core::MissingGeometry {
            name: "Cover".to_owned(),
            faces: 27,
            solids: 1,
            bodies: 1,
            ..dutchman_core::MissingGeometry::default()
        };
        let mut report = dutchman_core::Report::default();
        report.record_missing_geometry(dutchman_core::MissingGeometry {
            faces_missing: 5,
            open_solids: 1,
            ..part.clone()
        });
        report.set_outcome(dutchman_core::Outcome {
            mode: dutchman_core::Mode::Import,
            check: dutchman_core::Check::Verified,
            features: vec![],
        });
        assert_partial(
            &report,
            "5 of 27 faces are missing from \"Cover\"; it opens as an open surface, not a solid.",
        );
        // SolidCraft opens it whole after all.
        report.record_missing_geometry(part);
        let fields = crate::json::success("dutchman.convert/1", serde_json::json!({}), &report);
        let json = serde_json::Value::Object(fields);
        assert_eq!(json["ok"], true);
        assert_eq!(json["verification"]["status"], "verified");
        assert!(json.get("missing_geometry").is_none());
        assert_eq!(super::exit(&json), std::process::ExitCode::from(0));
    }
}

#[cfg(test)]
mod numeric_range_tests {
    use super::*;

    #[test]
    fn onshape_resource_limits_accept_large_values_and_their_boundaries() {
        for (option, accepted, rejected) in [
            ("--min-interval", ["0", "601", "31536000"], "31536001"),
            ("--max-calls", ["0", "1000001", "4294967295"], "4294967296"),
        ] {
            for value in accepted {
                let cli = Cli::try_parse_from([
                    "dutchman",
                    "onshape",
                    "fetch",
                    "synthetic",
                    option,
                    value,
                ])
                .unwrap();
                if let Command::Onshape {
                    command: OnshapeCommand::Fetch(options),
                } = cli.command
                {
                    // Prove the fetch-time validator accepts the CLI's full range too.
                    assert!(crate::onshape::parse_min_interval(options.min_interval).is_ok());
                } else {
                    panic!("expected Onshape fetch options");
                }
            }
            let error = Cli::try_parse_from([
                "dutchman",
                "onshape",
                "fetch",
                "synthetic",
                option,
                rejected,
            ])
            .err()
            .unwrap()
            .to_string();
            assert!(error.contains(option), "{error}");
            assert!(error.contains("range"), "{error}");
        }
    }

    #[test]
    fn numeric_cli_options_enforce_ranges_and_accept_defaults() {
        // Parses one value through the option's own declaration, as the command line does.
        fn parse(arg: &clap::Arg, long: &str, value: &str) -> Result<(), String> {
            clap::Command::new("check")
                .arg(arg.clone())
                .try_get_matches_from(["check".to_owned(), format!("--{long}={value}")])
                .map(|_| ())
                .map_err(|error| error.to_string())
        }

        fn check(command: clap::Command, mut path: Vec<String>) {
            path.push(command.get_name().to_owned());
            for arg in command.get_arguments() {
                let Some(long) = arg.get_long() else { continue };
                if !matches!(
                    long,
                    "jobs"
                        | "threads"
                        | "memory-mb"
                        | "max-memory"
                        | "memory-limit"
                        | "timeout"
                        | "freecad-timeout"
                        | "verify-timeout"
                        | "interval"
                        | "settle"
                        | "max-calls"
                        | "min-interval"
                        | "max-upload"
                        | "max-data"
                        | "min-free"
                        | "max-unzipped"
                        | "keep"
                        | "uploads"
                        | "runs"
                        | "time-limit"
                        | "step-time-limit"
                        | "compare-time-limit"
                ) {
                    continue;
                }
                // A zero preflight time limit stops the scan at its first check.
                let zero_allowed = matches!(
                    long,
                    "threads" | "max-memory" | "settle" | "min-interval" | "max-calls"
                ) || (long == "time-limit"
                    && path.last().map(String::as_str) == Some("preflight"));
                let mut values = vec!["-1", "NaN", "9999999999999999999999999999999999999999"];
                if !zero_allowed {
                    values.push("0");
                }
                for value in values {
                    let error = parse(arg, long, value).unwrap_err();
                    assert!(error.contains(long), "{path:?} {long}: {error}");
                    assert!(error.contains("range"), "{path:?} {long}: {error}");
                }
                for default in arg.get_default_values() {
                    let default = default.to_str().unwrap();
                    assert!(parse(arg, long, default).is_ok(), "{long}");
                }
                if zero_allowed {
                    assert!(parse(arg, long, "0").is_ok(), "{long}");
                }
            }
            for subcommand in command.get_subcommands() {
                check(subcommand.clone(), path.clone());
            }
        }
        let mut command = Cli::command();
        command.build();
        check(command, Vec::new());
    }
}

#[cfg(test)]
mod help_contract_tests {
    use clap::CommandFactory;

    // Uppercase openings are the majority style in this CLI. Pin that style so
    // adding lowercase siblings cannot silently change the convention.
    fn check_text(path: &str, text: Option<&clap::builder::StyledStr>, errors: &mut Vec<String>) {
        let text = text.map(ToString::to_string).unwrap_or_default();
        let text = text.trim();
        if text.is_empty() {
            errors.push(format!("{path}: missing help"));
            return;
        }
        if !text.ends_with('.') {
            errors.push(format!("{path}: help must end with a period: {text:?}"));
        }
        if text.chars().next().is_some_and(char::is_lowercase) {
            errors.push(format!("{path}: help must start uppercase: {text:?}"));
        }
    }

    fn walk(command: &clap::Command, path: &str, errors: &mut Vec<String>) {
        check_text(path, command.get_about(), errors);
        if let Some(long) = command.get_long_about() {
            check_text(&format!("{path} (long)"), Some(long), errors);
        }
        // Pilot owns its argument tree in a separate, pinned repository. Audit
        // our Pilot entry above; its internal help is maintained upstream.
        if path == "dutchman pilot" {
            return;
        }
        for arg in command.get_arguments() {
            let path = format!("{path} {}", arg.get_id());
            check_text(&path, arg.get_help(), errors);
            if let Some(long) = arg.get_long_help() {
                check_text(&format!("{path} (long)"), Some(long), errors);
            }
        }
        for child in command.get_subcommands() {
            walk(child, &format!("{path} {}", child.get_name()), errors);
        }
    }

    #[test]
    fn cli_help_is_complete_and_consistent() {
        // Inspect declarations before build() adds clap-owned help/version text.
        // Flattened arguments and feature-enabled subcommands are included.
        let command = super::Cli::command();
        let mut errors = Vec::new();
        walk(&command, command.get_name(), &mut errors);
        assert!(errors.is_empty(), "CLI help errors:\n{}", errors.join("\n"));
    }

    #[test]
    fn help_audit_rejects_missing_and_inconsistent_nested_help() {
        use clap::Command as Spec;

        let command = Spec::new("example")
            .about("Example.")
            .subcommand(Spec::new("missing"))
            .subcommand(
                Spec::new("nested")
                    .about("Nested.")
                    .arg(clap::Arg::new("missing"))
                    .arg(clap::Arg::new("lowercase").help("lowercase."))
                    .arg(clap::Arg::new("period").help("No period")),
            );
        let mut errors = Vec::new();
        walk(&command, command.get_name(), &mut errors);
        assert_eq!(errors.len(), 4, "{errors:#?}");
        assert!(errors
            .iter()
            .any(|error| error.contains("example missing:")));
        assert!(errors
            .iter()
            .any(|error| error.contains("example nested missing:")));
        assert!(errors.iter().any(|error| error.contains("start uppercase")));
        assert!(errors
            .iter()
            .any(|error| error.contains("end with a period")));
    }
}
