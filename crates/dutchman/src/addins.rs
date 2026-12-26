//! Installing the export add-ins that run inside Fusion and Inventor, from Dutchman itself.
//!
//! Each add-in is published as a release of its own repository, with a zip per kind of computer
//! and a `SHA256SUMS` file. Dutchman downloads the zip for this computer from that release, checks
//! it against `SHA256SUMS`, and installs it:
//!
//! - Fusion: Dutchman writes the add-in folder into Fusion's AddIns folder itself, file by file,
//!   so nothing carries a download mark and a Mac needs no terminal. A new copy is complete before
//!   the old one moves, and the old one comes back if the swap fails.
//! - Inventor (Windows only): the release ships the add-in's source and an `install.ps1` that
//!   compiles it against the Inventor on this computer, so Dutchman runs that script in the
//!   background and reports what it said.
//!
//! The command line (`dutchman addin`), the MCP server and the desktop app share this code; none
//! of them opens a dialog here.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Args, Subcommand, ValueEnum};
use serde_json::{json, Value};

/// The JSON document `dutchman addin --json` prints.
pub const SCHEMA: &str = "dutchman.addin/1";

/// The largest release zip accepted; the real ones are under 2 MB.
const MAX_ZIP: u64 = 64 << 20;
/// The largest release listing or checksum file accepted.
const MAX_TEXT: u64 = 4 << 20;
/// Members and unpacked bytes allowed in a release zip.
const MAX_MEMBERS: usize = 4096;
const MAX_UNPACKED: u64 = 256 << 20;
/// Releases looked at, newest first.
const RELEASES: usize = 20;
/// Hosts a release download may come from (GitHub sends the zip from its download host).
const HOSTS: [&str; 4] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
/// The file Dutchman leaves in an installed add-in folder: which release it came from.
pub const MARKER: &str = "dutchman-install.json";
/// Fusion's add-in folder name.
pub const FUSION_FOLDER: &str = "DutchmanExport";

/// A program the export add-ins run in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Program {
    Fusion,
    Inventor,
}

impl Program {
    pub const ALL: [Program; 2] = [Program::Fusion, Program::Inventor];

    /// The name used on the command line and in JSON.
    pub fn id(self) -> &'static str {
        match self {
            Program::Fusion => "fusion",
            Program::Inventor => "inventor",
        }
    }

    /// The program's name as people know it.
    pub fn name(self) -> &'static str {
        match self {
            Program::Fusion => "Fusion",
            Program::Inventor => "Inventor",
        }
    }

    /// The add-in's repository under github.com/dutchman-cad.
    pub fn repository(self) -> &'static str {
        match self {
            Program::Fusion => "dutchman-export-fusion",
            Program::Inventor => "dutchman-export-inventor",
        }
    }

    /// The release zip's platform word for this computer, or `None` when the add-in has no
    /// build for it.
    pub fn platform(self) -> Option<&'static str> {
        match self {
            Program::Fusion if cfg!(windows) => Some("windows"),
            Program::Fusion if cfg!(target_os = "macos") => Some("macos"),
            Program::Inventor if cfg!(windows) => Some("windows"),
            _ => None,
        }
    }

    /// What to do in the program after installing, in English (the desktop app translates it).
    pub fn next_step(self) -> &'static str {
        match self {
            Program::Fusion => {
                "In Fusion, open Utilities > Add-Ins, select DutchmanExport, and press Run."
            }
            Program::Inventor => {
                "Start Inventor. If the add-in isn't loaded, open Tools > Add-Ins, select Dutchman Export to SolidCraft, and check Loaded."
            }
        }
    }
}

/// Where a program's add-in stands on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The add-in has no build for this kind of computer.
    NotAvailable,
    /// The program's folders were not found (it is not installed, or never started).
    ProgramNotFound,
    /// The program is here and the add-in is not.
    NotInstalled,
    /// The add-in is installed; its release or manifest version when known.
    Installed { version: Option<String> },
}

impl State {
    pub fn id(&self) -> &'static str {
        match self {
            State::NotAvailable => "not_available",
            State::ProgramNotFound => "program_not_found",
            State::NotInstalled => "not_installed",
            State::Installed { .. } => "installed",
        }
    }

    pub fn version(&self) -> Option<&str> {
        match self {
            State::Installed { version } => version.as_deref(),
            _ => None,
        }
    }

    /// Whether the install button can do anything.
    pub fn can_install(&self) -> bool {
        matches!(self, State::NotInstalled | State::Installed { .. })
    }
}

/// Why an install did not happen. Nothing on the computer changed in any of these cases.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NotAvailable,
    ProgramNotFound,
    /// No release with a zip for this computer.
    NoRelease,
    /// The release could not be downloaded: the detail says why.
    Download(String),
    /// The zip does not match the release's `SHA256SUMS`.
    Checksum,
    /// The zip holds a path outside its folder, too many files, or not the add-in.
    Package(String),
    /// The add-in folder could not be written: the detail says why.
    Write(String),
    /// The program holds the old add-in's files.
    InUse,
    /// The Inventor install script stopped: its own words.
    Script(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::NotAvailable => write!(f, "This add-in isn't available on this computer."),
            Problem::ProgramNotFound => write!(
                f,
                "The program was not found. Install it, start it once, and try again."
            ),
            Problem::NoRelease => write!(
                f,
                "No release of the add-in has a download for this computer yet."
            ),
            Problem::Download(why) => write!(
                f,
                "The add-in could not be downloaded ({why}). Check the connection and try again."
            ),
            Problem::Checksum => write!(
                f,
                "The download does not match the release's checksum, so nothing was installed. Try again later."
            ),
            Problem::Package(why) => write!(
                f,
                "The download is not an add-in package Dutchman can install ({why})."
            ),
            Problem::Write(why) => write!(f, "The add-in could not be written: {why}."),
            Problem::InUse => write!(
                f,
                "The program is using the old add-in. Close it and try again."
            ),
            Problem::Script(why) => write!(f, "The add-in's installer stopped: {why}"),
        }
    }
}

/// Reads a URL; replaced in tests.
pub trait Fetch {
    /// The body of `url`, refused when it is longer than `limit` bytes.
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, String>;
}

/// HTTPS from GitHub only.
pub struct Http;

impl Fetch for Http {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        allowed(url)?;
        dutchman_core::activity::request(url, "download an add-in you chose to install");
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(120))
            .redirects(5)
            .build();
        let response = agent
            .get(url)
            .set("User-Agent", "dutchman")
            .set("Accept", "application/octet-stream, application/json")
            .call()
            .map_err(|e| match e {
                ureq::Error::Status(code, _) => format!("the server answered {code}"),
                ureq::Error::Transport(t) => t.kind().to_string(),
            })?;
        allowed(response.get_url())?;
        let mut body = Vec::new();
        response
            .into_reader()
            .take(limit.saturating_add(1))
            .read_to_end(&mut body)
            .map_err(|e| e.to_string())?;
        if u64::try_from(body.len()).unwrap_or(u64::MAX) > limit {
            return Err("the file is larger than expected".into());
        }
        Ok(body)
    }
}

fn allowed(url: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
    if parsed.scheme() == "https" && parsed.host_str().is_some_and(|h| HOSTS.contains(&h)) {
        Ok(())
    } else {
        Err("the address is not one of GitHub's".into())
    }
}

/// Where this computer keeps things: the folders the add-ins and programs live in. Each can be
/// replaced for tests (and by people with unusual setups) through an environment variable.
#[derive(Clone, Debug, Default)]
pub struct Places {
    /// Fusion's AddIns folder (`DUTCHMAN_FUSION_ADDINS`).
    pub fusion_addins: Option<PathBuf>,
    /// The roaming application data folder holding `Autodesk\Inventor <year>`
    /// (`DUTCHMAN_INVENTOR_SETTINGS`).
    pub inventor_settings: Option<PathBuf>,
    /// The folder holding `Inventor <year>` installations (`DUTCHMAN_INVENTOR_PROGRAMS`).
    pub inventor_programs: Option<PathBuf>,
    /// Pretend to be this platform (tests only).
    pub platform: Option<&'static str>,
}

impl Places {
    /// This computer's folders.
    pub fn here() -> Self {
        let var = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| !p.as_os_str().is_empty())
        };
        let fusion_addins = var("DUTCHMAN_FUSION_ADDINS").or_else(|| {
            if cfg!(target_os = "macos") {
                var("HOME").map(|home| {
                    home.join("Library/Application Support/Autodesk/Autodesk Fusion 360/API/AddIns")
                })
            } else if cfg!(windows) {
                var("APPDATA").map(|dir| dir.join(r"Autodesk\Autodesk Fusion 360\API\AddIns"))
            } else {
                None
            }
        });
        let inventor_settings = var("DUTCHMAN_INVENTOR_SETTINGS").or_else(|| {
            if cfg!(windows) {
                var("APPDATA").map(|dir| dir.join("Autodesk"))
            } else {
                None
            }
        });
        let inventor_programs = var("DUTCHMAN_INVENTOR_PROGRAMS").or_else(|| {
            if cfg!(windows) {
                var("ProgramFiles").map(|dir| dir.join("Autodesk"))
            } else {
                None
            }
        });
        Places {
            fusion_addins,
            inventor_settings,
            inventor_programs,
            platform: None,
        }
    }

    fn platform(&self, program: Program) -> Option<&'static str> {
        match self.platform {
            Some(platform) => match (program, platform) {
                (Program::Fusion, "windows" | "macos") | (Program::Inventor, "windows") => {
                    Some(platform)
                }
                _ => None,
            },
            None => program.platform(),
        }
    }
}

/// `Inventor <year>` folders directly inside `dir`.
fn inventor_years(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_prefix("Inventor 20"))
                    .is_some_and(|rest| rest.len() == 2 && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    found.sort();
    found.reverse();
    found
}

fn installed_version(folder: &Path, manifest: Option<&str>) -> Option<String> {
    let read = |name: &str, key: &str| {
        std::fs::read_to_string(folder.join(name))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.get(key)?.as_str().map(str::to_owned))
    };
    read(MARKER, "release")
        .map(|tag| tag.strip_prefix('v').unwrap_or(&tag).to_owned())
        .or_else(|| manifest.and_then(|name| read(name, "version")))
}

/// The Inventor add-in folders installed for this person, newest Inventor first.
fn inventor_installs(places: &Places) -> Vec<PathBuf> {
    places
        .inventor_settings
        .as_deref()
        .map(inventor_years)
        .unwrap_or_default()
        .into_iter()
        .map(|year| year.join("Addins").join("DutchmanExport"))
        .filter(|folder| folder.join("dutchman-export-inventor.dll").is_file())
        .collect()
}

/// Where `program`'s add-in stands.
pub fn status(program: Program, places: &Places) -> State {
    if places.platform(program).is_none() {
        return State::NotAvailable;
    }
    match program {
        Program::Fusion => {
            let Some(addins) = places.fusion_addins.as_deref() else {
                return State::ProgramNotFound;
            };
            // Fusion makes its API folder on its first start; AddIns may come later.
            let api = addins.parent().unwrap_or(addins);
            if !addins.is_dir() && !api.is_dir() {
                return State::ProgramNotFound;
            }
            let folder = addins.join(FUSION_FOLDER);
            if folder.join("DutchmanExport.manifest").is_file() {
                State::Installed {
                    version: installed_version(&folder, Some("DutchmanExport.manifest")),
                }
            } else {
                State::NotInstalled
            }
        }
        Program::Inventor => {
            if let Some(folder) = inventor_installs(places).first() {
                return State::Installed {
                    version: installed_version(folder, None),
                };
            }
            let programs = places
                .inventor_programs
                .as_deref()
                .map(inventor_years)
                .unwrap_or_default();
            if programs.is_empty() {
                State::ProgramNotFound
            } else {
                State::NotInstalled
            }
        }
    }
}

/// A release download: its tag, the zip's address and its expected SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub url: String,
    pub sha256: String,
}

fn downloads(program: Program) -> String {
    format!(
        "https://github.com/dutchman-cad/{}/releases/download/",
        program.repository()
    )
}

/// The newest release of `program`'s add-in with a zip for `platform`. The add-ins publish
/// pre-releases, which GitHub's "latest" leaves out, so this reads the list.
pub fn latest(program: Program, platform: &str, fetch: &dyn Fetch) -> Result<Release, Problem> {
    let list = format!(
        "https://api.github.com/repos/dutchman-cad/{}/releases?per_page={RELEASES}",
        program.repository()
    );
    let body = fetch.get(&list, MAX_TEXT).map_err(Problem::Download)?;
    let releases: Value =
        serde_json::from_slice(&body).map_err(|_| Problem::Download("unreadable list".into()))?;
    let prefix = downloads(program);
    let suffix = format!("-{platform}.zip");
    // GitHub doesn't list releases in version order (a 0.1.0-preview.10 can come after
    // preview.6), so take the highest version, not the first entry.
    let mut best: Option<(VersionKey, String, String)> = None;
    for release in releases.as_array().into_iter().flatten() {
        if release.get("draft").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(tag) = release.get("tag_name").and_then(Value::as_str) else {
            continue;
        };
        let name = format!(
            "{}-{}{suffix}",
            program.repository(),
            tag.trim_start_matches('v')
        );
        let assets = release.get("assets").and_then(Value::as_array);
        let has = |wanted: &str| {
            assets
                .into_iter()
                .flatten()
                .any(|asset| asset.get("name").and_then(Value::as_str) == Some(wanted))
        };
        if !has(&name) || !has("SHA256SUMS") {
            continue;
        }
        let Some(key) = version_key(tag) else {
            continue;
        };
        if best.as_ref().is_none_or(|(old, _, _)| key > *old) {
            best = Some((key, tag.to_owned(), name));
        }
    }
    let Some((_, tag, name)) = best else {
        return Err(Problem::NoRelease);
    };
    let sums = fetch
        .get(&format!("{prefix}{tag}/SHA256SUMS"), MAX_TEXT)
        .map_err(Problem::Download)?;
    let sha256 = String::from_utf8_lossy(&sums)
        .lines()
        .find_map(|line| {
            let (digest, file) = line.split_once(char::is_whitespace)?;
            (file.trim().trim_start_matches('*') == name).then(|| digest.to_ascii_lowercase())
        })
        .ok_or(Problem::Checksum)?;
    Ok(Release {
        url: format!("{prefix}{tag}/{name}"),
        tag,
        sha256,
    })
}

/// A release tag's version, ordered like semantic versions: numbers compare as numbers
/// (preview.10 is newer than preview.9), and a release is newer than its pre-releases.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct VersionKey {
    core: [u64; 3],
    release: bool,
    pre: Vec<PreSegment>,
}

/// Numeric pre-release segments sort before text ones, as in semantic versioning.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PreSegment {
    Number(u64),
    Text(String),
}

/// Whether a known release is newer than an installed version (including preview numbers).
pub fn newer_release(release: &str, installed: &str) -> bool {
    version_key(release)
        .zip(version_key(installed))
        .is_some_and(|(new, old)| new > old)
}

fn version_key(tag: &str) -> Option<VersionKey> {
    let version = tag.trim_start_matches('v');
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let mut numbers = core.split('.').map(|part| part.parse::<u64>().ok());
    let core = [numbers.next()??, numbers.next()??, numbers.next()??];
    if numbers.next().is_some() {
        return None;
    }
    let pre_segments: Vec<PreSegment> = pre
        .map(|pre| {
            pre.split('.')
                .map(|part| match part.parse::<u64>() {
                    Ok(number) => PreSegment::Number(number),
                    Err(_) => PreSegment::Text(part.to_owned()),
                })
                .collect()
        })
        .unwrap_or_default();
    let release = pre.is_none();
    Some(VersionKey {
        core,
        release,
        pre: pre_segments,
    })
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The files of a release zip, by their path inside it (forward slashes).
fn unpack(zip: &[u8]) -> Result<Vec<(String, Vec<u8>, bool)>, Problem> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip))
        .map_err(|_| Problem::Package("not a zip".into()))?;
    if archive.len() > MAX_MEMBERS {
        return Err(Problem::Package("too many files".into()));
    }
    let mut budget = MAX_UNPACKED;
    let mut files = Vec::new();
    for index in 0..archive.len() {
        let mut member = archive
            .by_index(index)
            .map_err(|_| Problem::Package("an unreadable file".into()))?;
        if member.is_dir() {
            continue;
        }
        let path = member
            .enclosed_name()
            .ok_or_else(|| Problem::Package("a path outside the package".into()))?;
        let name = path
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let executable = member.unix_mode().is_some_and(|mode| mode & 0o111 != 0);
        let mut bytes = Vec::new();
        (&mut member)
            .take(budget.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| Problem::Package("an unreadable file".into()))?;
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        budget = budget
            .checked_sub(size)
            .ok_or_else(|| Problem::Package("larger than expected".into()))?;
        files.push((name, bytes, executable));
    }
    Ok(files)
}

fn write_file(path: &Path, bytes: &[u8], executable: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    Ok(())
}

fn marker(release: &Release) -> Vec<u8> {
    let value = json!({
        "release": release.tag,
        "sha256": release.sha256,
        "installed_by": format!("dutchman {}", crate::BUILD_VERSION),
    });
    serde_json::to_vec_pretty(&value).unwrap_or_default()
}

/// Writes Fusion's add-in folder from the release zip's files.
fn install_fusion(
    addins: &Path,
    files: &[(String, Vec<u8>, bool)],
    release: &Release,
) -> Result<PathBuf, Problem> {
    // The zip holds one top folder; the add-in is its DutchmanExport folder, and the exporter
    // program its bin folder, which the add-in looks for inside its own folder.
    let mut wanted = Vec::new();
    for (name, bytes, executable) in files {
        let Some((_, inner)) = name.split_once('/') else {
            continue;
        };
        if let Some(rest) = inner.strip_prefix(&format!("{FUSION_FOLDER}/")) {
            wanted.push((rest.to_owned(), bytes, *executable));
        } else if let Some(program) = inner.strip_prefix("bin/") {
            if program.starts_with("dutchman-export-fusion") && !program.contains('/') {
                wanted.push((format!("bin/{program}"), bytes, true));
            }
        }
    }
    if !wanted
        .iter()
        .any(|(name, ..)| name == "DutchmanExport.manifest")
        || !wanted.iter().any(|(name, ..)| name.starts_with("bin/"))
    {
        return Err(Problem::Package("the add-in folder is missing".into()));
    }
    std::fs::create_dir_all(addins).map_err(|e| Problem::Write(e.to_string()))?;
    let target = addins.join(FUSION_FOLDER);
    let fresh = addins.join(format!(".{FUSION_FOLDER}-new"));
    let old = addins.join(format!(".{FUSION_FOLDER}-old"));
    for left in [&fresh, &old] {
        if left.exists() {
            std::fs::remove_dir_all(left).map_err(|e| Problem::Write(e.to_string()))?;
        }
    }
    let written = wanted
        .iter()
        .try_for_each(|(name, bytes, executable)| write_file(&fresh.join(name), bytes, *executable))
        .and_then(|()| write_file(&fresh.join(MARKER), &marker(release), false));
    if let Err(e) = written {
        std::fs::remove_dir_all(&fresh).ok();
        return Err(Problem::Write(e.to_string()));
    }
    if target.exists() && std::fs::rename(&target, &old).is_err() {
        std::fs::remove_dir_all(&fresh).ok();
        return Err(Problem::InUse);
    }
    if let Err(e) = std::fs::rename(&fresh, &target) {
        std::fs::rename(&old, &target).ok();
        std::fs::remove_dir_all(&fresh).ok();
        return Err(Problem::Write(e.to_string()));
    }
    // The new add-in is in place; a copy left over is removed by the next install.
    std::fs::remove_dir_all(&old).ok();
    Ok(target)
}

/// Runs the Inventor release's own installer from an unpacked copy, in the background.
fn install_inventor(
    files: &[(String, Vec<u8>, bool)],
    release: &Release,
    places: &Places,
) -> Result<PathBuf, Problem> {
    if !files.iter().any(|(name, ..)| name == "install.ps1") {
        return Err(Problem::Package("its installer is missing".into()));
    }
    let stage = tempfile::Builder::new()
        .prefix("dutchman-inventor-addin-")
        .tempdir()
        .map_err(|e| Problem::Write(e.to_string()))?;
    for (name, bytes, executable) in files {
        write_file(&stage.path().join(name), bytes, *executable)
            .map_err(|e| Problem::Write(e.to_string()))?;
    }
    let output = dutchman_launcher::background_command("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(stage.path().join("install.ps1"))
        .output()
        .map_err(|e| Problem::Script(format!("Windows PowerShell could not start ({e}).")))?;
    let said = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .map(str::to_owned)
    };
    if !output.status.success() {
        let why = said(&output.stderr)
            .or_else(|| said(&output.stdout))
            .unwrap_or_else(|| "it gave no reason.".into());
        return Err(Problem::Script(
            why.strip_prefix("Install failed: ")
                .unwrap_or(&why)
                .to_owned(),
        ));
    }
    let folder = inventor_installs(places)
        .into_iter()
        .next()
        .ok_or_else(|| Problem::Script("the add-in was not found after installing.".into()))?;
    write_file(&folder.join(MARKER), &marker(release), false)
        .map_err(|e| Problem::Write(e.to_string()))?;
    Ok(folder)
}

/// What an install did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub program: Program,
    pub release: String,
    pub folder: PathBuf,
}

/// Downloads `program`'s newest add-in release, checks it, and installs it.
pub fn install(program: Program, places: &Places, fetch: &dyn Fetch) -> Result<Installed, Problem> {
    let platform = places.platform(program).ok_or(Problem::NotAvailable)?;
    if status(program, places) == State::ProgramNotFound {
        return Err(Problem::ProgramNotFound);
    }
    let release = latest(program, platform, fetch)?;
    if !release.url.starts_with(&downloads(program)) {
        return Err(Problem::Download(
            "the address is not the add-in's release".into(),
        ));
    }
    let zip = fetch
        .get(&release.url, MAX_ZIP)
        .map_err(Problem::Download)?;
    if sha256(&zip) != release.sha256 {
        return Err(Problem::Checksum);
    }
    let files = unpack(&zip)?;
    let folder = match program {
        Program::Fusion => {
            let addins = places
                .fusion_addins
                .as_deref()
                .ok_or(Problem::ProgramNotFound)?;
            install_fusion(addins, &files, &release)?
        }
        Program::Inventor => install_inventor(&files, &release, places)?,
    };
    Ok(Installed {
        program,
        release: release.tag.trim_start_matches('v').to_owned(),
        folder,
    })
}

/// The JSON for one program's state.
pub fn state_json(program: Program, state: &State) -> Value {
    json!({
        "program": program.id(),
        "state": state.id(),
        "version": state.version(),
    })
}

/// Command-line settings for the export add-ins.
#[derive(Args)]
pub struct Command {
    #[command(subcommand)]
    pub action: Action,
    /// Print one JSON document.
    #[arg(long, global = true)]
    #[arg(verbatim_doc_comment)]
    pub json: bool,
}

#[derive(Subcommand)]
pub enum Action {
    /// Show whether each export add-in is installed.
    #[command(verbatim_doc_comment)]
    Status {
        /// Only this program.
        #[arg(verbatim_doc_comment)]
        program: Option<Program>,
    },
    /// Download the newest release of an export add-in, check it, and install it (again).
    #[command(verbatim_doc_comment)]
    Install {
        /// Fusion or Inventor.
        #[arg(verbatim_doc_comment)]
        program: Program,
    },
}

/// Runs `dutchman addin`; `Ok(false)` when an install did not happen.
pub fn run(command: &Command) -> Result<bool, String> {
    run_with(command, &Places::here(), &Http, &mut std::io::stdout())
}

fn run_with(
    command: &Command,
    places: &Places,
    fetch: &dyn Fetch,
    out: &mut dyn Write,
) -> Result<bool, String> {
    let mut print = |text: String| writeln!(out, "{text}").map_err(|e| e.to_string());
    match &command.action {
        Action::Status { program } => {
            let programs: Vec<Program> = match program {
                Some(one) => vec![*one],
                None => Program::ALL.to_vec(),
            };
            if command.json {
                let rows: Vec<Value> = programs
                    .iter()
                    .map(|p| state_json(*p, &status(*p, places)))
                    .collect();
                print(json!({"schema": SCHEMA, "addins": rows}).to_string())?;
            } else {
                for program in programs {
                    let state = status(program, places);
                    let text = match &state {
                        State::NotAvailable => "not available on this computer".to_owned(),
                        State::ProgramNotFound => format!("{} not found", program.name()),
                        State::NotInstalled => "not installed".to_owned(),
                        State::Installed { version: Some(v) } => format!("installed ({v})"),
                        State::Installed { version: None } => "installed".to_owned(),
                    };
                    print(format!("{} add-in: {text}", program.name()))?;
                }
            }
            Ok(true)
        }
        Action::Install { program } => {
            let result = install(*program, places, fetch);
            if command.json {
                let value = match &result {
                    Ok(done) => json!({
                        "schema": SCHEMA, "ok": true, "program": program.id(),
                        "state": "installed", "version": done.release,
                        "next_step": program.next_step(),
                    }),
                    Err(problem) => json!({
                        "schema": SCHEMA, "ok": false, "program": program.id(),
                        "state": status(*program, places).id(), "message": problem.to_string(),
                    }),
                };
                print(value.to_string())?;
            } else {
                match &result {
                    Ok(done) => {
                        print(format!(
                            "Installed the {} add-in {} in {}.",
                            program.name(),
                            done.release,
                            done.folder.display()
                        ))?;
                        print(program.next_step().to_owned())?;
                    }
                    Err(problem) => print(problem.to_string())?,
                }
            }
            Ok(result.is_ok())
        }
    }
}

#[cfg(test)]
mod tests;
