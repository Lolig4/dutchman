//! `dutchman-sync`: Dutchman Sync, a small background helper that keeps converted designs up to
//! date with their source files. It lives in the system tray (the menu bar on macOS).

// No console window behind the program on Windows.

use crate as dutchman_gui;

use std::ffi::OsString;
use std::process::ExitCode;

use dutchman_gui::i18n::Text;
use dutchman_gui::sync_helper::{app, login, say, window};

// A symlink's argv[0] carries the program selection; current_exe resolves its target.
static REEXEC_PROGRAM: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Run Sync from the multi-call executable, retaining its name for child windows and login.
pub fn run_multicall(args: Vec<OsString>) -> ExitCode {
    if let Some(program) = args
        .first()
        .and_then(|name| alias_path(name, std::env::var_os("PATH").as_deref()))
    {
        let _ = REEXEC_PROGRAM.set(program);
    }
    run(args)
}

pub(crate) fn reexec_program(fallback: &std::path::Path) -> &std::path::Path {
    REEXEC_PROGRAM
        .get()
        .map_or(fallback, std::path::PathBuf::as_path)
}

fn alias_path(
    name: &std::ffi::OsStr,
    search: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    let name = std::path::Path::new(name);
    let existing = |path: std::path::PathBuf| {
        let path = if cfg!(windows) && path.extension().is_none() && !path.is_file() {
            path.with_extension("exe")
        } else {
            path
        };
        let metadata = std::fs::metadata(&path).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
        metadata
            .is_file()
            .then(|| std::path::absolute(path).ok())
            .flatten()
    };
    if name.is_absolute() || name.components().count() > 1 {
        return existing(name.to_path_buf());
    }
    std::env::split_paths(search?)
        .take(1024)
        .find_map(|dir| existing(dir.join(name)))
}

const HELP: &str = "Keep converted designs up to date with their source files.

Usage: dutchman-sync [OPTIONS]

Options:
      --window       Open only the window where a folder is chosen
      --add SOURCE OUTPUT
                     Keep SOURCE converted into OUTPUT, then open the window
      --background   Started at login: open no window
  -h, --help         Print help and exit
  -V, --version      Print version and exit

Run without options to start Dutchman Sync in the system tray. Starting it again opens its
window. Folders and settings are shared with the Dutchman app (docs/keep-up-to-date.md).";

pub fn run(args: Vec<std::ffi::OsString>) -> ExitCode {
    if let Some(code) = dutchman::worker::run_if_worker() {
        return code;
    }
    let args: Vec<OsString> = args.into_iter().skip(1).collect();
    let first = args.first().map(|arg| arg.to_string_lossy().into_owned());
    let result = match first.as_deref() {
        Some("--help" | "-h") => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Some("--version" | "-V") => {
            println!("dutchman-sync {}", dutchman::BUILD_VERSION);
            return ExitCode::SUCCESS;
        }
        Some(app::WINDOW_ARG) => window::run(),
        Some(app::ADD_ARG) => {
            let Some((source, output)) = app::parse_add(&args) else {
                eprintln!("dutchman-sync: {}", say(Text::SyncArgsAddUsage, &[]));
                return ExitCode::from(2);
            };
            let added = dutchman::sync_state::path()
                .ok_or_else(|| say(Text::SyncStartupNoConfigFolder, &[]))
                .and_then(|state_file| app::add_folders(&state_file, &source, &output));
            if let Err(why) = added {
                // The window still opens, so the folders can be chosen by hand.
                eprintln!(
                    "dutchman-sync: {}",
                    say(
                        Text::SyncArgsCannotAdd,
                        &[("folder", &source.display().to_string()), ("reason", &why)],
                    )
                );
            }
            app::run_tray_showing_window()
        }
        Some(login::BACKGROUND_ARG) => app::run_tray(true),
        None => app::run_tray(false),
        Some(other) => {
            eprintln!(
                "dutchman-sync: {}",
                say(Text::SyncArgsUnknownArgument, &[("argument", other)])
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("dutchman-sync: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_relaunch_keeps_the_program_name_found_on_path() {
        let root = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) {
            "dutchman-sync.exe"
        } else {
            "dutchman-sync"
        };
        let alias = root.path().join(name);
        std::fs::write(&alias, b"synthetic executable").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&alias, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let search = std::env::join_paths([root.path()]).unwrap();
        assert_eq!(
            alias_path(std::ffi::OsStr::new(name), Some(&search)),
            Some(alias)
        );
    }

    #[cfg(unix)]
    #[test]
    fn sync_relaunch_skips_non_executable_path_entries() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("first");
        let second = root.path().join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        for (dir, mode) in [(&first, 0o644), (&second, 0o755)] {
            let path = dir.join("dutchman-sync");
            std::fs::write(&path, b"synthetic executable").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let search = std::env::join_paths([&first, &second]).unwrap();
        assert_eq!(
            alias_path(std::ffi::OsStr::new("dutchman-sync"), Some(&search)),
            Some(second.join("dutchman-sync"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn sync_relaunch_keeps_a_symlink_instead_of_its_cli_target() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("dutchman");
        let alias = root.path().join("dutchman-sync");
        std::fs::write(&target, b"synthetic executable").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        assert_eq!(alias_path(alias.as_os_str(), None), Some(alias));
    }
}
