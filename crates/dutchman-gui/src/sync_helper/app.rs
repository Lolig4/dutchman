//! Dutchman Sync as a program: the tray process, and the window it opens.

use dutchman_core::activity::Process;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::Arc;

use dutchman::sync::WatchSettings;
use dutchman::sync_state;

use super::controller::{self, Msg, Shell};
use super::engine::{RealEngine, Supervisor};
use super::instance;
use super::notify::Desktop;
use super::say;
use super::tray::{self, TrayControl};
use crate::i18n::Text;

/// The window's argument: open the folder window and nothing else.
pub const WINDOW_ARG: &str = "--window";

/// Keep a source folder converted into an output folder, then show the window:
/// `--add SOURCE OUTPUT`. The Dutchman app starts Sync this way after a conversion.
pub const ADD_ARG: &str = "--add";

/// The arguments that start Dutchman Sync watching `source`, converting into `output`.
pub fn add_arguments(source: &Path, output: &Path) -> Vec<OsString> {
    vec![ADD_ARG.into(), source.into(), output.into()]
}

/// The two folders of an `--add SOURCE OUTPUT` command line (`args` is everything after the
/// program name). Nothing else may follow them.
pub fn parse_add(args: &[OsString]) -> Option<(PathBuf, PathBuf)> {
    match args {
        [flag, source, output] if flag == ADD_ARG => {
            Some((PathBuf::from(source), PathBuf::from(output)))
        }
        _ => None,
    }
}

/// Adds the folders to the shared state, turned on, as the window's Start button does.
pub fn add_folders(state_file: &Path, source: &Path, output: &Path) -> Result<(), String> {
    let locale = crate::i18n::current_locale();
    let (source, output) =
        super::window::check(locale, &source.to_string_lossy(), &output.to_string_lossy())?;
    super::window::start(locale, state_file, source, output)
}

/// The converter program: the `dutchman` command beside this program (or in the macOS app's
/// Helpers folder), else this program itself, which converts one file in a child of its own
/// as the desktop app does.
pub fn converter(exe: &Path) -> PathBuf {
    let name = if cfg!(windows) {
        "dutchman.exe"
    } else {
        "dutchman"
    };
    let beside = exe.parent().map(|dir| dir.join(name));
    let helpers = exe
        .parent()
        .and_then(Path::parent)
        .map(|contents| contents.join("Helpers").join(name));
    [beside, helpers]
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
        .unwrap_or_else(|| exe.to_path_buf())
}

/// The Dutchman app's program: beside this one, as the archives and the AppImage lay them out.
pub fn dutchman_app(exe: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "dutchman-gui.exe"
    } else {
        "dutchman-gui"
    };
    exe.parent()
        .map(|dir| dir.join(name))
        .filter(|path| path.is_file())
}

struct TrayShell {
    exe: PathBuf,
    control: Arc<dyn TrayControl>,
    window: Option<Process>,
}

impl Shell for TrayShell {
    fn show_window(&mut self) {
        // Ask the existing window to restore and focus itself.
        if let Some(child) = &mut self.window {
            if matches!(child.try_wait(), Ok(None)) {
                if let Some(state) = sync_state::path() {
                    let _ = std::fs::write(state.with_extension("show"), b"show");
                }
                return;
            }
        }
        // visible: Open the app, file, folder or installer requested by the user.
        let mut command =
            dutchman_launcher::visible_command(crate::sync_entry::reexec_program(&self.exe));
        command.arg(WINDOW_ARG);
        self.window = dutchman_core::activity::spawn(&mut command, "open the Sync window")
            .map_err(|e| eprintln!("dutchman-sync: cannot open the window: {e}"))
            .ok();
    }

    fn open_app(&mut self) {
        const OPEN_APP: &str = "open Dutchman";
        let started = if let Some(app) = dutchman_app(&self.exe) {
            // visible: Open the app, file, folder or installer requested by the user.
            let mut command = dutchman_launcher::visible_command(app);
            dutchman_core::activity::launch(&mut command, OPEN_APP)
        } else if cfg!(target_os = "macos") {
            // visible: Open the app, file, folder or installer requested by the user.
            let mut command = dutchman_launcher::visible_command("open");
            command.args(["-a", "Dutchman Convert"]);
            dutchman_core::activity::launch(&mut command, OPEN_APP)
        } else {
            Err(std::io::Error::other(
                "the Dutchman app is not installed beside Dutchman Sync",
            ))
        };
        if let Err(e) = started {
            eprintln!("dutchman-sync: cannot open Dutchman: {e}");
        }
    }

    fn show_paused(&mut self, paused: bool) {
        self.control.set_paused(paused);
    }

    fn finished(&mut self) {
        close_window(&mut self.window);
        self.control.exit();
    }
}

/// Runs Dutchman Sync in the tray. `background` is set when the system started it at login.
pub fn run_tray(background: bool) -> Result<(), String> {
    run_tray_with(background, false)
}

/// Runs Dutchman Sync in the tray and opens its window at once (after `--add`).
pub fn run_tray_showing_window() -> Result<(), String> {
    run_tray_with(false, true)
}

fn run_tray_with(background: bool, open_window: bool) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| say(Text::SyncStartupNoProgram, &[("reason", &e.to_string())]))?;
    let state_file = sync_state::path().ok_or_else(|| say(Text::SyncStartupNoConfigFolder, &[]))?;
    let dir = state_file
        .parent()
        .ok_or_else(|| say(Text::SyncStartupNoStateFolder, &[]))?
        .to_path_buf();
    dutchman_core::activity::set_default(dir.join(dutchman_core::activity::FILE_NAME));
    let guard = match instance::launch(&dir) {
        Ok(instance::Launch::First(guard)) => guard,
        // The running copy was asked to open its window.
        Ok(instance::Launch::Running) => return Ok(()),
        Err(e) => {
            return Err(say(
                Text::SyncStartupAlreadyRunning,
                &[("reason", &e.to_string())],
            ))
        }
    };
    let (messages, receiver) = channel();
    let (show, shown) = channel();
    guard
        .serve(show)
        .map_err(|e| say(Text::SyncStartupSecondLaunch, &[("reason", &e.to_string())]))?;
    let forward = messages.clone();
    std::thread::spawn(move || {
        while shown.recv().is_ok() {
            if forward.send(Msg::ShowWindow).is_err() {
                break;
            }
        }
    });
    if open_window {
        // The first message the controller reads; a copy already showing its window just focuses.
        let _ = messages.send(Msg::ShowWindow);
    }
    let engine = Arc::new(RealEngine {
        settings: WatchSettings::new(converter(&exe)),
    });
    let result = tray::run(messages, move |control| {
        let mut supervisor = Supervisor::new(engine, Arc::new(Desktop), Some(state_file.clone()));
        let mut shell = TrayShell {
            exe,
            control,
            window: None,
        };
        controller::run(
            &receiver,
            &mut supervisor,
            &mut shell,
            &state_file,
            background,
        );
    });
    drop(guard);
    result
}

fn close_window(window: &mut Option<Process>) {
    if let Some(mut child) = window.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn add_takes_exactly_a_source_and_an_output_folder() {
        let args = |list: &[&str]| {
            list.iter()
                .map(|arg| OsString::from(*arg))
                .collect::<Vec<_>>()
        };
        let (source, output) = (Path::new("/cad/in"), Path::new("/cad/out"));
        assert_eq!(
            add_arguments(source, output),
            args(&["--add", "/cad/in", "/cad/out"])
        );
        assert_eq!(
            parse_add(&add_arguments(source, output)),
            Some((source.to_path_buf(), output.to_path_buf()))
        );
        assert_eq!(parse_add(&args(&["--add", "/cad/in"])), None);
        assert_eq!(parse_add(&args(&["--add", "/a", "/b", "/c"])), None);
        assert_eq!(parse_add(&args(&["--window", "/a", "/b"])), None);
    }

    #[test]
    fn add_puts_the_folder_pair_in_the_shared_state_turned_on() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("cad");
        let output = dir.path().join("converted");
        std::fs::create_dir(&source).unwrap();
        let state_file = dir.path().join("sync-state.json");
        add_folders(&state_file, &source, &output).unwrap();
        let state = sync_state::read_from(&state_file);
        let folder = state.folder(&output).unwrap();
        assert_eq!(folder.source.as_deref(), Some(source.as_path()));
        assert!(folder.enabled && !state.paused);
        assert!(output.is_dir());
        // A source that is not a folder is refused and adds nothing.
        let other = dir.path().join("elsewhere");
        assert!(add_folders(&state_file, &dir.path().join("no-such"), &other).is_err());
        assert!(sync_state::read_from(&state_file).folder(&other).is_none());
    }

    #[test]
    fn quitting_reaps_the_window_child() {
        let child = dutchman_core::background_command("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let mut window = Some(Process::started(
            child,
            std::path::Path::new("sleep"),
            "open the Sync window",
        ));
        close_window(&mut window);
        assert!(window.is_none());
    }
}
