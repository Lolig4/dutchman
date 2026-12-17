//! OpenSCAD scripts (`.scad`), read by the clean-room `solidcraft-scad` crate.
//!
//! The reader evaluates a script into a neutral tree (primitives, transforms, booleans,
//! extrusions, patterns) with its top-level variables as parameters. This module owns the
//! limits it runs under and the one way it may touch the filesystem: `include <...>` and
//! `use <...>` read only files inside the script's own folder. The tree travels in
//! [`Model::openscad`]; the core knows nothing about what a writer makes of it.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use solidcraft_scad::{ir, Limits, Resolver};

use crate::{Error, Model, Report, Severity};

/// The largest script, in bytes. The reader enforces the same cap on every file it reads.
pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
/// The most `include` and `use` files one script may read.
pub const MAX_INCLUDES: usize = 64;
/// The largest included file, in bytes.
pub const MAX_INCLUDE_BYTES: u64 = 1024 * 1024;
/// The most bytes all included files may add up to.
pub const MAX_INCLUDED_TOTAL: u64 = 8 * 1024 * 1024;
/// The most solids a script may build (each becomes at least one SolidCraft feature).
pub const MAX_NODES: usize = 20_000;
/// Stack for the evaluator thread: its recursion limit is bounded, but each level is deep.
#[cfg(not(target_family = "wasm"))]
const EVALUATOR_STACK: usize = 128 * 1024 * 1024;

/// Code for an include file that is not there (typically a library such as MCAD or BOSL2).
pub const LIBRARY_MISSING: &str = "openscad/library-missing";
/// Code for an include path that leaves the script's folder.
pub const INCLUDE_REFUSED: &str = "openscad/include-refused";

/// The limits the reader runs under: its defaults, tightened where a file becomes SolidCraft
/// features. All of them are work counters: a hostile script returns an error, never hangs.
pub fn limits() -> Limits {
    Limits {
        source_bytes: MAX_SOURCE_BYTES,
        tokens: 500_000,
        ast_depth: 128,
        recursion: 128,
        iterations: 1_000_000,
        nodes: MAX_NODES,
        list_length: 1_000_000,
        string_length: 1024 * 1024,
        steps: 5_000_000,
        include_depth: 16,
    }
}

/// Whether `bytes` could be an OpenSCAD script: text, not a binary file with the suffix.
pub fn looks_like_script(bytes: &[u8]) -> bool {
    let head = bytes.get(..bytes.len().min(8192)).unwrap_or(bytes);
    !head.contains(&0) && std::str::from_utf8(strip_bom(bytes)).is_ok()
}

fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

/// Reads the script `bytes` of the file at `path` into a model that carries its tree.
pub(crate) fn read(path: &Path, bytes: &[u8], report: &mut Report) -> Result<Model, Error> {
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(Error::TooLarge {
            path: path.to_path_buf(),
            bytes: bytes.len() as u64,
            limit: MAX_SOURCE_BYTES as u64,
        });
    }
    if !looks_like_script(bytes) {
        return Err(Error::Decode(
            "this .scad file is not text. Save the script as UTF-8 text from OpenSCAD and convert that."
                .to_owned(),
        ));
    }
    let text = String::from_utf8_lossy(strip_bom(bytes)).into_owned();
    let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let last_line = text.trim_end().lines().count();
    let (result, skipped) = evaluate(text, root)?;
    let document = result.map_err(|error| {
        let cut_off = cut_off_message(&error.message, error.span.line >= last_line);
        let advice = if cut_off.is_some() {
            "Check that line and save the complete script from OpenSCAD, then convert it again."
        } else {
            "Fix that line, or export a STEP file from OpenSCAD and convert that."
        };
        let message = cut_off.unwrap_or_else(|| error.message.trim_end_matches('.').to_owned());
        Error::Decode(format!(
            "OpenSCAD script, line {}, column {}: {message}. {advice}",
            error.span.line, error.span.column
        ))
    })?;
    for (code, detail) in skipped {
        report.push_coded(Severity::Degraded, "includes", code, detail);
    }
    for loss in &document.losses {
        report.push_coded(
            Severity::Degraded,
            "openscad",
            &loss_code(&loss.kind),
            format!(
                "line {}: {}",
                loss.span.line,
                loss.reason.trim_end_matches('.')
            ),
        );
    }
    for diagnostic in &document.diagnostics {
        report.push(
            Severity::Info,
            "openscad",
            format!(
                "line {}: {} {}",
                diagnostic.span.line, diagnostic.kind, diagnostic.message
            ),
        );
    }
    if document.tree.is_empty() {
        return Err(Error::EmptyExport(
            "the script builds no solid, so there is nothing to convert. Check that its modules are called at the top level."
                .to_owned(),
        ));
    }
    Ok(Model {
        ir: cadmpeg_ir::CadIr::empty(),
        fidelity: None,
        name: path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|stem| !stem.trim().is_empty())
            .unwrap_or_else(|| "Design".to_owned()),
        source_file: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        assembly: None,
        source_step: None,
        configuration_geometry: Default::default(),
        merge_bodies: false,
        openscad: Some(Arc::new(document)),
    })
}

/// What to say when a script looks cut off: a block, string, or comment that never ends (the
/// reader names the line where it starts), or an error on the last line. `None` for a syntax error
/// in the middle, which keeps the reader's own message.
fn cut_off_message(message: &str, on_last_line: bool) -> Option<String> {
    if let Some(what) = message.strip_prefix("unterminated ") {
        return Some(format!(
            "the {what} that starts here never ends; the file may be incomplete"
        ));
    }
    (on_last_line && message.starts_with("expected "))
        .then(|| "the script stops here; the file may be incomplete".to_owned())
}

/// The loss code for one of the reader's construct names: `openscad/` and the name in
/// lower-case words.
fn loss_code(kind: &str) -> String {
    let mut code = String::from("openscad/");
    let mut dash = true;
    for c in kind.chars().take(48) {
        if c.is_ascii_alphanumeric() {
            code.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash {
            code.push('-');
            dash = true;
        }
    }
    while code.ends_with('-') {
        code.pop();
    }
    if code == "openscad/" {
        code.push_str("unsupported");
    }
    code
}

type Evaluated = (
    solidcraft_scad::Result<ir::Document>,
    Vec<(&'static str, String)>,
);

/// Runs the reader on its own thread with a large stack, so a deeply recursive script reaches
/// the reader's recursion limit instead of the end of the stack.
#[cfg(not(target_family = "wasm"))]
fn evaluate(text: String, root: PathBuf) -> Result<Evaluated, Error> {
    let work = move || run(&text, root);
    std::thread::Builder::new()
        .name("openscad".to_owned())
        .stack_size(EVALUATOR_STACK)
        .spawn(work)
        .map_err(|error| Error::Decode(format!("cannot start the OpenSCAD reader: {error}")))?
        .join()
        .map_err(|_| {
            Error::Decode("the OpenSCAD reader failed unexpectedly on this file".to_owned())
        })
}

#[cfg(target_family = "wasm")]
fn evaluate(text: String, root: PathBuf) -> Result<Evaluated, Error> {
    Ok(run(&text, root))
}

fn run(text: &str, root: PathBuf) -> Evaluated {
    let mut includes = Includes::new(root);
    includes.sources.insert(None, text.to_owned());
    let result = solidcraft_scad::read(text, limits(), &mut includes);
    let skipped = includes
        .skipped
        .iter()
        .map(|(name, code, detail)| {
            if *code != LIBRARY_MISSING {
                return (*code, detail.clone());
            }
            let mut locations = includes.sources.iter().flat_map(|(file, source)| {
                include_lines(source, name)
                    .into_iter()
                    .map(move |line| (file, line))
            });
            let first = locations.next();
            let detail = match (first, locations.next()) {
                (Some((file, line)), None) if line > 0 => match file {
                    Some(file) => format!("`{}`, line {line}: {detail}", file.display()),
                    None => format!("line {line}: {detail}"),
                },
                _ => detail.clone(),
            };
            (*code, detail)
        })
        .collect();
    (result, skipped)
}

/// Locate literal directives for diagnostics only; evaluation remains with the reader.
/// Stop after two matches: more than one possible caller is not a certain location.
/// Two zeroes mark syntax this diagnostic scanner cannot attribute confidently.
fn include_lines(source: &str, name: &str) -> Vec<usize> {
    let mut chars = source.chars().peekable();
    let mut line = 1usize;
    let mut matches = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            '\n' => line = line.saturating_add(1),
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        line = line.saturating_add(1);
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\n' {
                        line = line.saturating_add(1);
                    }
                    if c == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        break;
                    }
                }
            }
            '"' => {
                while let Some(c) = chars.next() {
                    if c == '\n' {
                        line = line.saturating_add(1);
                    }
                    if c == '"' {
                        break;
                    }
                    if c == '\\' && chars.next() == Some('\n') {
                        line = line.saturating_add(1);
                    }
                }
            }
            c if c.is_alphabetic() || c == '_' || c == '$' => {
                let start_line = line;
                let mut word = String::from(c);
                while chars
                    .peek()
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                {
                    if let Some(c) = chars.next() {
                        word.push(c);
                    }
                }
                if word != "include" && word != "use" {
                    continue;
                }
                // Comments between the keyword and path are deliberately not guessed.
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    if chars.next() == Some('\n') {
                        line = line.saturating_add(1);
                    }
                }
                if chars.peek() != Some(&'<') {
                    return vec![0, 0];
                }
                chars.next();
                let mut path = String::new();
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '\n' {
                        line = line.saturating_add(1);
                    }
                    if c == '>' {
                        closed = true;
                        break;
                    }
                    path.push(c);
                }
                if closed && path == name {
                    matches.push(start_line);
                    if matches.len() == 2 {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    matches
}

/// Reads included files, only from inside the script's folder.
struct Includes {
    root: Option<PathBuf>,
    reads: usize,
    total: u64,
    /// Includes that were not read, each with its code and a plain sentence.
    skipped: Vec<(String, &'static str, String)>,
    sources: BTreeMap<Option<PathBuf>, String>,
}

impl Includes {
    fn new(root: PathBuf) -> Self {
        let root = if root.as_os_str().is_empty() {
            Path::new(".")
        } else {
            root.as_path()
        };
        Self {
            root: std::fs::canonicalize(root).ok(),
            reads: 0,
            total: 0,
            skipped: Vec::new(),
            sources: BTreeMap::new(),
        }
    }

    fn skip(&mut self, name: &str, code: &'static str, detail: String) -> Result<String, String> {
        if !self.skipped.iter().any(|(_, _, seen)| *seen == detail) && self.skipped.len() < 64 {
            self.skipped.push((name.to_owned(), code, detail));
        }
        // An empty file: the script goes on, and what it takes from the file is reported.
        Ok(String::new())
    }

    fn load(&mut self, name: &str) -> Result<String, String> {
        if name.is_empty() || name.contains(['\0', '\\', ':']) {
            return self.skip(
                name,
                INCLUDE_REFUSED,
                format!("`{name}` is not a path inside the script's folder, so it was not read"),
            );
        }
        let relative = Path::new(name);
        if relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return self.skip(
                name,
                INCLUDE_REFUSED,
                format!("`{name}` leaves the script's folder (absolute paths and `..` are not followed), so it was not read"),
            );
        }
        let Some(root) = self.root.clone() else {
            return self.skip(
                name,
                LIBRARY_MISSING,
                format!("`{name}` was not read: the script's folder cannot be opened"),
            );
        };
        if self.reads >= MAX_INCLUDES {
            return Err(format!(
                "more than {MAX_INCLUDES} included files; Dutchman reads at most that many"
            ));
        }
        let missing = |this: &mut Self| {
            this.skip(
                name,
                LIBRARY_MISSING,
                format!("`{name}` is not in the script's folder. Copy it next to the script to convert what it adds; the modules it defines are left out"),
            )
        };
        let Ok(found) = std::fs::canonicalize(root.join(relative)) else {
            return missing(self);
        };
        if !found.starts_with(&root) {
            return self.skip(
                name,
                INCLUDE_REFUSED,
                format!("`{name}` is a link that leaves the script's folder, so it was not read"),
            );
        }
        let Ok(file) = std::fs::File::open(&found) else {
            return missing(self);
        };
        let Ok(meta) = file.metadata() else {
            return missing(self);
        };
        if !meta.is_file() {
            return missing(self);
        }
        let mut bytes = Vec::new();
        if file
            .take(MAX_INCLUDE_BYTES + 1)
            .read_to_end(&mut bytes)
            .is_err()
        {
            return missing(self);
        }
        if bytes.len() as u64 > MAX_INCLUDE_BYTES {
            return Err(format!(
                "`{name}` is over {} MiB, the most Dutchman reads from one included file",
                MAX_INCLUDE_BYTES / (1024 * 1024)
            ));
        }
        self.total = self.total.saturating_add(bytes.len() as u64);
        if self.total > MAX_INCLUDED_TOTAL {
            return Err("the included files add up to more than 8 MiB".to_owned());
        }
        self.reads += 1;
        if !looks_like_script(&bytes) {
            return self.skip(
                name,
                LIBRARY_MISSING,
                format!("`{name}` is not a text file, so it was not read"),
            );
        }
        let text = String::from_utf8_lossy(strip_bom(&bytes)).into_owned();
        self.sources.insert(
            found.strip_prefix(&root).ok().map(Path::to_path_buf),
            text.clone(),
        );
        Ok(text)
    }
}

impl Resolver for Includes {
    fn resolve(&mut self, path: &str) -> Result<String, String> {
        self.load(path)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn script(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn convert(path: &Path) -> (Result<Model, Error>, Report) {
        let mut report = Report::default();
        let bytes = std::fs::read(path).unwrap();
        let model = read(path, &bytes, &mut report);
        (model, report)
    }

    #[test]
    fn a_plain_script_carries_its_tree_and_parameters() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(dir.path(), "box.scad", "w = 12;\ncube([w, 4, 5]);\n");
        let (model, _) = convert(&path);
        let model = model.unwrap();
        let document = model.openscad.unwrap();
        assert_eq!(document.params.len(), 1);
        assert_eq!(document.tree.len(), 1);
        assert_eq!(model.name, "box");
    }

    #[test]
    fn includes_stay_inside_the_scripts_folder() {
        let dir = tempfile::tempdir().unwrap();
        script(
            dir.path(),
            "part.scad",
            "module peg() cylinder(h=4, r=1);\n",
        );
        let path = script(
            dir.path(),
            "main.scad",
            "include <part.scad>\nuse <MCAD/boxes.scad>\ninclude <../outside.scad>\ninclude </etc/passwd>\npeg();\n",
        );
        let (model, report) = convert(&path);
        let document = model.unwrap().openscad.unwrap();
        assert_eq!(document.tree.len(), 1, "the included module is available");
        let codes: Vec<_> = report
            .losses()
            .iter()
            .filter_map(|loss| loss.code.as_deref())
            .collect();
        assert!(codes.contains(&LIBRARY_MISSING), "{codes:?}");
        assert_eq!(
            codes
                .iter()
                .filter(|code| **code == INCLUDE_REFUSED)
                .count(),
            2,
            "{codes:?}"
        );
    }

    #[test]
    fn missing_include_and_use_name_the_directive_line() {
        for directive in ["include", "use"] {
            let dir = tempfile::tempdir().unwrap();
            let text = format!(
                "// include <gears.scad>\n/* use <gears.scad> */\nlabel = \"include <gears.scad>\";\n{directive} <gears.scad>\ncube(2);\n"
            );
            let path = script(dir.path(), "main.scad", &text);
            let (model, report) = convert(&path);
            assert_eq!(model.unwrap().openscad.unwrap().tree.len(), 1);
            let losses: Vec<_> = report
                .losses()
                .iter()
                .filter(|loss| loss.code.as_deref() == Some(LIBRARY_MISSING))
                .collect();
            assert_eq!(losses.len(), 1);
            assert!(
                losses[0].detail.starts_with("line 4: `gears.scad`"),
                "{:?}",
                losses[0].detail
            );
        }
    }

    #[test]
    fn commented_out_includes_do_not_report_missing_libraries() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(
            dir.path(),
            "main.scad",
            "// include <gears.scad>\n/* use <gears.scad> */\ncube(2);\n",
        );
        let (model, report) = convert(&path);
        assert_eq!(model.unwrap().openscad.unwrap().tree.len(), 1);
        assert!(!report
            .losses()
            .iter()
            .any(|loss| loss.code.as_deref() == Some(LIBRARY_MISSING)));
    }

    #[test]
    fn nested_missing_include_names_its_source_file() {
        let dir = tempfile::tempdir().unwrap();
        script(
            dir.path(),
            "part.scad",
            "// synthetic library\ninclude <gears.scad>\nmodule peg() cube(2);\n",
        );
        let path = script(dir.path(), "main.scad", "include <part.scad>\npeg();\n");
        let (model, report) = convert(&path);
        assert_eq!(model.unwrap().openscad.unwrap().tree.len(), 1);
        let loss = report
            .losses()
            .iter()
            .find(|loss| loss.code.as_deref() == Some(LIBRARY_MISSING))
            .unwrap();
        assert!(
            loss.detail.starts_with("`part.scad`, line 2: `gears.scad`"),
            "{}",
            loss.detail
        );
    }

    #[test]
    fn diagnostic_locations_ignore_comments_strings_and_uncertain_callers() {
        assert_eq!(
            include_lines("// include <a>\n/* use <a> */\ns = \"use <a>\";", "a"),
            Vec::<usize>::new()
        );
        assert_eq!(
            include_lines("s = \"escaped \\\" include <a>\";\nuse <a>", "a"),
            vec![2]
        );
        assert_eq!(include_lines("include <a>\nuse <a>", "a"), vec![1, 2]);
        let (result, skipped) = run("include <a>\nuse <a>\ncube(2);", PathBuf::new());
        assert!(result.is_ok());
        assert!(skipped.iter().all(|(_, detail)| !detail.contains("line ")));
    }

    #[test]
    fn a_link_out_of_the_folder_is_not_followed() {
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            script(outside.path(), "secret.scad", "cube(99);\n");
            let dir = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(
                outside.path().join("secret.scad"),
                dir.path().join("link.scad"),
            )
            .unwrap();
            let path = script(dir.path(), "main.scad", "include <link.scad>\nsphere(1);\n");
            let (model, report) = convert(&path);
            assert_eq!(model.unwrap().openscad.unwrap().tree.len(), 1);
            assert!(report
                .losses()
                .iter()
                .any(|loss| loss.code.as_deref() == Some(INCLUDE_REFUSED)));
        }
    }

    #[test]
    fn hostile_scripts_come_back_as_errors() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            (
                "recursion.scad",
                "module forever() { forever(); }\nforever();\n".to_owned(),
            ),
            (
                "loop.scad",
                "for (i = [0:1000000000]) cube(1);\n".to_owned(),
            ),
            (
                "nested.scad",
                format!(
                    "{}cube(1);{}",
                    "translate([1,0,0]) {".repeat(5000),
                    "}".repeat(5000)
                ),
            ),
            ("unclosed.scad", "cube([1,2,3\n".to_owned()),
        ] {
            let path = script(dir.path(), name, &text);
            let (model, _) = convert(&path);
            assert!(
                matches!(model, Err(Error::Decode(_))),
                "{name}: {:?}",
                model.map(|_| ())
            );
        }
    }

    // These scripts are synthetic and deliberately stop in unfinished statements.
    #[test]
    fn truncated_scripts_name_the_line_and_suggest_a_complete_file() {
        for (name, text, line) in [
            ("brace", "module peg() {\n  cube(2);\n", 1),
            ("string", "cube(2);\nlabel = \"unfinished", 2),
            ("call", "module peg(h) { cube(h); }\npeg(\n  h =", 3),
        ] {
            let mut report = Report::default();
            let result = read(Path::new("truncated.scad"), text.as_bytes(), &mut report);
            let Err(Error::Decode(message)) = result else {
                panic!("{name}: expected a readable decoding error");
            };
            assert!(
                message.contains(&format!("line {line},")),
                "{name}: {message}"
            );
            assert!(
                message.contains("file may be incomplete"),
                "{name}: {message}"
            );
            assert!(
                message.contains("save the complete script"),
                "{name}: {message}"
            );
            assert!(
                !message.to_ascii_lowercase().contains("invalid"),
                "{name}: {message}"
            );
            assert!(!message.contains("Eof"), "{name}: {message}");
        }
    }

    #[test]
    fn a_syntax_error_in_the_middle_is_not_called_incomplete() {
        let mut report = Report::default();
        let text = "cube(2);\nsphere(3 4);\ncube(5);\ncube(6);\n";
        let Err(Error::Decode(message)) =
            read(Path::new("middle.scad"), text.as_bytes(), &mut report)
        else {
            panic!("expected a readable decoding error");
        };
        assert!(message.contains("line 2,"), "{message}");
        assert!(!message.contains("may be incomplete"), "{message}");
        assert!(message.contains("Fix that line"), "{message}");
    }

    #[test]
    fn a_huge_file_and_a_binary_file_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let big = vec![b' '; MAX_SOURCE_BYTES + 1];
        let path = dir.path().join("big.scad");
        let mut report = Report::default();
        assert!(matches!(
            read(&path, &big, &mut report),
            Err(Error::TooLarge { .. })
        ));
        assert!(matches!(
            read(&path, b"\x00\x01\x02cube(1);", &mut report),
            Err(Error::Decode(_))
        ));
    }

    #[test]
    fn a_script_with_no_solid_is_an_empty_export() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(dir.path(), "none.scad", "a = 1;\n");
        let (model, _) = convert(&path);
        assert!(matches!(model, Err(Error::EmptyExport(_))));
    }

    #[test]
    fn loss_codes_are_stable_words() {
        assert_eq!(loss_code("hull"), "openscad/hull");
        assert_eq!(loss_code("Minkowski sum"), "openscad/minkowski-sum");
        assert_eq!(loss_code("!"), "openscad/unsupported");
    }
}
