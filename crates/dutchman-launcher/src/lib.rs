//! Discover and run installed Dutchman CAD commands.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The version of this build as the apps show and compare it. The one place every program
/// takes it from: the package version, or `X.Y.Z-rc.N` when the release workflow sets
/// `DUTCHMAN_PRERELEASE=rc.N` for a release candidate, or a nightly's own version when the
/// nightly workflow sets `DUTCHMAN_NIGHTLY_VERSION`. Cargo.toml keeps `X.Y.Z` throughout.
pub const BUILD_VERSION: &str = match option_env!("DUTCHMAN_NIGHTLY_VERSION") {
    Some(version) => version,
    None => RELEASE_VERSION,
};

const PRERELEASE: &str = match option_env!("DUTCHMAN_PRERELEASE") {
    Some(pre) => pre,
    None => "",
};
const JOINED: Option<[u8; env!("CARGO_PKG_VERSION").len() + 1 + PRERELEASE.len()]> =
    joined(env!("CARGO_PKG_VERSION"), PRERELEASE);
const RELEASE_VERSION: &str = match &JOINED {
    Some(bytes) => match std::str::from_utf8(bytes) {
        Ok(version) => version,
        Err(_) => env!("CARGO_PKG_VERSION"),
    },
    None => env!("CARGO_PKG_VERSION"),
};

/// `base-pre` as bytes, at compile time (a const cannot `format!`).
/// Return `None` without a suffix or when the output buffer is not exactly large enough.
const fn joined<const N: usize>(base: &str, pre: &str) -> Option<[u8; N]> {
    if pre.is_empty() {
        return None;
    }
    let mut out = [0u8; N];
    let mut remaining: &mut [u8] = &mut out;
    let mut source = base.as_bytes();
    while let Some((byte, rest)) = source.split_first() {
        let Some((slot, tail)) = remaining.split_first_mut() else {
            return None;
        };
        *slot = *byte;
        remaining = tail;
        source = rest;
    }
    let Some((slot, tail)) = remaining.split_first_mut() else {
        return None;
    };
    *slot = b'-';
    remaining = tail;
    source = pre.as_bytes();
    while let Some((byte, rest)) = source.split_first() {
        let Some((slot, tail)) = remaining.split_first_mut() else {
            return None;
        };
        *slot = *byte;
        remaining = tail;
        source = rest;
    }
    if remaining.is_empty() {
        Some(out)
    } else {
        None
    }
}

/// Parses `1.2.3`, `v1.2.3` or `1.2.3-rc.1` (an optional leading `v`, semver rules otherwise,
/// so no leading zeros). Build metadata (`+abc`) is dropped: it does not take part in ordering.
pub fn parse_version(text: &str) -> Option<semver::Version> {
    let mut version = semver::Version::parse(text.strip_prefix('v').unwrap_or(text)).ok()?;
    version.build = semver::BuildMetadata::EMPTY;
    Some(version)
}

/// Whether `candidate` is a newer release than `installed`, by semver with pre-releases:
/// `0.2.0-rc.1 < 0.2.0-rc.2 < 0.2.0 < 0.2.1`. False when either cannot be read.
pub fn is_newer(candidate: &str, installed: &str) -> bool {
    match (parse_version(candidate), parse_version(installed)) {
        (Some(next), Some(current)) => next > current,
        _ => false,
    }
}

/// Whether `text` is a final release version (`1.2.3`, not `1.2.3-rc.1` or a nightly).
pub fn is_final(text: &str) -> bool {
    parse_version(text).is_some_and(|version| version.pre.is_empty())
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod version_tests {
    use super::*;

    #[test]
    fn join_version_checks_buffer_boundaries_at_compile_time() {
        const EXACT: Option<[u8; 10]> = joined("1.2.3", "rc.1");
        const SHORT_BASE: Option<[u8; 2]> = joined("1.2.3", "rc.1");
        const SHORT_SEPARATOR: Option<[u8; 5]> = joined("1.2.3", "rc.1");
        const SHORT_SUFFIX: Option<[u8; 9]> = joined("1.2.3", "rc.1");
        const LONG: Option<[u8; 11]> = joined("1.2.3", "rc.1");
        const NO_SUFFIX: Option<[u8; 6]> = joined("1.2.3", "");
        assert_eq!(EXACT, Some(*b"1.2.3-rc.1"));
        assert_eq!(SHORT_BASE, None);
        assert_eq!(SHORT_SEPARATOR, None);
        assert_eq!(SHORT_SUFFIX, None);
        assert_eq!(LONG, None);
        assert_eq!(NO_SUFFIX, None);
    }

    #[test]
    fn candidates_sort_below_their_final_release() {
        let order = [
            "0.2.0-rc.1",
            "0.2.0-rc.2",
            "0.2.0-rc.10",
            "0.2.0",
            "0.2.1",
            "v0.10.0",
        ];
        for pair in order.windows(2) {
            assert!(is_newer(pair[1], pair[0]), "{} > {}", pair[1], pair[0]);
            assert!(!is_newer(pair[0], pair[1]), "{} !> {}", pair[0], pair[1]);
            assert!(!is_newer(pair[0], pair[0]));
        }
    }

    #[test]
    fn a_candidate_is_offered_its_final_release_and_never_the_reverse() {
        assert!(is_newer("0.5.0", "0.5.0-rc.1"));
        assert!(is_newer("v0.5.0", "0.5.0-rc.3"));
        assert!(!is_newer("0.5.0-rc.1", "0.5.0"));
        assert!(is_newer("0.5.0", "0.5.0-nightly.abc1234"));
    }

    #[test]
    fn build_metadata_and_unreadable_versions_never_order() {
        assert!(!is_newer("0.5.0+b", "0.5.0+a"));
        assert!(!is_newer("0.5.1", "garbage"));
        assert!(!is_newer("0.5", "0.4.0"));
        assert!(!is_newer("01.0.0", "0.4.0"));
    }

    #[test]
    fn only_plain_versions_are_final() {
        assert!(is_final("1.2.3") && is_final("v1.2.3") && is_final("1.2.3+abc"));
        assert!(!is_final("1.2.3-rc.1") && !is_final("nightly") && !is_final("1.2"));
    }

    #[test]
    fn this_build_reports_its_version_with_any_candidate_suffix() {
        let base = env!("CARGO_PKG_VERSION");
        match option_env!("DUTCHMAN_PRERELEASE") {
            Some(pre) if !pre.is_empty() && option_env!("DUTCHMAN_NIGHTLY_VERSION").is_none() => {
                assert_eq!(BUILD_VERSION, format!("{base}-{pre}"));
            }
            _ if option_env!("DUTCHMAN_NIGHTLY_VERSION").is_none() => {
                assert_eq!(BUILD_VERSION, base);
            }
            _ => {}
        }
        assert!(parse_version(BUILD_VERSION).is_some());
    }
}

/// An installed command and the executable selected for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub name: String,
    pub path: PathBuf,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['-', '.'])
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Per-user module folder; resolving it never creates it.
pub fn modules_folder() -> Option<PathBuf> {
    // `DUTCHMAN_USER_DIR` puts every per-user folder under one folder (as dutchman-telemetry's
    // `isolated_dir`; this crate keeps no dependencies).
    if let Some(dir) = std::env::var_os("DUTCHMAN_USER_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Some(dir.join("modules"));
    }
    module_folder_for(
        std::env::consts::OS,
        std::env::var_os("HOME").map(PathBuf::from),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
    )
}

fn module_folder_for(
    os: &str,
    home: Option<PathBuf>,
    local: Option<PathBuf>,
    data: Option<PathBuf>,
) -> Option<PathBuf> {
    let nonempty = |path: &PathBuf| !path.as_os_str().is_empty();
    match os {
        "windows" => Some(local.filter(nonempty)?.join("Dutchman/modules")),
        "macos" => Some(
            home.filter(nonempty)?
                .join("Library/Application Support/Dutchman/modules"),
        ),
        _ => Some(
            data.filter(nonempty)
                .or_else(|| home.filter(nonempty).map(|h| h.join(".local/share")))?
                .join("dutchman/modules"),
        ),
    }
}

/// Search locations in priority order: program folder, user modules, then PATH.
fn search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe().and_then(std::fs::canonicalize) {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.to_owned());
        }
    }
    dirs.extend(modules_folder());
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    let current = std::env::current_dir().ok();
    dirs.into_iter()
        .filter_map(|dir| {
            if dir.is_absolute() {
                Some(dir)
            } else {
                current.as_ref().map(|base| base.join(dir))
            }
        })
        .collect()
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// Find a command beside the running executable, then in the user modules folder, then PATH.
/// Programs answering `info --json` with a SemVer version are modules: the newer installed
/// copy wins, with bundled winning ties and PATH used only without installed copies.
/// Names contain at most 64 lowercase ASCII letters, digits or hyphens and start with a letter or digit.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    if !valid_name(name) {
        return None;
    }
    let candidates = module_candidates(name);
    let mut selected: Option<(PathBuf, semver::Version)> = None;
    for path in &candidates {
        let version = query(path, &["info", "--json"], false).and_then(|text| {
            let value: serde_json::Value = serde_json::from_str(&text).ok()?;
            semver::Version::parse(value.get("version")?.as_str()?).ok()
        });
        if let Some(version) = version {
            if selected
                .as_ref()
                .is_none_or(|(_, current)| version.cmp_precedence(current).is_gt())
            {
                selected = Some((path.clone(), version));
            }
        }
    }
    if let Some((path, _)) = selected {
        return Some(path);
    }
    // Electronics is a module even when every installed copy fails info.
    if name == "electronics" {
        return None;
    }
    find_in_dirs(name, search_dirs())
}

/// Module candidates keep bundled and per-user copies separate from PATH.
/// PATH is considered only when neither installed copy exists.
pub fn module_candidates(name: &str) -> Vec<PathBuf> {
    if !valid_name(name) {
        return Vec::new();
    }
    let bundled = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH")
        .map(|value| std::env::split_paths(&value).collect())
        .unwrap_or_default();
    module_candidates_in(name, bundled, modules_folder(), path)
}

fn module_candidates_in(
    name: &str,
    bundled: Option<PathBuf>,
    user: Option<PathBuf>,
    path: Vec<PathBuf>,
) -> Vec<PathBuf> {
    let filename = format!("dutchman-{name}{}", std::env::consts::EXE_SUFFIX);
    let installed: Vec<_> = bundled
        .into_iter()
        .chain(user)
        .map(|dir| dir.join(&filename))
        .filter(|path| path.is_file())
        .collect();
    if installed.is_empty() {
        find_in_dirs(name, path).into_iter().collect()
    } else {
        installed
    }
}

fn find_in_dirs(name: &str, dirs: Vec<PathBuf>) -> Option<PathBuf> {
    let filename = format!("dutchman-{name}{}", std::env::consts::EXE_SUFFIX);
    dirs.into_iter()
        .map(|dir| dir.join(&filename))
        .find(|path| executable(path))
}

/// List executable commands sorted by name, resolving each with the module version rules.
pub fn installed_tools() -> Vec<Tool> {
    let mut tools = BTreeMap::new();
    for dir in search_dirs() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let filename = entry.file_name();
            let Some(filename) = filename.to_str() else {
                continue;
            };
            #[cfg(windows)]
            let filename = match filename.rsplit_once('.') {
                Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") => stem,
                _ => continue,
            };
            let Some(name) = filename.strip_prefix("dutchman-") else {
                continue;
            };
            // The launcher and the Sync tray helper (`dutchman-sync`) are programs, not tools.
            if !matches!(name, "launcher" | "sync") && valid_name(name) && executable(&entry.path())
            {
                tools.entry(name.to_owned()).or_insert_with(|| entry.path());
            }
        }
    }
    tools
        .into_keys()
        .filter_map(|name| find_tool(&name).map(|path| Tool { name, path }))
        .collect()
}

/// Read the first stdout line of `--version`, allowing three seconds and at most 4096 bytes.
pub fn tool_version(path: &Path) -> Option<String> {
    query(path, &["--version"], true)
        .and_then(|text| text.lines().next().map(|line| line.trim().to_owned()))
}

fn query(path: &Path, args: &[&str], first_line: bool) -> Option<String> {
    let mut child = background_command(path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let stdout = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let reader = std::thread::Builder::new().spawn(move || {
        let mut line = Vec::new();
        let mut stdout = io::BufReader::new(stdout);
        let result = if first_line {
            (&mut stdout).take(4096).read_until(b'\n', &mut line)
        } else {
            (&mut stdout).take(4096).read_to_end(&mut line)
        };
        // Drain remaining output so a second line cannot terminate the child with SIGPIPE.
        if result.is_ok() {
            let _ = io::copy(&mut stdout, &mut io::sink());
        }
        let _ = sender.send(result.ok().map(|_| line));
    });
    if reader.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let line = receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()??;
    let line = String::from_utf8(line).ok()?.trim().to_owned();
    (!line.is_empty()).then_some(line)
}

/// Replace this process on Unix; elsewhere wait with inherited standard streams.
/// Exit codes outside 0 through 255 become 1.
pub fn exec(path: &Path, args: &[OsString]) -> io::Result<i32> {
    let mut command = background_command(path);
    command.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(not(unix))]
    {
        let status = command.status()?;
        Ok(status
            .code()
            .filter(|code| (0..=255).contains(code))
            .unwrap_or(1))
    }
}

/// Explain where to install an absent command.
pub fn not_installed_message(name: &str) -> String {
    format!("dutchman: `dutchman {name}` is not installed; get it at https://github.com/dutchman-cad/{name}")
}

/// Format installed commands and their available version strings for help.
pub fn tools_listing() -> String {
    let tools = installed_tools();
    if tools.is_empty() {
        return String::new();
    }
    let mut text = String::from("Installed Dutchman CAD tools:\n");
    for tool in tools {
        text.push_str(&format!("  {}", tool.name));
        if let Some(version) = tool_version(&tool.path) {
            text.push_str(&format!("  {version}"));
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod folder_tests {
    use super::*;

    #[test]
    fn priority_and_missing_folder() {
        let root = std::env::temp_dir().join(format!("dutchman-search-{}", std::process::id()));
        let dirs: Vec<_> = ["beside", "modules", "path"]
            .iter()
            .map(|p| root.join(p))
            .collect();
        for dir in &dirs {
            std::fs::create_dir_all(dir).unwrap();
            let file = dir.join(format!("dutchman-demo{}", std::env::consts::EXE_SUFFIX));
            std::fs::write(&file, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        for dir in &dirs {
            assert_eq!(
                find_in_dirs("demo", dirs.clone()),
                Some(dir.join(format!("dutchman-demo{}", std::env::consts::EXE_SUFFIX)))
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
        assert_eq!(find_in_dirs("demo", dirs), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn modules_consider_path_only_without_installed_copies() {
        let root =
            std::env::temp_dir().join(format!("dutchman-module-search-{}", std::process::id()));
        let dirs: Vec<_> = ["bundled", "user", "path"]
            .iter()
            .map(|name| root.join(name))
            .collect();
        let filename = format!("dutchman-demo{}", std::env::consts::EXE_SUFFIX);
        for dir in &dirs {
            std::fs::create_dir_all(dir).unwrap();
            let file = dir.join(&filename);
            std::fs::write(&file, "").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let candidates = || {
            module_candidates_in(
                "demo",
                Some(dirs[0].clone()),
                Some(dirs[1].clone()),
                vec![dirs[2].clone()],
            )
        };
        assert_eq!(
            candidates(),
            vec![dirs[0].join(&filename), dirs[1].join(&filename)]
        );
        std::fs::remove_dir_all(&dirs[0]).unwrap();
        assert_eq!(candidates(), vec![dirs[1].join(&filename)]);
        std::fs::remove_dir_all(&dirs[1]).unwrap();
        assert_eq!(candidates(), vec![dirs[2].join(&filename)]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn platform_folders() {
        let home = || Some(PathBuf::from("/home/demo"));
        assert_eq!(
            module_folder_for("macos", home(), None, None),
            Some(PathBuf::from(
                "/home/demo/Library/Application Support/Dutchman/modules"
            ))
        );
        assert_eq!(
            module_folder_for(
                "windows",
                None,
                Some(PathBuf::from("C:/Users/demo/AppData/Local")),
                None
            ),
            Some(PathBuf::from(
                "C:/Users/demo/AppData/Local/Dutchman/modules"
            ))
        );
        for data in [None, Some(PathBuf::new())] {
            assert_eq!(
                module_folder_for("linux", home(), None, data),
                Some(PathBuf::from("/home/demo/.local/share/dutchman/modules"))
            );
        }
        assert_eq!(
            module_folder_for("linux", home(), None, Some(PathBuf::from("/data"))),
            Some(PathBuf::from("/data/dutchman/modules"))
        );
    }
}

/// Create a command for background work without a new Windows console.
/// Use `background_command_with_flags` when additional Windows flags are needed;
/// `CommandExt::creation_flags` replaces flags rather than adding them.
pub fn background_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    background_command_with_flags(program, 0)
}

/// Create a background command, preserving additional Windows creation flags.
#[allow(clippy::disallowed_methods)] // The one place background commands are built.
pub fn background_command_with_flags(
    program: impl AsRef<std::ffi::OsStr>,
    extra_flags: u32,
) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000 | extra_flags);
    }
    #[cfg(not(windows))]
    let _ = extra_flags;
    // Keep the binding mutable on Windows without platform-specific declarations.
    let _ = &mut command;
    command
}

/// Create a command that opens something the person asked to see (a file, a folder, a web page,
/// an app or an installer), so it may show its own window. Everything else uses
/// `background_command`.
#[allow(clippy::disallowed_methods)] // The one place visible commands are built.
pub fn visible_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    Command::new(program)
}
