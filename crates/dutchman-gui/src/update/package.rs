//! Package identity, version metadata, and bounded background package-manager jobs.
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

use super::{version, MAX_BYTES};
use crate::i18n::{self, Locale, Text};
use crate::updates::say;

mod appimage;
mod msi;
mod scoop;
mod windows;

/// The message shown when GitHub cannot be reached during a download.
pub(super) fn unreachable_message() -> &'static str {
    windows::UNREACHABLE
}

/// Button cards show the failure alone; logs and standalone errors keep recovery advice.
/// Match only known trailing advice, so periods in OS reasons and paths are preserved.
pub(crate) fn failure_headline(error: &str) -> &str {
    for (full, headline) in [
        (
            Text::UpdatePackageMetadataTooLarge,
            Text::UpdatePackageMetadataTooLargeHeadline,
        ),
        (
            Text::UpdatePackageMetadataUnread,
            Text::UpdatePackageMetadataUnreadHeadline,
        ),
        (
            Text::UpdatePackageScoopNotFound,
            Text::UpdatePackageScoopNotFoundHeadline,
        ),
        (
            Text::UpdatePackageHomebrewNotFound,
            Text::UpdatePackageHomebrewNotFoundHeadline,
        ),
        (
            Text::UpdatePackageOutputUnread,
            Text::UpdatePackageOutputUnreadHeadline,
        ),
        (
            Text::UpdatePackageOutputUncaptured,
            Text::UpdatePackageOutputUncapturedHeadline,
        ),
        (
            Text::UpdatePackageStartFailed,
            Text::UpdatePackageStartFailedHeadline,
        ),
        (
            Text::UpdatePackageStdoutUncaptured,
            Text::UpdatePackageStdoutUncapturedHeadline,
        ),
        (
            Text::UpdatePackageStderrUncaptured,
            Text::UpdatePackageStderrUncapturedHeadline,
        ),
        (
            Text::UpdatePackageTimedOut,
            Text::UpdatePackageTimedOutHeadline,
        ),
        (
            Text::UpdatePackageOutputWorkerStopped,
            Text::UpdatePackageOutputWorkerStoppedHeadline,
        ),
        (Text::UpdatePackageExited, Text::UpdatePackageExitedHeadline),
        (
            Text::UpdatePackageWaitFailed,
            Text::UpdatePackageWaitFailedHeadline,
        ),
        (
            Text::UpdatePackageWorkerStopped,
            Text::UpdatePackageWorkerStoppedHeadline,
        ),
        (
            Text::UpdatePackageWorkerStartFailed,
            Text::UpdatePackageWorkerStartFailedHeadline,
        ),
        (
            Text::UpdatePackageDownloadWorkerStopped,
            Text::UpdatePackageDownloadWorkerStoppedHeadline,
        ),
        (
            Text::UpdatePackageDownloadWorkerStartFailed,
            Text::UpdatePackageDownloadWorkerStartFailedHeadline,
        ),
        (
            Text::UpdatePackageInstallerWorkerStopped,
            Text::UpdatePackageInstallerWorkerStoppedHeadline,
        ),
        (
            Text::UpdatePackageHelperStartFailed,
            Text::UpdatePackageHelperStartFailedHeadline,
        ),
        (
            Text::UpdatePackageRestartWorkerStartFailed,
            Text::UpdatePackageRestartWorkerStartFailedHeadline,
        ),
    ] {
        let full = i18n::text(Locale::default(), full);
        let headline = i18n::text(Locale::default(), headline);
        if let Some(advice) = full.strip_prefix(headline) {
            if let Some(message) = error.strip_suffix(advice) {
                return message;
            }
        }
    }
    for advice in [
        " Retry, or download the installer from dutchmancad.xyz.",
        " Copy the command to retry in PowerShell.",
        " Copy the command to retry.",
        " Close other Dutchman copies and restart before updating this portable folder.",
        " Use the manual download link to get the new version.",
    ] {
        if let Some(message) = error.strip_suffix(advice) {
            return message;
        }
    }
    error
}

/// Marks a job as only downloading until finished or dropped (also on a panic), so Dutchman
/// may close without losing anything.
struct Downloading(Arc<AtomicBool>);
impl Downloading {
    fn start(flag: &Arc<AtomicBool>) -> Self {
        flag.store(true, Ordering::SeqCst);
        Self(flag.clone())
    }
    fn finish(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}
impl Drop for Downloading {
    fn drop(&mut self) {
        self.finish();
    }
}

type Fetch<'a> = dyn Fn(&str, u64, &mut dyn std::io::Write) -> Result<(), String> + 'a;

/// Wraps a fetch so the download phase ends once the package itself has been fetched: what
/// follows (SHA-256 check, replacing files) must not be interrupted by closing.
fn ending_download<'a>(
    guard: &'a Downloading,
    inner: &'a Fetch<'a>,
) -> impl Fn(&str, u64, &mut dyn std::io::Write) -> Result<(), String> + 'a {
    move |url, limit, out| {
        let result = inner(url, limit, out);
        if !url.ends_with(".sha256") {
            guard.finish();
        }
        result
    }
}

pub(super) fn windows_startup(install: &Install) -> Option<scoop::Failure> {
    if matches!(install, Install::Msi(_)) {
        msi::startup()
    } else {
        scoop::startup(install)
    }
}

const TIMEOUT: Duration = Duration::from_secs(15 * 60);
const TAIL_LINES: usize = 12;
const LINE_BYTES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    Direct,
    #[cfg_attr(not(windows), allow(dead_code))] // Constructed by Windows install detection.
    Msi(PathBuf),
    #[cfg_attr(not(windows), allow(dead_code))]
    Zip(PathBuf),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // Constructed on Linux from APPIMAGE.
    AppImage(PathBuf),
    Cask(PathBuf),
    Formula(PathBuf),
    Scoop(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Download,
    Homebrew,
    Zip,
    AppImage,
    Scoop,
    Msi,
}

impl Install {
    pub fn detect(exe: &Path) -> Self {
        let path = exe.to_string_lossy().replace('\\', "/");
        let lower = path.to_ascii_lowercase();
        for (marker, cask) in [
            ("/caskroom/dutchman-convert/", true),
            ("/cellar/dutchman/", false),
            ("/opt/dutchman/", false),
        ] {
            if let Some(index) = lower.find(marker) {
                let prefix = PathBuf::from(path.get(..index).unwrap_or("/"));
                return if cask {
                    Self::Cask(prefix)
                } else {
                    Self::Formula(prefix)
                };
            }
        }
        if let Some(index) = lower.find("/scoop/apps/dutchman/") {
            let root = path.get(..index).unwrap_or("");
            return Self::Scoop(PathBuf::from(root).join("scoop/shims"));
        }
        Self::Direct
    }

    // Both inputs come from this user: LOCALAPPDATA and the installer's HKCU value.
    // Normalize separators and case explicitly so the pure check is testable on Linux.
    #[cfg(any(windows, test))]
    pub fn detect_msi(exe: &Path, local: &Path, registered: &Path) -> Self {
        let normal = |p: &Path| {
            p.to_string_lossy()
                .replace('\\', "/")
                .trim_start_matches("//?/")
                .trim_end_matches('/')
                .to_lowercase()
        };
        let expected = local.join("Programs/Dutchman");
        if normal(registered) == normal(&expected)
            && normal(exe) == format!("{}/dutchman-gui.exe", normal(&expected))
        {
            Self::Msi(expected)
        } else {
            Self::Direct
        }
    }

    #[cfg(any(windows, test))]
    fn detect_zip(exe: &Path) -> Self {
        if let Some(folder) = exe.parent() {
            if ["dutchman-gui.exe", "dutchman.exe", "dutchman-mcp.exe"]
                .iter()
                .all(|name| folder.join(name).is_file())
            {
                return Self::Zip(folder.to_path_buf());
            }
        }
        Self::Direct
    }

    pub fn current() -> Self {
        let Some(exe) = std::env::current_exe()
            .ok()
            .map(|p| p.canonicalize().unwrap_or(p))
        else {
            return Self::Direct;
        };
        let install = Self::detect(&exe);
        #[cfg(windows)]
        if install == Self::Direct
            && exe
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("dutchman-gui.exe"))
        {
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                if let Some(registered) = msi::registered_folder() {
                    let msi = Self::detect_msi(&exe, Path::new(&local), &registered);
                    if msi != Self::Direct {
                        return msi;
                    }
                }
            }
        }
        #[cfg(windows)]
        if install == Self::Direct {
            let portable = Self::detect_zip(&exe);
            if portable != Self::Direct {
                windows::cleanup(&portable);
                return portable;
            }
        }
        // Homebrew moves a cask's bundle into /Applications, unlike a formula's symlink.
        if install == Self::Direct && exe.starts_with("/Applications/Dutchman Convert.app") {
            for prefix in ["/opt/homebrew", "/usr/local"] {
                if Path::new(prefix).join("Caskroom/dutchman-convert").is_dir() {
                    return Self::Cask(prefix.into());
                }
            }
        }
        #[cfg(target_os = "linux")]
        if install == Self::Direct {
            return appimage::detect(
                std::env::var_os("APPIMAGE").as_deref(),
                std::env::var_os("APPDIR").as_deref(),
                &exe,
            );
        }
        install
    }

    pub fn source(&self) -> Option<&'static str> {
        match self {
            Self::Cask(_) => Some("https://raw.githubusercontent.com/dutchman-cad/homebrew-tap/main/Casks/dutchman-convert.rb"),
            Self::Formula(_) => Some("https://raw.githubusercontent.com/dutchman-cad/homebrew-tap/main/Formula/dutchman.rb"),
            Self::Scoop(_) => Some("https://raw.githubusercontent.com/dutchman-cad/scoop-bucket/main/bucket/dutchman.json"),
            Self::Direct | Self::Msi(_) | Self::Zip(_) | Self::AppImage(_) => None,
        }
    }

    pub fn command(&self) -> Option<&'static str> {
        match self {
            Self::Cask(_) => {
                Some("brew update && brew upgrade --cask dutchman-cad/tap/dutchman-convert")
            }
            Self::Formula(_) => Some("brew update && brew upgrade dutchman-cad/tap/dutchman"),
            Self::Scoop(_) => Some("scoop update; if ($?) { scoop update dutchman }"),
            Self::Direct | Self::Msi(_) | Self::Zip(_) | Self::AppImage(_) => None,
        }
    }

    pub fn action(&self) -> Action {
        match self {
            Self::Direct => Action::Download,
            Self::Zip(_) => Action::Zip,
            Self::AppImage(_) => Action::AppImage,
            Self::Cask(_) | Self::Formula(_) => Action::Homebrew,
            Self::Scoop(_) => Action::Scoop,
            Self::Msi(_) => Action::Msi,
        }
    }

    pub fn label(&self) -> &'static str {
        let label = match self.action() {
            Action::Download => Text::UpdateWindowDownload,
            Action::Homebrew => Text::UpdatePackageWithHomebrew,
            Action::Scoop => Text::UpdatePackageWithScoop,
            Action::Msi => Text::UpdatePackageInstallCloses,
            Action::Zip | Action::AppImage => Text::UpdatePackageUpdateNow,
        };
        i18n::text(Locale::default(), label)
    }

    fn restart(&self) -> Result<Spec, String> {
        match self {
            Self::Cask(_) => Ok(Spec::new(
                "/usr/bin/open",
                &["-n", "/Applications/Dutchman Convert.app"],
            )),
            Self::Formula(prefix) => Ok(Spec::new(prefix.join("bin/dutchman-gui"), &[])),
            Self::Scoop(shims) => Ok(Spec::new(shims.join("dutchman-gui.exe"), &[])),
            Self::Msi(folder) | Self::Zip(folder) => {
                Ok(Spec::new(folder.join("dutchman-gui.exe"), &[]))
            }
            Self::AppImage(_) => Err(say(Text::UpdatePackageAppImageHelper, &[])),
            Self::Direct => Err(say(Text::UpdatePackageDirectDownload, &[])),
        }
    }
}

pub fn parse_version(install: &Install, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_BYTES {
        return Err(say(Text::UpdatePackageMetadataTooLarge, &[]));
    }
    let text =
        std::str::from_utf8(bytes).map_err(|_| say(Text::UpdatePackageMetadataUnread, &[]))?;
    let candidate = if matches!(install, Install::Scoop(_)) {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|_| say(Text::UpdatePackageMetadataUnread, &[]))?;
        value
            .get("version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned()
    } else {
        let quoted = |field: &str| -> Option<&str> {
            text.lines().find_map(|line| {
                let rest = line.trim().strip_prefix(field)?;
                if !rest.starts_with(char::is_whitespace) {
                    return None;
                }
                let rest = rest.trim_start();
                let quote = rest.chars().next()?;
                if quote != '"' && quote != '\'' {
                    return None;
                }
                rest.strip_prefix(quote)?
                    .split_once(quote)
                    .map(|(value, _)| value)
            })
        };
        if let Some(explicit) = quoted("version") {
            explicit.to_owned()
        } else if matches!(install, Install::Formula(_)) {
            quoted("url")
                .and_then(|url| {
                    url.split('/').find_map(|segment| {
                        let tag = segment
                            .strip_suffix(".tar.gz")
                            .or_else(|| segment.strip_suffix(".zip"))
                            .unwrap_or(segment);
                        version(tag).map(|_| tag.trim_start_matches('v'))
                    })
                })
                .unwrap_or("")
                .to_owned()
        } else {
            String::new()
        }
    };
    let tag = format!("v{candidate}");
    version(&tag)
        .map(|_| tag)
        .ok_or_else(|| say(Text::UpdatePackageNoStableVersion, &[]))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Spec {
    program: PathBuf,
    args: Vec<OsString>,
    no_auto_update: bool,
    detached: bool,
}
impl Spec {
    fn new(program: impl Into<PathBuf>, args: &[&str]) -> Self {
        Self {
            program: program.into(),
            args: args.iter().map(OsString::from).collect(),
            no_auto_update: false,
            detached: false,
        }
    }
    /// The command to run, started through the activity log.
    fn command(&self) -> Command {
        // DETACHED_PROCESS keeps the installer independent of the updater.
        let mut command = dutchman_core::background_command_with_flags(
            &self.program,
            if self.detached { 0x0000_0008 } else { 0 },
        );
        command.args(&self.args).stdin(Stdio::null());
        if self.detached {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
        if self.no_auto_update {
            command.env("HOMEBREW_NO_AUTO_UPDATE", "1");
        }
        command
    }
}

fn find_program(name: &str, extra: &[PathBuf]) -> Option<PathBuf> {
    extra
        .iter()
        .cloned()
        .chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .take(256)
                .map(|dir| dir.join(name)),
        )
        .find(|path| path.is_file())
}

fn find_scoop(shims: &Path) -> Result<PathBuf, String> {
    let user_shims = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|p| p.join("scoop/shims"))
        .unwrap_or_else(|| shims.to_path_buf());
    find_program(
        "scoop.exe",
        &[user_shims.join("scoop.exe"), shims.join("scoop.exe")],
    )
    .or_else(|| {
        find_program(
            "scoop.ps1",
            &[user_shims.join("scoop.ps1"), shims.join("scoop.ps1")],
        )
    })
    .ok_or_else(|| say(Text::UpdatePackageScoopNotFound, &[]))
}

fn plan(install: &Install) -> Result<Vec<Spec>, String> {
    match install {
        Install::Cask(_) | Install::Formula(_) => {
            // macOS allows Homebrew to replace the running app; Scoop on Windows needs a hand-off.
            let brew = find_program(
                "brew",
                &[
                    "/opt/homebrew/bin/brew".into(),
                    "/usr/local/bin/brew".into(),
                ],
            )
            .ok_or_else(|| say(Text::UpdatePackageHomebrewNotFound, &[]))?;
            let mut upgrade = Spec::new(
                &brew,
                if matches!(install, Install::Cask(_)) {
                    &["upgrade", "--cask", "dutchman-cad/tap/dutchman-convert"]
                } else {
                    &["upgrade", "dutchman-cad/tap/dutchman"]
                },
            );
            upgrade.no_auto_update = true;
            Ok(vec![Spec::new(brew, &["update"]), upgrade])
        }
        Install::Msi(_) => Err(say(Text::UpdatePackageMsiNeedsClose, &[])),
        Install::Scoop(_) => Err(say(Text::UpdatePackageScoopNeedsClose, &[])),
        Install::Zip(_) => Err(say(Text::UpdatePackageZipUpdateNow, &[])),
        Install::AppImage(_) => Err(say(Text::UpdatePackageAppImageUpdateNow, &[])),
        Install::Direct => Err(say(Text::UpdatePackageUseDownload, &[])),
    }
}

type Output = Arc<dyn Fn(String) + Send + Sync>;

fn pipe_output(
    mut reader: impl Read + Send + 'static,
    output: Output,
) -> Result<std::thread::JoinHandle<Result<(), String>>, String> {
    std::thread::Builder::new()
        .name("package-output".into())
        .spawn(move || {
            let mut buffer = [0; 1024];
            let mut line = Vec::new();
            loop {
                let count = reader.read(&mut buffer).map_err(|error| {
                    say(
                        Text::UpdatePackageOutputUnread,
                        &[("reason", &error.to_string())],
                    )
                })?;
                if count == 0 {
                    break;
                }
                for byte in buffer.iter().take(count) {
                    if (*byte == b'\n' || *byte == b'\r' || line.len() >= LINE_BYTES)
                        && !line.is_empty()
                    {
                        output(String::from_utf8_lossy(&line).into_owned());
                        line.clear();
                    }
                    if *byte != b'\n' && *byte != b'\r' {
                        line.push(*byte);
                    }
                }
            }
            if !line.is_empty() {
                output(String::from_utf8_lossy(&line).into_owned());
            }
            Ok(())
        })
        .map_err(|e| {
            say(
                Text::UpdatePackageOutputUncaptured,
                &[("reason", &e.to_string())],
            )
        })
}

/// Why update steps and restarts start a program, for the activity log.
const UPDATE: &str = "update Dutchman";
const RESTART: &str = "restart Dutchman after an update";

fn run_command(spec: &Spec, deadline: Instant, output: Output) -> Result<(), String> {
    run_for(spec, UPDATE, deadline, output)
}

fn run_for(spec: &Spec, purpose: &str, deadline: Instant, output: Output) -> Result<(), String> {
    let mut command = spec.command();
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = dutchman_core::activity::spawn(&mut command, purpose).map_err(|e| {
        say(
            Text::UpdatePackageStartFailed,
            &[
                ("program", &spec.program.display().to_string()),
                ("reason", &e.to_string()),
            ],
        )
    })?;
    let readers = (|| {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| say(Text::UpdatePackageStdoutUncaptured, &[]))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| say(Text::UpdatePackageStderrUncaptured, &[]))?;
        Ok::<_, String>(vec![
            pipe_output(stdout, output.clone())?,
            pipe_output(stderr, output)?,
        ])
    })();
    let readers = match readers {
        Ok(readers) => readers,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    loop {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(say(Text::UpdatePackageTimedOut, &[]));
        }
        match child.try_wait() {
            Ok(Some(status)) if readers.iter().all(|reader| reader.is_finished()) => {
                for reader in readers {
                    reader
                        .join()
                        .map_err(|_| say(Text::UpdatePackageOutputWorkerStopped, &[]))??;
                }
                return if status.success() {
                    Ok(())
                } else {
                    Err(say(
                        Text::UpdatePackageExited,
                        &[
                            ("program", &spec.program.display().to_string()),
                            ("status", &status.to_string()),
                        ],
                    ))
                };
            }
            Ok(_) => std::thread::sleep(Duration::from_millis(100)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(say(
                    Text::UpdatePackageWaitFailed,
                    &[("reason", &error.to_string())],
                ));
            }
        }
    }
}

fn run_plan(
    specs: &[Spec],
    mut runner: impl FnMut(&Spec, Instant, Output) -> Result<(), String>,
    output: Output,
) -> Result<(), String> {
    let deadline = Instant::now() + TIMEOUT;
    for spec in specs {
        output(format!(
            "Running {} {}",
            spec.program.display(),
            spec.args
                .iter()
                .map(|s| s.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ")
        ));
        runner(spec, deadline, output.clone())?;
    }
    Ok(())
}

fn execute(
    progress: &Mutex<Progress>,
    specs: Result<Vec<Spec>, String>,
    runner: impl FnMut(&Spec, Instant, Output) -> Result<(), String>,
    output: Output,
) {
    let result = specs.and_then(|specs| run_plan(&specs, runner, output));
    if let Ok(mut p) = progress.lock() {
        p.finish(result);
    }
}

fn download_progress_line(downloading: bool, seconds: u64) -> String {
    let step = if downloading {
        "Downloading the update: waiting for the server…"
    } else {
        "Checking the update and getting it ready…"
    };
    format!("{step} ({seconds} seconds elapsed).")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Running,
    Ready,
    Installed,
    Failed(String),
    Restarting,
    Restarted,
}

#[derive(Clone, Debug)]
pub struct Progress {
    pub phase: Phase,
    pub tail: VecDeque<String>,
}
impl Progress {
    fn line(&mut self, line: String) {
        for line in line.lines() {
            self.tail.push_back(
                line.chars()
                    .take(LINE_BYTES)
                    .filter(|c| !c.is_control() || *c == '\t')
                    .collect(),
            );
            while self.tail.len() > TAIL_LINES {
                self.tail.pop_front();
            }
        }
    }
    fn finish(&mut self, result: Result<(), String>) {
        self.phase = match result {
            Ok(()) => Phase::Installed,
            Err(error) => Phase::Failed(error),
        };
    }
}

pub struct Job {
    progress: Arc<Mutex<Progress>>,
    pub tag: String,
    prepared: Arc<Mutex<Option<windows::Verified>>>,
    /// True while a release file is being fetched. Nothing is installed yet, so the window may
    /// close and take the download with it.
    downloading: Arc<AtomicBool>,
}
impl Default for Job {
    fn default() -> Self {
        Self::new()
    }
}
impl Job {
    pub fn new() -> Self {
        Self {
            progress: Arc::new(Mutex::new(Progress {
                phase: Phase::Idle,
                tail: VecDeque::new(),
            })),
            tag: String::new(),
            prepared: Arc::new(Mutex::new(None)),
            downloading: Arc::new(AtomicBool::new(false)),
        }
    }
    /// Whether the job is only downloading, so closing Dutchman loses nothing.
    pub fn downloading(&self) -> bool {
        self.downloading.load(Ordering::SeqCst)
    }
    /// Whether a close request must wait: work is under way and is not just a download.
    pub fn blocks_close(&self) -> bool {
        self.busy() && !self.downloading()
    }
    pub fn snapshot(&self) -> Progress {
        self.progress
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|_| Progress {
                phase: Phase::Failed(say(Text::UpdatePackageWorkerStopped, &[])),
                tail: VecDeque::new(),
            })
    }
    pub fn busy(&self) -> bool {
        matches!(
            self.snapshot().phase,
            Phase::Running | Phase::Ready | Phase::Restarting
        )
    }
    pub fn holds_release(&self) -> bool {
        matches!(
            self.snapshot().phase,
            Phase::Running | Phase::Ready | Phase::Installed | Phase::Restarting | Phase::Restarted
        )
    }
    pub fn start(&mut self, install: Install, tag: String, ctx: &egui::Context) {
        if !matches!(self.snapshot().phase, Phase::Idle) {
            return;
        }
        self.tag = tag;
        self.set_phase(Phase::Running);
        let progress = self.progress.clone();
        let ctx = ctx.clone();
        let failed = self.progress.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("package-update".into())
            .spawn(move || {
                let state = progress.clone();
                let repaint = ctx.clone();
                let output: Output = Arc::new(move |line| {
                    if let Ok(mut p) = state.lock() {
                        p.line(line);
                    }
                    repaint.request_repaint();
                });
                execute(&progress, plan(&install), run_command, output);
                ctx.request_repaint();
            })
        {
            if let Ok(mut p) = failed.lock() {
                p.finish(Err(say(
                    Text::UpdatePackageWorkerStartFailed,
                    &[("reason", &error.to_string())],
                )));
            }
        }
    }
    pub fn prepare_windows(&mut self, install: Install, tag: String, ctx: &egui::Context) {
        if self.snapshot().phase != Phase::Idle {
            return;
        }
        self.tag = tag.clone();
        self.set_phase(Phase::Running);
        let progress = self.progress.clone();
        let prepared = self.prepared.clone();
        let downloading = self.downloading.clone();
        let ctx = ctx.clone();
        let result = std::thread::Builder::new()
            .name("windows-download".into())
            .spawn(move || {
                // True for the whole download (checksum and package), cleared before the
                // verification and install, and cleared if this thread panics.
                let guard = Downloading::start(&downloading);
                // A separate heartbeat keeps the window informative even during a stalled
                // read, hashing or disk I/O. Dropping the sender stops it on every exit.
                let (heartbeat, receiver) = std::sync::mpsc::channel::<()>();
                let state = progress.clone();
                let repaint = ctx.clone();
                let flag = downloading.clone();
                let started = Instant::now();
                let _ = std::thread::Builder::new()
                    .name("update-progress".into())
                    .spawn(move || {
                        while matches!(
                            receiver.recv_timeout(Duration::from_secs(3)),
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                        ) {
                            if let Ok(mut p) = state.lock() {
                                p.line(download_progress_line(
                                    flag.load(Ordering::SeqCst),
                                    started.elapsed().as_secs(),
                                ));
                            }
                            repaint.request_repaint();
                        }
                    });
                let fetch = ending_download(&guard, &windows::download);
                let result = windows::prepare(&install, &tag, &fetch).and_then(|package| {
                    if let Some(package) = package {
                        *prepared
                            .lock()
                            .map_err(|_| say(Text::UpdatePackageDownloadWorkerStopped, &[]))? =
                            Some(package);
                        Ok(Phase::Ready)
                    } else {
                        Ok(Phase::Installed)
                    }
                });
                drop(heartbeat);
                if let Ok(mut p) = progress.lock() {
                    p.phase = result.unwrap_or_else(Phase::Failed);
                }
                ctx.request_repaint();
            });
        if let Err(error) = result {
            self.set_phase(Phase::Failed(say(
                Text::UpdatePackageDownloadWorkerStartFailed,
                &[("reason", &error.to_string())],
            )));
        }
    }

    pub fn handoff_windows(&mut self, install: Install, tag: String, ctx: &egui::Context) {
        if self.snapshot().phase != Phase::Idle && self.snapshot().phase != Phase::Ready {
            return;
        }
        self.tag = tag.clone();
        self.set_phase(Phase::Restarting);
        let progress = self.progress.clone();
        let failed = self.progress.clone();
        let prepared = self.prepared.clone();
        let ctx = ctx.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("windows-handoff".into())
            .spawn(move || {
                let result = if matches!(install, Install::Msi(_)) {
                    prepared
                        .lock()
                        .map_err(|_| say(Text::UpdatePackageInstallerWorkerStopped, &[]))
                        .and_then(|mut p| {
                            p.take()
                                .ok_or_else(|| say(Text::UpdatePackageDownloadFirst, &[]))
                        })
                        .and_then(|package| msi::spawn(&install, &tag, package))
                } else {
                    scoop::spawn(&install, &tag)
                };
                if let Ok(mut p) = progress.lock() {
                    p.phase = match result {
                        Ok(()) => Phase::Restarted,
                        Err(error) => Phase::Failed(error),
                    };
                }
                ctx.request_repaint();
            })
        {
            if let Ok(mut p) = failed.lock() {
                p.phase = Phase::Failed(say(
                    Text::UpdatePackageHelperStartFailed,
                    &[("reason", &error.to_string())],
                ));
            }
        }
    }
    fn set_phase(&self, phase: Phase) {
        if let Ok(mut p) = self.progress.lock() {
            p.phase = phase;
        }
    }
    pub fn restart(&self, install: Install, ctx: &egui::Context) {
        if self.snapshot().phase != Phase::Installed {
            return;
        }
        self.set_phase(Phase::Restarting);
        let progress = self.progress.clone();
        let ctx = ctx.clone();
        let failed = self.progress.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("package-restart".into())
            .spawn(move || {
                let result = if matches!(install, Install::Zip(_)) {
                    windows::restart(&install)
                } else if matches!(install, Install::AppImage(_)) {
                    appimage::restart(&install)
                } else {
                    install.restart().and_then(|spec| {
                        if matches!(install, Install::Cask(_)) {
                            run_for(&spec, RESTART, Instant::now() + TIMEOUT, Arc::new(|_| {}))
                        } else {
                            let mut command = spec.command();
                            command.stdout(Stdio::null()).stderr(Stdio::null());
                            dutchman_core::activity::launch(&mut command, RESTART).map_err(|e| {
                                say(
                                    Text::UpdatePackageRestartFailed,
                                    &[("reason", &e.to_string())],
                                )
                            })
                        }
                    })
                };
                if let Ok(mut p) = progress.lock() {
                    p.phase = match result {
                        Ok(()) => Phase::Restarted,
                        Err(e) => Phase::Failed(e),
                    };
                }
                ctx.request_repaint();
            })
        {
            if let Ok(mut p) = failed.lock() {
                p.phase = Phase::Failed(say(
                    Text::UpdatePackageRestartWorkerStartFailed,
                    &[("reason", &error.to_string())],
                ));
            }
        }
    }

    pub fn preview(&mut self, tag: String, phase: Phase, output: &str) {
        self.tag = tag;
        if let Ok(mut p) = self.progress.lock() {
            p.phase = phase;
            p.tail.clear();
            p.line(output.into());
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use appimage::replace;
pub(crate) use windows::{download, verify};
