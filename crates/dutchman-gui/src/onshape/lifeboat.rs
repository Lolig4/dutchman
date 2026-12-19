//! Local requester for CAD Lifeboat job protocol 1. No Onshape requests are made here: Dutchman
//! writes a job file, reads the status file CAD Lifeboat keeps, and may start the CAD Lifeboat program.
use crate::fusion_export::{agent, job};
use crate::i18n::{self, Locale, Text};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Where to get CAD Lifeboat. Used nowhere else.
pub const LIFEBOAT_DOWNLOAD_URL: &str = "https://github.com/cad-lifeboat/lifeboat/releases/latest";

/// CAD Lifeboat's agent file and job folder, under `~/.cad-export`.
const AGENT_FILE: &str = "agents/lifeboat-onshape.json";
const JOBS: &str = "onshape-jobs";

/// The document id and the link's own tab (`/e/<id>`), when it has one, of a document link.
pub fn source(link: &str) -> Result<(String, Option<String>), String> {
    let link = link.trim();
    let has_element = link.contains("/e/");
    let parsed = dutchman::onshape::DocumentUrl::parse(
        &if has_element {
            link.to_owned()
        } else {
            format!("{}/e/{}", link.trim_end_matches('/'), "0".repeat(24))
        },
        None,
    )
    .map_err(|e| e.message)?;
    Ok((parsed.document, has_element.then_some(parsed.element)))
}

/// Whether CAD Lifeboat is open: a fresh agent file (updated under 60 s ago), or an older one
/// whose process still runs.
pub fn present(cad: &Path) -> bool {
    present_at(cad, agent::now_secs(), &agent::pid_alive_system)
}

fn present_at(cad: &Path, now: i64, pid_alive: &dyn Fn(u32) -> bool) -> bool {
    let Ok(Some(text)) = agent::read_small(&cad.join(AGENT_FILE), agent::SMALL_FILE) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    if v.get("exporter").and_then(Value::as_str) != Some("lifeboat-onshape")
        || v.get("protocol").and_then(Value::as_u64) != Some(1)
    {
        return false;
    }
    let fresh = v
        .get("updated")
        .and_then(Value::as_str)
        .and_then(agent::parse_time)
        .is_some_and(|t| now.abs_diff(t) < agent::HEARTBEAT_SECS.unsigned_abs());
    fresh
        || v.get("pid")
            .and_then(Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .is_some_and(|pid| pid != 0 && pid_alive(pid))
}

/// A random version 4 UUID, the suggested job id.
fn uuid_v4() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| {
        i18n::format(
            Locale::default(),
            Text::OnshapeLifeboatJobIdFailed,
            &[("reason", &e.to_string())],
        )
    })?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] = b;
    Ok(format!(
        "{a:02x}{b:02x}{c:02x}{d:02x}-{e:02x}{f:02x}-{g:02x}{h:02x}-{i:02x}{j:02x}-{k:02x}{l:02x}{m:02x}{n:02x}{o:02x}{p:02x}"
    ))
}

/// How long until `at` (Unix time) from `now`, in plain words: "in under a minute",
/// "in about 6 minutes", "in about 2 hours".
fn wait_words(locale: Locale, at: i64, now: i64) -> String {
    let left = at.saturating_sub(now);
    if left < 60 {
        i18n::text(locale, Text::OnshapeLifeboatWaitUnderMinute).to_owned()
    } else if left < 90 * 60 {
        let m = (left + 59) / 60;
        if m == 1 {
            i18n::text(locale, Text::OnshapeLifeboatWaitOneMinute).to_owned()
        } else {
            let minutes = m.to_string();
            i18n::format(
                locale,
                Text::OnshapeLifeboatWaitMinutes,
                &[("minutes", &minutes)],
            )
        }
    } else {
        let h = (left + 1800) / 3600;
        if h == 1 {
            i18n::text(locale, Text::OnshapeLifeboatWaitOneHour).to_owned()
        } else {
            let hours = h.to_string();
            i18n::format(locale, Text::OnshapeLifeboatWaitHours, &[("hours", &hours)])
        }
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Queued,
    Running,
    Paused,
    Done,
    Failed,
    Canceled,
}

/// Why a job failed or was canceled; a code this program does not know is `Error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    InvalidJob,
    UnsupportedProtocol,
    OutputUnwritable,
    Error,
    Canceled,
}

impl Reason {
    fn parse(code: Option<&str>) -> Self {
        match code {
            Some("invalid_job") => Self::InvalidJob,
            Some("unsupported_protocol") => Self::UnsupportedProtocol,
            Some("output_unwritable") => Self::OutputUnwritable,
            Some("canceled") => Self::Canceled,
            _ => Self::Error,
        }
    }

    fn words(self, locale: Locale) -> &'static str {
        i18n::text(
            locale,
            match self {
                Self::InvalidJob => Text::OnshapeLifeboatReasonInvalidJob,
                Self::UnsupportedProtocol => Text::OnshapeLifeboatReasonUnsupportedProtocol,
                Self::OutputUnwritable => Text::OnshapeLifeboatReasonOutputUnwritable,
                Self::Error => Text::OnshapeLifeboatReasonError,
                Self::Canceled => Text::OnshapeLifeboatReasonCanceled,
            },
        )
    }
}

/// One read of a job's status file.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: State,
    pub reason: Reason,
    pub message: String,
    pub done: u64,
    pub total: Option<u64>,
    /// When a paused export carries on, as a clock time on this computer.
    /// While paused: when CAD Lifeboat carries on by itself (Unix time).
    pub resumes: Option<i64>,
    pub saved: Vec<PathBuf>,
}

impl Status {
    fn parse(v: &Value, id: &str, locale: Locale) -> Result<Self, String> {
        if v.get("protocol").and_then(Value::as_u64) != Some(1)
            || v.get("id").and_then(Value::as_str) != Some(id)
        {
            return Err(i18n::text(locale, Text::OnshapeLifeboatStatusUnsupported).into());
        }
        let state = match v.get("state").and_then(Value::as_str) {
            Some("queued") => State::Queued,
            Some("running") => State::Running,
            Some("paused") => State::Paused,
            Some("done") => State::Done,
            Some("failed") => State::Failed,
            Some("canceled") => State::Canceled,
            _ => return Err(i18n::text(locale, Text::OnshapeLifeboatStatusUnknownState).into()),
        };
        let reason = if state == State::Canceled && v.get("reason").is_none_or(Value::is_null) {
            Reason::Canceled
        } else {
            Reason::parse(v.get("reason").and_then(Value::as_str))
        };
        Ok(Self {
            state,
            reason,
            message: v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            done: v
                .pointer("/progress/done")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            total: v.pointer("/progress/total").and_then(Value::as_u64),
            resumes: if state == State::Paused {
                v.get("paused_until")
                    .and_then(Value::as_str)
                    .and_then(agent::parse_time)
            } else {
                None
            },
            saved: v
                .get("saved")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect(),
        })
    }

    pub fn is_final(&self) -> bool {
        matches!(self.state, State::Done | State::Failed | State::Canceled)
    }

    /// The headline for the person, in plain words.
    pub fn headline(&self) -> String {
        self.headline_in(Locale::default(), unix_now())
    }

    /// The headline in `locale`, with a paused export's wait counted from `now` (Unix time).
    /// CAD Lifeboat's own message stays as it wrote it.
    fn headline_in(&self, locale: Locale, now: i64) -> String {
        let done = self.done.to_string();
        let text = |text| i18n::text(locale, text).to_owned();
        match self.state {
            State::Queued => text(Text::OnshapeLifeboatQueued),
            State::Running => match self.total {
                Some(total) => i18n::format(
                    locale,
                    Text::OnshapeLifeboatRunningOf,
                    &[("done", &done), ("total", &total.to_string())],
                ),
                None => i18n::format(locale, Text::OnshapeLifeboatRunning, &[("done", &done)]),
            },
            State::Paused => match self.resumes {
                Some(at) => i18n::format(
                    locale,
                    Text::OnshapeLifeboatPausedUntil,
                    &[("wait", &wait_words(locale, at, now))],
                ),
                None => text(Text::OnshapeLifeboatPaused),
            },
            State::Done => text(Text::OnshapeLifeboatDone),
            State::Failed => {
                if self.message.is_empty() {
                    self.reason.words(locale).into()
                } else {
                    format!("{} {}", self.reason.words(locale), self.message)
                }
            }
            State::Canceled => text(Text::OnshapeLifeboatCanceled),
        }
    }
}

/// The index of the saved bundle to open: the first whose tab is `element` when the link had
/// one, else the first. `None` when nothing was saved. `root_of` names a bundle's tab.
pub fn choose(
    bundles: &[PathBuf],
    element: Option<&str>,
    root_of: &dyn Fn(&Path) -> Option<String>,
) -> Option<usize> {
    if bundles.is_empty() {
        return None;
    }
    Some(
        element
            .and_then(|e| {
                bundles
                    .iter()
                    .position(|p| root_of(p).is_some_and(|root| root == e))
            })
            .unwrap_or(0),
    )
}

fn real_root(path: &Path) -> Option<String> {
    dutchman::onshape::bundle_design(path).map(|(_, root)| root)
}

#[derive(Default)]
pub struct Request {
    /// The `.cad-export` folder; `None` means the one under the home folder.
    pub cad: Option<PathBuf>,
    pub id: Option<String>,
    pub element: Option<String>,
    pub status: Option<Status>,
    pub error: Option<String>,
    /// The saved bundles of a finished job, and which one was opened by itself.
    pub saved: Vec<PathBuf>,
    pub chosen: Option<usize>,
    /// A bundle for the app to open now.
    pub pending: Option<PathBuf>,
    finished: bool,
    pub launch_failed: bool,
    /// Starts CAD Lifeboat; `None` runs the real program. Tests set their own.
    pub starter: Option<fn() -> std::io::Result<()>>,
}

impl Request {
    /// A request that keeps CAD Lifeboat's files under `cad` instead of the home folder.
    #[cfg(feature = "test-support")]
    pub fn in_folder(cad: PathBuf) -> Self {
        Self {
            cad: Some(cad),
            ..Self::default()
        }
    }

    pub fn active(&self) -> bool {
        self.id.is_some() && !self.finished
    }

    /// Whether CAD Lifeboat is open, by its agent file.
    fn lifeboat_open(&self) -> bool {
        self.cad
            .clone()
            .or_else(agent::cad_export_dir)
            .as_deref()
            .is_some_and(present)
    }

    /// Tries to start CAD Lifeboat; a failure shows the download link.
    pub fn start_lifeboat(&mut self) {
        let start = self.starter.unwrap_or(start);
        self.launch_failed = start().is_err();
    }

    /// Writes the job, which can wait for CAD Lifeboat, and starts CAD Lifeboat when it is not open.
    pub fn begin(&mut self, link: &str, root: &Path) -> Result<(), String> {
        self.submit(link, root)?;
        if !self.lifeboat_open() {
            self.start_lifeboat();
            if self.launch_failed {
                self.withdraw();
            }
        }
        Ok(())
    }

    /// Takes back the job after a failed start, so a retry leaves one job: removes
    /// `<id>.json` when CAD Lifeboat has not claimed it, else asks to cancel it.
    fn withdraw(&mut self) {
        let (Some(cad), Some(id)) = (&self.cad, self.id.take()) else {
            return;
        };
        let dir = cad.join(JOBS);
        if dir.join(format!("{id}.status.json")).exists() {
            let _ = job::cancel(&dir, &id);
        } else {
            let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
        }
    }

    /// Whether the job can still be stopped: queued (also while waiting for CAD Lifeboat to open),
    /// running or paused.
    pub fn stoppable(&self) -> bool {
        self.active()
            && match &self.status {
                Some(status) => {
                    matches!(status.state, State::Queued | State::Running | State::Paused)
                }
                None => true,
            }
    }

    pub fn submit(&mut self, link: &str, root: &Path) -> Result<(), String> {
        let (document, element) = source(link)?;
        let cad = self
            .cad
            .clone()
            .or_else(agent::cad_export_dir)
            .ok_or_else(|| i18n::text(Locale::default(), Text::OnshapeLifeboatNoHome).to_owned())?;
        let dir = cad.join(JOBS);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let id = uuid_v4()?;
        let value = json!({
            "protocol": 1,
            "id": id,
            "requested": job::iso_now(),
            "requester": format!("Dutchman {}", dutchman::BUILD_VERSION),
            "action": "export",
            "output_dir": root.join(document),
            "documents": [link.trim()],
            "step": true,
        });
        job::atomic_write(
            &dir,
            &format!("{id}.json"),
            &serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        *self = Self {
            cad: Some(cad),
            starter: self.starter,
            id: Some(id),
            element,
            ..Self::default()
        };
        Ok(())
    }

    /// Stop = create `<id>.cancel`.
    pub fn stop(&mut self) {
        if let (Some(cad), Some(id)) = (&self.cad, &self.id) {
            if let Err(e) = job::cancel(&cad.join(JOBS), id) {
                self.error = Some(e.to_string());
            }
        }
    }

    pub fn poll(&mut self) {
        self.poll_with(&real_root);
    }

    fn poll_with(&mut self, root_of: &dyn Fn(&Path) -> Option<String>) {
        if self.finished {
            return;
        }
        let (Some(cad), Some(id)) = (&self.cad, &self.id) else {
            return;
        };
        let read = agent::read_small(
            &cad.join(JOBS).join(format!("{id}.status.json")),
            agent::SMALL_FILE,
        )
        .and_then(|text| match text {
            None => Ok(None),
            Some(text) => serde_json::from_str::<Value>(&text)
                .map_err(|e| e.to_string())
                .and_then(|v| Status::parse(&v, id, Locale::default()))
                .map(Some),
        });
        match read {
            Err(e) => self.error = Some(e),
            Ok(None) => {}
            Ok(Some(status)) => {
                self.error = None;
                self.launch_failed = false;
                self.finished = status.is_final();
                if status.state == State::Done {
                    self.saved = status
                        .saved
                        .iter()
                        .filter(|p| super::is_bundle(p))
                        .cloned()
                        .collect();
                    self.chosen = choose(&self.saved, self.element.as_deref(), root_of);
                    self.pending = self.chosen.and_then(|i| self.saved.get(i).cloned());
                }
                self.status = Some(status);
            }
        }
    }

    /// The saved bundles that were not opened by themselves, each of which gets an Open button.
    pub fn others(&self) -> impl Iterator<Item = &PathBuf> {
        self.saved
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != self.chosen)
            .map(|(_, p)| p)
    }

    pub fn ui(&mut self, ui: &mut eframe::egui::Ui) {
        let locale = Locale::default();
        let tr = |text| i18n::text(locale, text);
        if self.id.is_some() && self.status.is_none() && !self.lifeboat_open() && !self.finished {
            ui.label(tr(Text::OnshapeLifeboatWaitingToOpen));
        }
        if self.launch_failed {
            ui.label(tr(Text::OnshapeLifeboatNotStarted));
            ui.hyperlink_to(tr(Text::OnshapeLifeboatDownload), LIFEBOAT_DOWNLOAD_URL);
        }
        if let Some(status) = &self.status {
            ui.label(status.headline());
            if !status.message.is_empty() && status.state != State::Failed {
                ui.small(&status.message);
            }
        }
        if self.stoppable() && ui.button(tr(Text::OnshapeLifeboatStop)).clicked() {
            self.stop();
        }
        let others: Vec<PathBuf> = self.others().cloned().collect();
        if !others.is_empty() {
            ui.label(tr(Text::OnshapeLifeboatMoreSaved));
        }
        for path in others {
            ui.horizontal(|ui| {
                ui.label(path.file_name().unwrap_or_default().to_string_lossy());
                if ui.button(tr(Text::OnshapeLifeboatOpen)).clicked() {
                    self.pending = Some(path.clone());
                }
            });
        }
        if let Some(e) = &self.error {
            ui.label(e);
        }
        if self.active() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
    }
}

/// CAD Lifeboat's bundle identifier, the same before and after the app took that name.
#[cfg(any(target_os = "macos", test))]
const BUNDLE_ID: &str = "io.github.cad-lifeboat.lifeboat";

/// The macOS `open` arguments to try in order: the bundle identifier first, then the app
/// names, current and from before the rename.
#[cfg(any(target_os = "macos", test))]
fn mac_open_args() -> [[&'static str; 2]; 3] {
    [
        ["-b", BUNDLE_ID],
        ["-a", "CAD Lifeboat"],
        ["-a", "Lifeboat"],
    ]
}

/// The per-user Windows installs to try in order, current and from before the rename.
#[cfg(any(windows, test))]
fn windows_exes(local_app_data: &Path) -> [PathBuf; 2] {
    [
        local_app_data.join("CAD Lifeboat").join("lifeboat.exe"),
        local_app_data.join("Lifeboat").join("lifeboat.exe"),
    ]
}

/// Opens the CAD Lifeboat app. It has no documented way to open at one page, so it opens as it
/// does when started from the system's menu.
pub(crate) fn start() -> std::io::Result<()> {
    const OPEN_LIFEBOAT: &str = "open CAD Lifeboat";
    #[cfg(target_os = "macos")]
    {
        // `open` waits only for the launch request and exits non-zero when no such app is
        // installed, so the next name is tried.
        for args in mac_open_args() {
            // visible: Open the app, file, folder or installer requested by the user.
            let mut command = dutchman_launcher::visible_command("open");
            command.args(args);
            if dutchman_core::activity::status(&mut command, OPEN_LIFEBOAT)
                .is_ok_and(|status| status.success())
            {
                return Ok(());
            }
        }
        Err(std::io::Error::other("CAD Lifeboat is not installed"))
    }
    #[cfg(windows)]
    {
        let base = PathBuf::from(
            std::env::var_os("LOCALAPPDATA")
                .ok_or_else(|| std::io::Error::other("LOCALAPPDATA is not set"))?,
        );
        let exe = windows_exes(&base)
            .into_iter()
            .find(|exe| exe.is_file())
            .ok_or_else(|| std::io::Error::other("CAD Lifeboat is not installed"))?;
        // visible: Open the app, file, folder or installer requested by the user.
        let mut command = dutchman_launcher::visible_command(exe);
        dutchman_core::activity::launch(&mut command, OPEN_LIFEBOAT)
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        // The binary keeps its name `lifeboat` under both app names.
        // visible: Open the app, file, folder or installer requested by the user.
        let mut command = dutchman_launcher::visible_command("lifeboat");
        dutchman_core::activity::launch(&mut command, OPEN_LIFEBOAT)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
    use super::*;
    const LINK: &str = "https://acme.onshape.com/documents/0123456789abcdef01234567/w/0123456789abcdef01234567/e/abcdef0123456789abcdef01";

    #[test]
    fn the_request_errors_keep_their_english_and_have_german() {
        for locale in [Locale::En, Locale::Pending, Locale::default()] {
            assert_eq!(
                i18n::format(
                    locale,
                    Text::OnshapeLifeboatJobIdFailed,
                    &[("reason", "no entropy")]
                ),
                "Cannot make a job id: no entropy"
            );
            assert_eq!(
                i18n::text(locale, Text::OnshapeLifeboatNoHome),
                "Set your home folder to use CAD Lifeboat."
            );
        }
        let german = i18n::format(
            Locale::De,
            Text::OnshapeLifeboatJobIdFailed,
            &[("reason", "no entropy")],
        );
        assert!(german.ends_with(": no entropy"), "{german}");
        assert_ne!(german, "Cannot make a job id: no entropy");
        let german = i18n::text(Locale::De, Text::OnshapeLifeboatNoHome);
        assert!(!german.is_empty());
        assert_ne!(german, "Set your home folder to use CAD Lifeboat.");
    }

    fn request(cad: &Path, link: &str) -> Request {
        let mut r = Request {
            cad: Some(cad.to_path_buf()),
            ..Request::default()
        };
        r.submit(link, cad).unwrap();
        r
    }

    fn write_status(cad: &Path, r: &Request, value: &Value) {
        job::atomic_write(
            &cad.join(JOBS),
            &format!("{}.status.json", r.id.as_ref().unwrap()),
            &serde_json::to_vec(value).unwrap(),
        )
        .unwrap();
    }

    fn bundle(dir: &Path, name: &str, element: &str) -> PathBuf {
        use std::io::Write;
        let path = dir.join(name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("manifest.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(
            json!({"document": {"id": "0123456789abcdef01234567"}, "root_element": element})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        zip.finish().unwrap();
        path
    }

    #[test]
    fn job_file_has_the_protocol_fields_and_a_random_uuid() {
        let temp = tempfile::tempdir().unwrap();
        let r = request(temp.path(), LINK);
        let id = r.id.as_ref().unwrap();
        let dir = temp.path().join(JOBS);
        let v: Value =
            serde_json::from_slice(&std::fs::read(dir.join(format!("{id}.json"))).unwrap())
                .unwrap();
        assert_eq!(v["protocol"], 1);
        assert_eq!(v["id"], id.as_str());
        assert_eq!(v["documents"], json!([LINK]));
        assert_eq!(v["step"], true);
        assert_eq!(v["action"], "export");
        assert!(v["requester"].as_str().unwrap().starts_with("Dutchman "));
        assert_eq!(
            v["output_dir"],
            temp.path()
                .join("0123456789abcdef01234567")
                .to_str()
                .unwrap()
        );
        // Only the finished job file is there: no temporary file is left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let b: Vec<&str> = id.split('-').collect();
        assert_eq!(
            b.iter().map(|s| s.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(b[2].starts_with('4'));
        assert!(matches!(b[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'));
        let again = request(temp.path(), LINK);
        assert_ne!(again.id, r.id);
    }

    #[test]
    fn stop_creates_the_cancel_file() {
        let temp = tempfile::tempdir().unwrap();
        let mut r = request(temp.path(), LINK);
        r.stop();
        let id = r.id.as_ref().unwrap();
        assert!(temp.path().join(JOBS).join(format!("{id}.cancel")).exists());
    }

    #[test]
    fn failed_start_withdraws_an_unclaimed_job() {
        let temp = tempfile::tempdir().unwrap();
        let mut r = Request {
            cad: Some(temp.path().to_path_buf()),
            starter: Some(|| Err(std::io::Error::other("no"))),
            ..Request::default()
        };
        r.begin(LINK, temp.path()).unwrap();
        assert!(r.launch_failed && !r.active() && !r.stoppable());
        let files = std::fs::read_dir(temp.path().join(JOBS)).unwrap().count();
        assert_eq!(files, 0);
        // A job CAD Lifeboat already claimed is canceled instead.
        let mut r = request(temp.path(), LINK);
        r.starter = Some(|| Err(std::io::Error::other("no")));
        write_status(
            temp.path(),
            &r,
            &json!({"protocol": 1, "id": r.id.clone().unwrap(), "state": "running"}),
        );
        let id = r.id.clone().unwrap();
        r.start_lifeboat();
        r.withdraw();
        let dir = temp.path().join(JOBS);
        assert!(dir.join(format!("{id}.json")).exists());
        assert!(dir.join(format!("{id}.cancel")).exists());
    }

    #[test]
    fn each_state_maps_to_plain_words() {
        let temp = tempfile::tempdir().unwrap();
        let mut r = request(temp.path(), LINK);
        let id = r.id.clone().unwrap();
        for (state, finished, words) in [
            ("queued", false, "Waiting for CAD Lifeboat"),
            ("running", false, "Exporting: 3 of 7 Part Studios done."),
            ("paused", false, "carries on by itself"),
            ("done", true, "Done."),
            ("failed", true, "did not finish"),
            ("canceled", true, "Stopped."),
        ] {
            r.finished = false;
            let status = json!({"protocol":1,"id":id,"state":state,"progress":{"done":3,"total":7},"future":true,"saved":[]});
            write_status(temp.path(), &r, &status);
            r.poll_with(&|_| None);
            let s = r.status.as_ref().unwrap();
            assert_eq!(r.finished, finished, "{state}");
            assert!(s.headline().contains(words), "{state}: {}", s.headline());
        }
    }

    #[test]
    fn paused_until_shows_as_the_wait_left() {
        let at = agent::parse_time("2026-11-29T09:38:00Z").unwrap();
        assert_eq!(wait_words(Locale::En, at, at - 20), "in under a minute");
        assert_eq!(wait_words(Locale::En, at, at - 60), "in about 1 minute");
        assert_eq!(wait_words(Locale::En, at, at - 330), "in about 6 minutes");
        assert_eq!(
            wait_words(Locale::En, at, at - 3 * 3600),
            "in about 3 hours"
        );
        assert_eq!(wait_words(Locale::En, at, at + 100), "in under a minute");
        let temp = tempfile::tempdir().unwrap();
        let mut r = request(temp.path(), LINK);
        let status = json!({"protocol":1,"id":r.id,"state":"paused","paused_until":"2026-11-29T09:38:00Z","progress":{"done":3,"total":7}});
        write_status(temp.path(), &r, &status);
        r.poll_with(&|_| None);
        let s = r.status.as_ref().unwrap();
        assert_eq!(s.resumes, Some(at));
        assert!(
            s.headline().contains("carries on by itself in"),
            "{}",
            s.headline()
        );
    }

    #[test]
    fn unknown_reasons_mean_error() {
        assert_eq!(Reason::parse(Some("something_new")), Reason::Error);
        assert_eq!(Reason::parse(None), Reason::Error);
        assert_eq!(Reason::parse(Some("invalid_job")), Reason::InvalidJob);
        assert_eq!(Reason::parse(Some("canceled")), Reason::Canceled);
        let temp = tempfile::tempdir().unwrap();
        let mut r = request(temp.path(), LINK);
        let status = json!({"protocol":1,"id":r.id,"state":"failed","reason":"brand_new","message":"Because."});
        write_status(temp.path(), &r, &status);
        r.poll_with(&|_| None);
        let s = r.status.as_ref().unwrap();
        assert_eq!(s.reason, Reason::Error);
        assert!(s.headline().contains("Because."));
    }

    #[test]
    fn unknown_state_or_other_job_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let mut r = request(temp.path(), LINK);
        write_status(
            temp.path(),
            &r,
            &json!({"protocol":1,"id":r.id,"state":"dancing"}),
        );
        r.poll_with(&|_| None);
        assert!(r.error.is_some() && r.status.is_none());
        write_status(
            temp.path(),
            &r,
            &json!({"protocol":1,"id":"other","state":"running"}),
        );
        r.poll_with(&|_| None);
        assert!(r.status.is_none());
    }

    fn done_with(saved: &[&str], link: &str, root_of: &dyn Fn(&Path) -> Option<String>) -> Request {
        let temp = tempfile::tempdir().unwrap();
        let mut r = request(temp.path(), link);
        let status = json!({"protocol":1,"id":r.id,"state":"done","saved":saved});
        write_status(temp.path(), &r, &status);
        r.poll_with(root_of);
        r
    }

    #[test]
    fn done_opens_the_bundle_of_the_links_element() {
        let root = |p: &Path| {
            Some(
                if p.ends_with("b.onshape-bundle") {
                    "abcdef0123456789abcdef01"
                } else {
                    "ffffffffffffffffffffffff"
                }
                .to_owned(),
            )
        };
        let r = done_with(
            &["/x/a.onshape-bundle", "/x/a.step", "/x/b.onshape-bundle"],
            LINK,
            &root,
        );
        assert_eq!(r.pending, Some(PathBuf::from("/x/b.onshape-bundle")));
        // Only the bundle that was not opened by itself gets an Open button.
        assert_eq!(
            r.others().collect::<Vec<_>>(),
            [&PathBuf::from("/x/a.onshape-bundle")]
        );
    }

    #[test]
    fn done_falls_back_to_the_first_bundle() {
        let no_match = |_: &Path| Some("ffffffffffffffffffffffff".to_owned());
        let r = done_with(
            &["/x/a.step", "/x/a.onshape-bundle", "/x/b.onshape-bundle"],
            LINK,
            &no_match,
        );
        assert_eq!(r.pending, Some(PathBuf::from("/x/a.onshape-bundle")));
        assert_eq!(r.others().count(), 1);
        let no_element = LINK.split("/e/").next().unwrap();
        let r = done_with(
            &["/x/a.onshape-bundle", "/x/b.onshape-bundle"],
            no_element,
            &|_| Some("abcdef0123456789abcdef01".into()),
        );
        assert_eq!(r.pending, Some(PathBuf::from("/x/a.onshape-bundle")));
        let r = done_with(&["/x/only.step"], LINK, &no_match);
        assert_eq!(r.pending, None);
        assert_eq!(r.others().count(), 0);
    }

    #[test]
    fn several_bundles_list_all_but_the_opened_one() {
        let r = done_with(
            &[
                "/x/a.onshape-bundle",
                "/x/b.onshape-bundle",
                "/x/c.onshape-bundle",
            ],
            LINK.split("/e/").next().unwrap(),
            &|_| None,
        );
        assert_eq!(r.chosen, Some(0));
        assert_eq!(r.others().count(), 2);
    }

    #[test]
    fn element_match_reads_real_bundle_manifests() {
        let dir = tempfile::tempdir().unwrap();
        let a = bundle(dir.path(), "a.onshape-bundle", "ffffffffffffffffffffffff");
        let b = bundle(dir.path(), "b.onshape-bundle", "abcdef0123456789abcdef01");
        assert_eq!(
            choose(&[a, b], Some("abcdef0123456789abcdef01"), &real_root),
            Some(1)
        );
    }

    #[test]
    fn stale_agent_means_not_open() {
        let temp = tempfile::tempdir().unwrap();
        let cad = temp.path();
        assert!(!present_at(cad, 1_000_000, &|_| true));
        std::fs::create_dir_all(cad.join("agents")).unwrap();
        let now = agent::now_secs();
        let write = |updated: i64, exporter: &str| {
            std::fs::write(
                cad.join(AGENT_FILE),
                json!({"protocol":1,"exporter":exporter,"pid":4242,"updated":job::iso_at(updated)})
                    .to_string(),
            )
            .unwrap();
        };
        write(now - 5, "lifeboat-onshape");
        assert!(present_at(cad, now, &|_| false));
        write(now - 600, "lifeboat-onshape");
        assert!(!present_at(cad, now, &|_| false));
        assert!(present_at(cad, now, &|pid| pid == 4242));
        write(now - 5, "someone-else");
        assert!(!present_at(cad, now, &|_| true));
    }

    #[test]
    fn link_validation() {
        assert!(source(LINK).is_ok());
        assert!(source(LINK.split("/e/").next().unwrap())
            .unwrap()
            .1
            .is_none());
        assert!(source("https://example.com/documents/a/w/b").is_err());
    }

    #[test]
    fn start_tries_the_bundle_id_then_both_app_names() {
        assert_eq!(
            mac_open_args(),
            [
                ["-b", "io.github.cad-lifeboat.lifeboat"],
                ["-a", "CAD Lifeboat"],
                ["-a", "Lifeboat"]
            ]
        );
        let base = Path::new("local");
        assert_eq!(
            windows_exes(base),
            [
                base.join("CAD Lifeboat").join("lifeboat.exe"),
                base.join("Lifeboat").join("lifeboat.exe")
            ]
        );
    }

    /// Each fixed line and button of the export with the English it had before it moved to the
    /// catalogs.
    const PLAIN: &[(Text, &str)] = &[
        (
            Text::OnshapeLifeboatWaitingToOpen,
            "Waiting for CAD Lifeboat to open.",
        ),
        (
            Text::OnshapeLifeboatNotStarted,
            "CAD Lifeboat could not be started. Is it installed?",
        ),
        (Text::OnshapeLifeboatDownload, "Download CAD Lifeboat"),
        (
            Text::OnshapeLifeboatStatusUnsupported,
            "CAD Lifeboat returned an unsupported status. Update CAD Lifeboat and try again.",
        ),
        (
            Text::OnshapeLifeboatStatusUnknownState,
            "CAD Lifeboat returned an unknown state. Update CAD Lifeboat and try again.",
        ),
        (Text::OnshapeLifeboatStop, "Stop"),
        (Text::OnshapeLifeboatMoreSaved, "More bundles were saved:"),
        (Text::OnshapeLifeboatOpen, "Open"),
    ];

    fn status(state: State) -> Status {
        Status {
            state,
            reason: Reason::Error,
            message: String::new(),
            done: 3,
            total: Some(7),
            resumes: None,
            saved: Vec::new(),
        }
    }

    #[test]
    fn the_export_reads_as_before_in_a_language_with_every_string_pending() {
        let now = 1_000_000;
        for locale in [Locale::En, Locale::Pending] {
            for (text, english) in PLAIN {
                assert_eq!(i18n::text(locale, *text), *english, "{text:?}");
            }
            let line = |s: &Status| s.headline_in(locale, now);
            assert_eq!(
                line(&status(State::Queued)),
                "Waiting for CAD Lifeboat to start your export."
            );
            let mut running = status(State::Running);
            assert_eq!(line(&running), "Exporting: 3 of 7 Part Studios done.");
            running.total = None;
            assert_eq!(line(&running), "Exporting: 3 Part Studios done.");
            let mut paused = status(State::Paused);
            assert_eq!(
                line(&paused),
                "Onshape asked CAD Lifeboat to slow down. It carries on by itself."
            );
            paused.resumes = Some(now + 330);
            assert_eq!(
                line(&paused),
                "Onshape asked CAD Lifeboat to slow down. It carries on by itself in about 6 \
                 minutes."
            );
            assert_eq!(line(&status(State::Done)), "Done. Your export is saved.");
            assert_eq!(
                line(&status(State::Canceled)),
                "Stopped. The files saved so far are kept."
            );
            let mut failed = status(State::Failed);
            for (reason, words) in [
                (Reason::InvalidJob, "CAD Lifeboat could not use this link."),
                (
                    Reason::UnsupportedProtocol,
                    "This CAD Lifeboat is too old or too new. Update both apps.",
                ),
                (
                    Reason::OutputUnwritable,
                    "CAD Lifeboat could not save into that folder.",
                ),
                (Reason::Error, "The export did not finish."),
                (Reason::Canceled, "The export was stopped."),
            ] {
                failed.reason = reason;
                failed.message = String::new();
                assert_eq!(line(&failed), words);
                failed.message = "Because.".into();
                assert_eq!(line(&failed), format!("{words} Because."));
            }
            for (left, words) in [
                (20, "in under a minute"),
                (60, "in about 1 minute"),
                (330, "in about 6 minutes"),
                (3 * 3600, "in about 3 hours"),
            ] {
                assert_eq!(wait_words(locale, now + left, now), words);
            }
            // An hour rounds to two or more, but its singular stays in the catalog.
            assert_eq!(
                i18n::text(locale, Text::OnshapeLifeboatWaitOneHour),
                "in about 1 hour"
            );
            assert_eq!(
                Status::parse(&json!({"protocol": 2, "id": "a"}), "a", locale),
                Err(PLAIN[3].1.to_owned())
            );
            assert_eq!(
                Status::parse(
                    &json!({"protocol": 1, "id": "a", "state": "x"}),
                    "a",
                    locale
                ),
                Err(PLAIN[4].1.to_owned())
            );
        }
    }

    #[test]
    fn the_export_draws_its_lines_and_buttons_from_the_catalog() {
        use egui_kittest::kittest::Queryable;
        let temp = tempfile::tempdir().unwrap();
        let request = Request {
            cad: Some(temp.path().to_path_buf()),
            id: Some("job".into()),
            status: Some(status(State::Running)),
            saved: vec!["one.onshape-bundle".into(), "two.onshape-bundle".into()],
            chosen: Some(0),
            launch_failed: true,
            ..Request::default()
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(eframe::egui::vec2(600.0, 400.0))
            .build_ui_state(|ui, request: &mut Request| request.ui(ui), request);
        h.run_steps(2);
        let tr = |text| i18n::text(Locale::En, text);
        h.get_by_label(tr(Text::OnshapeLifeboatNotStarted));
        h.get_by_label(tr(Text::OnshapeLifeboatDownload));
        h.get_by_label("Exporting: 3 of 7 Part Studios done.");
        h.get_by_label(tr(Text::OnshapeLifeboatStop));
        h.get_by_label(tr(Text::OnshapeLifeboatMoreSaved));
        h.get_by_label("two.onshape-bundle");
        h.get_by_label(tr(Text::OnshapeLifeboatOpen)).click();
        h.run_steps(2);
        assert_eq!(h.state().pending, Some(PathBuf::from("two.onshape-bundle")));
    }
}
