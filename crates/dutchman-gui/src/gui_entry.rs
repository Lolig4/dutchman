//! `dutchman-gui`: the desktop app. See the crate's library for how it is built.

// No console window behind the app on Windows. `--version` and `--help` still print when the
// output is redirected; `dutchman --version` is the way to read the version from a terminal.

use crate as dutchman_gui;
use crate::i18n::{self, Locale, Text};

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;

/// The startup errors are in the catalogs under `startup.*` and still print in English.
fn say(text: Text, values: &[(&str, &str)]) -> String {
    i18n::format(Locale::default(), text, values)
}

fn graphics_help() -> &'static str {
    i18n::text(Locale::default(), Text::StartupGraphicsHelp)
}

const HELP: &str = "Convert native CAD designs into SolidCraft designs in a desktop window.

Usage: dutchman-gui [OPTIONS]
       dutchman-gui from-solidcraft <file.sc>

Options:
  -h, --help     Print help and exit
  -V, --version  Print version and exit
  --fetch-again <record>  Refresh an Onshape source through the fetch approval flow

Run without options to open the window, then add designs or folders to convert.
Use from-solidcraft to open the source actions for a design sent by SolidCraft.";

#[derive(Debug, PartialEq, Eq)]
enum Startup {
    Window,
    Design(std::path::PathBuf),
    FetchAgain(std::path::PathBuf),
    Help,
    Version,
}

/// Parses arguments after the program name without starting graphics or reading the environment.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<Startup, String> {
    let mut args = args.into_iter();
    let first = args.next();
    if first.as_deref() == Some(std::ffi::OsStr::new("from-solidcraft")) {
        let file = args
            .next()
            .ok_or_else(|| say(Text::StartupChooseDesign, &[]))?;
        if args.next().is_some() {
            return Err(say(Text::StartupOneDesign, &[]));
        }
        return Ok(Startup::Design(file.into()));
    }
    let args = first.into_iter().chain(args);
    let mut startup = Startup::Window;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--fetch-again") => {
                startup = Startup::FetchAgain(
                    args.next()
                        .map(std::path::PathBuf::from)
                        .ok_or_else(|| say(Text::StartupChooseLinkRecord, &[]))?,
                );
            }
            Some("--help" | "-h") => startup = Startup::Help,
            Some("--version" | "-V") if startup != Startup::Help => startup = Startup::Version,
            Some("--version" | "-V") => {}
            _ => {
                return Err(say(
                    Text::StartupUnknownArgument,
                    &[("argument", &arg.to_string_lossy())],
                ));
            }
        }
    }
    Ok(startup)
}

/// Stop a driver that stalls before eframe can return a startup error.
fn graphics_timed_out(ready: Receiver<()>, timeout: Duration) -> bool {
    matches!(ready.recv_timeout(timeout), Err(RecvTimeoutError::Timeout))
}

pub fn run(args: Vec<std::ffi::OsString>) -> ExitCode {
    if let Some(code) = dutchman::worker::run_if_worker() {
        return code;
    }
    let mut design = None;
    let mut fetch_again = None;
    match parse_args(args.into_iter().skip(1)) {
        Ok(Startup::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(Startup::Version) => {
            println!("dutchman-gui {}", dutchman::BUILD_VERSION);
            return ExitCode::SUCCESS;
        }
        Err(err) => {
            eprintln!("dutchman-gui: {err}");
            return ExitCode::from(2);
        }
        Ok(Startup::Window) => {}
        Ok(Startup::Design(path)) => match std::path::absolute(path) {
            Ok(path) => design = Some(path),
            Err(why) => {
                let why = why.to_string();
                eprintln!("{}", say(Text::StartupLocateDesign, &[("reason", &why)]));
                return ExitCode::FAILURE;
            }
        },
        Ok(Startup::FetchAgain(record)) => match std::path::absolute(record) {
            Ok(record) => fetch_again = Some(record),
            Err(why) => {
                let why = why.to_string();
                eprintln!(
                    "{}",
                    say(Text::StartupLocateLinkRecord, &[("reason", &why)])
                );
                return ExitCode::FAILURE;
            }
        },
    }
    let (sent, incoming) = channel();
    let guard = if let Some(dir) = dutchman::sync_state::config_dir() {
        match dutchman_gui::desktop_instance::launch(
            &dir,
            design
                .as_deref()
                .or(fetch_again.as_deref())
                .unwrap_or(std::path::Path::new("")),
        ) {
            Ok(dutchman_gui::desktop_instance::Launch::Running) => return ExitCode::SUCCESS,
            Ok(dutchman_gui::desktop_instance::Launch::First(guard)) => {
                if let Err(why) = guard.serve(sent) {
                    let why = why.to_string();
                    eprintln!("{}", say(Text::StartupCannotListen, &[("reason", &why)]));
                    return ExitCode::FAILURE;
                }
                Some(guard)
            }
            Err(why) => {
                let why = why.to_string();
                eprintln!("{}", say(Text::StartupCannotOpen, &[("reason", &why)]));
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let (ready, receiver) = channel();
    let watchdog = match std::thread::Builder::new()
        .name("graphics-startup".to_owned())
        .spawn(move || {
            if graphics_timed_out(receiver, Duration::from_secs(30)) {
                eprintln!(
                    "dutchman-gui: {}",
                    say(Text::StartupGraphicsTimeout, &[("help", graphics_help())])
                );
                std::process::exit(1);
            }
        }) {
        Ok(watchdog) => watchdog,
        Err(err) => {
            let err = err.to_string();
            eprintln!(
                "dutchman-gui: {}",
                say(Text::StartupCannotMonitorGraphics, &[("reason", &err)])
            );
            return ExitCode::FAILURE;
        }
    };
    let initialized = ready.clone();
    let result = dutchman_gui::native_paste::run(
        dutchman_gui::SETTINGS_NAME,
        dutchman_gui::options(),
        Box::new(move |cc| {
            // eframe creates the window and renderer before calling the app creator.
            let _ = initialized.send(());
            let mut app = dutchman_gui::App::new(cc);
            app.set_design_inbox(incoming);
            if let Some(path) = design {
                app.open_sent_design(path);
            }
            if let Some(record) = &fetch_again {
                app.fetch_again(record, &cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    );
    // An early error (or a normal close) also cancels the startup deadline.
    drop(ready);
    let _ = watchdog.join();
    drop(guard);
    finish(result)
}

fn window_failed(reason: &str) -> String {
    say(
        Text::StartupWindowFailed,
        &[("reason", reason), ("help", graphics_help())],
    )
}

fn finish(result: eframe::Result) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("dutchman-gui: {}", window_failed(&err.to_string()));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_arguments_choose_text_or_a_window() {
        assert_eq!(parse_args([]), Ok(Startup::Window));
        assert_eq!(
            parse_args(["from-solidcraft", "design with spaces.sc"].map(OsString::from)),
            Ok(Startup::Design("design with spaces.sc".into()))
        );
        assert!(parse_args([OsString::from("from-solidcraft")]).is_err());
        assert_eq!(
            parse_args(["--fetch-again", "design.link.json"].map(OsString::from)),
            Ok(Startup::FetchAgain("design.link.json".into()))
        );
        assert!(parse_args([OsString::from("--fetch-again")]).is_err());
        for arg in ["--version", "-V"] {
            assert_eq!(parse_args([OsString::from(arg)]), Ok(Startup::Version));
        }
        for arg in ["--help", "-h"] {
            assert_eq!(parse_args([OsString::from(arg)]), Ok(Startup::Help));
        }
        for arg in ["--unknown", "part.f3d"] {
            let message = parse_args([OsString::from(arg)]).unwrap_err();
            assert!(message.contains(arg));
            assert!(message.contains("--help"));
        }
        assert_eq!(
            parse_args(["--version", "--help"].map(OsString::from)),
            Ok(Startup::Help)
        );
        assert!(parse_args(["--help", "--unknown"].map(OsString::from)).is_err());
    }

    #[test]
    fn graphics_startup_has_a_deadline_until_ready_or_canceled() {
        let (ready, receiver) = channel();
        assert!(graphics_timed_out(receiver, Duration::ZERO));
        let (initialized, receiver) = channel();
        assert!(initialized.send(()).is_ok());
        assert!(!graphics_timed_out(receiver, Duration::ZERO));
        let (cancelled, receiver) = channel();
        drop(cancelled);
        assert!(!graphics_timed_out(receiver, Duration::ZERO));
        drop(ready);
    }

    #[test]
    fn a_window_error_returns_failure() {
        assert_eq!(finish(Ok(())), ExitCode::SUCCESS);
        let error = eframe::Error::AppCreation(Box::new(std::io::Error::other("no renderer")));
        assert_eq!(finish(Err(error)), ExitCode::FAILURE);
        assert!(graphics_help().contains("OpenGL"));
        assert!(graphics_help().contains("dutchman convert"));
    }

    type Values = &'static [(&'static str, &'static str)];

    #[test]
    fn the_startup_errors_keep_their_english_and_have_german() {
        const HELP: &str = "Check that a desktop session and working graphics drivers are \
            available (X11 or Wayland with OpenGL on Linux). Run dutchman-gui from a terminal \
            and include its diagnostics when reporting startup trouble. You can still convert \
            files with dutchman convert.";
        let cases: [(Text, Values, &str); 11] = [
            (
                Text::StartupChooseDesign,
                &[],
                "Choose a design file to open.",
            ),
            (
                Text::StartupOneDesign,
                &[],
                "Choose one design file at a time.",
            ),
            (
                Text::StartupChooseLinkRecord,
                &[],
                "Choose a link record to fetch again.",
            ),
            (
                Text::StartupUnknownArgument,
                &[("argument", "part.f3d")],
                "unknown argument 'part.f3d'. Run dutchman-gui --help for usage.",
            ),
            (
                Text::StartupLocateDesign,
                &[("reason", "no such folder")],
                "Cannot locate the design: no such folder. Use its full path and try again.",
            ),
            (
                Text::StartupLocateLinkRecord,
                &[("reason", "no such folder")],
                "Cannot locate the link record: no such folder. Use its full path and try again.",
            ),
            (
                Text::StartupCannotListen,
                &[("reason", "address in use")],
                "Cannot listen for designs: address in use",
            ),
            (
                Text::StartupCannotOpen,
                &[("reason", "access denied")],
                "Cannot open Dutchman: access denied",
            ),
            (Text::StartupGraphicsHelp, &[], HELP),
            (
                Text::StartupGraphicsTimeout,
                &[("help", "HELP")],
                "graphics did not initialize within 30 seconds. HELP",
            ),
            (
                Text::StartupCannotMonitorGraphics,
                &[("reason", "out of threads")],
                "cannot monitor graphics startup: out of threads",
            ),
        ];
        for (text, values, english) in cases {
            assert_eq!(say(text, values), english);
            let german = i18n::format(Locale::De, text, values);
            assert_ne!(german, english, "{text:?} has no German");
            for (_, value) in values {
                assert!(german.contains(value), "{german}");
            }
        }
        assert_eq!(
            window_failed("no renderer"),
            format!("cannot run the desktop window: no renderer. {HELP}")
        );
        assert_eq!(
            parse_args([OsString::from("from-solidcraft")]),
            Err("Choose a design file to open.".to_owned())
        );
        assert_eq!(
            parse_args(["from-solidcraft", "a.sc", "b.sc"].map(OsString::from)),
            Err("Choose one design file at a time.".to_owned())
        );
        assert_eq!(
            parse_args([OsString::from("--fetch-again")]),
            Err("Choose a link record to fetch again.".to_owned())
        );
    }
}
