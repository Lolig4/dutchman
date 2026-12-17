//! The activity log: one line for every process Dutchman starts and ends, every file it reads,
//! writes or replaces, and every network request it makes, appended to `activity.log`.
//!
//! A line says when, what kind of action, and the program and purpose, the path, or the host.
//! It never holds a file's contents, a command's arguments or environment, or a key. Recording
//! never fails the work it records: a log that cannot be written is skipped.
//!
//! Recording requires a chosen destination. The file is the one `DUTCHMAN_ACTIVITY_LOG`
//! names, else the one the program chose with [`set_default`] (the command line's next to
//! `dutchman.log`, Sync's in its own folder). Processes Dutchman starts are told the same file
//! with [`pass_on`], so the worker processes of a run write one log.

use std::cell::RefCell;
#[cfg(not(target_family = "wasm"))]
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::OnceLock;
use std::time::SystemTime;

/// The log's file name, next to `dutchman.log`.
pub const FILE_NAME: &str = "activity.log";

/// An optional override for recording (`1` enables it, other values disable it).
pub const FLAG: &str = "DUTCHMAN_FEATURE_ACTIVITY_LOG";

/// The file the activity is appended to, inherited by the processes Dutchman starts.
pub const PATH_VAR: &str = "DUTCHMAN_ACTIVITY_LOG";

/// The size past which the log moves to one older file and starts again.
#[cfg(not(target_family = "wasm"))]
const CAP: u64 = 4 << 20;

/// The most bytes of one line's details; a longer path or message is cut there.
const MAX_DETAILS: usize = 4096;

/// Recording defaults to on; an explicit flag enables it only when exactly `1`.
pub fn enabled_from(flag: Option<&str>) -> bool {
    flag.is_none() || flag == Some("1")
}

/// Where activity goes for these values of [`FLAG`] and [`PATH_VAR`], if anywhere.
pub fn destination_from(flag: Option<&str>, path: Option<&str>) -> Option<PathBuf> {
    if !enabled_from(flag) {
        return None;
    }
    path.filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
}

thread_local! {
    static TEST_LOG: RefCell<Option<Option<PathBuf>>> = const { RefCell::new(None) };
}

/// The file the program chose for its activity, used when [`PATH_VAR`] names none.
static DEFAULT: OnceLock<PathBuf> = OnceLock::new();

/// Chooses where this program's activity goes when [`PATH_VAR`] names no file: the command
/// line's next to `dutchman.log`, Sync's in its own folder. The first choice stays. Records
/// nothing when [`FLAG`] explicitly disables recording.
pub fn set_default(path: PathBuf) {
    let _ = DEFAULT.set(path);
}

/// Where activity goes for these values of [`FLAG`] and [`PATH_VAR`] and the program's
/// [`set_default`] choice, if anywhere: a file the environment names comes first.
pub fn destination_with(
    flag: Option<&str>,
    path: Option<&str>,
    default: Option<&Path>,
) -> Option<PathBuf> {
    if !enabled_from(flag) {
        return None;
    }
    destination_from(flag, path).or_else(|| default.map(Path::to_path_buf))
}

/// Where this thread's activity goes now, if anywhere.
pub fn destination() -> Option<PathBuf> {
    if let Some(chosen) = TEST_LOG.with(|log| log.borrow().clone()) {
        return chosen;
    }
    let flag = std::env::var(FLAG).ok();
    let path = std::env::var(PATH_VAR).ok();
    destination_with(
        flag.as_deref(),
        path.as_deref(),
        DEFAULT.get().map(PathBuf::as_path),
    )
}

/// Whether this thread's activity is being recorded now.
pub fn recording() -> bool {
    destination().is_some()
}

/// Tells a process about to start where this thread's activity goes, so its own lines join
/// the same log. While recording is off it is told nothing new and inherits as before.
pub fn pass_on(command: &mut Command) {
    if let Some(path) = destination() {
        command.env(FLAG, "1").env(PATH_VAR, path);
    }
}

/// Runs `run` with this thread's activity going to `log` (or nowhere), whatever the
/// environment says, then restores the previous choice. For tests.
#[doc(hidden)]
pub fn with_log<T>(log: Option<PathBuf>, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Option<PathBuf>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            TEST_LOG.with(|log| *log.borrow_mut() = previous);
        }
    }
    let previous = TEST_LOG.with(|chosen| chosen.borrow_mut().replace(log));
    let _restore = Restore(previous);
    run()
}

/// One recorded action.
#[derive(Clone, Copy, Debug)]
pub enum Event<'a> {
    /// A process started: its program's file name, why, and its process id.
    Start {
        program: &'a str,
        purpose: &'a str,
        pid: u32,
    },
    /// A process Dutchman started ended, or stopped being watched, and how.
    End {
        program: &'a str,
        purpose: &'a str,
        pid: u32,
        outcome: &'a str,
    },
    /// A process could not be started, and why.
    StartFailed {
        program: &'a str,
        purpose: &'a str,
        error: &'a str,
    },
    /// A file was read.
    Read { path: &'a Path },
    /// A new file was written.
    Write { path: &'a Path },
    /// An existing file was replaced.
    Replace { path: &'a Path },
    /// A network request went to a host, and why.
    Request { host: &'a str, purpose: &'a str },
}

/// The log line for `event` at `time`, ending in a newline. Always a single line: control
/// characters in a name, path or message are written as escapes.
pub fn line(time: SystemTime, event: &Event<'_>) -> String {
    let (kind, details) = match event {
        Event::Start {
            program,
            purpose,
            pid,
        } => (
            "process start",
            format!("{program} (pid {pid}) to {purpose}"),
        ),
        Event::End {
            program,
            purpose,
            pid,
            outcome,
        } => (
            "process end",
            format!("{program} (pid {pid}) to {purpose}: {outcome}"),
        ),
        Event::StartFailed {
            program,
            purpose,
            error,
        } => (
            "process did not start",
            format!("{program} to {purpose}: {error}"),
        ),
        Event::Read { path } => ("file read", program_name(path)),
        Event::Write { path } => ("file write", program_name(path)),
        Event::Replace { path } => ("file replace", program_name(path)),
        Event::Request { host, purpose } => ("network request", format!("{host} to {purpose}")),
    };
    format!("{} {kind}: {}\n", rfc3339(time), single_line(&details))
}

/// `text` with control characters escaped and cut to [`MAX_DETAILS`] bytes.
fn single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_DETAILS));
    for c in text.chars() {
        if out.len() >= MAX_DETAILS {
            out.push_str("...");
            break;
        }
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// How an ended process finished, in the log's words.
pub fn outcome(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit code {code}"),
        None => status.to_string(),
    }
}

/// Records `event` where this thread's activity goes, if anywhere. Never fails: a log that
/// cannot be written is skipped.
pub fn record(event: &Event<'_>) {
    #[cfg(not(target_family = "wasm"))]
    if let Some(path) = destination() {
        let _ = append(&path, CAP, &line(SystemTime::now(), event));
    }
    #[cfg(target_family = "wasm")]
    let _ = event;
}

/// Records a network request to `url`'s host to do `purpose`, before it is sent. Only the host
/// is kept: never the scheme, user, password, port, path, query or fragment, so no document
/// id or key reaches the log. Looks at `url` only while recording.
pub fn request(url: &str, purpose: &str) {
    if recording() {
        record(&Event::Request {
            host: host(url),
            purpose,
        });
    }
}

/// Starts `command` to do `purpose`, recording its start with its process id, or that it could
/// not start and why. Only the program's file name is kept: never its folder, arguments or
/// environment, so no path the person chose, file contents or key reaches the log. Its end is
/// recorded when it is waited for, stopped, or no longer watched.
pub fn spawn(command: &mut Command, purpose: &str) -> std::io::Result<Process> {
    let spawned = command.spawn();
    Process::from_spawn(spawned, Path::new(command.get_program()), purpose)
}

/// Runs `command` to do `purpose` to its end, like [`Command::status`], recording its start
/// and how it ended.
pub fn status(command: &mut Command, purpose: &str) -> std::io::Result<ExitStatus> {
    spawn(command, purpose)?.wait()
}

/// Runs `command` to do `purpose` to its end, like [`Command::output`]: with no input and both
/// outputs captured, recording its start and how it ended.
pub fn output(command: &mut Command, purpose: &str) -> std::io::Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn(command, purpose)?.wait_with_output()
}

/// Starts `command` to do `purpose` and waits for it on a thread of its own, for a program that
/// goes on by itself, such as an app or a folder window: the caller goes on at once, and the end
/// is recorded, in the same log, when it comes.
pub fn launch(command: &mut Command, purpose: &str) -> std::io::Result<()> {
    let mut process = spawn(command, purpose)?;
    let Some(log) = destination() else {
        // Nothing to record: leave it running unwatched, as before the activity log.
        return Ok(());
    };
    let log = Some(log);
    // Without a thread to wait on, the process is still running: dropping it records that it
    // is no longer watched.
    let _ = std::thread::Builder::new()
        .name("activity-wait".to_owned())
        .spawn(move || {
            with_log(log, || {
                let _ = process.wait();
            });
        });
    Ok(())
}

/// Records a request that ended at `reached` after redirects from `requested`, when that is
/// another host. The first host was recorded by [`request`] when the request was sent.
pub fn redirected(requested: &str, reached: &str, purpose: &str) {
    if recording() && host(requested) != host(reached) {
        record(&Event::Request {
            host: host(reached),
            purpose,
        });
    }
}

/// The host of `url`, without anything around it: what [`request`] records.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
    let host_and_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if host_and_port.starts_with('[') {
        // An IPv6 address keeps its brackets and loses its port.
        return host_and_port
            .find(']')
            .and_then(|end| host_and_port.get(..=end))
            .unwrap_or(host_and_port);
    }
    host_and_port.split(':').next().unwrap_or_default()
}

/// Appends `line` to the log at `path`, first moving a log that would pass `cap` bytes to the
/// one older file next to it. Several processes may append at once: each line is one write.
#[cfg(not(target_family = "wasm"))]
fn append(path: &Path, cap: u64, line: &str) -> std::io::Result<()> {
    let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let added = u64::try_from(line.len()).unwrap_or(u64::MAX);
    if size > 0 && size.saturating_add(added) > cap {
        // Another process may have moved it first; then this line starts the new log.
        let _ = std::fs::rename(path, older(path));
    }
    let open = || {
        std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
    };
    let mut file = match open() {
        // The log's folder may be the output folder, made once the first design is written.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            open()?
        }
        opened => opened?,
    };
    file.write_all(line.as_bytes())
}

/// The one older log kept next to `path`: `activity.old.log` for `activity.log`.
pub fn older(path: &Path) -> PathBuf {
    path.with_extension("old.log")
}

/// A UTC RFC 3339 time to the second.
fn rfc3339(time: SystemTime) -> String {
    let seconds = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era
        .saturating_add(era.saturating_mul(400))
        .saturating_add(i64::from(month <= 2));
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// A process Dutchman started, recording its start and its end in the activity log.
///
/// Its waiting and stopping go through this wrapper so the end is recorded once, whichever way
/// it comes: an exit, a stop by Dutchman, a failed wait, or no longer being watched.
#[derive(Debug)]
pub struct Process {
    child: Child,
    program: String,
    purpose: String,
    pid: u32,
    ended: bool,
}

impl Process {
    /// Wraps a process just started from `program` to do `purpose`, recording its start.
    pub fn started(child: Child, program: &Path, purpose: &str) -> Self {
        let process = Self {
            pid: child.id(),
            child,
            program: program_name(program),
            purpose: purpose.to_owned(),
            ended: false,
        };
        record(&Event::Start {
            program: &process.program,
            purpose: &process.purpose,
            pid: process.pid,
        });
        process
    }

    /// Records that `program` could not be started to do `purpose`.
    pub fn start_failed(program: &Path, purpose: &str, error: &std::io::Error) {
        record(&Event::StartFailed {
            program: &program_name(program),
            purpose,
            error: &error.to_string(),
        });
    }

    /// Records how starting `program` to do `purpose` went: wraps a started process, or
    /// records that it could not start and returns why.
    pub fn from_spawn(
        spawned: std::io::Result<Child>,
        program: &Path,
        purpose: &str,
    ) -> std::io::Result<Self> {
        match spawned {
            Ok(child) => Ok(Self::started(child, program, purpose)),
            Err(err) => {
                Self::start_failed(program, purpose, &err);
                Err(err)
            }
        }
    }

    /// Like [`Child::try_wait`], recording the end once the process has exited.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        let waited = self.child.try_wait();
        match &waited {
            Ok(Some(status)) => self.end(&outcome(*status)),
            Ok(None) => {}
            Err(err) => self.end(&format!("could not wait for it: {err}")),
        }
        waited
    }

    /// Like [`Child::wait`], recording the end unless it already was.
    pub fn wait(&mut self) -> std::io::Result<ExitStatus> {
        let waited = self.child.wait();
        match &waited {
            Ok(status) => self.end(&outcome(*status)),
            Err(err) => self.end(&format!("could not wait for it: {err}")),
        }
        waited
    }

    /// Like [`Child::wait_with_output`], recording the end once the process has exited. Its
    /// input is closed first, and its outputs are read only when they were captured.
    pub fn wait_with_output(mut self) -> std::io::Result<Output> {
        drop(self.child.stdin.take());
        let stdout = self.child.stdout.take();
        let stderr = self.child.stderr.take();
        let (stdout, stderr) = std::thread::scope(|scope| {
            let stderr = scope.spawn(move || read_all(stderr));
            let stdout = read_all(stdout);
            let stderr = stderr.join().unwrap_or_else(|_| {
                Err(std::io::Error::other(
                    "the program's error output could not be read",
                ))
            });
            (stdout, stderr)
        });
        let status = self.wait()?;
        Ok(Output {
            status,
            stdout: stdout?,
            stderr: stderr?,
        })
    }

    /// Like [`Child::kill`], recording that Dutchman stopped it.
    pub fn kill(&mut self) -> std::io::Result<()> {
        let killed = self.child.kill();
        self.end("stopped by Dutchman");
        killed
    }

    /// Records the end once.
    fn end(&mut self, outcome: &str) {
        if self.ended {
            return;
        }
        self.ended = true;
        record(&Event::End {
            program: &self.program,
            purpose: &self.purpose,
            pid: self.pid,
            outcome,
        });
    }
}

impl std::ops::Deref for Process {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl std::ops::DerefMut for Process {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.end("no longer watched");
    }
}

/// The current log, bounded to the rotation size, for the Activity view.
/// Reading the activity log itself does not produce another activity event.
pub fn text() -> String {
    use std::io::Read as _;
    destination()
        .and_then(|path| std::fs::File::open(path).ok())
        .map(|file| {
            let mut text = String::new();
            let _ = file.take(4 << 20).read_to_string(&mut text);
            text
        })
        .unwrap_or_default()
}

/// Everything left in `pipe`, if there is one.
fn read_all(pipe: Option<impl std::io::Read>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        pipe.read_to_end(&mut bytes)?;
    }
    Ok(bytes)
}

/// A program's file name only: never its folder or arguments.
fn program_name(program: &Path) -> String {
    program
        .file_name()
        .unwrap_or(program.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
    }

    #[test]
    fn recording_is_on_by_default_and_can_be_disabled() {
        assert!(enabled_from(Some("1")));
        assert!(enabled_from(None));
        for off in [Some(""), Some("0"), Some("true"), Some(" 1"), Some("yes")] {
            assert!(!enabled_from(off), "{off:?}");
        }
        assert_eq!(
            destination_from(Some("1"), Some("/logs/activity.log")),
            Some(PathBuf::from("/logs/activity.log"))
        );
        assert_eq!(
            destination_from(None, Some("/logs/activity.log")),
            Some(PathBuf::from("/logs/activity.log"))
        );
        assert_eq!(
            destination_from(Some("0"), Some("/logs/activity.log")),
            None
        );
        assert_eq!(destination_from(Some("1"), None), None);
        assert_eq!(destination_from(Some("1"), Some("  ")), None);
    }

    #[test]
    fn a_file_the_environment_names_comes_before_the_programs_choice() {
        let chosen = Path::new("/out/activity.log");
        assert_eq!(
            destination_with(Some("1"), Some("/logs/activity.log"), Some(chosen)),
            Some(PathBuf::from("/logs/activity.log"))
        );
        assert_eq!(
            destination_with(Some("1"), None, Some(chosen)),
            Some(chosen.to_path_buf())
        );
        assert_eq!(
            destination_with(Some("1"), Some(" "), Some(chosen)),
            Some(chosen.to_path_buf())
        );
        assert_eq!(
            destination_with(None, None, Some(chosen)),
            Some(chosen.to_path_buf())
        );
        assert_eq!(destination_with(Some("0"), None, Some(chosen)), None);
        assert_eq!(destination_with(Some("1"), None, None), None);
        assert_eq!(destination_with(None, None, None), None);
    }

    #[test]
    fn a_started_process_is_told_the_same_log_only_while_recording() {
        let log = PathBuf::from("/out/activity.log");
        let told = |command: &Command| -> Vec<(String, Option<String>)> {
            command
                .get_envs()
                .map(|(key, value)| {
                    (
                        key.to_string_lossy().into_owned(),
                        value.map(|value| value.to_string_lossy().into_owned()),
                    )
                })
                .collect()
        };
        let mut on = crate::background_command("program");
        with_log(Some(log.clone()), || pass_on(&mut on));
        let mut expected = vec![
            (FLAG.to_owned(), Some("1".to_owned())),
            (
                PATH_VAR.to_owned(),
                Some(log.to_string_lossy().into_owned()),
            ),
        ];
        expected.sort();
        let mut seen = told(&on);
        seen.sort();
        assert_eq!(seen, expected);
        let mut off = crate::background_command("program");
        with_log(None, || pass_on(&mut off));
        assert!(told(&off).is_empty());
        assert!(with_log(Some(log), recording));
        assert!(!with_log(None, recording));
    }

    #[test]
    fn every_kind_has_its_own_line() {
        let path = Path::new("/designs/bracket.sc");
        let cases = [
            (
                Event::Start {
                    program: "solidcraft-cli",
                    purpose: "check the written design",
                    pid: 42,
                },
                "process start: solidcraft-cli (pid 42) to check the written design",
            ),
            (
                Event::End {
                    program: "solidcraft-cli",
                    purpose: "check the written design",
                    pid: 42,
                    outcome: "exit code 0",
                },
                "process end: solidcraft-cli (pid 42) to check the written design: exit code 0",
            ),
            (
                Event::StartFailed {
                    program: "solidcraft-cli",
                    purpose: "check the written design",
                    error: "not found",
                },
                "process did not start: solidcraft-cli to check the written design: not found",
            ),
            (Event::Read { path }, "file read: bracket.sc"),
            (Event::Write { path }, "file write: bracket.sc"),
            (Event::Replace { path }, "file replace: bracket.sc"),
            (
                Event::Request {
                    host: "example.com",
                    purpose: "look for an update",
                },
                "network request: example.com to look for an update",
            ),
        ];
        for (event, expected) in cases {
            assert_eq!(
                line(at(), &event),
                format!("2023-11-14T22:13:20Z {expected}\n")
            );
        }
    }

    #[test]
    fn a_request_keeps_only_the_host() {
        for (url, expected) in [
            (
                "https://github.com/dutchman-cad/dutchman/releases.atom",
                "github.com",
            ),
            ("https://cad.onshape.com", "cad.onshape.com"),
            ("http://127.0.0.1:8080/api/x?key=secret#part", "127.0.0.1"),
            ("https://user:secret@example.com:443/path", "example.com"),
            ("https://a@b@example.com/", "example.com"),
            ("http://[::1]:9000/report", "[::1]"),
            ("https://example.com?token=secret", "example.com"),
            ("https://example.com\\path", "example.com"),
            ("example.com/path", "example.com"),
            ("", ""),
        ] {
            assert_eq!(host(url), expected, "{url}");
        }
    }

    #[test]
    fn a_request_is_recorded_by_host_only_while_recording() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        let url = "https://user:key@example.com:8443/documents/d/123?token=secret";
        with_log(None, || request(url, "check for an update"));
        assert!(!log.exists());
        with_log(Some(log.clone()), || {
            request(url, "check for an update");
            redirected(url, "https://example.com/other", "check for an update");
            redirected(
                url,
                "https://files.example.net/x?sig=secret",
                "check for an update",
            );
        });
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with(" network request: example.com to check for an update"));
        assert!(lines[1].ends_with(" network request: files.example.net to check for an update"));
        // Past each line's time, which could hold any digits.
        let details: Vec<&str> = lines
            .iter()
            .filter_map(|line| line.split_once(' ').map(|(_, details)| details))
            .collect();
        for secret in [
            "user",
            "key",
            "8443",
            "documents",
            "123",
            "token",
            "secret",
            "sig",
        ] {
            assert!(
                details.iter().all(|line| !line.contains(secret)),
                "{secret} in {text}"
            );
        }
    }

    /// The lines `log` holds for `program`: other programs, such as a memory check, may start
    /// while a test runs.
    fn lines_for(log: &Path, program: &str) -> Vec<String> {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        text.lines()
            .filter(|line| line.contains(&format!(": {program} ")))
            .map(str::to_owned)
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_recorded_by_program_name_with_its_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        let mut command = crate::background_command("sh");
        command
            .args(["-c", "exit 3", "/home/acme/designs/bracket.sc"])
            .env("TOKEN", "secret-key");
        let status = with_log(Some(log.clone()), || {
            status(&mut command, "move a file to the trash").unwrap()
        });
        assert_eq!(status.code(), Some(3));
        let lines = lines_for(&log, "sh");
        assert_eq!(lines.len(), 2, "{lines:?}");
        let pid = lines[0]
            .split_once(" process start: sh (pid ")
            .and_then(|(_, rest)| rest.split_once(')'))
            .map(|(pid, _)| pid.to_owned())
            .unwrap();
        assert!(
            lines[0].ends_with(&format!(
                " process start: sh (pid {pid}) to move a file to the trash"
            )),
            "{lines:?}"
        );
        assert!(
            lines[1].ends_with(&format!(
                " process end: sh (pid {pid}) to move a file to the trash: exit code 3"
            )),
            "{lines:?}"
        );
        let text = std::fs::read_to_string(&log).unwrap();
        for secret in ["acme", "bracket", "exit 3", "TOKEN", "secret-key"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn output_is_captured_and_its_end_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        let mut command = crate::background_command("sh");
        command.args(["-c", "echo out; echo err >&2; exit 2"]);
        let output = with_log(Some(log.clone()), || {
            output(&mut command, "read the system version").unwrap()
        });
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
        let lines = lines_for(&log, "sh");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains(" process start: sh (pid "), "{lines:?}");
        assert!(
            lines[1].ends_with(" to read the system version: exit code 2"),
            "{lines:?}"
        );
    }

    #[test]
    fn a_program_that_cannot_start_is_recorded_without_a_start_line() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        let missing = dir.path().join("acme-tools").join("missing-tool");
        let failed = with_log(Some(log.clone()), || {
            status(
                &mut crate::background_command(&missing),
                "run a missing tool",
            )
        });
        assert!(failed.is_err());
        let lines = lines_for(&log, "missing-tool");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains(" process did not start: missing-tool to run a missing tool: "),
            "{lines:?}"
        );
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains("process start"), "{text}");
        assert!(!text.contains("acme-tools"), "{text}");
    }

    #[test]
    fn nothing_is_written_for_processes_while_off() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing-tool");
        with_log(None, || {
            assert!(status(&mut crate::background_command(&missing), "run it").is_err());
            assert!(output(&mut crate::background_command(&missing), "run it").is_err());
            assert!(launch(&mut crate::background_command(&missing), "run it").is_err());
            #[cfg(unix)]
            {
                let mut command = crate::background_command("sh");
                command.args(["-c", "exit 0"]);
                assert!(status(&mut command, "run it").unwrap().success());
                assert!(output(&mut command, "run it").unwrap().status.success());
                launch(&mut command, "run it").unwrap();
            }
        });
        // A launched program's end is recorded from another thread: give it time to come.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_launched_program_ends_in_the_same_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        let mut command = crate::background_command("sh");
        command.args(["-c", "exit 4"]);
        with_log(Some(log.clone()), || {
            launch(&mut command, "open a folder").unwrap();
        });
        let deadline = crate::time::Instant::now() + Duration::from_secs(30);
        let mut lines = lines_for(&log, "sh");
        while lines.len() < 2 && crate::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            lines = lines_for(&log, "sh");
        }
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains(" process start: sh (pid "), "{lines:?}");
        assert!(
            lines[1].ends_with(" to open a folder: exit code 4"),
            "{lines:?}"
        );
    }

    #[test]
    fn a_line_stays_one_line() {
        let path = Path::new("odd\nname\r\t.sc");
        let text = line(at(), &Event::Write { path });
        assert_eq!(
            text,
            "2023-11-14T22:13:20Z file write: odd\\nname\\r\\t.sc\n"
        );
        assert_eq!(text.lines().count(), 1);
        let long = "x".repeat(MAX_DETAILS * 2);
        let text = line(
            at(),
            &Event::Request {
                host: &long,
                purpose: "test",
            },
        );
        assert!(text.len() < MAX_DETAILS + 64);
        assert!(text.ends_with("...\n"));
    }

    #[test]
    fn activity_private_paths_are_shortened_and_the_view_reads_the_same_lines() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        with_log(Some(log), || {
            record(&Event::Read {
                path: Path::new("/private/customer/bracket.step"),
            });
            record(&Event::Write {
                path: Path::new("/private/customer/bracket.sc"),
            });
            request(
                "https://secret@example.test/private?key=secret",
                "download a design",
            );
            let view = text();
            assert_eq!(view.lines().count(), 3);
            assert!(view.contains("file read: bracket.step"));
            assert!(view.contains("file write: bracket.sc"));
            assert!(view.contains("network request: example.test to download a design"));
            assert!(!view.contains("private"));
            assert!(!view.contains("secret"));
            assert_eq!(text(), view);
        });
    }

    #[test]
    fn times_are_utc_to_the_second() {
        assert_eq!(rfc3339(SystemTime::UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(at()), "2023-11-14T22:13:20Z");
        let leap = SystemTime::UNIX_EPOCH + Duration::from_secs(951_782_400);
        assert_eq!(rfc3339(leap), "2000-02-29T00:00:00Z");
        let before = SystemTime::UNIX_EPOCH - Duration::from_secs(10);
        assert_eq!(rfc3339(before), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn a_full_log_moves_to_one_older_file() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        let first = "a".repeat(30) + "\n";
        let second = "b".repeat(30) + "\n";
        let third = "c".repeat(30) + "\n";
        append(&log, 64, &first).unwrap();
        append(&log, 64, &second).unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            first.clone() + &second
        );
        append(&log, 64, &third).unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), third);
        assert_eq!(
            std::fs::read_to_string(older(&log)).unwrap(),
            first + &second
        );
        assert_eq!(older(&log), dir.path().join("activity.old.log"));
    }

    #[test]
    fn nothing_is_recorded_while_off() {
        let dir = tempfile::tempdir().unwrap();
        with_log(None, || {
            record(&Event::Read {
                path: Path::new("/designs/bracket.sc"),
            })
        });
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert_eq!(with_log(None, destination), None);
    }

    #[test]
    fn a_log_that_cannot_be_written_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the log's folder would be: neither the folder nor the log can be made.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, b"").unwrap();
        let log = blocked.join(FILE_NAME);
        with_log(Some(log.clone()), || {
            record(&Event::Read {
                path: Path::new("/designs/bracket.sc"),
            })
        });
        assert!(!log.exists());
    }

    #[test]
    fn a_log_folder_not_made_yet_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("out").join(FILE_NAME);
        with_log(Some(log.clone()), || {
            record(&Event::Read {
                path: Path::new("/designs/bracket.sc"),
            })
        });
        assert!(log.is_file());
    }

    #[test]
    fn the_test_choice_is_restored() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        with_log(Some(log.clone()), || {
            with_log(None, || assert_eq!(destination(), None));
            assert_eq!(destination(), Some(log.clone()));
        });
    }

    #[cfg(unix)]
    fn shell(script: &str) -> Child {
        crate::background_command("sh")
            .args(["-c", script])
            .spawn()
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_process_records_its_start_and_end_once() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        let pid = with_log(Some(log.clone()), || {
            let mut process = Process::started(shell("exit 3"), Path::new("/bin/sh"), "test it");
            let pid = process.id();
            let status = process.wait().unwrap();
            assert_eq!(status.code(), Some(3));
            drop(process);
            pid
        });
        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].ends_with(&format!("process start: sh (pid {pid}) to test it")));
        assert!(lines[1].ends_with(&format!(
            "process end: sh (pid {pid}) to test it: exit code 3"
        )));
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_process_says_dutchman_stopped_it() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        with_log(Some(log.clone()), || {
            let mut process = Process::started(shell("sleep 30"), Path::new("sh"), "wait");
            assert!(process.try_wait().unwrap().is_none());
            process.kill().unwrap();
            let _ = process.wait();
        });
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.contains(": stopped by Dutchman\n"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_process_dropped_unwatched_still_ends_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(FILE_NAME);
        with_log(Some(log.clone()), || {
            let mut child = shell("exit 0");
            let _ = child.wait();
            drop(Process::started(child, Path::new("sh"), "leave it"));
            Process::start_failed(
                Path::new("/nowhere/tool"),
                "run a missing tool",
                &std::io::Error::from(std::io::ErrorKind::NotFound),
            );
        });
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains(": no longer watched\n"), "{text}");
        assert!(
            text.contains("process did not start: tool to run a missing tool: "),
            "{text}"
        );
        assert!(!text.contains("/nowhere"), "{text}");
    }
}
