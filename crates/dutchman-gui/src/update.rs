//! Bounded, conditional release checks. Network work stays off the UI thread.
use std::io::Read;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::i18n::{self, Text};
use eframe::egui;
use serde_json::Value;

mod notes;
pub(crate) mod package;
use package::{Action, Install, Job, Phase};

#[cfg(test)]
const FEED: &str = "https://github.com/dutchman-cad/dutchman/releases.atom";
const API: &str = "https://api.github.com/repos/dutchman-cad/dutchman/releases/latest";
const RELEASES: &str = "https://github.com/dutchman-cad/dutchman/releases";
/// Where a person downloads Dutchman (redirects to the latest release).
const DOWNLOAD_PAGE: &str = "https://dutchmancad.xyz/download";
const MAX_BYTES: usize = 1_048_576;
const HOUR: u64 = 3600;
const THREE_DAYS: u64 = 3 * 24 * HOUR;

#[derive(Clone, Debug)]
pub struct Release {
    pub fixes_reports: Vec<String>,
    pub tag: String,
    pub notes: String,
    pub download: String,
}

fn version(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v')?.split('.');
    let mut number = || {
        let s = parts.next()?;
        if s.is_empty()
            || !s.bytes().all(|b| b.is_ascii_digit())
            || (s.len() > 1 && s.starts_with('0'))
        {
            return None;
        }
        s.parse().ok()
    };
    let result = (number()?, number()?, number()?);
    parts.next().is_none().then_some(result)
}

// Release notes carry this small machine-readable comment through GitHub's Atom
// feed too, so package installations get the same fix notices without report queries.
fn report_fixes(value: &Value) -> Vec<String> {
    value
        .get("fixes_reports")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(10000)
        .filter_map(Value::as_str)
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .map(str::to_owned)
        .collect()
}

fn notes_fixes(text: &str) -> Vec<String> {
    text.split_once("<!-- dutchman-release ")
        .and_then(|(_, rest)| rest.split_once(" -->"))
        .and_then(|(json, _)| serde_json::from_str::<Value>(json).ok())
        .map(|v| report_fixes(&v))
        .unwrap_or_default()
}

pub(crate) fn parse_feed(body: &[u8]) -> Result<Option<Release>, String> {
    Ok(feed_entries(body)?
        .into_iter()
        .max_by_key(|r| version(&r.tag)))
}

pub(crate) fn feed_entries(body: &[u8]) -> Result<Vec<Release>, String> {
    if body.len() > MAX_BYTES {
        return Err("Release feed is too large.".into());
    }
    let xml = std::str::from_utf8(body).map_err(|e| e.to_string())?;
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 20_000,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    if !doc.root_element().has_tag_name("feed") {
        return Err("Release feed could not be read.".into());
    }
    let mut releases = Vec::new();
    for entry in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("entry"))
        .take(200)
    {
        let field = |name| {
            entry
                .children()
                .find(|n| n.has_tag_name(name))
                .and_then(|n| n.text())
                .unwrap_or("")
        };
        let tag = field("id").rsplit('/').next().unwrap_or("");
        if version(tag).is_some() {
            releases.push(Release {
                fixes_reports: notes_fixes(field("content")),
                tag: tag.into(),
                notes: notes::html_to_markdown(field("content")),
                download: format!("{RELEASES}/tag/{tag}"),
            });
        }
    }
    Ok(releases)
}

pub(crate) enum Response {
    Unchanged,
    Body {
        bytes: Vec<u8>,
        etag: Option<String>,
    },
}

#[cfg_attr(not(test), allow(dead_code))]
struct Checked {
    etag: Option<String>,
    release: Option<Release>,
}

/// Asks for the newest stable release.
///
/// The releases Atom feed is read first, so ordinary checks never touch the rate-limited API:
/// it names every release by tag, carries the notes, and the download names follow from the
/// tag. The API is asked only when the feed cannot be fetched or read. A `fresh` check (the
/// reader pressed Update or Check now) sends no ETag and compares with this build, not with
/// what an earlier check found, so a newer release always replaces a cached one and a release
/// no longer offered is dropped.
#[cfg(test)]
fn check(
    fetch: &impl Fn(&str, Option<&str>) -> Result<Response, String>,
    known: &str,
    etag: Option<&str>,
    fresh: bool,
) -> Result<Checked, String> {
    let current = format!("v{}", dutchman::BUILD_VERSION);
    let (known, etag) = if fresh {
        (current.as_str(), None)
    } else {
        (known, etag)
    };
    match fetch(FEED, etag) {
        Ok(Response::Unchanged) => {
            return Ok(Checked {
                release: None,
                etag: etag.map(str::to_owned),
            })
        }
        Ok(Response::Body { bytes, etag }) => {
            if let Ok(top) = parse_feed(&bytes) {
                let newer = top
                    .filter(|r| dutchman_launcher::is_newer(&r.tag, known))
                    .map(|mut release| {
                        release.download = download_url(&release.tag);
                        release
                    });
                return Ok(Checked {
                    release: newer,
                    etag,
                });
            }
        }
        Err(_) => {}
    }
    check_api(fetch, known)
}

/// The file this installation downloads from a release, or the release page when its name is not known.
fn download_url(tag: &str) -> String {
    let appimage = std::env::current_exe()
        .ok()
        .is_some_and(|path| is_appimage(&path));
    match asset_name(tag, std::env::consts::OS, std::env::consts::ARCH, appimage) {
        Some(name) => format!("{RELEASES}/download/{tag}/{name}"),
        None => format!("{RELEASES}/tag/{tag}"),
    }
}

/// The release file name for a platform, as the release workflow names it.
fn asset_name(tag: &str, os: &str, arch: &str, appimage: bool) -> Option<String> {
    let version = tag.strip_prefix('v')?;
    match os {
        "macos" => Some(format!("dutchman-{version}-macos-universal.dmg")),
        "windows" => Some(format!("dutchman-{version}-{arch}-pc-windows-msvc.zip")),
        "linux" if !appimage => Some(format!(
            "dutchman-{version}-{arch}-unknown-linux-gnu.tar.gz"
        )),
        _ => None,
    }
}

/// The fallback when the feed is unavailable: GitHub's API, one request.
fn check_api(
    fetch: &impl Fn(&str, Option<&str>) -> Result<Response, String>,
    known: &str,
) -> Result<Checked, String> {
    let Response::Body { bytes, .. } = fetch(API, None)? else {
        return Err("Release details could not be read.".into());
    };
    if bytes.len() > MAX_BYTES {
        return Err("Release details are too large.".into());
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let tag = value.get("tag_name").and_then(Value::as_str).unwrap_or("");
    if value.get("prerelease").and_then(Value::as_bool) == Some(true)
        || value.get("draft").and_then(Value::as_bool) == Some(true)
        || version(tag).is_none()
    {
        return Err("No stable release was found.".into());
    }
    let body = value.get("body").and_then(Value::as_str).unwrap_or("");
    let appimage = std::env::current_exe()
        .ok()
        .is_some_and(|path| is_appimage(&path));
    let download = value
        .get("assets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(200)
        .find_map(|asset| {
            let name = asset.get("name")?.as_str()?;
            let url = asset.get("browser_download_url")?.as_str()?;
            (matches_asset(name, std::env::consts::OS, std::env::consts::ARCH, appimage)
                && url.starts_with("https://github.com/dutchman-cad/dutchman/releases/download/"))
            .then(|| url.to_owned())
        })
        .unwrap_or_else(|| download_url(tag));
    let newer = dutchman_launcher::is_newer(tag, known);
    Ok(Checked {
        release: newer.then(|| Release {
            fixes_reports: {
                let mut fixes = report_fixes(&value);
                fixes.extend(notes_fixes(body));
                fixes.sort();
                fixes.dedup();
                fixes
            },
            tag: tag.into(),
            notes: body.chars().take(notes::MAX_NOTES).collect(),
            download,
        }),
        etag: None,
    })
}

/// Pure API adapter used by the combined scheduler.
pub(crate) fn combined_api(bytes: &[u8], current: &str) -> Result<Option<Release>, String> {
    check_api(
        &|_, _| {
            Ok(Response::Body {
                bytes: bytes.to_vec(),
                etag: None,
            })
        },
        current,
    )
    .map(|c| c.release)
}

#[cfg(test)]
fn check_package(
    fetch: &impl Fn(&str, Option<&str>) -> Result<Response, String>,
    install: &Install,
    current: &str,
    known: &str,
    etag: Option<&str>,
) -> Result<Checked, String> {
    let source = install
        .source()
        .ok_or("No package metadata source was found.")?;
    let Response::Body { bytes, etag } = fetch(source, etag)? else {
        return Ok(Checked {
            release: None,
            etag: etag.map(str::to_owned),
        });
    };
    let tag = package::parse_version(install, &bytes)?;
    if !dutchman_launcher::is_newer(&tag, current) {
        return Ok(Checked {
            release: None,
            etag,
        });
    }
    if tag == known {
        return Ok(Checked {
            release: None,
            etag,
        });
    }
    let feed_release = match fetch(FEED, None) {
        Ok(Response::Body { bytes, .. }) => feed_entries(&bytes)
            .ok()
            .and_then(|entries| entries.into_iter().find(|entry| entry.tag == tag)),
        _ => None,
    };
    Ok(Checked {
        release: Some(Release {
            fixes_reports: feed_release
                .as_ref()
                .map(|r| r.fixes_reports.clone())
                .unwrap_or_default(),
            download: format!("{RELEASES}/tag/{tag}"),
            tag,
            notes: feed_release.map(|r| r.notes).unwrap_or_default(),
        }),
        etag,
    })
}

fn is_appimage(path: &Path) -> bool {
    let path = path.to_string_lossy();
    path.contains("/.mount_") || path.ends_with(".AppImage")
}

fn matches_asset(name: &str, os: &str, arch: &str, appimage: bool) -> bool {
    match os {
        "macos" => name.ends_with("-macos-universal.dmg"),
        "windows" => name.ends_with(&format!("-{arch}-pc-windows-msvc.zip")),
        "linux" if appimage => name.contains(arch) && name.ends_with(".AppImage"),
        "linux" => name.ends_with(&format!("-{arch}-unknown-linux-gnu.tar.gz")),
        _ => false,
    }
}

/// How long a network step may wait before the update gives up.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Timeouts {
    /// The host-name lookup, and then each connection attempt, may each take this long.
    pub connect: Duration,
    /// No bytes arriving for this long. A slow download that keeps moving is never cut.
    pub stall: Duration,
    /// A deadline for the whole request, set only for small requests (the release feed and
    /// checksums) so a server dripping one byte at a time cannot hold them forever.
    pub total: Option<Duration>,
}

impl Timeouts {
    pub(crate) const DEFAULT: Timeouts = Timeouts {
        connect: Duration::from_secs(15),
        stall: Duration::from_secs(30),
        total: None,
    };
    /// For the release feed, the API and checksum files: small, so also bounded in total.
    pub(crate) const SMALL: Timeouts = Timeouts {
        total: Some(Duration::from_secs(20)),
        ..Timeouts::DEFAULT
    };
}

/// Resolves host names on a helper thread so a firewall that swallows DNS cannot hang a step.
#[derive(Debug)]
struct TimedResolver(Duration);

impl ureq::Resolver for TimedResolver {
    fn resolve(&self, netloc: &str) -> std::io::Result<Vec<std::net::SocketAddr>> {
        use std::net::ToSocketAddrs;
        // The lookup itself cannot be canceled: the helper thread lives until getaddrinfo
        // returns (the system bounds that) and at the latest until the program exits. Only
        // the wait for it is cut here.
        let (tx, rx) = channel();
        let netloc = netloc.to_owned();
        std::thread::spawn(move || {
            let _ = tx.send(netloc.to_socket_addrs().map(|found| found.collect()));
        });
        rx.recv_timeout(self.0).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "host name lookup timed out")
        })?
    }
}

/// An HTTP agent whose name lookup, connection attempts, reads and writes are each bounded.
pub(crate) fn agent(timeouts: Timeouts, redirects: u32) -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .redirects(redirects)
        .resolver(TimedResolver(timeouts.connect))
        .timeout_connect(timeouts.connect)
        .timeout_read(timeouts.stall)
        .timeout_write(timeouts.stall);
    if let Some(total) = timeouts.total {
        builder = builder.timeout(total);
    }
    builder.build()
}

/// Why the activity log says an update check reached a host.
const CHECK_PURPOSE: &str = "check for an update";

pub(crate) fn fetch(url: &str, etag: Option<&str>) -> Result<Response, String> {
    fetch_with(url, etag, Timeouts::SMALL)
}

pub(crate) fn fetch_with(
    url: &str,
    etag: Option<&str>,
    timeouts: Timeouts,
) -> Result<Response, String> {
    let agent = agent(timeouts, 5);
    let mut request = agent.get(url).set(
        "User-Agent",
        &format!("Dutchman-update-check/{}", dutchman::BUILD_VERSION),
    );
    if let Some(etag) = etag {
        request = request.set("If-None-Match", etag);
    }
    dutchman_core::activity::request(url, CHECK_PURPOSE);
    let response = request.call().map_err(|e| e.to_string())?;
    dutchman_core::activity::redirected(url, response.get_url(), CHECK_PURPOSE);
    if response.status() == 304 {
        return Ok(Response::Unchanged);
    }
    let etag = response
        .header("ETag")
        .filter(|s| s.len() <= 1024)
        .map(str::to_owned);
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("Release response is too large.".into());
    }
    Ok(Response::Body { bytes, etag })
}

fn permitted(release_build: bool, env: Option<&str>) -> bool {
    release_build && env != Some("0")
}
/// Whether this build may reach the network on its own: a release build, unless
/// `DUTCHMAN_UPDATE_CHECK=0`.
pub(crate) fn network_allowed() -> bool {
    permitted(
        option_env!("DUTCHMAN_RELEASE_BUILD") == Some("1") && !cfg!(debug_assertions),
        std::env::var("DUTCHMAN_UPDATE_CHECK").ok().as_deref(),
    )
}
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// What the update window shows after Update is pressed, until a release is offered.
#[derive(Clone, Debug, PartialEq)]
enum Click {
    None,
    Checking,
    Failed(String),
}

/// Why a check failed, in words for people.
fn failure_text(error: &str) -> String {
    let e = error.to_ascii_lowercase();
    if e.contains("429") || e.contains("403") || e.contains("rate limit") {
        "GitHub is limiting requests right now. Try again in a few minutes.".into()
    } else if [
        "dns",
        "connection",
        "connect",
        "timed out",
        "timeout",
        "network",
        "resolve",
        "offline",
    ]
    .iter()
    .any(|word| e.contains(word))
    {
        "Could not reach GitHub. Check your internet connection and try again.".into()
    } else {
        "Could not check for updates.".into()
    }
}

pub struct Updater {
    pub report_ids: Vec<String>,
    install: Install,
    pub(crate) combined: crate::updates::desktop::Desktop,
    pub(crate) activity: bool,
    job: Job,
    closing: bool,
    scoop_confirm: bool,
    msi_needs_confirm: bool,
    msi_finish_confirmed: bool,
    windows_failure: bool,
    automatic: bool,
    skipped: String,
    remind_at: u64,
    release: Option<Release>,
    /// The check in flight was asked for by the reader, so it ignores earlier results.
    /// The reader asked from the update window, which then shows the outcome.
    click: Click,
    pub open: bool,
    settings: bool,
    /// Bumped while the window is closed, so each opening starts its notes at the top.
    notes_epoch: u32,
    allowed: bool,
    off_reason: &'static str,
    /// Whether the header shows the Donate and Discord buttons; chosen in Settings and saved
    /// with the update choices.
    pub show_donate: bool,
    pub show_discord: bool,
    /// Usage statistics: the first-start notice, Settings > Privacy and the sender.
    privacy: crate::privacy::Privacy,
    /// Settings > Export from inside Fusion and Inventor.
    pub(crate) addins: crate::addins_panel::Panel,
}

impl Updater {
    #[cfg(all(test, feature = "test-support"))]
    pub(crate) fn preview_updates(
        snapshot: crate::updates::model::Snapshot,
        locale: crate::i18n::Locale,
    ) -> Self {
        let mut updater = Self::new(None);
        updater.combined.scheduler.snapshot = snapshot;
        updater.combined.scheduler.preferences = Default::default();
        updater.combined.locale = locale;
        updater.combined.directory_for_preview();
        updater.settings = true;
        updater.allowed = true;
        updater.automatic = true;
        updater
    }
    pub fn new(settings: Option<&Value>) -> Self {
        Self::new_with_policy(settings, None)
    }
    pub(crate) fn new_with_policy(settings: Option<&Value>, policy: Option<&Value>) -> Self {
        let get = |key| settings.and_then(|v| v.get(key));
        let install = Install::current();
        let failure = package::windows_startup(&install);
        let combined = crate::updates::desktop::Desktop::new(settings, policy);
        let automatic = combined.scheduler.preferences.automatic;
        let mut updater = Self {
            combined,
            activity: false,
            report_ids: Vec::new(),
            install,
            job: Job::new(),
            closing: false,
            scoop_confirm: false,
            msi_needs_confirm: false,
            msi_finish_confirmed: false,
            windows_failure: false,
            automatic,
            show_donate: get("show_donate").and_then(Value::as_bool).unwrap_or(true),
            show_discord: get("show_discord").and_then(Value::as_bool).unwrap_or(true),
            privacy: crate::privacy::Privacy::new(),
            addins: crate::addins_panel::Panel::default(),
            skipped: get("skipped").and_then(Value::as_str).unwrap_or("").into(),
            remind_at: get("remind_at").and_then(Value::as_u64).unwrap_or(0),
            release: None,
            click: Click::None,
            open: false,
            settings: false,
            notes_epoch: 0,
            allowed: network_allowed(),
            off_reason: if std::env::var("DUTCHMAN_UPDATE_CHECK").ok().as_deref() == Some("0") {
                "DUTCHMAN_UPDATE_CHECK=0"
            } else {
                "source build"
            },
        };
        if let Some(failure) = failure {
            updater.release = Some(Release {
                fixes_reports: Vec::new(),
                download: format!("{RELEASES}/tag/{}", failure.tag),
                tag: failure.tag.clone(),
                notes: String::new(),
            });
            updater
                .job
                .preview(failure.tag, Phase::Failed(failure.error), &failure.output);
            updater.open = true;
            updater.windows_failure = true;
        }
        updater
    }
    /// Whether the reader leaves automatic checks on.
    pub fn automatic(&self) -> bool {
        self.automatic
    }
    /// Do not start a conversion while an MSI download is preparing to close the app.
    pub fn blocks_conversions(&self) -> bool {
        self.combined.installing()
            || self.job.busy()
            || self.privacy.uploading()
            || (self.install.action() == Action::Msi && self.job.holds_release())
            || (matches!(self.install.action(), Action::Zip | Action::AppImage)
                && matches!(
                    self.job.snapshot().phase,
                    Phase::Restarting | Phase::Restarted
                ))
    }
    pub fn windows_package(&self) -> bool {
        matches!(
            self.install.action(),
            Action::Msi | Action::Zip | Action::AppImage
        )
    }
    pub fn stopping_for_install(&self) -> bool {
        self.install.action() == Action::Msi
            && self.msi_finish_confirmed
            && self.job.snapshot().phase == Phase::Ready
    }
    fn msi_can_handoff(&mut self, can_restart: bool) -> bool {
        self.msi_needs_confirm |= !can_restart;
        can_restart && (!self.msi_needs_confirm || self.msi_finish_confirmed)
    }
    pub fn newer_known(&self) -> bool {
        self.release.is_some()
            || self
                .combined
                .scheduler
                .snapshot
                .offers
                .get("app")
                .is_some_and(|offer| {
                    self.combined.scheduler.preferences.eligible(
                        "app",
                        &offer.version,
                        self.combined.context().clock.now(),
                    )
                })
    }
    pub fn show_offers(&mut self) {
        if self.release.is_some() {
            self.open = true;
        } else {
            self.combined.prompt.open = true;
        }
    }
    pub fn saved(&self) -> Value {
        serde_json::json!({"automatic": self.automatic, "skipped": self.skipped, "remind_at": self.remind_at,
            "show_donate": self.show_donate, "show_discord": self.show_discord})
    }
    fn offered(&self, time: u64) -> bool {
        self.release
            .as_ref()
            .is_some_and(|r| r.tag != self.skipped && time >= self.remind_at)
    }
    /// Starts a check. A `fresh` one asks GitHub now and ignores every earlier result.
    fn start(&mut self, _ctx: &egui::Context, _fresh: bool) {
        if self.allowed && self.automatic && !self.job.holds_release() {
            self.combined.scheduler.poll(true);
        }
    }
    fn press(&mut self, ctx: &egui::Context) {
        if self.release.is_some() {
            self.open = true;
        } else {
            self.start(ctx, true);
            self.combined.prompt.open = true;
        }
    }
    pub fn tick(&mut self, ctx: &egui::Context) {
        // A download in progress has installed nothing, so it never keeps the window open.
        if self.job.blocks_close() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.open = true;
            self.closing = true;
        }
        if self.job.snapshot().phase == Phase::Restarted {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.install.action() == Action::Msi && self.job.snapshot().phase == Phase::Ready {
            self.open = true;
        }
        if self.windows_failure {
            if self.open {
                return;
            }
            self.windows_failure = false;
        }
        if self.job.holds_release() {
            return;
        }
        self.combined.scheduler.preferences.automatic = self.automatic;
        self.combined.poll(ctx, self.activity);
        if self.combined.installing() {
            self.settings = true;
        }
        if let Some(offer) = self.combined.app.take() {
            self.release = Some(Release {
                fixes_reports: self.combined.app_fixes(&offer.version),
                tag: offer.version.clone(),
                notes: crate::updates::model::summary(&offer.summary),
                download: download_url(&offer.version),
            });
            self.open = true;
        }
    }
    /// Whether the header shows its Update pill.
    pub fn pill_shown(&self) -> bool {
        self.offered(now())
    }
    pub fn header(&mut self, ui: &mut egui::Ui, narrow: bool) {
        if self.offered(now()) {
            let label = if narrow {
                "Update".into()
            } else {
                format!(
                    "Update to {}",
                    self.release
                        .as_ref()
                        .map(|r| r.tag.trim_start_matches('v'))
                        .unwrap_or("")
                )
            };
            if crate::theme::header_button(ui, label).clicked() {
                self.press(ui.ctx());
            }
        }
        let waiting = self
            .combined
            .scheduler
            .snapshot
            .offers
            .contains_key("electronics");
        let settings = crate::theme::header_button(
            ui,
            crate::i18n::current_text(crate::i18n::Text::SettingsTitle),
        );
        if waiting {
            // A small dot on the pill's corner says a module update is waiting.
            let r = settings.rect;
            let center = egui::pos2(r.right() - 8.0, r.top() + 8.0);
            let painter = ui.painter();
            painter.circle_filled(center, 6.5, ui.visuals().panel_fill);
            painter.circle_filled(center, 5.0, ui.visuals().hyperlink_color);
            settings.ctx.accesskit_node_builder(settings.id, |node| {
                node.set_label("Settings, update available");
            });
        }
        if settings.clicked() {
            self.settings = true;
        }
    }
    /// Opens the Settings window (UI tests and screenshots only).
    #[cfg(feature = "test-support")]
    pub(crate) fn open_settings_for_test(&mut self) {
        self.settings = true;
    }

    /// `top` is the bottom edge of the header, so the update window opens below its controls.
    #[cfg(feature = "test-support")]
    pub fn preview_current(&mut self) {
        // A deterministic release-build preview: no automatic request can run.
        self.allowed = true;
        self.automatic = true;
        self.preview_module(0);
    }

    #[cfg(feature = "test-support")]
    pub fn preview_checks_off(&mut self, environment: bool) {
        self.allowed = false;
        self.off_reason = if environment {
            "DUTCHMAN_UPDATE_CHECK=0"
        } else {
            "source build"
        };
    }

    #[cfg(feature = "test-support")]
    pub fn preview_module(&mut self, state: u8) {
        self.combined.preview_without_storage();
        self.combined.scheduler.snapshot.generation = 1;
        self.combined.scheduler.snapshot.electronics = Some(if state == 2 {
            crate::module_update::Installed::ModulesFolder("0.2.0".into())
        } else {
            crate::module_update::Installed::Included("0.1.0".into())
        });
        self.combined.scheduler.snapshot.module_updated = (state == 2).then(|| "0.2.0".into());
        self.combined
            .scheduler
            .snapshot
            .offers
            .remove("electronics");
        if state == 1 {
            self.combined.scheduler.snapshot.offers.insert(
                "electronics".into(),
                crate::updates::model::Offer {
                    item: "electronics".into(),
                    installed: "0.1.0".into(),
                    version: "0.2.0".into(),
                    summary: "A newer electronics module is available.".into(),
                    action: crate::updates::model::Action::Releases(RELEASES.into()),
                },
            );
        }
        self.settings = true;
    }

    /// A usage-statistics request is in flight (at most five seconds); conversions wait for it.
    pub fn telemetry_uploading(&self) -> bool {
        self.privacy.uploading()
    }
    /// A conversion batch (or Sync regeneration batch) finished.
    pub fn telemetry_batch_finished(&mut self) {
        self.privacy.batch_finished();
    }
    /// Called every frame with whether conversion, Sync, diagnosis and Fusion export are idle.
    pub fn telemetry_poll(&mut self, idle: bool) {
        self.privacy
            .poll(idle, crate::telemetry_send::updates_allowed(self.automatic));
    }

    #[cfg(feature = "test-support")]
    pub fn preview_privacy(
        &mut self,
        config: std::path::PathBuf,
        controls: (Option<String>, Option<String>),
        german: bool,
    ) {
        let policy = config.join("policy.json");
        let env = std::sync::Arc::new(move || {
            Some(dutchman_telemetry::TelemetryEnv {
                enabled_build: true,
                config: config.join("config"),
                policy: policy.clone(),
                do_not_track: controls.0.clone(),
                no_telemetry: controls.1.clone(),
                today: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |t| t.as_secs() / 86400),
            })
        });
        self.privacy =
            crate::privacy::Privacy::with_env(env, crate::telemetry_send::Uploader::production());
        if german {
            self.privacy.set_locale(crate::i18n::Locale::De);
        }
    }

    /// Opens Settings, where Privacy is.
    #[cfg(feature = "test-support")]
    pub fn preview_settings(&mut self) {
        self.settings = true;
    }

    /// Reveal the main page when another Settings window links to its report panel.
    pub(crate) fn close_settings(&mut self) {
        self.settings = false;
    }

    /// Returns whether Settings requested the Activity window.
    pub fn windows(&mut self, ctx: &egui::Context, can_restart: bool, top: f32) -> bool {
        let mut activity_requested = false;
        if self.privacy.notice(ctx).is_some() {
            self.settings = true;
        }
        self.privacy.viewer(ctx);
        if !self.open {
            self.notes_epoch = self.notes_epoch.wrapping_add(1);
        }
        let mut settings = self.settings;
        egui::Window::new(crate::i18n::current_text(crate::i18n::Text::SettingsTitle))
            .fade_in(false)
            .fade_out(false)
            .min_width(560.0)
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(ctx.style().visuals.window_fill().to_opaque()),
            )
            .default_width(640.0)
            .open(&mut settings)
            .collapsible(false)
            .show(ctx, |ui| {
                // More sections than a small window holds: they scroll.
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let heading = ui.heading(crate::i18n::current_text(
                        crate::i18n::Text::SettingsUpdates,
                    ));
                    heading.ctx.accesskit_node_builder(heading.id, |node| {
                        node.set_role(egui::accesskit::Role::Heading);
                        node.set_label(crate::i18n::current_text(
                            crate::i18n::Text::SettingsUpdates,
                        ));
                    });
                    let locale = self.combined.locale;
                    crate::theme::control_row(ui, |ui| {
                        let changed = ui
                            .add_enabled(
                                self.allowed,
                                egui::Checkbox::new(
                                    &mut self.automatic,
                                    crate::i18n::text(locale, crate::i18n::Text::UpdatesAutomatic),
                                ),
                            )
                            .changed();
                        self.combined.scheduler.preferences.automatic = self.automatic;
                        if changed {
                            self.combined.persist();
                        }
                        if crate::updates::settings::check(ui, self.allowed, self.automatic, locale)
                        {
                            self.combined.scheduler.poll(true);
                        }
                    });
                    ui.push_id("combined-update-rows", |ui| {
                        if let Some(action) = crate::updates::settings::show(
                            ui,
                            &self.combined.scheduler.snapshot,
                            &self.combined.scheduler.preferences,
                            self.allowed,
                            self.activity || self.combined.installing(),
                            self.combined.locale,
                        ) {
                            use crate::updates::settings::Action;
                            match action {
                                Action::Update(id) => {
                                    self.combined.request_item(&id, self.activity)
                                }
                                Action::Skip(id) => {
                                    if let Some(offer) =
                                        self.combined.scheduler.snapshot.offers.get(&id)
                                    {
                                        self.combined
                                            .scheduler
                                            .preferences
                                            .skip(&id, &offer.version);
                                    }
                                    self.combined.persist();
                                }
                            }
                        }
                        if let Some(progress) = self.combined.progress() {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(progress);
                            });
                        }
                    });
                    if !self.allowed {
                        ui.label(crate::i18n::format(
                            crate::i18n::current_locale(),
                            crate::i18n::Text::UpdatesDisabled,
                            &[
                                ("version", dutchman::BUILD_VERSION),
                                ("reason", self.off_reason),
                            ],
                        ));
                    }
                    let heading =
                        ui.heading(crate::i18n::current_text(crate::i18n::Text::SettingsHeader));
                    heading.ctx.accesskit_node_builder(heading.id, |node| {
                        node.set_role(egui::accesskit::Role::Heading);
                        node.set_label(crate::i18n::current_text(
                            crate::i18n::Text::SettingsHeader,
                        ));
                    });
                    crate::theme::control_row(ui, |ui| {
                        use crate::i18n::{self, Text};
                        ui.label(i18n::text(locale, Text::SettingsShowButtons));
                        for (value, label, accessible) in [
                            (
                                &mut self.show_donate,
                                Text::SettingsDonate,
                                Text::SettingsDonateAccessibility,
                            ),
                            (
                                &mut self.show_discord,
                                Text::SettingsDiscord,
                                Text::SettingsDiscordAccessibility,
                            ),
                        ] {
                            let response = ui.checkbox(value, i18n::text(locale, label));
                            response.ctx.accesskit_node_builder(response.id, |node| {
                                node.set_label(i18n::text(locale, accessible))
                            });
                        }
                    });
                    ui.add_space(12.0);
                    self.addins.ui(ui, locale);
                    ui.add_space(12.0);
                    let updates_on = crate::telemetry_send::updates_allowed(self.automatic);
                    self.privacy.settings_ui(ui, updates_on);
                    ui.add_space(12.0);
                    // Its own heading, so the button doesn't read as a privacy control.
                    ui.heading(crate::i18n::current_text(crate::i18n::Text::Activity));
                    ui.label(crate::i18n::current_text(
                        crate::i18n::Text::ActivityExplain,
                    ));
                    if ui
                        .button(crate::i18n::current_text(crate::i18n::Text::ShowActivity))
                        .clicked()
                    {
                        activity_requested = true;
                    }
                });
            });
        self.settings = settings;
        let locale = self.combined.locale;
        let t = |text: Text| i18n::text(locale, text);
        // The window keeps its English id in every language, so its place is kept.
        let window_id = egui::Id::new("Dutchman update");
        let mut open = self.open;
        if self.click != Click::None && self.open {
            let click = self.click.clone();
            let mut retry = false;
            egui::Window::new(t(Text::UpdateWindowTitle))
                .id(window_id)
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-24.0, top + 8.0))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(420.0)
                .show(ctx, |ui| match &click {
                    Click::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(t(Text::UpdateWindowChecking));
                        });
                    }
                    Click::Failed(text) => {
                        ui.heading(t(Text::UpdateWindowCheckFailed));
                        ui.label(text);
                        ui.horizontal(|ui| {
                            retry = ui
                                .add(
                                    egui::Button::new(t(Text::UpdateWindowRetry))
                                        .fill(ui.visuals().selection.bg_fill),
                                )
                                .clicked();
                            ui.hyperlink_to(t(Text::UpdateWindowDownloadPage), DOWNLOAD_PAGE);
                        });
                    }
                    Click::None => {}
                });
            if retry {
                self.press(ctx);
            }
        } else if let Some(release) = self.release.clone() {
            egui::Window::new(t(Text::UpdateWindowTitle))
                .id(window_id)
                // Under the header, at its right.
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-24.0, top + 8.0))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(420.0)
                .show(ctx, |ui| {
                    // After a successful package update only the result and Restart apply.
                    let installed = self.job.snapshot().phase == Phase::Installed
                        || (self.job.snapshot().phase == Phase::Restarted
                            && self.install.action() != Action::Msi);
                    if installed {
                        ui.heading(i18n::format(
                            locale,
                            Text::UpdateWindowInstalled,
                            &[("version", self.job.tag.trim_start_matches('v'))],
                        ));
                        self.package_ui(ui, &release, can_restart);
                        return;
                    }
                    ui.heading(i18n::format(
                        locale,
                        Text::UpdateWindowAvailable,
                        &[("version", release.tag.trim_start_matches('v'))],
                    ));
                    if let Some(notice) = dutchman::report_send::fixed_notice(
                        &self.report_ids,
                        &release.fixes_reports,
                    ) {
                        ui.label(notice);
                    }
                    egui::ScrollArea::vertical()
                        .id_salt(("update-notes", release.tag.clone(), self.notes_epoch))
                        .max_height(320.0)
                        .show(ui, |ui| {
                            if release.notes.is_empty() {
                                ui.label(t(Text::UpdateWindowNotesUnread));
                                ui.hyperlink_to(
                                    t(Text::UpdateWindowReleasePage),
                                    format!("{RELEASES}/tag/{}", release.tag),
                                );
                            } else {
                                notes::show(ui, notes_body(&release.notes, &release.tag));
                            }
                        });
                    self.package_ui(ui, &release, can_restart);
                    ui.horizontal(|ui| {
                        if self.install.action() == Action::Download
                            && ui
                                .add(
                                    egui::Button::new(t(Text::UpdateWindowDownload))
                                        .fill(ui.visuals().selection.bg_fill),
                                )
                                .clicked()
                        {
                            let url = if cfg!(windows) {
                                format!("{RELEASES}/tag/{}", release.tag)
                            } else {
                                release.download.clone()
                            };
                            ctx.open_url(egui::OpenUrl::new_tab(url));
                        }
                        if ui
                            .add_enabled(
                                !self.job.busy(),
                                egui::Button::new(t(Text::UpdateWindowSkipVersion)),
                            )
                            .clicked()
                        {
                            self.skipped = release.tag.clone();
                            self.combined
                                .scheduler
                                .preferences
                                .skip("app", &release.tag);
                            self.combined.persist();
                            self.open = false;
                        }
                        if ui
                            .add_enabled(
                                !self.job.busy(),
                                egui::Button::new(t(Text::UpdateWindowRemindLater)),
                            )
                            .on_hover_text(t(Text::UpdateWindowRemindLaterHint))
                            .clicked()
                        {
                            self.remind_at = now().saturating_add(THREE_DAYS);
                            self.combined
                                .scheduler
                                .preferences
                                .remind("app", &release.tag, now());
                            self.combined.prompt.allow_reminder("app", &release.tag);
                            self.combined.persist();
                            self.open = false;
                        }
                    });
                });
        }
        self.open = open && self.open;
        if !self.open {
            self.click = Click::None;
        }
        activity_requested
    }
    fn package_ui(&mut self, ui: &mut egui::Ui, release: &Release, can_restart: bool) {
        let can_restart = can_restart && !crate::updates::desktop::fusion_busy();
        let locale = self.combined.locale;
        let t = |text: Text| i18n::text(locale, text);
        if matches!(
            self.install.action(),
            Action::Msi | Action::Zip | Action::AppImage
        ) {
            self.windows_ui(ui, release, can_restart);
            return;
        }
        let Some(command) = self.install.command() else {
            return;
        };
        let progress = self.job.snapshot();
        match &progress.phase {
            Phase::Idle => {
                if self.install.action() == Action::Scoop {
                    if self.scoop_confirm {
                        ui.label(t(Text::UpdateWindowScoopConfirm));
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    can_restart,
                                    egui::Button::new(t(Text::UpdateWindowUpdateAndRestart)),
                                )
                                .clicked()
                            {
                                self.skipped.clear();
                                self.remind_at = 0;
                                self.scoop_confirm = false;
                                self.job.handoff_windows(
                                    self.install.clone(),
                                    release.tag.clone(),
                                    ui.ctx(),
                                );
                            }
                            if ui.button(t(Text::UpdateWindowCancel)).clicked() {
                                self.scoop_confirm = false;
                            }
                        });
                        if !can_restart {
                            ui.label(t(Text::UpdateWindowFinishBeforeUpdating));
                        }
                    } else if ui
                        .add_enabled(can_restart, egui::Button::new(self.install.label()))
                        .clicked()
                    {
                        self.scoop_confirm = true;
                    }
                } else if ui
                    .add_enabled(can_restart, egui::Button::new(self.install.label()))
                    .clicked()
                {
                    self.skipped.clear();
                    self.remind_at = 0;
                    self.job
                        .start(self.install.clone(), release.tag.clone(), ui.ctx());
                }
            }
            Phase::Running | Phase::Ready | Phase::Restarting => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t(if progress.phase == Phase::Restarting {
                        Text::UpdateWindowRestarting
                    } else {
                        Text::UpdateWindowUpdating
                    }));
                });
                ui.label(t(Text::UpdateWindowCloseWindowHint));
                if self.closing {
                    ui.label(t(Text::UpdateWindowFinishBeforeClosing));
                }
            }
            Phase::Installed | Phase::Restarted => {
                ui.label(t(Text::UpdateWindowFinished));
                if !progress.tail.is_empty() {
                    egui::CollapsingHeader::new(t(Text::UpdateWindowOutput))
                        .id_salt("package-output-done")
                        .default_open(false)
                        .show(ui, |ui| {
                            ui.monospace(
                                progress.tail.iter().cloned().collect::<Vec<_>>().join("\n"),
                            );
                        });
                }
                if ui
                    .add_enabled(
                        can_restart,
                        egui::Button::new(t(Text::UpdateWindowRestartDutchman))
                            .fill(ui.visuals().selection.bg_fill),
                    )
                    .clicked()
                {
                    self.job.restart(self.install.clone(), ui.ctx());
                }
                if !can_restart {
                    ui.label(t(Text::UpdateWindowFinishBeforeRestarting));
                }
                return;
            }
            Phase::Failed(error) => {
                ui.label(package::failure_headline(error));
            }
        }
        if !progress.tail.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("package-output")
                .max_height(190.0)
                .show(ui, |ui| {
                    ui.monospace(progress.tail.iter().cloned().collect::<Vec<_>>().join("\n"));
                });
        }
        // The command is an alternative before an update starts and the fallback after a
        // failure; while one runs it would only invite running it twice.
        if matches!(progress.phase, Phase::Running | Phase::Restarting) {
            return;
        }
        ui.separator();
        ui.label(t(Text::UpdateWindowRunYourself));
        if matches!(self.install, Install::Scoop(_)) {
            ui.label(t(Text::UpdateWindowPowerShell));
        }
        ui.code(command);
        if ui.button(t(Text::UpdateWindowCopyCommand)).clicked() {
            ui.ctx().copy_text(command.into());
        }
    }

    fn windows_ui(&mut self, ui: &mut egui::Ui, release: &Release, can_restart: bool) {
        let locale = self.combined.locale;
        let t = |text: Text| i18n::text(locale, text);
        match self.job.snapshot().phase {
            Phase::Idle => {
                if self.install.action() == Action::Msi {
                    ui.label(t(Text::UpdateWindowInstallerSteps));
                } else if self.install.action() == Action::AppImage {
                    ui.label(t(Text::UpdateWindowAppImageSteps));
                } else {
                    ui.label(t(Text::UpdateWindowZipSteps));
                }
                if ui
                    .add_enabled(can_restart, egui::Button::new(self.install.label()))
                    .clicked()
                {
                    self.msi_needs_confirm = false;
                    self.msi_finish_confirmed = false;
                    self.skipped.clear();
                    self.remind_at = 0;
                    self.job
                        .prepare_windows(self.install.clone(), release.tag.clone(), ui.ctx());
                }
            }
            Phase::Running | Phase::Restarting => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t(Text::UpdateWindowPreparing));
                });
            }
            Phase::Ready => {
                if self.msi_can_handoff(can_restart) {
                    self.job
                        .handoff_windows(self.install.clone(), release.tag.clone(), ui.ctx());
                } else {
                    if self.msi_finish_confirmed {
                        ui.label(t(Text::UpdateWindowFinishingFiles));
                    } else {
                        ui.label(t(Text::UpdateWindowInstallerVerified));
                        if ui
                            .button(t(if can_restart {
                                Text::UpdateWindowCloseAndInstall
                            } else {
                                Text::UpdateWindowFinishFilesAndInstall
                            }))
                            .clicked()
                        {
                            self.msi_finish_confirmed = true;
                        }
                    }
                    if ui.button(t(Text::UpdateWindowCancelInstall)).clicked() {
                        self.msi_needs_confirm = false;
                        self.msi_finish_confirmed = false;
                        self.job = Job::new();
                    }
                }
            }
            Phase::Installed => {
                ui.label(t(Text::UpdateWindowProgramsReady));
                if ui
                    .add_enabled(
                        can_restart,
                        egui::Button::new(t(Text::UpdateWindowRestartNow)),
                    )
                    .clicked()
                {
                    self.job.restart(self.install.clone(), ui.ctx());
                }
                if !can_restart {
                    ui.label(t(Text::UpdateWindowProgramsRestartWait));
                }
            }
            Phase::Restarted => {
                ui.label(t(Text::UpdateWindowProgramsRestarting));
            }
            Phase::Failed(error) => {
                ui.label(package::failure_headline(&error));
                ui.horizontal(|ui| {
                    if ui.button(t(Text::UpdateWindowTryAgain)).clicked() {
                        self.job = Job::new();
                    }
                    ui.hyperlink_to(
                        t(Text::UpdateWindowDownloadManually),
                        format!("{RELEASES}/tag/{}", release.tag),
                    );
                });
                return;
            }
        }
        ui.hyperlink_to(
            t(Text::UpdateWindowDownloadLink),
            format!("{RELEASES}/tag/{}", release.tag),
        );
    }

    /// Supplies a Homebrew job without starting any processes, for GPU screenshots.
    pub fn preview_homebrew(&mut self, installed: bool) {
        self.install = Install::Cask("/opt/homebrew".into());
        self.open = true;
        let output = "Running /opt/homebrew/bin/brew update\nAlready up-to-date.\nRunning /opt/homebrew/bin/brew upgrade --cask dutchman-cad/tap/dutchman-convert\n==> Downloading Dutchman Convert\n==> Upgrading dutchman-convert\n==> Moving App 'Dutchman Convert.app' to '/Applications/Dutchman Convert.app'";
        self.job.preview(
            self.release
                .as_ref()
                .map(|r| r.tag.clone())
                .unwrap_or_default(),
            if installed {
                Phase::Installed
            } else {
                Phase::Running
            },
            output,
        );
    }
    /// Supplies the Scoop confirmation without running any package-manager processes.
    pub fn preview_scoop(&mut self) {
        self.install = Install::Scoop("C:/Users/Owner/scoop/shims".into());
        self.job = Job::new();
        self.scoop_confirm = true;
        self.open = true;
    }
    /// Offers the newest release in a releases feed without networking, for GPU screenshots.
    pub fn preview_feed(&mut self, atom: &[u8]) {
        if let Ok(Some(release)) = parse_feed(atom) {
            self.preview(release);
            self.open = true;
        }
    }
    /// Shows the update window as it is while the latest release is being asked for.
    pub fn preview_checking(&mut self) {
        self.allowed = false;
        self.open = true;
        self.click = Click::Checking;
    }
    /// Shows the update window after a failed check, with its Retry button.
    pub fn preview_failed(&mut self, error: &str) {
        self.allowed = false;
        self.open = true;
        self.click = Click::Failed(failure_text(error));
    }
    /// Shows the update window after a download that could not reach GitHub, for GPU screenshots.
    pub fn preview_download_unreachable(&mut self) {
        self.install = Install::Zip("C:/Program Files/Dutchman".into());
        self.open = true;
        self.job.preview(
            self.release
                .as_ref()
                .map(|r| r.tag.clone())
                .unwrap_or_default(),
            Phase::Failed(package::unreachable_message().into()),
            "",
        );
    }
    /// Supplies a release without networking for UI previews and GPU screenshots.
    pub fn preview(&mut self, release: Release) {
        self.combined.preview_without_storage();
        self.allowed = false;
        self.install = Install::Direct;
        self.release = Some(release);
        self.skipped.clear();
        self.remind_at = 0;
    }
}

#[cfg(test)]
mod tests;

/// Release notes without a first line that only repeats the version the heading already names.
fn notes_body<'a>(notes: &'a str, tag: &str) -> &'a str {
    let version = tag.trim_start_matches('v');
    let trimmed = notes.trim_start();
    match trimmed.split_once('\n') {
        Some((first, rest))
            if first
                .trim()
                .trim_start_matches("Dutchman")
                .trim()
                .trim_start_matches('v')
                == version =>
        {
            rest.trim_start()
        }
        None if trimmed
            .trim()
            .trim_start_matches("Dutchman")
            .trim()
            .trim_start_matches('v')
            == version =>
        {
            ""
        }
        _ => trimmed,
    }
}
