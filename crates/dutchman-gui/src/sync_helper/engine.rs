//! Runs the sync engine for every folder the shared state asks for, and turns what it reports
//! into notifications and "last checked" times.
//!
//! The engine itself is `dutchman::sync::watch`; [`Engine`] is the seam the tests replace.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use dutchman::sync::{Observed, Observer, Status, WatchSettings};
use dutchman::sync_state::{self, Folder, State};

use crate::i18n::{self, Locale, Text};

/// What an engine tells the supervisor about a folder.
pub enum Event {
    /// A design's outcome.
    Design(Observed),
    /// The folder was looked at.
    Scanned,
    /// The engine could not run for the folder (it is not a folder, the conversion program is
    /// missing); the folder is not watched until it is turned off and on again.
    Broken(String),
}

/// Watches one folder of converted designs.
pub trait Engine: Send + Sync + 'static {
    /// Converts the folder's source folder into it where it has no design yet, so a folder
    /// chosen for the first time has link records to watch. Stops early when `stop` is set.
    fn prepare(&self, folder: &Folder, stop: &AtomicBool, events: &mut dyn FnMut(Event));
    /// Watches `folder` until `stop` is set. While `auto_update` is off a changed source is
    /// reported and left alone.
    fn watch(
        &self,
        folder: &Path,
        auto_update: &AtomicBool,
        stop: &AtomicBool,
        events: &mut dyn FnMut(Event),
    );
}

/// Shows the user a message outside any window.
pub trait Notifier: Send + Sync + 'static {
    fn notify(&self, title: &str, body: &str);
}

/// The engine as `dutchman sync --watch` runs it.
pub struct RealEngine {
    pub settings: WatchSettings,
}

struct Forward<'a> {
    auto_update: &'a AtomicBool,
    events: &'a mut dyn FnMut(Event),
    folder: &'a Path,
}

impl Observer for Forward<'_> {
    fn auto_update(&self) -> bool {
        self.auto_update.load(Ordering::Relaxed)
    }
    fn updating(&mut self, design: &Path, percent: u8) {
        sync_state::log_if_failed(
            sync_state::update(|state| {
                if let Some(folder) = state.folder_mut(self.folder) {
                    if let Some(d) = folder.designs.iter_mut().find(|d| d.design == design) {
                        d.status = "updating".to_owned();
                        d.percent = percent;
                    } else {
                        folder.designs.push(dutchman::sync_state::DesignStatus {
                            design: design.to_path_buf(),
                            status: "updating".to_owned(),
                            percent,
                            ..Default::default()
                        });
                    }
                }
            }),
            "a design's progress",
        );
    }
    fn requested(&self, design: &Path) -> bool {
        sync_state::read()
            .folders
            .iter()
            .find(|f| sync_state::same_folder(&f.output, self.folder))
            .is_some_and(|f| {
                f.designs
                    .iter()
                    .any(|d| d.design == design && d.update_requested)
            })
    }
    fn event(&mut self, observed: Observed) {
        (self.events)(Event::Design(observed));
    }
    fn scanned(&mut self) {
        (self.events)(Event::Scanned);
    }
}

impl Engine for RealEngine {
    fn prepare(&self, folder: &Folder, stop: &AtomicBool, events: &mut dyn FnMut(Event)) {
        let Some(source) = folder.source.as_ref().filter(|source| source.is_dir()) else {
            return;
        };
        // Select before conversion: legacy no-clobber may reuse owned outputs.
        // With Auto-update off, even the startup pass must leave sources alone.
        if !folder.auto_update {
            return;
        }
        let plan = dutchman::batch::plan_sync(std::slice::from_ref(source), &folder.output);
        for job in plan.jobs {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if dutchman::sync::is_onshape(&job.input) {
                continue;
            }
            // An unreadable output is also kept; only a definite absence is safe.
            if !matches!(job.output.try_exists(), Ok(false)) {
                continue;
            }
            if let Some(parent) = job.output.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    events(Event::Broken(super::say(
                        Text::SyncEngineOutputFolder,
                        &[("reason", &e.to_string())],
                    )));
                    return;
                }
            }
            let mut command = dutchman_core::background_command(&self.settings.program);
            command
                .arg("convert")
                .arg(&job.input)
                .arg(&job.output)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            dutchman_core::activity::pass_on(&mut command);
            let mut child = match dutchman_core::activity::Process::from_spawn(
                command.spawn(),
                &self.settings.program,
                "convert a design for Sync",
            ) {
                Ok(child) => child,
                Err(e) => {
                    events(Event::Broken(super::say(
                        Text::SyncEngineConverter,
                        &[("reason", &e.to_string())],
                    )));
                    return;
                }
            };
            loop {
                match child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if stop.load(Ordering::Relaxed) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        }
    }

    fn watch(
        &self,
        folder: &Path,
        auto_update: &AtomicBool,
        stop: &AtomicBool,
        events: &mut dyn FnMut(Event),
    ) {
        let mut observer = Forward {
            auto_update,
            events,
            folder,
        };
        if let Err(why) = dutchman::sync::watch(folder, &self.settings, stop, &mut observer) {
            (observer.events)(Event::Broken(why));
        }
    }
}

/// The notification for a design's outcome, if it deserves one: its title and body.
pub(crate) fn describe(locale: Locale, observed: &Observed) -> Option<(String, String)> {
    let name = observed
        .design
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let name = name.as_str();
    match observed.status {
        Status::Updated => Some((
            i18n::text(locale, Text::SyncNotifyUpdatedTitle).to_owned(),
            i18n::format(locale, Text::SyncNotifyUpdatedBody, &[("name", name)]),
        )),
        Status::Failed => Some((
            i18n::text(locale, Text::SyncNotifyFailedTitle).to_owned(),
            i18n::format(
                locale,
                Text::SyncNotifyFailedBody,
                &[
                    ("name", name),
                    ("reason", first_line(locale, &observed.message)),
                ],
            ),
        )),
        Status::Changed => Some((
            i18n::text(locale, Text::SyncNotifyChangedTitle).to_owned(),
            i18n::format(locale, Text::SyncNotifyChangedBody, &[("name", name)]),
        )),
        Status::Unchanged | Status::SourceMissing | Status::Onshape => None,
    }
}

/// The notification for a folder the engine cannot watch: its title and body.
fn cannot_watch(locale: Locale, folder: &Path, why: &str) -> (String, String) {
    let folder = folder.display().to_string();
    (
        i18n::text(locale, Text::SyncNotifyCannotWatchTitle).to_owned(),
        i18n::format(
            locale,
            Text::SyncNotifyCannotWatchBody,
            &[("folder", folder.as_str()), ("reason", why)],
        ),
    )
}

fn first_line(locale: Locale, message: &str) -> &str {
    let line = message.lines().next().unwrap_or_default().trim();
    line.strip_suffix('.').unwrap_or(if line.is_empty() {
        i18n::text(locale, Text::SyncNotifyFailedNoReason)
    } else {
        line
    })
}

/// `time` as RFC 3339 in UTC, to the second: `2026-11-22T09:30:00Z`.
pub fn rfc3339(time: SystemTime) -> String {
    let secs = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX / 2));
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

struct Running {
    stop: Arc<AtomicBool>,
    auto_update: Arc<AtomicBool>,
    join: JoinHandle<()>,
}

/// Keeps one engine thread per watched folder, as the state asks.
pub struct Supervisor {
    engine: Arc<dyn Engine>,
    notifier: Arc<dyn Notifier>,
    state_path: Option<PathBuf>,
    running: BTreeMap<PathBuf, Running>,
    /// English until the app has a language setting.
    locale: Locale,
    activity: Arc<Activity>,
}

/// What the folder threads are doing, for the usage statistics sender: it waits for idle and
/// sends after a batch of regenerations has finished.
#[derive(Default)]
struct Activity {
    /// Folder threads inside their first conversion pass.
    preparing: AtomicUsize,
    /// A design was regenerated (or failed to be) since the last look.
    regenerated: AtomicBool,
}

impl Supervisor {
    /// `state_path` is where "last checked" is written; `None` writes nothing.
    pub fn new(
        engine: Arc<dyn Engine>,
        notifier: Arc<dyn Notifier>,
        state_path: Option<PathBuf>,
    ) -> Self {
        Self {
            engine,
            notifier,
            state_path,
            running: BTreeMap::new(),
            locale: Locale::default(),
            activity: Arc::new(Activity::default()),
        }
    }

    /// No folder is in its first conversion pass. A regeneration of a watched design is seen
    /// in the shared state as an `updating` design.
    pub fn idle(&self, state: &State) -> bool {
        self.activity.preparing.load(Ordering::Relaxed) == 0
            && !state
                .folders
                .iter()
                .any(|f| f.designs.iter().any(|d| d.status == "updating"))
    }

    /// Whether designs were regenerated since the last call.
    pub fn take_regenerated(&self) -> bool {
        self.activity.regenerated.swap(false, Ordering::Relaxed)
    }

    /// The folders being watched.
    pub fn watching(&self) -> Vec<&Path> {
        self.running.keys().map(PathBuf::as_path).collect()
    }

    /// Starts the folders `state` turns on, stops the ones it turns off (all, when paused) and
    /// hands each running folder its current auto-update setting.
    pub fn reconcile(&mut self, state: &State) {
        let wanted: BTreeMap<&Path, &Folder> = if state.paused {
            BTreeMap::new()
        } else {
            state.enabled().map(|f| (f.output.as_path(), f)).collect()
        };
        let gone: Vec<PathBuf> = self
            .running
            .keys()
            .filter(|path| !wanted.contains_key(path.as_path()))
            .cloned()
            .collect();
        for path in gone {
            if let Some(running) = self.running.remove(&path) {
                running.stop.store(true, Ordering::Relaxed);
                // The thread ends within a scan; it is not waited for here.
                drop(running.join);
            }
        }
        for (path, folder) in wanted {
            if let Some(running) = self.running.get(path) {
                running
                    .auto_update
                    .store(folder.auto_update, Ordering::Relaxed);
                continue;
            }
            let running = self.start(folder);
            self.running.insert(path.to_path_buf(), running);
        }
    }

    fn start(&self, folder: &Folder) -> Running {
        let stop = Arc::new(AtomicBool::new(false));
        let auto_update = Arc::new(AtomicBool::new(folder.auto_update));
        let (engine, notifier) = (Arc::clone(&self.engine), Arc::clone(&self.notifier));
        let (stop_flag, auto_flag) = (Arc::clone(&stop), Arc::clone(&auto_update));
        let (folder, state_path) = (folder.clone(), self.state_path.clone());
        let locale = self.locale;
        let activity = Arc::clone(&self.activity);
        let join = std::thread::spawn(move || {
            let checked = Mutex::new(None::<Instant>);
            let mut events = |event: Event| match event {
                Event::Design(observed) => {
                    if matches!(observed.status, Status::Updated | Status::Failed) {
                        activity.regenerated.store(true, Ordering::Relaxed);
                    }
                    if let Some((title, body)) = describe(locale, &observed) {
                        notifier.notify(&title, &body);
                    }
                    if let Some(path) = &state_path {
                        let _ = publish(path, &folder.output, &observed);
                    }
                    record_checked(&state_path, &folder.output, &checked, true);
                }
                Event::Scanned => record_checked(&state_path, &folder.output, &checked, false),
                Event::Broken(why) => {
                    let (title, body) = cannot_watch(locale, &folder.output, &why);
                    notifier.notify(&title, &body);
                }
            };
            activity.preparing.fetch_add(1, Ordering::Relaxed);
            engine.prepare(&folder, &stop_flag, &mut events);
            activity.preparing.fetch_sub(1, Ordering::Relaxed);
            if !stop_flag.load(Ordering::Relaxed) {
                engine.watch(&folder.output, &auto_flag, &stop_flag, &mut events);
            }
        });
        Running {
            stop,
            auto_update,
            join,
        }
    }

    /// Stops every folder and waits for the threads to end.
    pub fn stop_all(&mut self) {
        for running in self.running.values() {
            running.stop.store(true, Ordering::Relaxed);
        }
        for (_, running) in std::mem::take(&mut self.running) {
            let _ = running.join.join();
        }
    }
}

/// Stable per-design names keep equal filenames in different folders separate.
fn report_path(state_file: &Path, design: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(design.as_os_str().as_encoded_bytes());
    state_file
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("sync-reports")
        .join(format!(
            "{}.json",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ))
}

/// Reports live in Dutchman's private state folder and are replaced atomically.
fn write_report(path: &Path, report: &serde_json::Value) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or("cannot find the Sync report folder")?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("cannot create the Sync report folder: {e}"))?;
    let bytes = serde_json::to_vec_pretty(report).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    temp.write_all(&bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|e| format!("cannot write the Sync report: {e}"))?;
    temp.persist(path)
        .map_err(|e| format!("cannot replace the Sync report: {}", e.error))?;
    Ok(())
}

/// Publishes an outcome without overwriting folder controls.
fn publish(path: &Path, output: &Path, observed: &Observed) -> Result<(), String> {
    let record = std::fs::read(dutchman::link::path_for(&observed.design))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    if record.is_none() {
        return Ok(());
    }
    let source = record
        .as_ref()
        .and_then(|r| r.pointer("/source/path"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let extension = Path::new(source)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("CAD")
        .to_ascii_lowercase();
    let program = match extension.as_str() {
        "f3d" | "f3z" => "Fusion",
        "sldprt" | "sldasm" => "SolidWorks",
        "par" | "psm" | "asm" => "Solid Edge",
        "fcstd" => "FreeCAD",
        "ipt" | "iam" => "Inventor",
        "onshape-bundle" => "Onshape",
        _ => &extension,
    }
    .to_owned();
    let report_file = report_path(path, &observed.design);
    let report = if let Some(report) = &observed.report {
        // Failure to save the explanation must not hide the failed outcome.
        write_report(&report_file, report)
            .ok()
            .map(|()| report_file)
    } else {
        if matches!(observed.status, Status::Updated | Status::Unchanged) {
            // Delete only our derived path, never a path supplied by the state file.
            let _ = std::fs::remove_file(&report_file);
        }
        None
    };
    sync_state::update_at(path, |state| {
        if let Some(folder) = state.folder_mut(output) {
            let status = match observed.status {
                Status::Updated | Status::Unchanged => "up_to_date",
                Status::Changed => "changed",
                Status::Onshape => "onshape",
                Status::Failed => "failed",
                Status::SourceMissing => "missing",
            };
            let entry = dutchman::sync_state::DesignStatus {
                design: observed.design.clone(),
                program,
                status: status.to_owned(),
                percent: 100,
                report,
                update_requested: false,
            };
            if let Some(old) = folder
                .designs
                .iter_mut()
                .find(|d| d.design == observed.design)
            {
                *old = entry;
            } else {
                folder.designs.push(entry);
            }
        }
    })
}

/// How often "last checked" is written when nothing else happened: the state file is shared,
/// so it is not rewritten at every scan.
const CHECKED_EVERY: Duration = Duration::from_secs(30);

fn record_checked(
    state_path: &Option<PathBuf>,
    output: &Path,
    last: &Mutex<Option<Instant>>,
    force: bool,
) {
    let Some(path) = state_path else { return };
    let Ok(mut last) = last.lock() else { return };
    if !force && last.is_some_and(|at| at.elapsed() < CHECKED_EVERY) {
        return;
    }
    *last = Some(Instant::now());
    let entries = dutchman::sync::scan(output);
    sync_state::log_if_failed(
        sync_state::update_at(path, |state| {
            if let Some(folder) = state.folder_mut(output) {
                folder.designs.retain(|design| {
                    entries.iter().any(|entry| {
                        !entry.source.as_os_str().is_empty() && entry.output == design.design
                    })
                });
            }
        }),
        "the folder's designs",
    );
    sync_state::log_if_failed(
        sync_state::update_at(path, |state| {
            if let Some(folder) = state.folder_mut(output) {
                folder.last_checked = Some(rfc3339(SystemTime::now()));
            }
        }),
        "the folder's last check time",
    );
}

#[cfg(test)]
pub mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use std::sync::mpsc::{channel, Sender};

    #[test]
    fn startup_never_converts_an_onshape_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("cad");
        let output = dir.path().join("out");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(
            source.join("snapshot.onshape-bundle"),
            b"synthetic placeholder",
        )
        .unwrap();
        let folder = Folder {
            source: Some(source),
            output: output.clone(),
            auto_update: true,
            enabled: true,
            last_checked: None,
            designs: Vec::new(),
        };
        let engine = RealEngine {
            settings: WatchSettings::new(dir.path().join("must-not-run")),
        };
        engine.prepare(&folder, &AtomicBool::new(false), &mut |_| {
            panic!("startup tried to launch the converter")
        });
        assert_eq!(std::fs::read_dir(output).unwrap().count(), 0);
    }

    #[test]
    fn real_engine_restart_preserves_existing_designs_and_selects_new_sources() {
        let Some(program) = std::env::var_os("DUTCHMAN_SYNC_TEST_PROGRAM") else {
            // The batched lane runner supplies the real CLI.
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("cad");
        let output = dir.path().join("out");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&output).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../dutchman-core/tests/fixtures");
        let input = source.join("existing.f3d");
        std::fs::copy(fixture.join("generated_unit_cube.f3d"), &input).unwrap();
        let mut folder = Folder {
            source: Some(source.clone()),
            output: output.clone(),
            auto_update: true,
            enabled: true,
            last_checked: None,
            designs: Vec::new(),
        };
        let engine = RealEngine {
            settings: WatchSettings::new(PathBuf::from(program)),
        };
        let stop = AtomicBool::new(false);
        let mut events = |_| {};
        engine.prepare(&folder, &stop, &mut events);
        let design = output.join("existing.sc");
        let before = std::fs::read(&design).unwrap();
        let record = std::fs::read(output.join("existing.link.json")).unwrap();
        std::fs::write(&input, b"changed source").unwrap();
        std::fs::copy(
            fixture.join("generated_unit_cube.f3d"),
            source.join("new.f3d"),
        )
        .unwrap();
        folder.auto_update = false;
        engine.prepare(&folder, &stop, &mut events);
        assert_eq!(std::fs::read(&design).unwrap(), before);
        assert_eq!(
            std::fs::read(output.join("existing.link.json")).unwrap(),
            record
        );
        assert!(!output.join("new.sc").exists());
        folder.auto_update = true;
        engine.prepare(&folder, &stop, &mut events);
        assert!(output.join("new.sc").is_file());
        assert_eq!(std::fs::read(&design).unwrap(), before);
        assert_eq!(
            std::fs::read(output.join("existing.link.json")).unwrap(),
            record
        );
    }

    /// What a fake engine was asked.
    #[derive(Debug, PartialEq, Eq)]
    pub enum Call {
        Prepare(PathBuf),
        Watch(PathBuf),
    }

    /// An engine that says what it was asked and replays canned events.
    pub struct Fake {
        pub calls: Sender<Call>,
        pub script: Vec<Observed>,
        pub auto_seen: Sender<(PathBuf, bool)>,
    }

    impl Engine for Fake {
        fn prepare(&self, folder: &Folder, _stop: &AtomicBool, _events: &mut dyn FnMut(Event)) {
            let _ = self.calls.send(Call::Prepare(folder.output.clone()));
        }
        fn watch(
            &self,
            folder: &Path,
            auto_update: &AtomicBool,
            stop: &AtomicBool,
            events: &mut dyn FnMut(Event),
        ) {
            let _ = self.calls.send(Call::Watch(folder.to_path_buf()));
            for observed in &self.script {
                events(Event::Design(observed.clone()));
            }
            events(Event::Scanned);
            let _ = self
                .auto_seen
                .send((folder.to_path_buf(), auto_update.load(Ordering::Relaxed)));
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    pub struct Recorder(pub Mutex<Sender<(String, String)>>);

    impl Notifier for Recorder {
        fn notify(&self, title: &str, body: &str) {
            if let Ok(sender) = self.0.lock() {
                let _ = sender.send((title.to_owned(), body.to_owned()));
            }
        }
    }

    fn observed(name: &str, status: Status, message: &str) -> Observed {
        Observed {
            design: PathBuf::from("/out").join(name),
            status,
            message: message.to_owned(),
            report: None,
        }
    }

    fn state(folders: &[(&str, bool, bool)], paused: bool) -> State {
        let mut state = State {
            paused,
            ..State::default()
        };
        for (output, auto_update, enabled) in folders {
            state.folders.push(Folder {
                output: PathBuf::from(output),
                source: None,
                auto_update: *auto_update,
                enabled: *enabled,
                last_checked: None,
                designs: Vec::new(),
            });
        }
        state
    }

    struct Rig {
        supervisor: Supervisor,
        calls: std::sync::mpsc::Receiver<Call>,
        auto: std::sync::mpsc::Receiver<(PathBuf, bool)>,
        notes: std::sync::mpsc::Receiver<(String, String)>,
    }

    fn rig(script: Vec<Observed>, state_path: Option<PathBuf>) -> Rig {
        let (calls_tx, calls) = channel();
        let (auto_tx, auto) = channel();
        let (notes_tx, notes) = channel();
        let engine = Arc::new(Fake {
            calls: calls_tx,
            script,
            auto_seen: auto_tx,
        });
        let notifier = Arc::new(Recorder(Mutex::new(notes_tx)));
        Rig {
            supervisor: Supervisor::new(engine, notifier, state_path),
            calls,
            auto,
            notes,
        }
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn enabled_folders_are_prepared_then_watched_and_others_are_not() {
        let mut rig = rig(Vec::new(), None);
        rig.supervisor
            .reconcile(&state(&[("/a", true, true), ("/b", true, false)], false));
        assert_eq!(
            rig.calls.recv_timeout(WAIT).unwrap(),
            Call::Prepare("/a".into())
        );
        assert_eq!(
            rig.calls.recv_timeout(WAIT).unwrap(),
            Call::Watch("/a".into())
        );
        assert_eq!(rig.supervisor.watching(), [Path::new("/a")]);
        rig.supervisor.stop_all();
        assert!(rig.calls.try_recv().is_err());
    }

    #[test]
    fn auto_update_off_is_passed_to_the_engine_and_changes_apply_while_running() {
        let mut rig = rig(Vec::new(), None);
        rig.supervisor
            .reconcile(&state(&[("/a", false, true)], false));
        assert_eq!(rig.auto.recv_timeout(WAIT).unwrap(), ("/a".into(), false));
        rig.supervisor
            .reconcile(&state(&[("/a", true, true)], false));
        let flag = rig.supervisor.running.get(Path::new("/a")).unwrap();
        assert!(flag.auto_update.load(Ordering::Relaxed));
        rig.supervisor.stop_all();
    }

    #[test]
    fn pausing_stops_every_folder_and_resuming_starts_them_again() {
        let mut rig = rig(Vec::new(), None);
        let folders = [("/a", true, true), ("/b", true, true)];
        rig.supervisor.reconcile(&state(&folders, false));
        assert_eq!(rig.supervisor.watching().len(), 2);
        rig.supervisor.reconcile(&state(&folders, true));
        assert!(rig.supervisor.watching().is_empty());
        rig.supervisor.reconcile(&state(&folders, false));
        assert_eq!(rig.supervisor.watching().len(), 2);
        rig.supervisor.stop_all();
        assert!(rig.supervisor.watching().is_empty());
    }

    #[test]
    fn updates_and_failures_notify_and_the_rest_stay_quiet() {
        let script = vec![
            observed("a.sc", Status::Unchanged, ""),
            observed("b.sc", Status::Updated, ""),
            observed(
                "c.sc",
                Status::Failed,
                "cannot read the source.\nsecond line",
            ),
            observed("d.sc", Status::Changed, ""),
            observed("e.sc", Status::SourceMissing, "x not found"),
        ];
        let mut rig = rig(script, None);
        rig.supervisor
            .reconcile(&state(&[("/a", true, true)], false));
        let updated = rig.notes.recv_timeout(WAIT).unwrap();
        assert_eq!(updated.0, "Design updated");
        assert!(updated.1.contains("b.sc"));
        let failed = rig.notes.recv_timeout(WAIT).unwrap();
        assert_eq!(failed.0, "Update failed");
        assert_eq!(
            failed.1,
            "c.sc: cannot read the source. The previous design is kept."
        );
        let changed = rig.notes.recv_timeout(WAIT).unwrap();
        assert_eq!(changed.0, "Source changed");
        assert!(changed.1.contains("Auto-update is off"));
        rig.supervisor.stop_all();
        assert!(rig.notes.try_recv().is_err());
    }

    #[test]
    fn notifications_come_from_the_catalog_and_fall_back_to_english_for_a_pending_locale() {
        let english = |status, message| describe(Locale::En, &observed("a.sc", status, message));
        assert_eq!(
            english(Status::Updated, ""),
            Some((
                "Design updated".to_owned(),
                "a.sc was converted again.".to_owned()
            ))
        );
        assert_eq!(
            english(Status::Failed, ""),
            Some((
                "Update failed".to_owned(),
                "a.sc: the conversion failed. The previous design is kept.".to_owned()
            ))
        );
        assert_eq!(
            english(Status::Changed, ""),
            Some((
                "Source changed".to_owned(),
                "The source of a.sc changed. Auto-update is off, so it was not converted."
                    .to_owned()
            ))
        );
        assert_eq!(
            cannot_watch(Locale::En, Path::new("/out"), "no such folder"),
            (
                "Dutchman Sync cannot watch a folder".to_owned(),
                format!("{}: no such folder", Path::new("/out").display())
            )
        );
        for status in [
            Status::Updated,
            Status::Failed,
            Status::Changed,
            Status::Unchanged,
        ] {
            let note = observed("a.sc", status, "cannot read the source.");
            assert_eq!(
                describe(Locale::Pending, &note),
                describe(Locale::En, &note)
            );
        }
        assert_eq!(
            cannot_watch(Locale::Pending, Path::new("/out"), "x"),
            cannot_watch(Locale::En, Path::new("/out"), "x")
        );
    }

    #[test]
    fn a_scan_records_last_checked_in_the_shared_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(sync_state::FILE_NAME);
        let on = state(&[("/a", true, true)], false);
        sync_state::write_to(&path, &on).unwrap();
        let mut rig = rig(Vec::new(), Some(path.clone()));
        rig.supervisor.reconcile(&on);
        rig.auto.recv_timeout(WAIT).unwrap();
        rig.supervisor.stop_all();
        let after = sync_state::read_from(&path);
        let checked = after.folders.first().unwrap().last_checked.clone().unwrap();
        assert!(checked.ends_with('Z') && checked.len() == 20, "{checked}");
        assert!(after.folders.first().unwrap().enabled);
    }

    fn write_link_record(design: &Path) {
        std::fs::write(
            dutchman::link::path_for(design),
            serde_json::json!({
                "schema": dutchman::link::SCHEMA,
                "source": {"path": "example.f3d"},
                "output": {"file": "example.sc"}
            })
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn publishing_preserves_controls_and_replaces_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(sync_state::FILE_NAME);
        let mut state = State::default();
        state.add_folder(dir.path().into(), None);
        state.folders[0].auto_update = false;
        sync_state::write_to(&file, &state).unwrap();
        let mut event = observed("example.sc", Status::Changed, "");
        event.design = dir.path().join("example.sc");
        write_link_record(&event.design);
        publish(&file, dir.path(), &event).unwrap();
        event.status = Status::SourceMissing;
        publish(&file, dir.path(), &event).unwrap();
        let state = sync_state::read_from(&file);
        assert!(!state.folders[0].auto_update);
        assert_eq!(state.folders[0].designs.len(), 1);
        assert_eq!(state.folders[0].designs[0].status, "missing");
    }

    #[test]
    fn a_report_write_failure_does_not_hide_the_failed_status() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(sync_state::FILE_NAME);
        let mut state = State::default();
        state.add_folder(dir.path().into(), None);
        sync_state::write_to(&file, &state).unwrap();
        let mut event = observed("example.sc", Status::Failed, "Cannot write the design");
        event.design = dir.path().join("example.sc");
        write_link_record(&event.design);
        std::fs::write(dir.path().join("sync-reports"), b"blocked").unwrap();
        event.report = Some(serde_json::json!({"ok": false}));
        publish(&file, dir.path(), &event).unwrap();
        let state = sync_state::read_from(&file);
        assert_eq!(state.folders[0].designs[0].status, "failed");
        assert!(state.folders[0].designs[0].report.is_none());
    }

    #[test]
    fn reports_stay_in_state_folder_and_are_removed_after_success() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("designs");
        std::fs::create_dir(&output).unwrap();
        let file = dir.path().join("config").join(sync_state::FILE_NAME);
        let mut state = State::default();
        state.add_folder(output.clone(), None);
        sync_state::write_to(&file, &state).unwrap();
        let mut event = observed("example.sc", Status::Failed, "Cannot update");
        event.design = output.join("example.sc");
        write_link_record(&event.design);
        let neighbor = event.design.with_extension("sync-report.json");
        std::fs::write(&neighbor, b"user file").unwrap();
        event.report = Some(serde_json::json!({"ok": false}));
        publish(&file, &output, &event).unwrap();
        let report = sync_state::read_from(&file).folders[0].designs[0]
            .report
            .clone()
            .unwrap();
        assert_eq!(report, report_path(&file, &event.design));
        assert!(report.starts_with(file.parent().unwrap()));
        assert_ne!(report, report_path(&file, &output.join("other/example.sc")));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&report).unwrap()).unwrap(),
            event.report.clone().unwrap()
        );
        event.report = Some(serde_json::json!({"ok": false, "retry": true}));
        publish(&file, &output, &event).unwrap();
        assert_eq!(
            std::fs::read_dir(report.parent().unwrap()).unwrap().count(),
            1
        );
        event.status = Status::Unchanged;
        event.report = None;
        publish(&file, &output, &event).unwrap();
        assert!(!report.exists());
        assert!(sync_state::read_from(&file).folders[0].designs[0]
            .report
            .is_none());
        assert_eq!(std::fs::read(neighbor).unwrap(), b"user file");
    }

    #[test]
    fn times_are_rfc3339_utc() {
        let at = |secs| SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        assert_eq!(rfc3339(at(0)), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(at(951_782_400)), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(at(1_795_339_800)), "2026-11-22T09:30:00Z");
    }
}
