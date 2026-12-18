//! Optional modules: separate programs that read a file Dutchman does not.
//!
//! Modules use the newer bundled or per-user `dutchman-<name>` copy, with bundled winning ties.
//! PATH is used only when neither installed copy exists. It answers `info --json` (what it reads), `detect <file>
//! --json` (does it read this one) and `read <file> --out <dir> --json` (write a placed-parts
//! package, see [`crate::package`]). Dutchman reads that package like any other input.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::package::read_package;
use crate::{Error, Format, Model, Report, Severity, Stage};

/// A layer's type in plain words: `courtyard` is "Courtyard", `3D body` stays "3D body", and a
/// Gerber set's `drill` file is a "Drill file".
pub fn layer_kind_label(kind: Option<&str>) -> String {
    let Some(kind) = kind.filter(|k| !k.is_empty()) else {
        return "—".to_owned();
    };
    if kind == "drill" {
        return "Drill file".to_owned();
    }
    let mut chars = kind.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Whether a `layers` row is a Gerber set's drill file, which takes `plated-holes` or
/// `unplated-holes` instead of an artwork role.
pub fn layer_is_drill(row: &Value) -> bool {
    row.get("kind").and_then(Value::as_str) == Some("drill")
}

/// A listed layer's type in plain words, with where a drill file's plating came from:
/// "Drill file, plating from its name" or "Drill file, plating unknown" (read as unplated).
pub fn layer_row_kind_label(row: &Value) -> String {
    let kind = row.get("kind").and_then(Value::as_str);
    let mut label = layer_kind_label(kind);
    if layer_is_drill(row) {
        match row.get("role_source").and_then(Value::as_str) {
            Some("file name") => label.push_str(", plating from its name"),
            Some("default") => label.push_str(", plating unknown"),
            _ => {}
        }
    }
    label
}

/// How a listed layer is drawn with no mapping, in plain words. A layer whose artwork is left
/// out but which holds 3D bodies says where the bodies go: they become part bodies (the Part
/// bodies setting), not layer artwork.
pub fn layer_drawing_label(row: &Value) -> String {
    let drawn_as = row.get("drawn_as").and_then(Value::as_str).unwrap_or("");
    let counts = row.get("counts").and_then(Value::as_object);
    let count = |key: &str| {
        counts
            .and_then(|c| c.get(key))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    if matches!(drawn_as, "left-out" | "none") && count("bodies") > 0 {
        let artwork = ["lines", "arcs", "areas", "texts", "pads", "vias"]
            .iter()
            .any(|key| count(key) > 0);
        return if artwork {
            "Left out; bodies via Part bodies".to_owned()
        } else {
            "Via Part bodies".to_owned()
        };
    }
    layer_role_label(drawn_as)
}

/// What a listed layer holds, as the desktop and command line say it: its nonzero counts in
/// plain words, or no label when the module counted nothing or sent no counts. We never say
/// "Empty": the counts leave out what a layer can still hold, such as the mask openings Altium
/// makes from pads, or a 3D body when the module is older than its `bodies` count.
pub fn layer_counts_label(row: &Value) -> Option<String> {
    let counts = row.get("counts")?.as_object()?;
    let pad = if layer_is_drill(row) { "hole" } else { "pad" };
    let mut labels = Vec::new();
    let pads = if layer_is_drill(row) { "holes" } else { "pads" };
    for (key, singular, plural) in [
        ("lines", "line", "lines"),
        ("arcs", "arc", "arcs"),
        ("areas", "area", "areas"),
        ("texts", "text", "texts"),
        ("pads", pad, pads),
        ("vias", "via", "vias"),
        ("bodies", "body", "bodies"),
    ] {
        if let Some(count) = counts.get(key).and_then(Value::as_u64).filter(|n| *n > 0) {
            let word = if count == 1 { singular } else { plural };
            labels.push(format!("{count} {word}"));
        }
    }
    (!labels.is_empty()).then(|| labels.join(", "))
}

/// A drawing role in the plain words used by the desktop and command line.
pub fn layer_role_label(role: &str) -> String {
    match role {
        "" => "—".to_owned(),
        "left-out" | "none" => "Left out".to_owned(),
        "silkscreen-top" => "Silkscreen top".to_owned(),
        "silkscreen-bottom" => "Silkscreen bottom".to_owned(),
        "mask-top" => "Solder mask top".to_owned(),
        "mask-bottom" => "Solder mask bottom".to_owned(),
        "paste-top" => "Paste top".to_owned(),
        "paste-bottom" => "Paste bottom".to_owned(),
        "mechanical" => "Mechanical".to_owned(),
        "plated-holes" => "Plated holes".to_owned(),
        "unplated-holes" => "Unplated holes".to_owned(),
        "outline" => "Board outline".to_owned(),
        "copper-all" => "Copper, every layer".to_owned(),
        other => match other.strip_prefix("copper-") {
            Some(layer) => format!("Copper ({layer})"),
            None => other.to_owned(),
        },
    }
}

/// The command name of the electronics module: `dutchman-electronics`.
pub const ELECTRONICS: &str = "electronics";

/// The module interface version this Dutchman speaks.
pub const INTERFACE: u64 = 1;

/// Where to get the electronics module.
pub const ELECTRONICS_URL: &str = "https://github.com/dutchman-cad/dutchman-electronics";

/// The extensions recognized while the module is absent, so a board file gets "needs the
/// electronics module" instead of an unknown-file error. With the module installed, its own
/// `info` listing decides.
pub const FALLBACK_EXTENSIONS: &[&str] = &["PcbDoc"];

/// The most a module may write into its output folder.
const MAX_OUTPUT_BYTES: u64 = 4 << 30;
/// The most files a module may write into its output folder.
const MAX_OUTPUT_FILES: u64 = 100_000;
/// The most of a module's output on stdout or stderr Dutchman keeps.
const MAX_STDOUT_BYTES: u64 = 16 << 20;
const MAX_STDERR_BYTES: u64 = 64 << 10;
/// The longest part of a module's own message shown in an error.
const MAX_MESSAGE_CHARS: usize = 2000;

/// What bounds one run of a module.
#[derive(Clone, Debug)]
pub struct Limits {
    /// How long `read` may run before it is stopped.
    pub timeout: Duration,
    /// How long the quick questions, `info` and `detect`, may take.
    pub query_timeout: Duration,
    /// The most bytes of files the module may leave in its output folder.
    pub output_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(600),
            query_timeout: Duration::from_secs(15),
            output_bytes: MAX_OUTPUT_BYTES,
        }
    }
}

/// What `info --json` says about a module.
#[derive(Clone, Debug)]
pub struct Info {
    pub name: String,
    pub version: String,
    pub interface: u64,
    /// Every extension the module reads, lowercase, without the dot.
    pub extensions: Vec<String>,
    /// Advertised suffix spelling, for case-sensitive file dialogs.
    pub advertised_extensions: Vec<String>,
    pub read_options: Option<Value>,
}

/// The message for a board file when the module is not installed.
pub fn missing_message() -> String {
    format!(
        "this is a circuit board file, and Dutchman reads those with its electronics module, which is \
         not installed. Install `dutchman-electronics` next to `dutchman` or on your PATH: {ELECTRONICS_URL}"
    )
}

/// The electronics module, when it is installed.
pub fn find() -> Option<PathBuf> {
    select(
        dutchman_launcher::module_candidates(ELECTRONICS),
        &mut Report::default(),
    )
}

/// Prefer usable copies; equal versions keep the bundled copy.
/// If none works, retain the first candidate so reading reports why it cannot run.
pub(crate) fn select(candidates: Vec<PathBuf>, report: &mut Report) -> Option<PathBuf> {
    let fallback = candidates.first().cloned();
    let mut selected: Option<(PathBuf, semver::Version)> = None;
    for path in candidates {
        let version = info(&path, &Limits::default()).and_then(|info| {
            semver::Version::parse(&info.version).map_err(|err| {
                Error::Module(format!(
                    "module version {} is not supported: {err}",
                    info.version
                ))
            })
        });
        match version {
            Ok(version) => {
                if selected
                    .as_ref()
                    .is_none_or(|(_, current)| version.cmp_precedence(current).is_gt())
                {
                    selected = Some((path, version));
                }
            }
            Err(err) => report.push_at(
                Stage::Decode,
                Severity::Info,
                "electronics module",
                format!("Skipped electronics module at {}: {err}", path.display()),
            ),
        }
    }
    selected.map(|(path, _)| path).or(fallback)
}

/// Whether the electronics module is installed.
pub fn installed() -> bool {
    find().is_some()
}

/// A module program as it was when asked: path, modification time and size.
type Stamp = (PathBuf, Option<std::time::SystemTime>, u64);
type Cache = Mutex<HashMap<Stamp, Info>>;
static INFO_CACHE: OnceLock<Cache> = OnceLock::new();

/// Latest already-discovered installed electronics release, without starting a module.
/// Only the release string leaves the discovery cache.
pub fn cached_version() -> Option<String> {
    let cache = INFO_CACHE.get()?.lock().ok()?;
    cache
        .iter()
        .filter(|((path, modified, size), info)| {
            info.interface == INTERFACE
                && std::fs::metadata(path)
                    .ok()
                    .is_some_and(|m| m.len() == *size && m.modified().ok() == *modified)
        })
        .filter_map(|(_, info)| semver::Version::parse(&info.version).ok())
        .max()
        .map(|v| v.to_string())
}

/// Asks a module what it reads. Answers are remembered per program file as it is now (path,
/// modification time and size), so an upgraded module is asked again. A failure is never
/// remembered: the next call tries again.
pub fn info(program: &Path, limits: &Limits) -> Result<Info, Error> {
    let cache = INFO_CACHE.get_or_init(Default::default);
    let stamp = std::fs::metadata(program)
        .ok()
        .map(|meta| (program.to_path_buf(), meta.modified().ok(), meta.len()));
    if let Some(stamp) = &stamp {
        if let Ok(cache) = cache.lock() {
            if let Some(found) = cache.get(stamp) {
                return Ok(found.clone());
            }
        }
    }
    let fresh = ask_info(program, limits).map_err(Error::Module)?;
    if let (Some(stamp), Ok(mut cache)) = (stamp, cache.lock()) {
        cache.retain(|(path, _, _), _| path != &stamp.0);
        cache.insert(stamp, fresh.clone());
    }
    Ok(fresh)
}

fn ask_info(program: &Path, limits: &Limits) -> Result<Info, String> {
    let run = run(
        program,
        &["info".as_ref(), "--json".as_ref()],
        limits.query_timeout,
        "ask the electronics module what it reads",
    )
    .map_err(|err| cannot_start(program, &err))?;
    if run.timed_out || !run.status.is_some_and(|status| status.success()) {
        return Err(format!(
            "the electronics module at {} did not answer `info --json`{}",
            program.display(),
            detail(&run)
        ));
    }
    let value: Value = serde_json::from_slice(&run.stdout).map_err(|err| {
        format!(
            "the electronics module at {} answered `info --json` with something that is not JSON: {err}",
            program.display()
        )
    })?;
    validate_info_identity(&value)?;
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(ELECTRONICS)
        .to_owned();
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let interface = value.get("interface").and_then(Value::as_u64).unwrap_or(0);
    let advertised_extensions: Vec<String> = value
        .get("extensions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|ext| ext.trim_start_matches('.').to_owned())
        .filter(|ext| !ext.is_empty())
        .collect();
    let extensions = advertised_extensions
        .iter()
        .map(|ext| ext.to_ascii_lowercase())
        .collect();
    Ok(Info {
        name,
        version,
        interface,
        extensions,
        advertised_extensions,
        read_options: value.get("read_options").cloned(),
    })
}

// Older Electronics releases omitted these fields. Keep those replies working, but never
// interpret an explicitly different protocol or module as Electronics.
fn validate_info_identity(value: &Value) -> Result<(), String> {
    if value
        .get("schema")
        .is_some_and(|schema| schema.as_str() != Some("dutchman.module-info/1"))
    {
        return Err(
            "the electronics module answered info with a schema not supported yet. Install a compatible electronics module or update Dutchman."
                .to_owned(),
        );
    }
    if value
        .get("name")
        .is_some_and(|name| name.as_str() != Some(ELECTRONICS))
    {
        return Err(
            "the electronics module answered info with a different module name. Install dutchman-electronics and try again."
                .to_owned(),
        );
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod info_identity_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_current_and_legacy_info_with_additive_fields() {
        assert!(validate_info_identity(&json!({"version": "0.1.0"})).is_ok());
        assert!(validate_info_identity(&json!({
            "schema": "dutchman.module-info/1", "name": "electronics", "future": true
        }))
        .is_ok());
    }

    #[test]
    fn refuses_other_protocols_and_malformed_identity_fields() {
        for schema in [
            json!("dutchman.module-info/2"),
            json!("other/1"),
            json!(null),
            json!(1),
        ] {
            let error = validate_info_identity(&json!({"schema": schema})).unwrap_err();
            assert!(error.contains("update Dutchman"), "{error}");
        }
        for name in [json!("print"), json!(null), json!(1)] {
            let error = validate_info_identity(&json!({"name": name})).unwrap_err();
            assert!(error.contains("Install dutchman-electronics"), "{error}");
        }
    }
}

/// Extensions of circuit board files, used only when the installed module cannot be run, so such
/// a file gets the module's own error and not "unknown format".
const BOARD_LIKE_EXTENSIONS: &[&str] = &["PcbDoc", "kicad_pcb", "brd", "SchDoc", "tsx"];

/// Whether the installed electronics module reads files with this extension. When the module is
/// installed but cannot be run, a board-like extension still counts, and `read` then says why
/// the module could not be run.
pub fn reads_extension(ext: &str) -> bool {
    let Some(program) = find() else {
        return false;
    };
    let ext = ext.trim_start_matches('.');
    match info(&program, &Limits::default()) {
        Ok(info) => info.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext)),
        Err(_) => BOARD_LIKE_EXTENSIONS
            .iter()
            .any(|e| e.eq_ignore_ascii_case(ext)),
    }
}

/// The compound suffixes recognized by file name when the module is absent, so a tscircuit
/// export gets "install the electronics module" and not "unknown format".
const FALLBACK_COMPOUND_SUFFIXES: &[&str] = &["circuit.json"];

/// How long the `detect` question may take while only listing or classifying files. A missing
/// module, a slow one or a failure all mean the file is not a board.
const LISTING_DETECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest the module may take to read a tscircuit project: its own build limit is 300
/// seconds, so Dutchman never stops it sooner than this.
pub const TSCIRCUIT_READ_TIMEOUT: Duration = Duration::from_secs(330);

/// What `detect --json` says about a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Detection {
    Yes,
    MaybeByName,
    No,
}

/// Whether the file name ends with `suffix`, compared without regard to case. A compound suffix
/// (`circuit.json`) also matches a file named exactly that, as `tsci build` writes it.
fn name_ends_with(name: &str, suffix: &str) -> bool {
    let (name, suffix) = (name.to_ascii_lowercase(), suffix.to_ascii_lowercase());
    let suffix = suffix.trim_start_matches('.');
    if suffix.is_empty() {
        return false;
    }
    name.ends_with(&format!(".{suffix}")) || (suffix.contains('.') && name == suffix)
}

/// The longest of `suffixes` that `path`'s file name ends with.
pub fn name_suffix<'a>(
    path: &Path,
    suffixes: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let name = path.file_name()?.to_str()?;
    suffixes
        .into_iter()
        .filter(|suffix| name_ends_with(name, suffix))
        .max_by_key(|suffix| suffix.len())
}

/// The compound suffix (such as `circuit.json`) the installed module reads that `path` ends with.
/// Used for display and for naming outputs.
pub fn compound_suffix(path: &Path) -> Option<String> {
    let program = find()?;
    let info = info(&program, &Limits::default()).ok()?;
    name_suffix(
        path,
        info.extensions
            .iter()
            .map(String::as_str)
            .filter(|e| e.contains('.')),
    )
    .map(str::to_owned)
}

type DetectCache = Mutex<HashMap<(PathBuf, Option<std::time::SystemTime>, u64), bool>>;
static JSON_BOARDS: OnceLock<DetectCache> = OnceLock::new();

fn detection(program: &Path, input: &Path, limits: &Limits) -> Option<Detection> {
    let run = run(
        program,
        &["detect".as_ref(), input.as_os_str(), "--json".as_ref()],
        limits.query_timeout,
        "check whether the electronics module reads the design",
    )
    .ok()?;
    if run.timed_out || !run.status.is_some_and(|status| status.success()) {
        return None;
    }
    let value: Value = serde_json::from_slice(&run.stdout).ok()?;
    if value.get("ok").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    match value.get("detection").and_then(Value::as_str)? {
        "yes" => Some(Detection::Yes),
        "maybe_by_name" => Some(Detection::MaybeByName),
        "no" => Some(Detection::No),
        _ => None,
    }
}

/// Whether the module says a plain `.json` file is a board it reads: only `yes` counts. The
/// answer is remembered per file as it is now, so a folder scan asks once.
fn json_is_board(program: &Path, info: &Info, path: &Path) -> bool {
    let is_json = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    // A module that lists no `.json` format has nothing to say about plain JSON files.
    if !is_json || !info.extensions.iter().any(|e| e.ends_with(".json")) {
        return false;
    }
    let stamp = std::fs::metadata(path)
        .ok()
        .map(|meta| (path.to_path_buf(), meta.modified().ok(), meta.len()));
    let cache = JSON_BOARDS.get_or_init(Default::default);
    if let Some(stamp) = &stamp {
        if let Some(found) = cache.lock().ok().and_then(|c| c.get(stamp).copied()) {
            return found;
        }
    }
    let limits = Limits {
        query_timeout: LISTING_DETECT_TIMEOUT,
        ..Limits::default()
    };
    let answer = detection(program, path, &limits);
    let yes = answer == Some(Detection::Yes);
    // A failure is not remembered: the next call asks again.
    if let (Some(stamp), Some(_), Ok(mut cache)) = (stamp, answer, cache.lock()) {
        if cache.len() >= 4096 {
            cache.clear();
        }
        cache.insert(stamp, yes);
    }
    yes
}

fn json_is_board_name(path: &Path, info: &Info) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        && info.extensions.iter().any(|e| e.ends_with(".json"))
}

/// Whether a ZIP is a board according to the installed electronics module. Only a
/// positive content detection claims it; missing, older or failing modules leave it
/// available to the project archive reader.
pub fn zip_is_board(path: &Path) -> bool {
    if !is_zip_name(path) {
        return false;
    }
    find().is_some_and(|program| zip_is_board_with(&program, path, &Limits::default()))
}

fn is_zip_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

/// Asks a specific module whether a ZIP is a board, bounded by the query limits.
pub fn zip_is_board_with(program: &Path, path: &Path, limits: &Limits) -> bool {
    is_zip_name(path) && detection(program, path, limits) == Some(Detection::Yes)
}

/// Whether the electronics module reads this file: its name ends with an extension the module
/// advertises (compound ones such as `circuit.json` included), or it is a plain `.json` file the
/// module's `detect` says is a board. ZIPs require positive detection too. Without the module,
/// only a tscircuit export is recognized by name, so it gets the "install the module" message.
pub fn reads_file(path: &Path) -> bool {
    if is_zip_name(path) {
        return zip_is_board(path);
    }
    let Some(program) = find() else {
        return name_suffix(path, FALLBACK_COMPOUND_SUFFIXES.iter().copied()).is_some();
    };
    match info(&program, &Limits::default()) {
        Ok(info) => {
            name_suffix(path, info.extensions.iter().map(String::as_str)).is_some()
                || json_is_board(&program, &info, path)
        }
        Err(_) => name_suffix(
            path,
            BOARD_LIKE_EXTENSIONS
                .iter()
                .chain(FALLBACK_COMPOUND_SUFFIXES)
                .copied(),
        )
        .is_some(),
    }
}

/// Read a known option's advertised values; older modules accept the original options.
pub fn read_option_accepts(options: Option<&Value>, name: &str, value: &str) -> bool {
    match options {
        None => matches!(
            (name, value),
            ("bodies", "standard" | "file")
                | ("copper", "outer" | "all")
                | ("accept_overlay", "laminate")
        ),
        Some(options) => options
            .get(name)
            .and_then(|v| v.get("values"))
            .and_then(Value::as_array)
            .is_some_and(|values| values.iter().any(|v| v.as_str() == Some(value))),
    }
}

/// One source layer and its requested drawing role.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LayerMapping {
    pub source: String,
    pub role: String,
}
impl std::str::FromStr for LayerMapping {
    type Err = String;
    fn from_str(text: &str) -> Result<Self, String> {
        let (source, role) = text
            .split_once('=')
            .ok_or("Use SOURCE=ROLE for a layer mapping")?;
        let source = source.trim();
        let role = role.trim();
        if source.is_empty() || !layer_role_supported(role) {
            return Err("Choose a source and a supported layer drawing role".to_owned());
        }
        Ok(Self {
            source: source.to_owned(),
            role: role.to_owned(),
        })
    }
}
/// Roles accepted by the electronics module, including named copper layers.
pub fn layer_role_supported(role: &str) -> bool {
    matches!(
        role,
        "silkscreen-top"
            | "silkscreen-bottom"
            | "mask-top"
            | "mask-bottom"
            | "paste-top"
            | "paste-bottom"
            | "mechanical"
            | "plated-holes"
            | "unplated-holes"
            | "none"
    ) || role.strip_prefix("copper-").is_some_and(|s| !s.is_empty())
}
/// Whether this module advertises layer mappings.
pub fn layers_supported(info: &Info) -> bool {
    info.read_options
        .as_ref()
        .is_some_and(|v| v.get("layer").is_some())
}
/// List board layers using the module's bounded query runner.
pub fn layers(
    program: &Path,
    input: &Path,
    board: Option<&str>,
    limits: &Limits,
) -> Result<Value, Error> {
    if !layers_supported(&info(program, limits)?) {
        return Err(Error::Module("Layer mapping is not supported yet by this electronics module; update it to choose layers".to_owned()));
    }
    let mut args = vec![
        OsStr::new("layers"),
        input.as_os_str(),
        OsStr::new("--json"),
    ];
    if let Some(board) = board {
        args.extend([OsStr::new("--board"), OsStr::new(board)]);
    }
    let output = run(program, &args, limits.query_timeout, "list board layers")
        .map_err(|err| Error::Module(err.to_string()))?;
    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|err| Error::Module(format!("Could not read the layer list: {err}")))?;
    if !output.status.is_some_and(|s| s.success())
        || value.get("ok").and_then(Value::as_bool) == Some(false)
        || value.get("schema").and_then(Value::as_str) != Some("dutchman.module-layers/1")
        || !value.get("layers").is_some_and(Value::is_array)
    {
        return Err(Error::Module(
            value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Layer listing is not supported yet for this board")
                .to_owned(),
        ));
    }
    if value
        .get("layers")
        .and_then(Value::as_array)
        .is_some_and(|layers| layers.len() > 4096)
    {
        return Err(Error::Module(
            "The board has more layers than we can list yet (4096).".to_owned(),
        ));
    }
    Ok(value)
}

/// Solder mask shape requested from the electronics module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoardMask {
    /// Follow the copper surface.
    #[default]
    Conformal,
    /// Use a flat sheet.
    Flat,
}
impl BoardMask {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Conformal => "conformal",
            Self::Flat => "flat",
        }
    }
}
impl std::fmt::Display for BoardMask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
impl std::str::FromStr for BoardMask {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "conformal" => Ok(Self::Conformal),
            "flat" => Ok(Self::Flat),
            _ => Err("board mask must be conformal or flat".to_owned()),
        }
    }
}

/// Which component bodies the electronics module should use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoardBodies {
    /// Use Dutchman's realistic standard packages.
    Standard,
    /// Keep the board models and fill only missing models with stand-ins.
    #[default]
    File,
    /// Place components without 3D bodies. Requires an advertised module option.
    None,
}
impl BoardBodies {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::File => "file",
            Self::None => "none",
        }
    }
}
impl std::fmt::Display for BoardBodies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
impl std::str::FromStr for BoardBodies {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "standard" => Ok(Self::Standard),
            "file" => Ok(Self::File),
            "none" => Ok(Self::None),
            _ => Err("board bodies must be standard, file, or none".to_owned()),
        }
    }
}

/// Which copper layers of a board the module is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CopperLayers {
    /// The two outer faces only (the default).
    #[default]
    Outer,
    /// The outer faces and every inner copper layer (`read --copper all`).
    All,
}

impl CopperLayers {
    /// Stable command-line and JSON spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Outer => "outer",
            Self::All => "all",
        }
    }
}

impl std::fmt::Display for CopperLayers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for CopperLayers {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "outer" => Ok(Self::Outer),
            "all" => Ok(Self::All),
            _ => Err("copper must be outer or all".to_owned()),
        }
    }
}

/// Reads `input` with the installed electronics module.
pub fn read(
    input: &Path,
    copper: CopperLayers,
    bodies: BoardBodies,
    report: &mut Report,
) -> Result<Model, Error> {
    let program = select(dutchman_launcher::module_candidates(ELECTRONICS), report).ok_or(
        Error::NotSupportedYet {
            format: Format::ModuleBoard,
        },
    )?;
    read_with(&program, input, copper, bodies, &Limits::default(), report)
}

/// Reads `input` with the module `program`: checks its interface and that it reads this file,
/// runs `read` into a temporary folder, reads the package it wrote there and deletes the folder.
pub fn read_with(
    program: &Path,
    input: &Path,
    copper: CopperLayers,
    bodies: BoardBodies,
    limits: &Limits,
    report: &mut Report,
) -> Result<Model, Error> {
    read_board_with(
        program,
        input,
        copper,
        bodies,
        BoardMask::default(),
        None,
        limits,
        report,
    )
}

/// Read a board using advertised mask and variant options.
#[allow(clippy::too_many_arguments)]
pub fn read_board_with(
    program: &Path,
    input: &Path,
    copper: CopperLayers,
    bodies: BoardBodies,
    mask: BoardMask,
    variant: Option<&str>,
    limits: &Limits,
    report: &mut Report,
) -> Result<Model, Error> {
    read_board_models_with(
        program, input, copper, bodies, mask, variant, None, limits, report,
    )
}

/// Read a board with a user-selected models folder.
#[allow(clippy::too_many_arguments)]
pub fn read_board_models_with(
    program: &Path,
    input: &Path,
    copper: CopperLayers,
    bodies: BoardBodies,
    mask: BoardMask,
    variant: Option<&str>,
    models_dir: Option<&Path>,
    limits: &Limits,
    report: &mut Report,
) -> Result<Model, Error> {
    read_board_layers_with(
        program,
        input,
        copper,
        bodies,
        mask,
        variant,
        models_dir,
        &[],
        limits,
        report,
    )
}

/// Read a board with explicit layer mappings.
#[allow(clippy::too_many_arguments)]
pub fn read_board_layers_with(
    program: &Path,
    input: &Path,
    copper: CopperLayers,
    bodies: BoardBodies,
    mask: BoardMask,
    variant: Option<&str>,
    models_dir: Option<&Path>,
    layers: &[LayerMapping],
    limits: &Limits,
    report: &mut Report,
) -> Result<Model, Error> {
    let env_models = std::env::var_os("DUTCHMAN_MODELS_DIR").map(std::path::PathBuf::from);
    let models_dir = models_dir.or(env_models.as_deref());
    let info = info(program, limits).map_err(|err| match err {
        Error::Module(reason) => Error::Module(format!(
            "the electronics module is installed but could not be run: {reason}"
        )),
        other => other,
    })?;
    if info.interface != INTERFACE {
        return Err(Error::Module(format!(
            "the electronics module {} speaks module interface {}, and this Dutchman speaks interface {INTERFACE}. \
             Install a matching version: {ELECTRONICS_URL}",
            info.version, info.interface
        )));
    }
    if layers.len() > 4096
        || layers
            .iter()
            .any(|m| m.source.len() > 4096 || m.role.len() > 4096)
    {
        return Err(Error::Module(
            "The layer mapping exceeds the supported size; use fewer or shorter entries".to_owned(),
        ));
    }
    if !layers.is_empty() && !layers_supported(&info) {
        return Err(Error::Module("Layer mapping is not supported yet by this electronics module; update it to choose layers".to_owned()));
    }
    let layer_args = layers
        .iter()
        .map(|entry| {
            format!("{}={}", entry.source, entry.role)
                .parse::<LayerMapping>()
                .map(|_| format!("{}={}", entry.source, entry.role))
                .map_err(Error::Module)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let by_name = name_suffix(input, info.extensions.iter().map(String::as_str)).is_some();
    let detected = detection(program, input, limits);
    // A plain `.json` is read only when the module itself says it is a board.
    let plain_json =
        !by_name && detected == Some(Detection::Yes) && json_is_board_name(input, &info);
    let detected_zip = is_zip_name(input) && detected == Some(Detection::Yes);
    if !by_name && !plain_json && !detected_zip {
        let extension = input
            .extension()
            .and_then(OsStr::to_str)
            .unwrap_or_default();
        return Err(Error::Module(format!(
            "the installed electronics module {} does not read .{extension} files; it reads {}",
            info.version,
            info.extensions
                .iter()
                .map(|e| format!(".{e}"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    if detected == Some(Detection::No) {
        return Err(Error::Module(format!(
            "the electronics module {} says {} is not a circuit board it reads, so Dutchman does not treat it as one (the module decides this from the file's contents and its name)",
            info.version,
            input.display()
        )));
    }
    // A tscircuit project may be built by `tsci` first, which the module allows 300 seconds.
    let tscircuit = input
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tsx") || ext.eq_ignore_ascii_case("json"));
    let read_timeout = if tscircuit {
        limits.timeout.max(TSCIRCUIT_READ_TIMEOUT)
    } else {
        limits.timeout
    };
    let scratch = tempfile::Builder::new()
        .prefix("dutchman-module-")
        .tempdir()
        .map_err(|source| Error::Io {
            path: std::env::temp_dir(),
            source,
        })?;
    let out = scratch.path();
    let supports =
        |option: &str, value: &str| read_option_accepts(info.read_options.as_ref(), option, value);
    let supports_bodies = supports("bodies", bodies.name());
    let supports_mask = supports("mask", mask.name());
    let mut supports_variant = info
        .read_options
        .as_ref()
        .is_some_and(|v| v.get("variant").is_some() || v.get("variants").is_some());

    if let Some(name) = variant.filter(|_| !supports_variant) {
        let mut base_report = Report::default();
        let _ = read_board_models_with(
            program,
            input,
            copper,
            bodies,
            mask,
            None,
            models_dir,
            limits,
            &mut base_report,
        )?;
        supports_variant = base_report.board_variants.iter().any(|v| v == name);
    }
    // `--copper all` (when asked for) first, then one `--accept-overlay <kind>` for each kind
    // the module only sends when told. An older module rejects an option it does not know.
    let read_args = |copper_all: bool,
                     accept: bool,
                     body: bool,
                     mask_arg: bool,
                     variant_arg: bool|
     -> Vec<&OsStr> {
        let mut args: Vec<&OsStr> = vec![
            "read".as_ref(),
            input.as_os_str(),
            "--out".as_ref(),
            out.as_os_str(),
            "--json".as_ref(),
        ];
        for layer in &layer_args {
            args.extend([OsStr::new("--layer"), OsStr::new(layer)]);
        }
        if let Some(folder) = models_dir {
            args.extend([OsStr::new("--models"), folder.as_os_str()]);
        }
        if mask_arg && supports_mask {
            args.extend([OsStr::new("--mask"), OsStr::new(mask.name())]);
        }
        if variant_arg && supports_variant {
            if let Some(name) = variant {
                args.extend([OsStr::new("--variant"), OsStr::new(name)]);
            }
        }
        if body {
            args.extend([OsStr::new("--bodies"), OsStr::new(bodies.name())]);
        }
        if copper_all {
            args.push(OsStr::new("--copper"));
            args.push(OsStr::new("all"));
        }
        for format in crate::package::ACCEPTED_MODEL_FORMATS {
            if supports("accept_model", format) {
                args.extend([OsStr::new("--accept-model"), OsStr::new(format)]);
            }
        }
        if accept {
            for kind in crate::package::ACCEPTED_OVERLAY_KINDS {
                args.push(OsStr::new("--accept-overlay"));
                args.push(OsStr::new(kind));
            }
        }
        args
    };
    let want_copper = copper == CopperLayers::All && supports("copper", "all");
    let mut run = run(
        program,
        &read_args(
            want_copper,
            supports("accept_overlay", "laminate"),
            supports_bodies,
            true,
            true,
        ),
        read_timeout,
        "read the design with the electronics module",
    )
    .map_err(|err| Error::Module(cannot_start(program, &err)))?;
    // Which options an older module turned down: the one extra read leaves out only those.
    let (mut copper_unsupported, mut accept_unsupported) = (
        copper == CopperLayers::All && !want_copper,
        !supports("accept_overlay", "laminate"),
    );
    let mut bodies_unsupported = !supports_bodies;
    let mut mask_used = true;
    let mut variant_used = true;
    if !run.timed_out && !run.status.is_some_and(|s| s.success()) {
        let said = format!("{}{}", lossy(&run.stderr), lossy(&run.stdout)).to_ascii_lowercase();
        let rejected = said.contains("unexpected argument")
            || said.contains("unrecognized")
            || said.contains("unknown option")
            || said.contains("unknown argument");
        let names_copper = said.contains("--copper");
        let names_accept = said.contains("--accept-overlay");
        let names_bodies = said.contains("--bodies");
        let names_extra = said.contains("--mask") || said.contains("--variant");
        if rejected
            || names_copper
            || names_accept
            || names_bodies
            || said.contains("--mask")
            || said.contains("--variant")
        {
            let unnamed =
                rejected && !names_copper && !names_accept && !names_bodies && !names_extra;
            mask_used = !said.contains("--mask") && !unnamed;
            variant_used = !said.contains("--variant") && !unnamed;
            bodies_unsupported = !supports_bodies
                || names_bodies
                || (rejected && !names_copper && !names_accept && !names_extra);
            // `--copper` came before `--accept-overlay` in modules, so one that does not know
            // `--copper` does not know `--accept-overlay` either. An error that names only
            // `--accept-overlay` keeps `--copper`; one that names neither leaves both out.
            accept_unsupported = !names_bodies && !names_extra;
            copper_unsupported =
                want_copper && (names_copper || (!names_accept && !names_bodies && !names_extra));
            run = self::run(
                program,
                &read_args(
                    want_copper && !copper_unsupported,
                    !accept_unsupported && supports("accept_overlay", "laminate"),
                    !bodies_unsupported,
                    mask_used,
                    variant_used,
                ),
                read_timeout,
                "read the design again with the electronics module",
            )
            .map_err(|err| Error::Module(cannot_start(program, &err)))?;
        }
    }
    report.board_mask = (mask_used && supports_mask).then(|| mask.name().to_owned());
    report.board_variant = variant
        .filter(|_| variant_used && supports_variant)
        .map(str::to_owned);
    if variant.is_some() && report.board_variant.is_none() {
        return Err(Error::Module("The electronics module does not support this variant selection yet; update it and try again.".to_owned()));
    }
    report.board_bodies = if bodies_unsupported {
        None
    } else {
        Some(bodies.name().to_owned())
    };
    let stderr = lossy(&run.stderr);
    let fail = |report: &mut Report, message: String| {
        if !stderr.trim().is_empty() {
            report.push_at(
                Stage::Decode,
                Severity::Info,
                "electronics module",
                clip(&stderr),
            );
        }
        Err(Error::Module(message))
    };
    if run.timed_out {
        return fail(
            report,
            format!(
                "the electronics module did not finish reading this file within {} seconds and was stopped",
                read_timeout.as_secs()
            ),
        );
    }
    let said = serde_json::from_slice::<Value>(&run.stdout).ok();
    let refused = said
        .as_ref()
        .is_some_and(|v| v.get("ok") == Some(&Value::Bool(false)));
    let success = run.status.is_some_and(|status| status.success());
    if !success || refused {
        let message = said
            .as_ref()
            .and_then(|v| {
                ["message", "error", "reason"]
                    .iter()
                    .find_map(|key| v.get(key).and_then(Value::as_str))
            })
            .map(str::to_owned)
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| stderr.trim().to_owned());
        return fail(
            report,
            format!(
                "the electronics module could not read this file ({}){}",
                status_words(run.status),
                if message.is_empty() {
                    String::new()
                } else {
                    format!(": {}", clip(&message))
                }
            ),
        );
    }
    if let Err(message) = measure(out, limits.output_bytes) {
        return fail(report, message);
    }
    let manifest = out.join("manifest.json");
    let bytes = match std::fs::symlink_metadata(&manifest) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_STDOUT_BYTES * 4 => {
            std::fs::read(&manifest).map_err(|source| Error::Io {
                path: manifest.clone(),
                source,
            })?
        }
        Ok(_) => {
            return fail(
                report,
                "the electronics module wrote a manifest.json that is not a regular file or is too large"
                    .to_owned(),
            )
        }
        Err(_) => {
            return fail(
                report,
                "the electronics module finished but wrote no manifest.json, so there is nothing to read"
                    .to_owned(),
            )
        }
    };
    if let Ok(manifest) = serde_json::from_slice::<Value>(&bytes) {
        report.board_summary = Some(board_summary(&manifest));
        let (inputs, incomplete) = source_inputs(&manifest);
        report.board_source_inputs = inputs;
        report.board_source_inputs_incomplete = incomplete;
        if supports_variant || manifest.get("variants").is_some() {
            report.board_variants = board_variants(&manifest);
            if let Some(said) = &said {
                for name in board_variants(said) {
                    if report.board_variants.len() < 1024 && !report.board_variants.contains(&name)
                    {
                        report.board_variants.push(name);
                    }
                }
            }
        }
    }
    if report.board_mask.is_none() && (supports_mask || mask == BoardMask::Flat) {
        report.push_at(Stage::Decode, Severity::Degraded, "electronics module", "The electronics module does not support the selected solder mask mode yet; its default was used. Update the module to choose a solder mask mode.".to_owned());
    }
    if bodies_unsupported {
        report.push_at(Stage::Decode, Severity::Degraded, "electronics module", "The electronics module does not support the selected part bodies mode; its own default was used. Install a newer electronics module to choose part bodies.".to_owned());
    }
    if accept_unsupported {
        report.push_at(
            Stage::Decode,
            Severity::Info,
            "electronics module",
            format!(
                "the installed electronics module {} does not support `--accept-overlay`, so it sent no laminate and an opaque solder mask; install a newer module for those: {ELECTRONICS_URL}",
                info.version
            ),
        );
    }
    if copper_unsupported {
        report.push_at(
            Stage::Decode,
            Severity::Degraded,
            "electronics module",
            format!(
                "the installed electronics module {} does not support `--copper all`, so only the top and bottom copper layers were read; install a newer module for inner layers: {ELECTRONICS_URL}",
                info.version
            ),
        );
    }
    read_package(out, &bytes, report)
}

/// Fails when the folder holds more than `limit` bytes or too many files.
fn measure(dir: &Path, limit: u64) -> Result<(), String> {
    let (mut bytes, mut files) = (0u64, 0u64);
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            files += 1;
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                bytes = bytes.saturating_add(meta.len());
            }
            if bytes > limit || files > MAX_OUTPUT_FILES {
                return Err(format!(
                    "the electronics module wrote more than Dutchman accepts ({} GiB or {MAX_OUTPUT_FILES} files), so the file was not read",
                    limit >> 30
                ));
            }
        }
    }
    Ok(())
}

struct Run {
    status: Option<ExitStatus>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    timed_out: bool,
}

fn drain(mut pipe: impl Read + Send + 'static, keep: u64) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let _ = (&mut pipe).take(keep).read_to_end(&mut kept);
        // Read the rest so the module never blocks on a full pipe.
        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        kept
    })
}

/// Runs `program` to do `purpose`, keeping a bounded part of its output, and stops it at
/// `timeout`.
fn run(program: &Path, args: &[&OsStr], timeout: Duration, purpose: &str) -> std::io::Result<Run> {
    let mut command = crate::background_command(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = crate::activity::spawn(&mut command, purpose)?;
    let stdout = child.stdout.take().map(|p| drain(p, MAX_STDOUT_BYTES));
    let stderr = child.stderr.take().map(|p| drain(p, MAX_STDERR_BYTES));
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // After a timeout a child of the module may still hold the pipes: leave the readers behind.
    let collect = |handle: Option<std::thread::JoinHandle<Vec<u8>>>| {
        if timed_out {
            return Vec::new();
        }
        handle.and_then(|h| h.join().ok()).unwrap_or_default()
    };
    Ok(Run {
        status,
        stdout: collect(stdout),
        stderr: collect(stderr),
        timed_out,
    })
}

fn cannot_start(program: &Path, err: &std::io::Error) -> String {
    format!(
        "the electronics module at {} could not be started: {err}",
        program.display()
    )
}

fn status_words(status: Option<ExitStatus>) -> String {
    match status {
        Some(status) => match status.code() {
            Some(code) => format!("exit status {code}"),
            None => "stopped by a signal".to_owned(),
        },
        None => "no exit status".to_owned(),
    }
}

fn detail(run: &Run) -> String {
    let stderr = lossy(&run.stderr);
    let stderr = stderr.trim();
    let how = if run.timed_out {
        "it timed out".to_owned()
    } else {
        status_words(run.status)
    };
    if stderr.is_empty() {
        format!(" ({how})")
    } else {
        format!(" ({how}): {}", clip(stderr))
    }
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn clip(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_MESSAGE_CHARS {
        return text.to_owned();
    }
    let kept: String = text.chars().take(MAX_MESSAGE_CHARS).collect();
    format!("{kept}...")
}

/// Plain description of the contents listed by the electronics module.
fn board_summary(manifest: &Value) -> String {
    let mut items = vec!["Board".to_owned()];
    let overlays = manifest.get("overlays").and_then(Value::as_array);
    for (kind, label) in [
        ("copper", "copper"),
        ("mask", "solder mask"),
        ("silkscreen", "silkscreen"),
        ("laminate", "laminate"),
    ] {
        if overlays.is_some_and(|rows| {
            rows.iter()
                .any(|row| row.get("kind").and_then(Value::as_str) == Some(kind))
        }) {
            items.push(label.to_owned());
        }
    }
    if let Some(parts) = manifest.get("parts").and_then(Value::as_array) {
        // The manifest includes the board substrate itself.
        let count = parts.len().saturating_sub(1);
        items.push(format!(
            "{count} {}",
            if count == 1 { "part" } else { "parts" }
        ));
    }
    format!("{}.", crate::join_list(&items, crate::Conjunction::And))
}

/// The most `source_inputs` entries kept from one manifest.
pub const MAX_SOURCE_INPUTS: usize = 2_000;

/// The files a manifest's `source_inputs` names: project-relative paths with `/` separators and
/// the SHA-256 of each. The flag is set when entries were left out: more than
/// [`MAX_SOURCE_INPUTS`], or an entry without a usable relative path or 64-digit hash. A manifest
/// with no `source_inputs` gives none and is not incomplete.
pub fn source_inputs(manifest: &Value) -> (Vec<crate::BoardInput>, bool) {
    let Some(items) = manifest.get("source_inputs").and_then(Value::as_array) else {
        return (Vec::new(), false);
    };
    let mut incomplete = items.len() > MAX_SOURCE_INPUTS;
    let mut inputs = Vec::new();
    for item in items.iter().take(MAX_SOURCE_INPUTS) {
        let path = item.get("path").and_then(Value::as_str).unwrap_or_default();
        let digest = item
            .get("sha256")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let usable = !path.is_empty()
            && !path.contains(['\\', '\0'])
            && !path.starts_with('/')
            && !path.contains(':')
            && digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit());
        if usable {
            inputs.push(crate::BoardInput {
                path: path.to_owned(),
                sha256: digest.to_ascii_lowercase(),
            });
        } else {
            incomplete = true;
        }
    }
    (inputs, incomplete)
}

/// Available board variants advertised by a module manifest or Info notes.
pub fn board_variants(value: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(items) = value.get("variants").and_then(Value::as_array) {
        for item in items.iter().take(1024) {
            if let Some(name) = item
                .as_str()
                .or_else(|| item.get("name").and_then(Value::as_str))
            {
                if names.len() < 1024 && !names.iter().any(|n| n == name) {
                    names.push(name.to_owned());
                }
            }
        }
    }
    if let Some(notes) = value.get("notes").and_then(Value::as_array) {
        for note in notes.iter().take(1024) {
            let message = note
                .as_str()
                .or_else(|| note.get("message").and_then(Value::as_str))
                .unwrap_or_default();
            if let Some(rest) = message.strip_prefix("Available variants: ") {
                for name in rest
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                {
                    if names.len() < 1024 && !names.iter().any(|n| n == name) {
                        names.push(name.to_owned());
                    }
                }
            }
        }
    }
    names
}

#[cfg(test)]
#[cfg(unix)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Held by every test here: each writes a module script and runs it. A script still open
    /// for writing when another test forks is inherited by that child, and running it then
    /// fails with "text file busy".
    pub(super) fn scripts() -> std::sync::MutexGuard<'static, ()> {
        static SCRIPTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
        SCRIPTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A module script: `read` body is the shell text run for `read`.
    fn fake(dir: &Path, interface: u64, read: &str) -> PathBuf {
        let path = dir.join("dutchman-electronics");
        let script = format!(
            r#"#!/bin/sh
case "$1" in
info) echo '{{"schema":"dutchman.module-info/1","name":"electronics","version":"9.9.9","interface":{interface},"extensions":["PcbDoc","kicad_pcb"]}}' ;;
detect) echo '{{"schema":"dutchman.module-detect/1","detection":"yes","format":"altium_pcbdoc"}}' ;;
read) in="$2"; out="$4"
{read}
;;
esac
"#
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn module_layer_mappings_require_support_and_preserve_arguments() {
        let _lock = scripts();
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("mapped");
        let program = fake(dir.path(), 1, &ok_read());
        let input = board(dir.path());
        let mappings = vec![
            "Mechanical 10=silkscreen-top"
                .parse::<LayerMapping>()
                .unwrap(),
            "purpose:CourtyardTop=none".parse().unwrap(),
        ];
        let read = || {
            read_board_layers_with(
                &program,
                &input,
                CopperLayers::Outer,
                BoardBodies::File,
                BoardMask::default(),
                None,
                None,
                &mappings,
                &Limits::default(),
                &mut Report::default(),
            )
        };
        assert!(read()
            .unwrap_err()
            .to_string()
            .contains("not supported yet"));
        let script = std::fs::read_to_string(&program)
            .unwrap()
            .replace(
                "\"extensions\":[",
                "\"read_options\":{\"layer\":{}},\"extensions\":[",
            )
            .replace(
                "in=\"$2\"; out=\"$4\"",
                r#"in="$2"; out="$4"
found=0
for arg in "$@"; do
  case "$arg" in
    'Mechanical 10=silkscreen-top'|'purpose:CourtyardTop=none') found=$((found+1));;
  esac
done
[ "$found" = 2 ] || exit 1"#,
            );
        let script = script.replace(
            "[ \"$found\" = 2 ] || exit 1",
            &format!("[ \"$found\" = 2 ] || exit 1\ntouch '{}'", marker.display()),
        );
        std::fs::write(&program, script).unwrap();
        // Package geometry is deliberately minimal; reaching its reader proves argument delivery.
        let _ = read();
        assert!(marker.is_file());
        assert!("x=made-up".parse::<LayerMapping>().is_err());
    }

    #[test]
    fn module_layers_query_parses_stack_order() {
        let _lock = scripts();
        let dir = tempfile::tempdir().unwrap();
        let program = fake(dir.path(), 1, "exit 1");
        let script = std::fs::read_to_string(&program).unwrap()
            .replace("\"interface\":1", "\"read_options\":{\"layer\":{}},\"interface\":1")
            .replace("detect) ", "layers) echo '{\"schema\":\"dutchman.module-layers/1\",\"format\":\"altium_pcbdoc\",\"layers\":[{\"name\":\"Top Layer\",\"drawn_as\":\"copper-1\"},{\"name\":\"Mechanical 10\",\"drawn_as\":\"left-out\"}]}' ;;\ndetect) ");
        std::fs::write(&program, script).unwrap();
        let value = layers(&program, &board(dir.path()), None, &Limits::default()).unwrap();
        assert_eq!(value["layers"][0]["name"], "Top Layer");
        assert_eq!(value["layers"][1]["drawn_as"], "left-out");
    }

    fn ok_read() -> String {
        r#"echo step > "$out/b.step"
printf '%s' '{"schema":"dutchman.parts/1","name":"Tiny","models":[{"id":"m","file":"b.step"}],"parts":[{"name":"Board","model":"m"}]}' > "$out/manifest.json"
cat "$out/manifest.json""#
            .to_owned()
    }

    fn board(dir: &Path) -> PathBuf {
        let path = dir.join("tiny.PcbDoc");
        std::fs::write(&path, b"board").unwrap();
        path
    }

    fn run_read(read: &str, limits: &Limits) -> Result<Model, Error> {
        let dir = tempfile::tempdir().unwrap();
        let program = fake(dir.path(), 1, read);
        read_with(
            &program,
            &board(dir.path()),
            CopperLayers::Outer,
            BoardBodies::Standard,
            limits,
            &mut Report::default(),
        )
    }

    #[test]
    fn zip_detection_requires_a_positive_bounded_reply() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("fab.ZIP");
        let limits = Limits::default();
        assert!(!zip_is_board_with(
            &dir.path().join("missing"),
            &input,
            &limits
        ));
        for (reply, expected) in [
            (
                r#"echo '{"detection":"yes","format":"gerber_x2","ok":true}'"#,
                true,
            ),
            (r#"echo '{"detection":"no"}'"#, false),
            (r#"echo '{"detection":"maybe_by_name"}'"#, false),
            (r#"echo '{"detection":"yes","ok":false}'"#, false),
            ("echo old-module", false),
            ("exit 1", false),
        ] {
            let program = fake(dir.path(), 1, "");
            std::fs::write(&program, format!("#!/bin/sh\n{reply}\n")).unwrap();
            assert_eq!(
                zip_is_board_with(&program, &input, &limits),
                expected,
                "{reply}"
            );
            assert!(!zip_is_board_with(
                &program,
                &input.with_extension("f3d"),
                &limits
            ));
        }
        let program = fake(dir.path(), 1, "");
        std::fs::write(&program, "#!/bin/sh\nsleep 1\n").unwrap();
        let short = Limits {
            query_timeout: Duration::from_millis(50),
            ..Limits::default()
        };
        assert!(!zip_is_board_with(&program, &input, &short));
    }

    #[test]
    fn a_detected_zip_can_be_read_without_an_advertised_zip_extension() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("read-called");
        let program = fake(
            dir.path(),
            1,
            &format!("touch '{}'\nexit 1", marker.display()),
        );
        let input = dir.path().join("fab.zip");
        std::fs::write(
            &input,
            b"synthetic input; fake module does not inspect bytes",
        )
        .unwrap();
        // The fake advertises board extensions only. Reaching read proves a detected ZIP
        // passes the module's input checks without an advertised ZIP extension.
        let _ = read_with(
            &program,
            &input,
            CopperLayers::Outer,
            BoardBodies::Standard,
            &Limits::default(),
            &mut Report::default(),
        );
        assert!(marker.is_file());
    }

    #[test]
    fn model_sources_chosen_folder_is_forwarded() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("args");
        let program = fake(
            dir.path(),
            1,
            &format!("echo \"$*\" > '{}'\n{}", log.display(), ok_read()),
        );
        let folder = dir.path().join("My models");
        let _ = read_board_models_with(
            &program,
            &board(dir.path()),
            CopperLayers::Outer,
            BoardBodies::Standard,
            BoardMask::Conformal,
            None,
            Some(&folder),
            &Limits::default(),
            &mut Report::default(),
        );
        let args = std::fs::read_to_string(log).unwrap();
        assert!(args.contains(&format!("--models {}", folder.display())));
    }

    #[test]
    fn board_contents_summary() {
        assert_eq!(
            super::board_summary(
                &serde_json::json!({"parts":[{},{},{}],"overlays":[{"kind":"copper"},{"kind":"mask"}]})
            ),
            "Board, copper, solder mask, and 2 parts."
        );
        assert_eq!(super::board_summary(&serde_json::json!({})), "Board.");
    }

    #[test]
    fn advertised_mask_is_forwarded_and_rejected_mask_retries() {
        let _scripts = scripts();
        for (advertise, reject) in [(false, false), (true, false), (true, true)] {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("args");
            let check = if reject {
                "case \" $* \" in *' --mask '*) echo 'unknown option --mask' >&2; exit 2;; esac"
            } else {
                ""
            };
            let body = format!("echo \"$*\" >> '{}'\n{check}\n{}", log.display(), ok_read());
            let program = fake(dir.path(), 1, &body);
            let script = std::fs::read_to_string(&program).unwrap().replace(
                "\"interface\":1",
                "\"read_options\":{\"mask\":{\"values\":[\"conformal\",\"flat\"]},\"bodies\":{\"values\":[\"standard\"]}},\"interface\":1");
            if advertise {
                std::fs::write(&program, script).unwrap();
            }
            let mut report = Report::default();
            let _ = read_board_with(
                &program,
                &board(dir.path()),
                CopperLayers::Outer,
                BoardBodies::Standard,
                BoardMask::Flat,
                None,
                &Limits::default(),
                &mut report,
            );
            let args = std::fs::read_to_string(log).unwrap();
            assert_eq!(args.contains("--mask flat"), advertise, "{args}");
            assert_eq!(args.lines().count(), if reject { 2 } else { 1 });
            assert_eq!(
                report.board_mask.as_deref(),
                if advertise && !reject {
                    Some("flat")
                } else {
                    None
                }
            );
        }
    }

    #[test]
    fn manifest_variants_enable_named_read() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("args");
        let source = dir.path().join("source.step");
        std::fs::write(&source, crate::package::box_step("Board", [7.0, 5.0, 1.0])).unwrap();
        let package_read = ok_read().replace(
            "echo step > \"$out/b.step\"",
            &format!("cp '{}' \"$out/b.step\"", source.display()),
        );
        let body = format!(
            "echo \"$*\" >> '{}'\n{}",
            log.display(),
            package_read.replace(
                "\"name\":\"Tiny\"",
                "\"name\":\"Tiny\",\"variants\":[\"A\",\"B\"]"
            )
        );
        let program = fake(dir.path(), 1, &body);
        let mut report = Report::default();
        let _ = read_board_with(
            &program,
            &board(dir.path()),
            CopperLayers::Outer,
            BoardBodies::Standard,
            BoardMask::Conformal,
            Some("B"),
            &Limits::default(),
            &mut report,
        )
        .unwrap();
        let args = std::fs::read_to_string(log).unwrap();
        assert_eq!(args.lines().count(), 2, "{args}");
        assert!(
            args.lines().last().unwrap().contains("--variant B"),
            "{args}"
        );
        assert_eq!(report.board_variant.as_deref(), Some("B"));
        assert_eq!(report.board_variants, vec!["A", "B"]);
    }

    #[test]
    fn manifest_source_inputs_are_kept_bounded_and_checked() {
        let hash = "a".repeat(64);
        let (inputs, incomplete) = source_inputs(&serde_json::json!({"source_inputs": [
            {"path": "entry.tsx", "sha256": hash, "role": "entry"},
            {"path": "../shared/x.ts", "sha256": hash.to_uppercase(), "outside_project": true},
            {"path": "/etc/passwd", "sha256": hash},
            {"path": "c:/x", "sha256": hash},
            {"path": "short.ts", "sha256": "abc"},
        ]}));
        assert_eq!(
            inputs.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["entry.tsx", "../shared/x.ts"]
        );
        assert_eq!(inputs[1].sha256, hash);
        assert!(incomplete);
        assert_eq!(source_inputs(&serde_json::json!({})), (Vec::new(), false));
        let many: Vec<_> = (0..MAX_SOURCE_INPUTS + 5)
            .map(|i| serde_json::json!({"path": format!("f{i}.ts"), "sha256": hash}))
            .collect();
        let (inputs, incomplete) = source_inputs(&serde_json::json!({"source_inputs": many}));
        assert_eq!(inputs.len(), MAX_SOURCE_INPUTS);
        assert!(incomplete);
    }

    #[test]
    fn info_preserves_optional_read_options() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let program = fake(dir.path(), 1, "exit 0");
        assert!(info(&program, &Limits::default())
            .unwrap()
            .read_options
            .is_none());
        let script = std::fs::read_to_string(&program).unwrap();
        let published = r#"{"bodies": {"values": ["standard","file"], "default": "standard"}, "copper": {"values": ["outer","all"], "default": "outer"}, "mask": {"values": ["conformal","flat"], "default": "conformal"}, "accept_overlay": {"values": ["laminate"]}}"#;
        let script = script.replace(
            "\"interface\":1",
            &format!("\"read_options\":{published},\"interface\":1"),
        );
        std::fs::write(&program, script).unwrap();
        let parsed = info(&program, &Limits::default()).unwrap();
        assert!(read_option_accepts(
            parsed.read_options.as_ref(),
            "bodies",
            "standard"
        ));
        assert_eq!(
            parsed.read_options,
            Some(serde_json::from_str(published).unwrap())
        );
        assert!(read_option_accepts(
            parsed.read_options.as_ref(),
            "copper",
            "all"
        ));
        assert!(read_option_accepts(
            parsed.read_options.as_ref(),
            "accept_overlay",
            "laminate"
        ));
    }

    #[test]
    fn advertised_read_options_and_legacy_defaults() {
        assert!(read_option_accepts(None, "bodies", "standard"));
        assert!(read_option_accepts(None, "bodies", "file"));
        let options = serde_json::json!({"bodies":{"values":["file"],"default":"file"},"mask":{"values":["flat"]}});
        assert!(read_option_accepts(Some(&options), "bodies", "file"));
        assert!(!read_option_accepts(Some(&options), "bodies", "standard"));
        assert!(!read_option_accepts(Some(&options), "copper", "all"));
    }

    #[test]
    fn no_bodies_requires_advertisement() {
        let _scripts = scripts();
        assert!(!read_option_accepts(None, "bodies", "none"));
        for values in [
            None,
            Some(r#"["standard","file"]"#),
            Some(r#"["standard","file","none"]"#),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("args");
            let body = format!("echo \"$*\" >> '{}'\n{}", log.display(), ok_read());
            let program = fake(dir.path(), 1, &body);
            if let Some(values) = values {
                let script = std::fs::read_to_string(&program).unwrap().replace(
                    "\"interface\":1",
                    &format!(
                        "\"read_options\":{{\"bodies\":{{\"values\":{values}}}}},\"interface\":1"
                    ),
                );
                std::fs::write(&program, script).unwrap();
            }
            let advertised = values.is_some_and(|v| v.contains("none"));
            let info = info(&program, &Limits::default()).unwrap();
            assert_eq!(
                read_option_accepts(info.read_options.as_ref(), "bodies", "none"),
                advertised
            );
            let mut report = Report::default();
            // The dummy STEP is intentionally unreadable; these assertions cover the runner.
            let _ = read_with(
                &program,
                &board(dir.path()),
                CopperLayers::Outer,
                BoardBodies::None,
                &Limits::default(),
                &mut report,
            );
            let args = std::fs::read_to_string(log).unwrap();
            assert_eq!(args.contains("--bodies none"), advertised);
            assert_eq!(report.board_bodies.as_deref(), advertised.then_some("none"));
        }
        assert_eq!("none".parse::<BoardBodies>().unwrap().name(), "none");
        assert_eq!(BoardBodies::default(), BoardBodies::File);
    }

    #[test]
    fn advertised_models_are_forwarded_to_module() {
        let _scripts = scripts();
        for advertise in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("args");
            let body = format!("echo \"$*\" >> '{}'\n{}", log.display(), ok_read());
            let program = fake(dir.path(), 1, &body);
            if advertise {
                let script = std::fs::read_to_string(&program).unwrap().replace(
                    "\"interface\":1",
                    "\"read_options\":{\"accept_model\":{\"values\":[\"sldprt\",\"iges\",\"parasolid_text\"]}},\"interface\":1");
                std::fs::write(&program, script).unwrap();
            }
            let _ = read_with(
                &program,
                &board(dir.path()),
                CopperLayers::Outer,
                BoardBodies::Standard,
                &Limits::default(),
                &mut Report::default(),
            );
            let args = std::fs::read_to_string(log).unwrap();
            assert!(!args.contains("--accept-model sat"));
            assert_eq!(args.contains("--accept-model sldprt"), advertise);
            assert!(!args.contains("--accept-model iges"));
            assert!(!args.contains("--accept-model parasolid_text"));
        }
    }

    #[test]
    fn embedded_model_options_require_advertisement() {
        assert!(!read_option_accepts(None, "accept_model", "sat"));
        let options =
            serde_json::json!({"accept_model":{"values":["sldprt","iges","parasolid_text"]}});
        let accepted: Vec<_> = crate::package::ACCEPTED_MODEL_FORMATS
            .iter()
            .filter(|format| read_option_accepts(Some(&options), "accept_model", format))
            .copied()
            .collect();
        assert_eq!(accepted, ["sldprt"]);
        assert!(!accepted.contains(&"parasolid_text"));
        assert!(!accepted.contains(&"iges"));
        assert!(!accepted.contains(&"sat"));
        assert!(!read_option_accepts(None, "accept_model", "sldprt"));
    }

    #[test]
    fn file_bodies_are_explicit_and_reported() {
        let _scripts = scripts();
        let (report, calls) = read_bodies(&copper_echo(), CopperLayers::Outer, BoardBodies::File);
        assert!(calls[0].contains("--bodies file"));
        assert_eq!(report.board_bodies.as_deref(), Some("file"));
    }

    #[test]
    fn rejected_bodies_keeps_other_options() {
        let _scripts = scripts();
        let (report, calls) = read_copper(&rejecting("--bodies"), CopperLayers::All);
        assert!(calls[0].contains("--bodies standard"));
        assert!(!calls[2].contains("--bodies"));
        assert!(calls[2].contains("--copper all"));
        assert!(report.board_bodies.is_none());
    }

    #[test]
    fn a_failing_module_is_a_named_error_with_its_message() {
        let _scripts = scripts();
        let error = run_read(
            "echo 'layer table is truncated' >&2; exit 3",
            &Limits::default(),
        )
        .unwrap_err();
        let text = error.to_string();
        assert!(matches!(error, Error::Module(_)), "{text}");
        assert!(text.contains("exit status 3"), "{text}");
        assert!(text.contains("layer table is truncated"), "{text}");
    }

    #[test]
    fn a_module_saying_not_ok_shows_its_message() {
        let _scripts = scripts();
        let error = run_read(
            r#"echo '{"ok":false,"message":"unsupported board version"}'; exit 1"#,
            &Limits::default(),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("unsupported board version"),
            "{error}"
        );
    }

    #[test]
    fn a_module_that_never_finishes_is_stopped() {
        let _scripts = scripts();
        let limits = Limits {
            timeout: Duration::from_millis(300),
            ..Limits::default()
        };
        let started = Instant::now();
        let error = run_read("sleep 30", &limits).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(error.to_string().contains("did not finish"), "{error}");
    }

    #[test]
    fn a_module_without_a_manifest_is_a_named_error() {
        let _scripts = scripts();
        let error = run_read("exit 0", &Limits::default()).unwrap_err();
        assert!(error.to_string().contains("no manifest.json"), "{error}");
    }

    /// A module that records each `read` command line it is given beside the board.
    fn copper_echo() -> String {
        r#"echo "$*" >> "$(dirname "$in")/calls.log"
echo step > "$out/b.step"
printf '%s' '{"schema":"dutchman.parts/1","name":"Tiny","models":[{"id":"m","file":"b.step"}],"parts":[{"name":"Board","model":"m"}]}' > "$out/manifest.json"
cat "$out/manifest.json""#
            .to_owned()
    }

    /// Reads with the module `read` script and returns the report and each command line the
    /// module was run with. The package itself is not what these tests are about.
    fn read_copper(read: &str, copper: CopperLayers) -> (Report, Vec<String>) {
        read_bodies(read, copper, BoardBodies::Standard)
    }

    fn read_bodies(read: &str, copper: CopperLayers, bodies: BoardBodies) -> (Report, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let program = fake(dir.path(), 1, read);
        let mut report = Report::default();
        read_with(
            &program,
            &board(dir.path()),
            copper,
            bodies,
            &Limits::default(),
            &mut report,
        )
        .ok();
        let calls = std::fs::read_to_string(dir.path().join("calls.log")).unwrap_or_default();
        (report, calls.lines().map(str::to_owned).collect())
    }

    /// A `read` script that rejects any command line naming `flag`, as an older module does,
    /// and otherwise acts like `copper_echo`. Each run is recorded, so a rejected run shows once
    /// and an accepted one twice.
    fn rejecting(flag: &str) -> String {
        format!(
            "echo \"$*\" >> \"$(dirname \"$in\")/calls.log\"\ncase \"$*\" in *{flag}*) echo \"error: unexpected argument '{flag}' found\" >&2; exit 2 ;; esac\n{}",
            copper_echo()
        )
    }

    #[test]
    fn an_argparse_style_rejection_that_names_no_option_still_gets_one_plain_retry() {
        let _scripts = scripts();
        let older = format!(
            "echo \"$*\" >> \"$(dirname \"$in\")/calls.log\"\ncase \"$*\" in *--copper*|*--accept-overlay*) echo \"usage: electronics read [-h]\nerror: unrecognized arguments\" >&2; exit 2 ;; esac\n{}",
            copper_echo()
        );
        let (report, calls) = read_copper(&older, CopperLayers::All);
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(
            !calls[2].contains("--copper") && !calls[2].contains("--accept-overlay"),
            "{calls:?}"
        );
        assert!(note(&report, "does not support `--accept-overlay`").is_some());
    }

    fn note<'a>(report: &'a Report, needle: &str) -> Option<&'a crate::report::Loss> {
        report.losses().iter().find(|l| l.detail.contains(needle))
    }

    #[test]
    fn both_options_are_passed_to_the_module_and_only_the_accepted_kinds_when_outer() {
        let _scripts = scripts();
        let (report, all) = read_copper(&copper_echo(), CopperLayers::All);
        assert_eq!(all.len(), 1, "{all:?}");
        assert!(
            all[0].ends_with("--json --bodies standard --copper all --accept-overlay laminate"),
            "{all:?}"
        );
        assert!(note(&report, "does not support").is_none());
        let (_, outer) = read_copper(&copper_echo(), CopperLayers::Outer);
        assert_eq!(outer.len(), 1, "{outer:?}");
        assert!(!outer[0].contains("--copper"), "{outer:?}");
        assert!(outer[0].ends_with("--accept-overlay laminate"), "{outer:?}");
        assert_eq!("all".parse::<CopperLayers>(), Ok(CopperLayers::All));
        assert!("inner".parse::<CopperLayers>().is_err());
    }

    #[test]
    fn an_older_module_without_copper_falls_back_with_both_notes_in_one_extra_read() {
        let _scripts = scripts();
        let (report, calls) = read_copper(&rejecting("--copper"), CopperLayers::All);
        // Asked with both, refused, then asked once more with neither.
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(calls[0].contains("--copper all"), "{calls:?}");
        assert!(
            !calls[2].contains("--copper") && !calls[2].contains("--accept-overlay"),
            "{calls:?}"
        );
        let copper = note(&report, "does not support `--copper all`").expect("copper note");
        assert_eq!(copper.severity, Severity::Degraded);
        assert!(note(&report, "does not support `--accept-overlay`").is_some());
    }

    #[test]
    fn a_module_without_accept_overlay_keeps_copper_and_notes_the_missing_kinds() {
        let _scripts = scripts();
        let (report, calls) = read_copper(&rejecting("--accept-overlay"), CopperLayers::All);
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert!(calls[0].contains("--accept-overlay laminate"), "{calls:?}");
        assert!(calls[2].ends_with("--copper all"), "{calls:?}");
        assert!(note(&report, "does not support `--accept-overlay`").is_some());
        assert!(note(&report, "does not support `--copper all`").is_none());
    }

    #[test]
    fn a_module_with_another_interface_is_refused() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let program = fake(dir.path(), 2, &ok_read());
        let error = read_with(
            &program,
            &board(dir.path()),
            CopperLayers::Outer,
            BoardBodies::Standard,
            &Limits::default(),
            &mut Report::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("interface 2"), "{error}");
    }

    #[test]
    fn too_much_output_is_refused() {
        let _scripts = scripts();
        let limits = Limits {
            output_bytes: 10,
            ..Limits::default()
        };
        let error = run_read(&ok_read(), &limits).unwrap_err();
        assert!(
            error.to_string().contains("more than Dutchman accepts"),
            "{error}"
        );
    }

    #[test]
    fn a_failed_info_is_retried_and_an_upgraded_module_is_read_again() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("dutchman-electronics");
        let write = |body: &str| {
            std::fs::write(&program, body).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let limits = Limits::default();
        write("#!/bin/sh\nexit 4\n");
        assert!(info(&program, &limits).is_err());
        write("#!/bin/sh\necho '{\"version\":\"1.0.0\",\"interface\":1,\"extensions\":[\"PcbDoc\"]}'\n");
        let advertised = info(&program, &limits).unwrap();
        assert_eq!(advertised.version, "1.0.0");
        assert_eq!(advertised.extensions, ["pcbdoc"]);
        assert_eq!(advertised.advertised_extensions, ["PcbDoc"]);
        // Same size, a new modification time and new answer.
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        write("#!/bin/sh\necho '{\"version\":\"2.0.0\",\"interface\":1,\"extensions\":[\"PcbDoc\"]}'\n");
        std::fs::File::options()
            .write(true)
            .open(&program)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert_eq!(info(&program, &limits).unwrap().version, "2.0.0");
        // Cached metadata remains available without executing the installed program.
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(cached_version().is_some());
    }

    #[test]
    fn a_module_that_cannot_be_run_is_named() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("dutchman-electronics");
        std::fs::write(&program, "#!/bin/sh\necho broken install >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = read_with(
            &program,
            &board(dir.path()),
            CopperLayers::Outer,
            BoardBodies::Standard,
            &Limits::default(),
            &mut Report::default(),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("the electronics module is installed but could not be run"),
            "{error}"
        );
    }

    #[test]
    fn a_detect_no_means_not_a_board() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let program = fake(dir.path(), 1, &ok_read());
        let script = std::fs::read_to_string(&program)
            .unwrap()
            .replace(r#""detection":"yes""#, r#""detection":"no""#);
        std::fs::write(&program, script).unwrap();
        let error = read_with(
            &program,
            &board(dir.path()),
            CopperLayers::Outer,
            BoardBodies::Standard,
            &Limits::default(),
            &mut Report::default(),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("is not a circuit board"),
            "{error}"
        );
    }

    /// A module that also reads tscircuit: `detect` answers from the file's contents.
    fn tscircuit_module(dir: &Path, read: &str) -> PathBuf {
        let path = dir.join("dutchman-electronics");
        let script = format!(
            r#"#!/bin/sh
case "$1" in
info) echo '{{"schema":"dutchman.module-info/1","name":"electronics","version":"9.9.9","interface":1,"extensions":["circuit.json","kicad_pcb","pcbdoc","prjpcb","tsx"]}}' ;;
detect)
  if grep -q '"type": *"source_' "$2"; then answer=yes
  elif case "$2" in *circuit.json|*.tsx) true;; *) false;; esac; then answer=maybe_by_name
  else answer=no; fi
  echo '{{"schema":"dutchman.module-detect/1","detection":"'$answer'"}}' ;;
read) in="$2"; out="$4"
{read}
;;
esac
"#
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn file(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    const CIRCUIT: &str =
        r#"[{"type":"source_project_metadata"},{"type":"source_component","name":"R1"}]"#;

    #[test]
    fn a_compound_suffix_matches_the_end_of_the_name_without_case() {
        let suffixes = ["circuit.json", "tsx", "pcbdoc"];
        let find = |name: &str| name_suffix(Path::new(name), suffixes);
        assert_eq!(find("board.circuit.json"), Some("circuit.json"));
        assert_eq!(find("BOARD.Circuit.JSON"), Some("circuit.json"));
        assert_eq!(find("circuit.json"), Some("circuit.json"));
        assert_eq!(find("dist/index/circuit.json"), Some("circuit.json"));
        assert_eq!(find("index.TSX"), Some("tsx"));
        assert_eq!(find("package.json"), None);
        assert_eq!(find("mycircuit.json"), None);
        assert_eq!(find("tsx"), None);
    }

    #[test]
    fn only_a_yes_makes_a_plain_json_a_board() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let program = tscircuit_module(dir.path(), "exit 0");
        let info = info(&program, &Limits::default()).unwrap();
        let board = file(dir.path(), "built.json", CIRCUIT);
        let other = file(dir.path(), "package.json", r#"{"name":"x"}"#);
        assert!(json_is_board(&program, &info, &board));
        assert!(!json_is_board(&program, &info, &other));
        assert!(!json_is_board(
            &program,
            &info,
            &file(dir.path(), "a.txt", CIRCUIT)
        ));
        // A module that lists no JSON format is never asked about a plain `.json`.
        let older = Info {
            extensions: vec!["pcbdoc".into()],
            ..info
        };
        assert!(!json_is_board(&program, &older, &board));
    }

    #[test]
    fn a_failing_detect_is_not_a_board() {
        let _scripts = scripts();
        let dir = tempfile::tempdir().unwrap();
        let program = tscircuit_module(dir.path(), "exit 0");
        let script = std::fs::read_to_string(&program)
            .unwrap()
            .replace("detect)", "detect) exit 3 ;;\nnodetect)");
        std::fs::write(&program, script).unwrap();
        let info = info(&program, &Limits::default()).unwrap();
        let board = file(dir.path(), "built.json", CIRCUIT);
        assert!(!json_is_board(&program, &info, &board));
    }

    fn read_tscircuit(name: &str, text: &str, read: &str, limits: &Limits) -> Result<Model, Error> {
        let dir = tempfile::tempdir().unwrap();
        let program = tscircuit_module(dir.path(), read);
        read_with(
            &program,
            &file(dir.path(), name, text),
            CopperLayers::Outer,
            BoardBodies::Standard,
            limits,
            &mut Report::default(),
        )
    }

    /// Whether the module was run and its package reached (the fake's STEP file is not a real
    /// one, so the package itself is then refused for placing nothing).
    fn reached_the_package(name: &str, text: &str, read: &str, limits: &Limits) -> bool {
        match read_tscircuit(name, text, read, limits) {
            Ok(_) => true,
            Err(error) => error.to_string().contains("parts package"),
        }
    }

    #[test]
    fn tscircuit_files_are_read_by_path_and_a_plain_json_only_when_detected() {
        let _scripts = scripts();
        let limits = Limits::default();
        for (name, text) in [
            ("tiny.circuit.json", CIRCUIT),
            ("TINY.CIRCUIT.JSON", CIRCUIT),
            ("circuit.json", CIRCUIT),
            ("built.json", CIRCUIT),
            // `maybe_by_name` is enough for a `.circuit.json` name.
            ("other.circuit.json", "[]"),
            ("index.tsx", "export default () => <board />"),
        ] {
            assert!(
                reached_the_package(name, text, &ok_read(), &limits),
                "{name}"
            );
        }
        for (name, text) in [("package.json", r#"{"name":"x"}"#), ("notes.txt", CIRCUIT)] {
            assert!(
                !reached_the_package(name, text, &ok_read(), &limits),
                "{name}"
            );
        }
    }

    #[test]
    fn the_module_receives_the_file_path_and_its_message_is_shown_as_is() {
        let _scripts = scripts();
        let message = "tscircuit CLI not found: install it (npm i -g @tscircuit/cli) or export a .circuit.json";
        let read = format!(
            r#"case "$in" in */index.tsx) ;; *) echo wrong path "$in" >&2; exit 4 ;; esac
echo '{{"ok":false,"message":"{message}"}}'; exit 2"#
        );
        let error = read_tscircuit("index.tsx", "x", &read, &Limits::default()).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }

    #[test]
    fn a_tscircuit_read_is_never_stopped_before_the_modules_own_build_limit() {
        let _scripts = scripts();
        let limits = Limits {
            timeout: Duration::from_millis(100),
            ..Limits::default()
        };
        let slow = format!("sleep 1\n{}", ok_read());
        assert!(reached_the_package("index.tsx", "x", &slow, &limits));
        assert!(reached_the_package(
            "a.circuit.json",
            CIRCUIT,
            &slow,
            &limits
        ));
        assert!(TSCIRCUIT_READ_TIMEOUT >= Duration::from_secs(300));
        // Other board files keep the limit they were given.
        let error = run_read(&slow, &limits).unwrap_err();
        assert!(error.to_string().contains("did not finish"), "{error}");
    }
}

/// Read-only description of module discovery for Settings.
pub fn location_description() -> String {
    if let Some(path) = find() {
        let source = if dutchman_launcher::modules_folder()
            .is_some_and(|folder| path.parent() == Some(folder.as_path()))
        {
            "your modules folder"
        } else if std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .ok()
            .is_some_and(|exe| exe.parent() == path.parent())
        {
            "bundled"
        } else {
            "PATH"
        };
        return format!("Electronics module: {} ({source})", path.display());
    }
    let folder = dutchman_launcher::modules_folder().map_or_else(
        || "user modules folder (unavailable)".to_owned(),
        |p| p.display().to_string(),
    );
    format!("Electronics module: not found. Looked beside the Dutchman program, then in {folder}, then on PATH.")
}

#[cfg(test)]
mod location_tests {
    #[test]
    fn settings_description_names_the_module() {
        assert!(super::location_description().starts_with("Electronics module: "));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod selection_tests {
    use super::*;

    fn stub(dir: &Path, version: Option<&str>) -> PathBuf {
        let path = dir.join(format!(
            "dutchman-electronics{}",
            std::env::consts::EXE_SUFFIX
        ));
        let json =
            serde_json::json!({"version": version, "interface": 1, "extensions": ["PcbDoc"]})
                .to_string();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let body = version.map_or_else(|| "exit 3".to_owned(), |_| format!("echo '{json}'"));
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(windows)]
        {
            // Use a real executable, as production discovery accepts .exe rather than .cmd.
            let source = dir.join("stub.rs");
            let body = version.map_or_else(
                || "std::process::exit(3);".to_owned(),
                |_| format!("println!(\"{{}}\", {json:?});"),
            );
            std::fs::write(&source, format!("fn main() {{ {body} }}")).unwrap();
            assert!(crate::background_command("rustc")
                .arg(&source)
                .arg("-o")
                .arg(&path)
                .status()
                .unwrap()
                .success());
        }
        path
    }

    #[test]
    fn module_versions_and_failed_info_choose_the_usable_copy() {
        #[cfg(unix)]
        let _scripts = super::tests::scripts();
        for (bundled_version, user_version, user_wins, skipped) in [
            ("1.9.0", Some("1.10.0"), true, false),
            ("1.0.0", Some("1.0.0"), false, false),
            ("1.0.0", Some("1.0.0+update"), false, false),
            ("1.0.0", None, false, true),
            ("1.0.0", Some("unknown"), false, true),
        ] {
            let bundled_dir = tempfile::tempdir().unwrap();
            let user_dir = tempfile::tempdir().unwrap();
            let bundled = stub(bundled_dir.path(), Some(bundled_version));
            let user = stub(user_dir.path(), user_version);
            let mut report = Report::default();
            assert_eq!(
                select(vec![bundled.clone(), user.clone()], &mut report),
                Some(if user_wins { user } else { bundled })
            );
            assert_eq!(
                report
                    .losses()
                    .iter()
                    .any(|loss| loss.detail.contains("Skipped electronics module")),
                skipped
            );
        }
    }

    #[test]
    fn a_broken_copy_reports_that_it_could_not_run() {
        #[cfg(unix)]
        let _scripts = super::tests::scripts();
        let dir = tempfile::tempdir().unwrap();
        let broken = stub(dir.path(), None);
        let mut report = Report::default();
        let selected = select(vec![broken.clone()], &mut report).unwrap();
        assert_eq!(selected, broken);
        let error = read_with(
            &selected,
            &dir.path().join("board.PcbDoc"),
            CopperLayers::Outer,
            BoardBodies::Standard,
            &Limits::default(),
            &mut report,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("the electronics module is installed but could not be run:"),
            "{error}"
        );
    }

    #[test]
    fn all_broken_copies_keep_the_bundled_reason() {
        #[cfg(unix)]
        let _scripts = super::tests::scripts();
        let bundled_dir = tempfile::tempdir().unwrap();
        let user_dir = tempfile::tempdir().unwrap();
        let bundled = stub(bundled_dir.path(), None);
        let user = stub(user_dir.path(), None);
        let mut report = Report::default();
        let selected = select(vec![bundled.clone(), user.clone()], &mut report).unwrap();
        let error = read_with(
            &selected,
            &bundled_dir.path().join("board.PcbDoc"),
            CopperLayers::Outer,
            BoardBodies::Standard,
            &Limits::default(),
            &mut report,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("installed but could not be run:"), "{error}");
        assert!(error.contains(&bundled.display().to_string()), "{error}");
        assert!(!error.contains(&user.display().to_string()), "{error}");
    }

    #[test]
    fn a_broken_bundled_copy_uses_the_working_user_copy_with_a_note() {
        #[cfg(unix)]
        let _scripts = super::tests::scripts();
        let bundled_dir = tempfile::tempdir().unwrap();
        let user_dir = tempfile::tempdir().unwrap();
        let bundled = stub(bundled_dir.path(), None);
        let user = stub(user_dir.path(), Some("1.0.0"));
        let mut report = Report::default();
        assert_eq!(select(vec![bundled, user.clone()], &mut report), Some(user));
        assert!(report.losses().iter().any(|loss| {
            loss.detail.contains("Skipped electronics module")
                && loss.detail.contains("did not answer")
        }));
    }

    #[test]
    fn only_path_module_is_used() {
        #[cfg(unix)]
        let _scripts = super::tests::scripts();
        let dir = tempfile::tempdir().unwrap();
        let path = stub(dir.path(), Some("1.0.0"));
        assert_eq!(
            select(vec![path.clone()], &mut Report::default()),
            Some(path)
        );
    }
}

#[cfg(test)]
mod board_option_tests {
    use super::*;
    #[test]
    fn mask_capability_and_variant_sources() {
        let options =
            serde_json::json!({"mask":{"values":["conformal","flat"],"default":"conformal"}});
        assert!(read_option_accepts(Some(&options), "mask", "flat"));
        assert!(!read_option_accepts(
            Some(&serde_json::json!({})),
            "mask",
            "flat"
        ));
        assert_eq!(
            board_variants(
                &serde_json::json!({"variants":["A",{"name":"B"}], "notes":[{"message":"Available variants: B, C; the base design was converted"}]})
            ),
            vec!["A", "B", "C"]
        );
        assert!(board_variants(&serde_json::json!({})).is_empty());
        assert_eq!("flat".parse::<BoardMask>().unwrap(), BoardMask::Flat);
        assert!("sheet".parse::<BoardMask>().is_err());
    }
}

#[cfg(test)]
mod module_layer_label_tests {
    use super::*;

    #[test]
    fn a_body_layer_says_its_bodies_are_part_bodies() {
        let row = |drawn_as: &str, counts: serde_json::Value| serde_json::json!({"drawn_as": drawn_as, "counts": counts});
        for (row, expected) in [
            (
                row("left-out", serde_json::json!({"bodies": 1})),
                "Via Part bodies",
            ),
            (
                row("left-out", serde_json::json!({"lines": 4, "bodies": 1})),
                "Left out; bodies via Part bodies",
            ),
            (
                row("left-out", serde_json::json!({"bodies": 0})),
                "Left out",
            ),
            (row("left-out", serde_json::json!({})), "Left out"),
            (
                row("silkscreen-top", serde_json::json!({"bodies": 1})),
                "Silkscreen top",
            ),
        ] {
            assert_eq!(layer_drawing_label(&row), expected);
        }
    }

    #[test]
    fn layer_counts_use_plain_words() {
        for (counts, expected) in [
            (
                serde_json::json!({"lines":12,"arcs":3,"areas":1}),
                "12 lines, 3 arcs, 1 area",
            ),
            (
                serde_json::json!({"lines":1,"arcs":1,"areas":2,"texts":1,"pads":1}),
                "1 line, 1 arc, 2 areas, 1 text, 1 pad",
            ),
            (serde_json::json!({"texts":4,"pads":18}), "4 texts, 18 pads"),
            (serde_json::json!({"bodies":1}), "1 body"),
            (serde_json::json!({"pads":10,"vias":3}), "10 pads, 3 vias"),
            (serde_json::json!({"vias":1}), "1 via"),
            (
                serde_json::json!({"lines":4,"bodies":2}),
                "4 lines, 2 bodies",
            ),
        ] {
            assert_eq!(
                layer_counts_label(&serde_json::json!({"counts":counts})).as_deref(),
                Some(expected)
            );
        }
        for (count, expected) in [(1, "1 hole"), (2, "2 holes")] {
            assert_eq!(
                layer_counts_label(&serde_json::json!({"kind":"drill","counts":{"pads":count}}))
                    .as_deref(),
                Some(expected)
            );
        }
        for row in [
            serde_json::json!({}),
            serde_json::json!({"counts":null}),
            serde_json::json!({"counts":{"lines":0,"arcs":0,"areas":0,"texts":0,"pads":0}}),
            serde_json::json!({"counts":{"pads":0,"bodies":0,"vias":0}}),
        ] {
            assert_eq!(layer_counts_label(&row), None);
        }
    }

    #[test]
    fn module_layer_labels_use_plain_words() {
        assert_eq!(layer_kind_label(Some("courtyard")), "Courtyard");
        assert_eq!(layer_kind_label(Some("3D body")), "3D body");
        assert_eq!(layer_kind_label(None), "—");
        assert_eq!(layer_role_label("silkscreen-top"), "Silkscreen top");
        assert_eq!(layer_role_label("left-out"), "Left out");
        assert_eq!(layer_role_label("copper-1"), "Copper (1)");
        assert_eq!(layer_role_label("future-role"), "future-role");
        assert_eq!(layer_kind_label(Some("drill")), "Drill file");
        let drill = |source| serde_json::json!({"kind": "drill", "role_source": source});
        assert_eq!(
            layer_row_kind_label(&drill(Some("file name"))),
            "Drill file, plating from its name"
        );
        assert_eq!(
            layer_row_kind_label(&drill(Some("default"))),
            "Drill file, plating unknown"
        );
        assert_eq!(layer_row_kind_label(&drill(None)), "Drill file");
        assert_eq!(
            layer_row_kind_label(&serde_json::json!({"kind": "courtyard"})),
            "Courtyard"
        );
        assert_eq!(layer_role_label("plated-holes"), "Plated holes");
        assert_eq!(layer_role_label("unplated-holes"), "Unplated holes");
    }
}
