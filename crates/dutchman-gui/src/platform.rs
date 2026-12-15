//! Handing files to the rest of the desktop: opening a design in SolidCraft, and showing a file
//! in the system's file manager. Each starts a process and returns at once; the process is
//! waited on in the background, so it never holds up the window.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::i18n::{self, Locale, Text};

/// The environment variable that names the SolidCraft app, when it is not on `PATH`.
pub const APP_ENV: &str = "SOLIDCRAFT_APP";

/// How a design was opened, so the window can say when the system default stood in.
#[derive(Debug, PartialEq, Eq)]
pub enum Opened {
    /// By the SolidCraft the version pill names, or the app found by `SOLIDCRAFT_APP` or `PATH`.
    SolidCraft,
    /// By the system's app for the design, because no SolidCraft was chosen or found.
    SystemDefault,
}

/// What to run to open a design in the SolidCraft a person chose.
#[derive(Debug, PartialEq, Eq)]
pub enum Launch {
    /// A program and its arguments, the design last.
    Run(PathBuf, Vec<OsString>),
    /// The chosen install has a command-line tool and no app beside it.
    CliOnly(String),
}

/// The platforms [`launch_for`] knows how to open an app on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// The message for a chosen `solidcraft-cli` that has no SolidCraft app next to it.
fn cli_only_message(cli: &Path) -> String {
    format!(
        "The SolidCraft you chose ({}) is a command-line install with no SolidCraft app next to it, so Dutchman cannot open the design in it. Install the SolidCraft app of that release, or choose a different solidcraft-cli in the SolidCraft version window.",
        cli.display()
    )
}

/// The Flatpak app ID when `cli` lives inside a Flatpak install (`…/flatpak/app/<id>/…`).
fn flatpak_id(cli: &Path) -> Option<String> {
    // The launcher Dutchman writes for a Flatpak SolidCraft stands for that app.
    if let Some(id) = dutchman_solidcraft::flatpak_app_of(cli) {
        return Some(id);
    }
    let parts: Vec<_> = cli
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    let at = parts
        .windows(2)
        .position(|w| matches!(w, [a, b] if a == "flatpak" && b == "app"))?;
    let id = parts.get(at + 2)?;
    id.contains('.').then(|| id.to_string())
}

/// How to open `design` in the SolidCraft whose `solidcraft-cli` is `cli`: the macOS bundle it
/// sits in (`open -a`, which works whatever the bundle's ID, `ai.storyteller.solidcraft` before
/// 0.49 or `io.tangencylabs.solidcraft` since), the app, AppImage or Flatpak of the same install
/// on Linux, `SolidCraft.exe` beside it on Windows. `is_file` says whether a path exists, so
/// this runs on every platform in tests.
pub fn launch_for(os: Os, cli: &Path, design: &Path, is_file: &dyn Fn(&Path) -> bool) -> Launch {
    let design = OsString::from(design);
    let dir = cli.parent().unwrap_or(Path::new(""));
    match os {
        Os::Mac => match cli
            .ancestors()
            .find(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
        {
            Some(app) => Launch::Run(PathBuf::from("open"), vec!["-a".into(), app.into(), design]),
            None => Launch::CliOnly(cli_only_message(cli)),
        },
        Os::Windows => ["SolidCraft.exe", "solidcraft.exe"]
            .iter()
            .map(|n| dir.join(n))
            .find(|c| is_file(c))
            .map(|exe| Launch::Run(exe, vec![design]))
            .unwrap_or_else(|| Launch::CliOnly(cli_only_message(cli))),
        Os::Linux => {
            if let Some(id) = flatpak_id(cli) {
                return Launch::Run(
                    PathBuf::from("flatpak"),
                    vec!["run".into(), id.into(), design],
                );
            }
            [
                "solidcraft",
                "SolidCraft",
                "SolidCraft.AppImage",
                "solidcraft.AppImage",
            ]
            .iter()
            .map(|n| dir.join(n))
            .find(|c| is_file(c))
            .map(|app| Launch::Run(app, vec![design]))
            .unwrap_or_else(|| Launch::CliOnly(cli_only_message(cli)))
        }
    }
}

/// Opens `design` in SolidCraft. With a `solidcraft-cli` chosen (the version pill's), that
/// install's own app opens it, and a CLI-only install is refused with a message rather than
/// opening another release. With none chosen: the app `SOLIDCRAFT_APP` names, else `solidcraft`
/// on `PATH` or beside this program, else whatever the system opens the design's extension with.
pub fn open_in_solidcraft(design: &Path, chosen_cli: Option<&Path>) -> Result<Opened, String> {
    if let Some(cli) = chosen_cli {
        return match launch_for(Os::current(), cli, design, &|p| p.is_file()) {
            Launch::Run(program, args) => {
                // visible: Open the app, file, folder or installer requested by the user.
                spawn(
                    dutchman_launcher::visible_command(program).args(args),
                    "open the design in SolidCraft",
                )
                .map(|()| Opened::SolidCraft)
            }
            Launch::CliOnly(message) => Err(message),
        };
    }
    match solidcraft_app() {
        // visible: Open the app, file, folder or installer requested by the user.
        Some(app) => spawn(
            dutchman_launcher::visible_command(app).arg(design),
            "open the design in SolidCraft",
        )
        .map(|()| Opened::SolidCraft),
        None => open(design).map(|()| Opened::SystemDefault),
    }
}

/// Whether a SolidCraft app was found, to say so beside the button.
pub fn has_solidcraft_app() -> bool {
    solidcraft_app().is_some()
}

fn solidcraft_app() -> Option<PathBuf> {
    if let Some(app) = std::env::var_os(APP_ENV).map(PathBuf::from) {
        return app.is_file().then_some(app);
    }
    let name = OsString::from(if cfg!(windows) {
        "solidcraft.exe"
    } else {
        "solidcraft"
    });
    on_path(&name).or_else(|| {
        let app = std::env::current_exe().ok()?.parent()?.join(&name);
        app.is_file().then_some(app)
    })
}

fn on_path(name: &OsString) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Why [`open`] and [`reveal`] start a program, for the activity log.
const OPEN: &str = "open a file with its default app";
const REVEAL: &str = "show a file in its folder";

/// Opens `path` with the system's default app for it.
pub fn open(path: &Path) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        // visible: Open the app, file, folder or installer requested by the user.
        spawn(dutchman_launcher::visible_command("open").arg(path), OPEN)
    } else if cfg!(windows) {
        explorer(path, false, OPEN)
    } else {
        // visible: Open the app, file, folder or installer requested by the user.
        spawn(
            dutchman_launcher::visible_command("xdg-open").arg(path),
            OPEN,
        )
    }
}

/// Shows `path` in the system's file manager: selected where the file manager can select it,
/// else its folder.
pub fn reveal(path: &Path) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        spawn(&mut unix_reveal_command(path, true), REVEAL)
    } else if cfg!(windows) {
        explorer(path, true, REVEAL)
    } else {
        spawn(&mut unix_reveal_command(path, false), REVEAL)
    }
}

// Keep paths as single arguments, including spaces and shell metacharacters.
fn unix_reveal_command(path: &Path, macos: bool) -> Command {
    // visible: Open the app, file, folder or installer requested by the user.
    let mut command = dutchman_launcher::visible_command(if macos { "open" } else { "xdg-open" });
    if macos {
        command.arg("-R").arg(path);
    } else {
        command.arg(path.parent().unwrap_or(path));
    }
    command
}

/// Starts `command` to do `purpose` and reaps it in the background.
fn spawn(command: &mut Command, purpose: &str) -> Result<(), String> {
    dutchman_core::activity::launch(command, purpose).map_err(|err| {
        format!(
            "could not start {}: {err}",
            command.get_program().to_string_lossy()
        )
    })
}

/// Explorer requires native separators, including when an app built a mixed path.
pub fn windows_path(path: &str) -> String {
    path.replace('/', "\\")
}

pub fn display_path(path: &Path) -> String {
    let path = path.display().to_string();
    if cfg!(windows) {
        windows_path(&path)
    } else {
        path
    }
}

/// Explorer parses /select itself. Quote only the path, keeping /select,<path> together.
pub fn explorer_argument(path: &str, select: bool) -> String {
    let path = windows_path(path);
    format!("{}\"{path}\"", if select { "/select," } else { "" })
}

fn explorer(path: &Path, select: bool, purpose: &str) -> Result<(), String> {
    // visible: Open the app, file, folder or installer requested by the user.
    let mut command = dutchman_launcher::visible_command("explorer");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.raw_arg(explorer_argument(&path.to_string_lossy(), select));
    }
    #[cfg(not(windows))]
    command.arg(explorer_argument(&path.to_string_lossy(), select));
    spawn(&mut command, purpose)
}

/// Copy the complete run log; report a filesystem error without changing the conversion.
pub fn copy_log(source: &Path, destination: &Path) -> Result<(), String> {
    if source == destination
        || std::fs::canonicalize(source)
            .ok()
            .zip(std::fs::canonicalize(destination).ok())
            .is_some_and(|(a, b)| a == b)
    {
        return Ok(());
    }
    let text = std::fs::read_to_string(source)
        .map_err(|e| log_error(Locale::default(), Text::RunLogReadFailed, &e))?;
    let header = text
        .lines()
        .find_map(|line| {
            let record: serde_json::Value = serde_json::from_str(line).ok()?;
            record.get("header")?.as_str().map(str::to_owned)
        })
        .unwrap_or_else(|| dutchman::identity::header(&serde_json::Value::Null));
    std::fs::write(destination, format!("{header}\n{text}"))
        .map_err(|e| log_error(Locale::default(), Text::RunLogCopyFailed, &e))
}

/// A failed read or copy of the log, with the system's reason, which stays English.
fn log_error(locale: Locale, text: Text, error: &std::io::Error) -> String {
    i18n::format(locale, text, &[("error", &error.to_string())])
}

/// The small line that names a card's run log: "Run log: /tmp/diagnostics/run.jsonl".
fn run_log_line(locale: Locale, shown: &str) -> String {
    i18n::format(locale, Text::RunLogPath, &[("path", shown)])
}

pub fn save_log(source: PathBuf) {
    std::thread::spawn(move || {
        let picked = pollster::block_on(
            rfd::AsyncFileDialog::new()
                .set_title(i18n::text(Locale::default(), Text::RunLogCopyDialog))
                .set_file_name(source.file_name().unwrap_or_default().to_string_lossy())
                .save_file(),
        );
        if let Some(file) = picked {
            if let Err(message) = copy_log(&source, file.path()) {
                pollster::block_on(
                    rfd::AsyncMessageDialog::new()
                        .set_title(i18n::text(Locale::default(), Text::RunLogCopyErrorTitle))
                        .set_description(message)
                        .set_level(rfd::MessageLevel::Error)
                        .show(),
                );
            }
        }
    });
}

/// Shared by result and report cards: always acts on their own run's log.
pub fn log_controls(ui: &mut eframe::egui::Ui, path: &Path, ready: bool) -> Result<(), String> {
    log_controls_with(ui, path, ready, |_| {})
}

/// [`log_controls`], with `more` buttons after them on the same row. Laid out top to bottom
/// in their own block, so a row around them cannot squeeze the buttons beside the log line.
pub fn log_controls_with(
    ui: &mut eframe::egui::Ui,
    path: &Path,
    ready: bool,
    more: impl FnOnce(&mut eframe::egui::Ui),
) -> Result<(), String> {
    ui.vertical(|ui| log_controls_in(ui, path, ready, more))
        .inner
}

fn log_controls_in(
    ui: &mut eframe::egui::Ui,
    path: &Path,
    ready: bool,
    more: impl FnOnce(&mut eframe::egui::Ui),
) -> Result<(), String> {
    // Named as the run log, so the path doesn't read as stray text; long paths are cut and
    // shown whole on hover.
    let locale = Locale::default();
    let t = |text| i18n::text(locale, text);
    let shown = display_path(path);
    ui.add(
        eframe::egui::Label::new(
            eframe::egui::RichText::new(run_log_line(locale, &shown))
                .small()
                .weak(),
        )
        .truncate(),
    )
    .on_hover_text(&shown);
    // The first row is immutable. A batch can show hundreds of cards without rereading it
    // on every frame (a start row may list thousands of members).
    let key = eframe::egui::Id::new(("diagnostic version", path));
    let notice = ui
        .ctx()
        .data(|data| data.get_temp::<Option<String>>(key))
        .unwrap_or_else(|| {
            let notice = dutchman::diagnostics::version_notice(path);
            ui.ctx()
                .data_mut(|data| data.insert_temp(key, notice.clone()));
            notice
        });
    if let Some(notice) = notice {
        ui.label(notice);
    }
    let mut result = Ok(());
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(ready, eframe::egui::Button::new(t(Text::RunLogShow)))
            .on_disabled_hover_text(t(Text::RunLogShowWaiting))
            .clicked()
        {
            result = reveal(path);
        }
        if ui
            .add_enabled(ready, eframe::egui::Button::new(t(Text::RunLogCopy)))
            .on_disabled_hover_text(t(Text::RunLogCopyWaiting))
            .clicked()
        {
            save_log(path.into());
        }
        more(ui);
    });
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn reveal_commands_select_on_mac_and_open_parent_on_linux() {
        let path = std::path::Path::new("/tmp/a folder/design;name.sc");
        let mac = super::unix_reveal_command(path, true);
        assert_eq!(mac.get_program(), "open");
        assert_eq!(
            mac.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("-R"), path.as_os_str()]
        );
        let linux = super::unix_reveal_command(path, false);
        assert_eq!(linux.get_program(), "xdg-open");
        assert_eq!(
            linux.get_args().collect::<Vec<_>>(),
            vec![std::ffi::OsStr::new("/tmp/a folder")]
        );
    }

    use super::*;

    fn none(_: &Path) -> bool {
        false
    }

    #[test]
    fn mac_opens_the_bundle_the_cli_sits_in() {
        let cli = Path::new("/Applications/SolidCraft 0.48.1.app/Contents/MacOS/solidcraft-cli");
        let launch = launch_for(Os::Mac, cli, Path::new("/x/a.solidcraft"), &none);
        assert_eq!(
            launch,
            Launch::Run(
                "open".into(),
                vec![
                    "-a".into(),
                    "/Applications/SolidCraft 0.48.1.app".into(),
                    "/x/a.solidcraft".into()
                ]
            )
        );
    }

    #[test]
    fn mac_cli_outside_a_bundle_is_cli_only() {
        let launch = launch_for(
            Os::Mac,
            Path::new("/usr/local/bin/solidcraft-cli"),
            Path::new("/x/a.solidcraft"),
            &none,
        );
        assert!(matches!(launch, Launch::CliOnly(m) if m.contains("no SolidCraft app")));
    }

    #[test]
    fn windows_opens_the_exe_beside_the_cli_or_is_cli_only() {
        let cli = Path::new("C:/Program Files/SolidCraft/solidcraft-cli.exe");
        let exe = Path::new("C:/Program Files/SolidCraft").join("SolidCraft.exe");
        let have = |p: &Path| p == exe;
        assert_eq!(
            launch_for(Os::Windows, cli, Path::new("a.solidcraft"), &have),
            Launch::Run(exe.clone(), vec!["a.solidcraft".into()])
        );
        assert!(matches!(
            launch_for(Os::Windows, cli, Path::new("a.solidcraft"), &none),
            Launch::CliOnly(_)
        ));
    }

    #[test]
    fn linux_opens_the_gui_binary_beside_the_cli_or_is_cli_only() {
        let cli = Path::new("/opt/solidcraft-0.48.1/solidcraft-cli");
        let gui = Path::new("/opt/solidcraft-0.48.1/solidcraft");
        let have = |p: &Path| p == gui;
        assert_eq!(
            launch_for(Os::Linux, cli, Path::new("/x/a.solidcraft"), &have),
            Launch::Run(gui.into(), vec!["/x/a.solidcraft".into()])
        );
        assert!(matches!(
            launch_for(Os::Linux, cli, Path::new("/x/a.solidcraft"), &none),
            Launch::CliOnly(m) if m.contains("/opt/solidcraft-0.48.1/solidcraft-cli")
        ));
    }

    #[test]
    fn linux_flatpak_cli_runs_that_flatpak_app() {
        for id in ["io.tangencylabs.solidcraft", "ai.storyteller.solidcraft"] {
            let cli =
                format!("/var/lib/flatpak/app/{id}/x86_64/stable/abc/files/bin/solidcraft-cli");
            assert_eq!(
                launch_for(
                    Os::Linux,
                    Path::new(&cli),
                    Path::new("/x/a.solidcraft"),
                    &none
                ),
                Launch::Run(
                    "flatpak".into(),
                    vec!["run".into(), id.into(), "/x/a.solidcraft".into()]
                )
            );
        }
    }

    #[test]
    fn no_chosen_cli_uses_the_default_path_not_a_chosen_install() {
        // With no choice, no launch plan is made from a CLI; the app/system route runs and
        // reports which one it used.
        assert_eq!(Opened::SystemDefault, Opened::SystemDefault);
        assert_ne!(Opened::SolidCraft, Opened::SystemDefault);
    }
    #[test]
    fn explorer_paths_and_selection_cover_mixed_spaces_and_unc() {
        for (input, expected) in [
            (
                "C:/Users/u/AppData/Local/Dutchman/diagnostics",
                r"C:\Users\u\AppData\Local\Dutchman\diagnostics",
            ),
            (
                r"C:\Users\A B/Dutchman/diagnostics\run.jsonl",
                r"C:\Users\A B\Dutchman\diagnostics\run.jsonl",
            ),
            (
                r"\\server/share name/diagnostics\run.jsonl",
                r"\\server\share name\diagnostics\run.jsonl",
            ),
        ] {
            assert_eq!(windows_path(input), expected);
            assert_eq!(explorer_argument(input, false), format!("\"{expected}\""));
            assert_eq!(
                explorer_argument(input, true),
                format!("/select,\"{expected}\"")
            );
        }
    }
    #[cfg(windows)]
    #[test]
    fn explorer_raw_selection_is_not_requoted_by_command() {
        use std::os::windows::process::CommandExt;
        // visible: Open the app, file, folder or installer requested by the user.
        let mut command = dutchman_launcher::visible_command("explorer");
        command.raw_arg(explorer_argument(
            r"C:\Users\A B/Dutchman/diagnostics\run.jsonl",
            true,
        ));
        // std's Windows command debug output includes the actual raw command line.
        assert!(format!("{command:?}").contains("/select,"));
        assert_eq!(command.get_args().count(), 1);
        let argument = explorer_argument(r"C:\Users\A B/Dutchman/diagnostics\run.jsonl", true);
        let output = dutchman_core::background_command("cmd.exe")
            .args(["/D", "/C", "echo"])
            .raw_arg(&argument)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), argument);
    }
    #[test]
    fn copying_log_preserves_name_contents_and_source() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir
            .path()
            .join("2026-11-02_163710_dutchman-0.2.6_failed.jsonl");
        let target = dir.path().join("copy.jsonl");
        std::fs::write(&source, "synthetic diagnostic\n").unwrap();
        copy_log(&source, &target).unwrap();
        let saved = std::fs::read_to_string(&target).unwrap();
        assert_eq!(
            saved.lines().next(),
            Some(dutchman::identity::header(&serde_json::Value::Null).as_str())
        );
        assert_eq!(
            saved.lines().skip(1).collect::<Vec<_>>(),
            ["synthetic diagnostic"]
        );
        assert_eq!(
            std::fs::read_to_string(&source).unwrap(),
            "synthetic diagnostic\n"
        );
        copy_log(&source, &source).unwrap();
        assert!(copy_log(&source, &dir.path().join("missing/copy")).is_err());
    }

    /// Each string of the run log controls with the English it had before it moved to the
    /// catalogs.
    const PLAIN: &[(Text, &str)] = &[
        (Text::RunLogShow, "Show this run's log"),
        (Text::RunLogShowWaiting, "Available when this run ends."),
        (Text::RunLogCopy, "Copy log to…"),
        (Text::RunLogCopyWaiting, "Available when this run ends."),
        (Text::RunLogCopyDialog, "Copy log to…"),
        (Text::RunLogCopyErrorTitle, "Copy log"),
    ];

    #[test]
    fn the_run_log_controls_read_as_before_in_a_language_with_every_string_pending() {
        let missing = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        for locale in [Locale::En, Locale::Pending] {
            for (text, english) in PLAIN {
                assert_eq!(i18n::text(locale, *text), *english, "{text:?}");
            }
            assert_eq!(
                run_log_line(locale, "/tmp/diagnostics/run.jsonl"),
                "Run log: /tmp/diagnostics/run.jsonl"
            );
            assert_eq!(
                log_error(locale, Text::RunLogReadFailed, &missing),
                "Could not read the log: no such file. Try again."
            );
            assert_eq!(
                log_error(locale, Text::RunLogCopyFailed, &missing),
                "Could not copy the log: no such file. Choose another location."
            );
        }
    }

    #[test]
    fn a_failed_copy_says_what_to_do_next() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("run.jsonl");
        std::fs::write(&source, "synthetic diagnostic\n").unwrap();
        let message = copy_log(&source, &dir.path().join("missing/copy")).unwrap_err();
        assert!(message.starts_with("Could not copy the log: "), "{message}");
        assert!(message.ends_with(". Choose another location."), "{message}");
        let message = copy_log(&dir.path().join("gone.jsonl"), &source).unwrap_err();
        assert!(message.starts_with("Could not read the log: "), "{message}");
        assert!(message.ends_with(". Try again."), "{message}");
    }

    #[test]
    fn the_run_log_controls_draw_their_text_from_the_catalog() {
        use egui_kittest::kittest::Queryable;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("run.jsonl");
        let shown = display_path(&log);
        let drawn = log.clone();
        let mut h = egui_kittest::Harness::builder().build_ui(move |ui| {
            let _ = log_controls(ui, &drawn, false);
        });
        h.run_steps(3);
        h.get_by_label(&run_log_line(Locale::En, &shown));
        h.get_by_label(i18n::text(Locale::En, Text::RunLogShow));
        h.get_by_label(i18n::text(Locale::En, Text::RunLogCopy));
    }
}
