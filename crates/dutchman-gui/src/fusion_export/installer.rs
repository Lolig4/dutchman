//! The find-and-set-up part of the "Export from Fusion" window: shown while no exporter has
//! announced itself. The exporter is set up by the CAD Lifeboat app, so this part installs that
//! app when it is missing (its installer, checked against the release's checksums) and opens it
//! when it is there. Anything else it finds is an exporter the person installed by hand, which
//! is used as it is. The window's [`Panel`](super::Panel) looks for the agent file; once the
//! exporter announces itself it carries on with the list of designs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};

use super::agent::{Agent, Presence};
use super::install;
use crate::i18n::{self, Locale, Text};
use crate::onshape::lifeboat::LIFEBOAT_DOWNLOAD_URL;
use crate::theme;

/// How often the add-ins folder is read while the window is open.
const POLL: Duration = Duration::from_secs(3);
const APP_POLL: Duration = Duration::from_secs(30);

/// The app lookup can start a system helper; reuse its answer between folder reads.
#[derive(Default)]
struct AppCheck {
    last: Option<(Instant, bool)>,
}

impl AppCheck {
    fn poll(&mut self, now: Instant, installed: fn() -> bool) -> bool {
        if let Some((checked, answer)) = self.last {
            if now.saturating_duration_since(checked) < APP_POLL {
                return answer;
            }
        }
        let answer = installed();
        self.last = Some((now, answer));
        answer
    }
}

/// What the install button has done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    Idle,
    /// Downloading, checking and running the app's installer.
    Running,
    /// The app is installed; `true` when it was opened as well.
    Done(bool),
    Failed(String),
}

/// What this computer can do for the app: the things the window asks of the system, replaced
/// in tests.
#[derive(Clone, Copy)]
pub struct Hooks {
    /// Whether the app is installed.
    pub app_installed: fn() -> bool,
    /// Opens the app.
    pub open_app: fn() -> std::io::Result<()>,
    /// Installs the app from its latest release.
    pub install_app: fn() -> Result<(), String>,
}

impl Default for Hooks {
    fn default() -> Self {
        Self {
            app_installed: crate::updates::sources::lifeboat::installed,
            open_app: crate::onshape::lifeboat::start,
            install_app: crate::updates::lifeboat_install::install_latest,
        }
    }
}

enum Message {
    Installed(Option<String>),
    App(bool),
    Finished(Result<bool, String>),
}

/// The state: what is in Fusion's Add-Ins folder (a hand-installed exporter), whether the app is
/// installed, and what the install button is doing.
pub struct Installer {
    installed: Option<String>,
    /// None until the first look.
    app: Option<bool>,
    install: Install,
    /// The last attempt to open the app failed.
    open_failed: bool,
    /// The app was started from this window, so the add-in may come up on its own.
    app_started: bool,
    hooks: Hooks,
    /// No background reads (tests and screenshots).
    frozen: bool,
    sender: Sender<Message>,
    receiver: Receiver<Message>,
    stop: Option<Arc<AtomicBool>>,
}

impl Default for Installer {
    fn default() -> Self {
        Self::new()
    }
}

impl Installer {
    pub fn new() -> Self {
        let (sender, receiver) = channel();
        Self {
            installed: None,
            app: None,
            install: Install::Idle,
            open_failed: false,
            app_started: false,
            hooks: Hooks::default(),
            frozen: false,
            sender,
            receiver,
            stop: None,
        }
    }

    /// Reads the Add-Ins folder and looks for the app now and then while the window is open.
    /// Does nothing when already running.
    pub fn start(&mut self, ctx: &egui::Context) {
        if self.frozen || self.stop.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.stop = Some(stop.clone());
        let (sender, ctx2, hooks) = (self.sender.clone(), ctx.clone(), self.hooks);
        std::thread::spawn(move || {
            let mut app_check = AppCheck::default();
            while !stop.load(Ordering::Relaxed) {
                let installed =
                    install::addins_dir().and_then(|dir| install::installed_version(&dir));
                let app = app_check.poll(Instant::now(), hooks.app_installed);
                if sender.send(Message::Installed(installed)).is_err()
                    || sender.send(Message::App(app)).is_err()
                {
                    return;
                }
                ctx2.request_repaint();
                let mut waited = Duration::ZERO;
                while waited < POLL && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                    waited += Duration::from_millis(100);
                }
            }
        });
    }

    /// Stops the background reads (the window closed).
    pub fn halt(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn drain(&mut self) {
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                Message::Installed(installed) => self.installed = installed,
                Message::App(app) => {
                    // An install in progress decides the state itself.
                    if self.install != Install::Running {
                        self.app = Some(app);
                    }
                }
                Message::Finished(Ok(opened)) => {
                    self.app = Some(true);
                    self.install = Install::Done(opened);
                }
                Message::Finished(Err(why)) => self.install = Install::Failed(why),
            }
        }
    }

    /// Downloads the app's installer, checks and runs it, then opens the app.
    fn start_install(&mut self, ctx: &egui::Context) {
        self.install = Install::Running;
        let (sender, ctx, hooks) = (self.sender.clone(), ctx.clone(), self.hooks);
        std::thread::spawn(move || {
            let result = (hooks.install_app)().map(|()| (hooks.open_app)().is_ok());
            let _ = sender.send(Message::Finished(result));
            ctx.request_repaint();
        });
    }

    fn open_app(&mut self) {
        self.open_failed = (self.hooks.open_app)().is_err();
        if !self.open_failed {
            self.app_started = true;
        }
    }

    /// The content while no exporter is there to take a job. `offered` is whether this
    /// computer can run Fusion at all; `presence` is what the agent folder says.
    pub fn ui(&mut self, ui: &mut egui::Ui, offered: bool, presence: &Presence) {
        self.drain();
        let palette = theme::palette(ui);
        match presence {
            Presence::Running(agent) => {
                ui.label(
                    RichText::new(tr(Text::FusionWindowExporterRunning))
                        .strong()
                        .color(palette.spectre),
                );
                ui.label(running_line(Locale::default(), agent));
            }
            Presence::Unresponsive(agent) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tr(Text::FusionWindowBusyTitle)).strong());
                });
                ui.label(i18n::format(
                    Locale::default(),
                    Text::FusionWindowBusyBody,
                    &[("version", &agent.version)],
                ));
            }
            Presence::Invalid(why) => {
                ui.label(RichText::new(why).color(palette.danger));
                self.not_found(ui, offered);
            }
            Presence::Absent | Presence::Gone => self.not_found(ui, offered),
        }
        if let Install::Failed(why) = &self.install {
            if presence.agent().is_none() {
                ui.add_space(theme::SPACE_2);
                ui.label(RichText::new(why).color(palette.danger));
            }
        }
    }

    fn not_found(&mut self, ui: &mut egui::Ui, offered: bool) {
        let palette = theme::palette(ui);
        if !offered {
            ui.label(tr(Text::FusionWindowNeedsFusion));
            return;
        }
        match self.install.clone() {
            Install::Running => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(Text::FusionWindowAppInstalling));
                });
                return;
            }
            Install::Done(opened) => {
                let (title, body) = if opened {
                    (
                        Text::FusionWindowAppDoneOpened,
                        Text::FusionWindowAppInstalledBody,
                    )
                } else {
                    (
                        Text::FusionWindowAppDoneInstaller,
                        Text::FusionWindowAppDoneInstallerBody,
                    )
                };
                ui.label(RichText::new(tr(title)).strong().color(palette.spectre));
                ui.label(tr(body));
                self.waiting(ui);
                return;
            }
            Install::Idle | Install::Failed(_) => {}
        }
        // An exporter put there by hand is used as it is; it only needs switching on.
        if let Some(have) = self.installed.clone() {
            ui.label(RichText::new(tr(Text::FusionWindowSwitchedOffTitle)).strong());
            ui.label(i18n::format(
                Locale::default(),
                Text::FusionWindowSwitchedOffBody,
                &[("version", &have)],
            ));
            switch_on_steps(ui);
            return;
        }
        match self.app {
            // The first look has not finished.
            None => {}
            Some(true) => {
                ui.label(RichText::new(tr(Text::FusionWindowAppInstalledTitle)).strong());
                ui.label(tr(Text::FusionWindowAppInstalledBody));
                ui.add_space(theme::SPACE_2);
                if ui.button(tr(Text::FusionWindowAppOpen)).clicked() {
                    self.open_app();
                }
                if self.open_failed {
                    ui.label(
                        RichText::new(tr(Text::FusionWindowAppOpenFailed)).color(palette.danger),
                    );
                }
                // Waiting only makes sense once the app has been started.
                if self.app_started {
                    self.waiting(ui);
                }
            }
            Some(false) => {
                ui.label(RichText::new(tr(Text::FusionWindowAppMissingTitle)).strong());
                ui.label(tr(Text::FusionWindowAppMissingBody));
                ui.add_space(theme::SPACE_2);
                if ui.button(tr(Text::FusionWindowAppInstall)).clicked() {
                    self.start_install(ui.ctx());
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr(Text::FusionWindowAppInstallNote));
                    ui.hyperlink_to(tr(Text::FusionWindowAppReleases), LIFEBOAT_DOWNLOAD_URL);
                });
            }
        }
    }

    fn waiting(&self, ui: &mut egui::Ui) {
        ui.add_space(theme::SPACE_2);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(tr(Text::FusionWindowAppWaiting));
        });
    }

    /// Shows a state without looking at this computer: for tests and screenshots. Background
    /// reads stop. `app` is whether CAD Lifeboat is installed.
    #[doc(hidden)]
    pub fn preview(&mut self, installed: Option<&str>, app: bool, step: Install) {
        self.halt();
        self.frozen = true;
        self.installed = installed.map(str::to_owned);
        self.app = Some(app);
        self.app_started = false;
        self.install = step;
    }

    /// Replaces what the window asks of the system (tests only).
    #[doc(hidden)]
    pub fn set_hooks(&mut self, hooks: Hooks) {
        self.hooks = hooks;
    }

    /// What the install button has done so far.
    #[doc(hidden)]
    pub fn install_state(&mut self) -> Install {
        self.drain();
        self.install.clone()
    }

    /// Current installation state, including activity reserved by the install button.
    #[doc(hidden)]
    pub fn state(&self) -> &Install {
        &self.install
    }
}

impl Drop for Installer {
    fn drop(&mut self) {
        self.halt();
    }
}

/// A string of this window in the app's language.
fn tr(text: Text) -> &'static str {
    i18n::text(Locale::default(), text)
}

/// "Version 0.4.0, in Fusion 2.0.21508."
fn running_line(locale: Locale, agent: &Agent) -> String {
    match &agent.fusion_version {
        Some(fusion) => i18n::format(
            locale,
            Text::FusionWindowExporterVersionIn,
            &[("version", &agent.version), ("fusion", fusion)],
        ),
        None => i18n::format(
            locale,
            Text::FusionWindowExporterVersion,
            &[("version", &agent.version)],
        ),
    }
}

/// The steps to switch the exporter on in Fusion, in order.
const SWITCH_ON_STEPS: [Text; 4] = [
    Text::FusionWindowSwitchOnStep1,
    Text::FusionWindowSwitchOnStep2,
    Text::FusionWindowSwitchOnStep3,
    Text::FusionWindowSwitchOnStep4,
];

/// One numbered switch-on step: "1. Tick Run on Startup."
fn switch_on_step(locale: Locale, number: usize, step: Text) -> String {
    format!("{number}. {}", i18n::text(locale, step))
}

/// The one thing the person has to do themselves, in plain words.
fn switch_on_steps(ui: &mut egui::Ui) {
    ui.add_space(theme::SPACE_2);
    ui.label(RichText::new(tr(Text::FusionWindowSwitchOnTitle)).strong());
    for (number, step) in (1..).zip(SWITCH_ON_STEPS) {
        ui.label(switch_on_step(Locale::default(), number, step));
    }
    ui.add_space(theme::SPACE_2);
    ui.label(tr(Text::FusionWindowSwitchOnManual));
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(tr(Text::FusionWindowSwitchOnWaiting));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn app_lookup_is_cached_between_folder_polls() {
        static CHECKS: AtomicUsize = AtomicUsize::new(0);
        fn installed() -> bool {
            CHECKS.fetch_add(1, Ordering::SeqCst) != 0
        }
        let mut cache = AppCheck::default();
        let now = Instant::now();
        for seconds in (0..30).step_by(3) {
            assert!(!cache.poll(now + Duration::from_secs(seconds), installed));
        }
        assert_eq!(CHECKS.load(Ordering::SeqCst), 1);
        assert!(cache.poll(now + APP_POLL, installed));
        assert_eq!(CHECKS.load(Ordering::SeqCst), 2);
        assert!(cache.poll(now + APP_POLL + POLL, installed));
        assert_eq!(CHECKS.load(Ordering::SeqCst), 2);
    }

    /// The installer drawn as the window's content, with the state the panel would hand it.
    struct State {
        installer: Installer,
        offered: bool,
        presence: Presence,
    }

    fn state(
        offered: bool,
        presence: Presence,
        installed: Option<&str>,
        app: bool,
        step: Install,
    ) -> State {
        let mut installer = Installer::new();
        installer.preview(installed, app, step);
        State {
            installer,
            offered,
            presence,
        }
    }

    fn harness(state: State) -> Harness<'static, State> {
        Harness::builder()
            .with_size(egui::vec2(600.0, 500.0))
            .build_state(
                |ctx, state: &mut State| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        state.installer.ui(ui, state.offered, &state.presence)
                    });
                },
                state,
            )
    }

    fn found() -> Agent {
        Agent {
            jobs_dir: "/jobs".into(),
            features: vec![],
            version: "0.4.0".into(),
            pid: Some(1),
            updated: Some(0),
            busy: None,
            job: None,
            fusion_version: Some("2.0.21508".into()),
        }
    }

    #[test]
    fn without_the_app_the_window_offers_to_install_it_and_nothing_else() {
        let mut h = harness(state(true, Presence::Absent, None, false, Install::Idle));
        h.run_steps(4);
        h.get_by_label("Install CAD Lifeboat");
        h.get_by_label("CAD Lifeboat is not installed.");
        h.get_by_label_contains("sets up the Fusion add-in");
        assert!(h.query_by_label("Open CAD Lifeboat").is_none());
        assert!(h.query_by_label("Install the Fusion exporter").is_none());
        let mut h = harness(state(false, Presence::Gone, None, false, Install::Idle));
        h.run_steps(4);
        assert!(h.query_by_label("Install CAD Lifeboat").is_none());
        h.get_by_label_contains("Windows and macOS");
    }

    #[test]
    fn with_the_app_the_window_opens_it_and_offers_no_install() {
        let mut h = harness(state(true, Presence::Absent, None, true, Install::Idle));
        h.run_steps(4);
        h.get_by_label("Open CAD Lifeboat");
        h.get_by_label("CAD Lifeboat is installed.");
        assert!(h.query_by_label("Install CAD Lifeboat").is_none());
    }

    #[test]
    fn an_agent_file_that_cannot_be_used_is_said_and_the_app_still_offered() {
        let why = "The Fusion exporter's agent file names a jobs folder outside your .cad-export folder, so Dutchman will not use it.";
        let mut h = harness(state(
            true,
            Presence::Invalid(why.into()),
            None,
            false,
            Install::Idle,
        ));
        h.run_steps(4);
        h.get_by_label(why);
        h.get_by_label("Install CAD Lifeboat");
    }

    #[test]
    fn fusion_busy_waits_and_offers_nothing() {
        let mut h = harness(state(
            true,
            Presence::Unresponsive(found()),
            None,
            false,
            Install::Idle,
        ));
        h.run_steps(4);
        assert!(h.query_by_label("Install CAD Lifeboat").is_none());
        h.get_by_label("Fusion is busy");
    }

    #[test]
    fn a_found_exporter_offers_neither_install_nor_open() {
        let mut h = harness(state(
            true,
            Presence::Running(found()),
            None,
            false,
            Install::Idle,
        ));
        h.run_steps(4);
        assert!(h.query_by_label("Install CAD Lifeboat").is_none());
        assert!(h.query_by_label("Open CAD Lifeboat").is_none());
        h.get_by_label("The Fusion exporter is running");
    }

    #[test]
    fn an_exporter_installed_by_hand_gets_the_switch_on_steps_and_no_offer() {
        for app in [false, true] {
            let mut h = harness(state(
                true,
                Presence::Absent,
                Some("0.4.1"),
                app,
                Install::Idle,
            ));
            h.run_steps(4);
            h.get_by_label("The Fusion exporter is installed, but not switched on");
            h.get_by_label_contains("Shift+S");
            assert!(h.query_by_label("Install CAD Lifeboat").is_none());
            assert!(h.query_by_label("Open CAD Lifeboat").is_none());
        }
    }

    #[test]
    fn a_running_install_shows_progress_and_a_finished_one_says_what_happened() {
        let mut h = harness(state(true, Presence::Absent, None, false, Install::Running));
        h.run_steps(4);
        h.get_by_label_contains("installing CAD Lifeboat");
        assert!(h.query_by_label("Install CAD Lifeboat").is_none());
        let mut h = harness(state(
            true,
            Presence::Absent,
            None,
            true,
            Install::Done(true),
        ));
        h.run_steps(4);
        h.get_by_label("CAD Lifeboat is installed and open.");
        let mut h = harness(state(
            true,
            Presence::Absent,
            None,
            false,
            Install::Done(false),
        ));
        h.run_steps(4);
        h.get_by_label("CAD Lifeboat's installer is open.");
    }

    fn click_install(h: &mut Harness<'static, State>) {
        h.run_steps(4);
        h.get_by_label("Install CAD Lifeboat").click();
        let started = std::time::Instant::now();
        while matches!(
            h.state_mut().installer.install_state(),
            Install::Idle | Install::Running
        ) {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "install did not finish"
            );
            std::thread::sleep(Duration::from_millis(20));
            h.step();
        }
        h.run_steps(4);
    }

    #[test]
    fn the_install_button_installs_the_app_and_then_opens_it() {
        static INSTALLS: AtomicUsize = AtomicUsize::new(0);
        static OPENS: AtomicUsize = AtomicUsize::new(0);
        let mut s = state(true, Presence::Absent, None, false, Install::Idle);
        s.installer.set_hooks(Hooks {
            app_installed: || false,
            open_app: || {
                OPENS.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            install_app: || {
                INSTALLS.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        });
        let mut h = harness(s);
        click_install(&mut h);
        assert_eq!(h.state_mut().installer.install_state(), Install::Done(true));
        assert_eq!(
            (
                INSTALLS.load(Ordering::SeqCst),
                OPENS.load(Ordering::SeqCst)
            ),
            (1, 1)
        );
        h.get_by_label("CAD Lifeboat is installed and open.");
    }

    #[test]
    fn a_failed_install_says_why_never_opens_the_app_and_can_be_tried_again() {
        static OPENS: AtomicUsize = AtomicUsize::new(0);
        let mut s = state(true, Presence::Absent, None, false, Install::Idle);
        s.installer.set_hooks(Hooks {
            app_installed: || false,
            open_app: || {
                OPENS.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            install_app: || Err("The download does not match its checksum.".into()),
        });
        let mut h = harness(s);
        click_install(&mut h);
        assert_eq!(
            h.state_mut().installer.install_state(),
            Install::Failed("The download does not match its checksum.".into())
        );
        assert_eq!(OPENS.load(Ordering::SeqCst), 0);
        h.get_by_label("The download does not match its checksum.");
        h.get_by_label("Install CAD Lifeboat");
    }

    #[test]
    fn the_open_button_opens_the_app() {
        static OPENS: AtomicUsize = AtomicUsize::new(0);
        let mut s = state(true, Presence::Absent, None, true, Install::Idle);
        s.installer.set_hooks(Hooks {
            app_installed: || true,
            open_app: || {
                OPENS.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            install_app: || panic!("the app is already installed"),
        });
        let mut h = harness(s);
        h.run_steps(4);
        assert!(
            h.query_by_label(WAITING).is_none(),
            "no waiting before the app is started"
        );
        h.get_by_label("Open CAD Lifeboat").click();
        h.run_steps(4);
        assert_eq!(OPENS.load(Ordering::SeqCst), 1);
        h.get_by_label(WAITING);
    }

    const WAITING: &str =
        "Waiting for the Fusion add-in. This window carries on by itself when it starts.";

    #[test]
    fn no_waiting_spinner_while_the_app_is_not_installed() {
        let s = state(true, Presence::Absent, None, false, Install::Idle);
        let mut h = harness(s);
        h.run_steps(4);
        h.get_by_label("CAD Lifeboat is not installed.");
        h.get_by_label("Install CAD Lifeboat");
        assert!(h.query_by_label(WAITING).is_none());
    }

    #[test]
    fn the_waiting_spinner_shows_once_the_installer_has_run() {
        let mut s = state(true, Presence::Absent, None, false, Install::Idle);
        s.installer.set_hooks(Hooks {
            app_installed: || false,
            open_app: || Ok(()),
            install_app: || Ok(()),
        });
        let mut h = harness(s);
        click_install(&mut h);
        h.get_by_label(WAITING);
    }

    /// Each string of the exporter's set-up steps with the English it had before it moved to
    /// the catalogs.
    const PLAIN: &[(Text, &str)] = &[
        (
            Text::FusionWindowExporterRunning,
            "The Fusion exporter is running",
        ),
        (Text::FusionWindowBusyTitle, "Fusion is busy"),
        (
            Text::FusionWindowNeedsFusion,
            "Export from Fusion needs Fusion, which runs on Windows and macOS. Use it from one of those computers.",
        ),
        (
            Text::FusionWindowSwitchedOffTitle,
            "The Fusion exporter is installed, but not switched on",
        ),
        (Text::FusionWindowSwitchOnTitle, "Switch it on once in Fusion"),
        (
            Text::FusionWindowSwitchOnManual,
            "Dutchman cannot do this for you. This window keeps waiting and updates when the exporter starts.",
        ),
        (
            Text::FusionWindowSwitchOnWaiting,
            "Waiting for the Fusion exporter…",
        ),
    ];

    #[test]
    fn the_set_up_steps_read_as_before_in_a_language_with_every_string_pending() {
        for locale in [Locale::En, Locale::Pending] {
            for (text, english) in PLAIN {
                assert_eq!(i18n::text(locale, *text), *english, "{text:?}");
            }
            let mut agent = found();
            assert_eq!(
                running_line(locale, &agent),
                "Version 0.4.0, in Fusion 2.0.21508."
            );
            agent.fusion_version = None;
            assert_eq!(running_line(locale, &agent), "Version 0.4.0.");
            assert_eq!(
                i18n::format(locale, Text::FusionWindowBusyBody, &[("version", "0.4.0")]),
                "The Fusion exporter 0.4.0 is in Fusion, which is busy. Fusion can take a few \
                 minutes while it opens a large design. Waiting for it to answer."
            );
            assert_eq!(
                i18n::format(
                    locale,
                    Text::FusionWindowSwitchedOffBody,
                    &[("version", "0.4.0")]
                ),
                "Version 0.4.0 is in Fusion's Add-Ins folder; Fusion has not started it."
            );
            let steps: Vec<String> = (1..)
                .zip(SWITCH_ON_STEPS)
                .map(|(number, step)| switch_on_step(locale, number, step))
                .collect();
            assert_eq!(
                steps,
                [
                    "1. Open Fusion and press Shift+S (Utilities > Add-Ins > Scripts and Add-Ins).",
                    "2. Open the Add-Ins tab and find FusionBulkExport.",
                    "3. Tick Run on Startup.",
                    "4. Switch Run on.",
                ]
            );
        }
    }

    #[test]
    fn a_running_or_switched_off_exporter_draws_its_lines_from_the_catalog() {
        let mut h = harness(state(
            true,
            Presence::Running(found()),
            None,
            true,
            Install::Idle,
        ));
        h.run_steps(4);
        h.get_by_label(tr(Text::FusionWindowExporterRunning));
        h.get_by_label("Version 0.4.0, in Fusion 2.0.21508.");

        let mut h = harness(state(
            true,
            Presence::Absent,
            Some("0.4.0"),
            true,
            Install::Idle,
        ));
        h.run_steps(4);
        h.get_by_label(tr(Text::FusionWindowSwitchOnTitle));
        h.get_by_label("3. Tick Run on Startup.");
        h.get_by_label(tr(Text::FusionWindowSwitchOnWaiting));
    }
}
