//! The other files a design was built from, recorded in its link record.
//!
//! A tscircuit `.tsx` board is built from more than the file you chose: the electronics module
//! lists them in its manifest's `source_inputs` (project-relative paths with SHA-256). The link
//! record keeps that list under `source.inputs`, so that change detection (`dutchman sync`, the
//! Sync helper, the app's "changed since last convert" list) notices an edit to any of them.
//! A design whose record has no `source.inputs` is checked by its chosen file alone, as before.
//!
//! ```json
//! "inputs": {"root_up": 1, "files": [{"path": "lib/led.tsx", "sha256": "…"}], "incomplete": false}
//! ```
//!
//! `root_up` is how many folders above the chosen file's own folder the project root lies (the
//! module's root is the nearest folder holding a `package.json`), so a record stays valid when
//! the source and output folders are moved together.

use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde_json::{json, Value};

use crate::watch;

/// The most input files recorded or checked for one design.
pub const MAX_INPUTS: usize = dutchman_core::module::MAX_SOURCE_INPUTS;

/// The most bytes of input files read to record or check one design. Files past it are not
/// recorded (the record says `incomplete`), and a hand-edited record naming more is not read
/// beyond it.
pub const MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;

/// How an input file differs from the record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The input as the record names it (project-relative, `/` separators).
    pub path: String,
    /// The file is not there (or is not a file), rather than having other bytes.
    pub missing: bool,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.missing {
            write!(f, "input file {} is missing", self.path)
        } else {
            write!(f, "input file {} changed", self.path)
        }
    }
}

/// The folder the module takes paths from: the nearest folder above `entry` with a
/// `package.json`, else the entry's own folder. Returned as how many folders above the entry's
/// folder it is.
fn root_up(entry: &Path) -> Option<usize> {
    let entry = std::fs::canonicalize(entry).ok()?;
    let dir = entry.parent()?;
    Some(
        dir.ancestors()
            .position(|folder| folder.join("package.json").is_file())
            .unwrap_or(0),
    )
}

/// `source`'s project root, `up` folders above its folder. The source is resolved first, as
/// [`root_up`] counted it: a record names its source relative to the record's folder, so the
/// path often runs through `..` (`out/../board.tsx`), and counting folders up through that
/// would land in the wrong one.
fn root(source: &Path, up: usize) -> Option<PathBuf> {
    let source = std::fs::canonicalize(source)
        .or_else(|_| std::path::absolute(source).map(|path| lexical(&path)))
        .ok()?;
    let dir = source.parent()?.to_path_buf();
    dir.ancestors().nth(up).map(Path::to_path_buf)
}

/// `path` with `.` and `..` applied without touching the disk.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// `path` under `root`, `..` applied; `None` for anything that is not a plain relative path.
fn resolve(root: &Path, path: &str) -> Option<PathBuf> {
    let mut out = root.to_path_buf();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// The `source.inputs` value for a conversion of `input` whose report lists inputs, or `None`
/// when it lists none. Inputs past [`MAX_INPUTS`] or [`MAX_INPUT_BYTES`] are left out and the
/// value says it is `incomplete`.
pub(crate) fn recorded(input: &Path, report: &Value) -> Option<Value> {
    let listed = report.pointer("/board_source_inputs/files")?.as_array()?;
    if listed.is_empty() {
        return None;
    }
    let up = root_up(input)?;
    let base = root(input, up)?;
    let mut incomplete = report
        .pointer("/board_source_inputs/incomplete")
        .and_then(Value::as_bool)
        == Some(true)
        || listed.len() > MAX_INPUTS;
    let mut bytes = 0_u64;
    let mut files = Vec::new();
    for item in listed.iter().take(MAX_INPUTS) {
        let (Some(path), Some(digest)) = (
            item.get("path").and_then(Value::as_str),
            item.get("sha256").and_then(Value::as_str),
        ) else {
            incomplete = true;
            continue;
        };
        let size = resolve(&base, path)
            .and_then(|file| std::fs::metadata(file).ok())
            .map_or(0, |meta| meta.len());
        bytes = bytes.saturating_add(size);
        if bytes > MAX_INPUT_BYTES {
            incomplete = true;
            break;
        }
        files.push(json!({"path": path, "sha256": digest}));
    }
    (!files.is_empty()).then(|| json!({"root_up": up, "files": files, "incomplete": incomplete}))
}

/// The recorded input files of `record`, with the folder their paths start from.
fn listed<'a>(record: &'a Value, source: &Path) -> Option<(PathBuf, &'a [Value])> {
    let inputs = record.pointer("/source/inputs")?;
    let files = inputs.get("files")?.as_array()?;
    let up = usize::try_from(inputs.get("root_up").and_then(Value::as_u64).unwrap_or(0)).ok()?;
    Some((root(source, up)?, files.get(..files.len().min(MAX_INPUTS))?))
}

/// The first recorded input file of `record` that differs from the record, for the design whose
/// chosen file is `source`; `None` when none does or the record names none. A file that is gone
/// is a change. At most [`MAX_INPUTS`] files and [`MAX_INPUT_BYTES`] bytes are looked at.
pub fn changed(record: &Value, source: &Path) -> Option<Change> {
    let (base, files) = listed(record, source)?;
    let mut bytes = 0_u64;
    for item in files {
        let path = item.get("path").and_then(Value::as_str)?;
        let missing = || Change {
            path: path.to_owned(),
            missing: true,
        };
        let Some(file) = resolve(&base, path) else {
            return Some(missing());
        };
        let Ok(meta) = std::fs::metadata(&file) else {
            return Some(missing());
        };
        if !meta.is_file() {
            return Some(missing());
        }
        bytes = bytes.saturating_add(meta.len());
        if bytes > MAX_INPUT_BYTES {
            return None;
        }
        let recorded = item.get("sha256").and_then(Value::as_str);
        match watch::hash(&file) {
            Ok(digest) if recorded.is_some_and(|r| r.eq_ignore_ascii_case(&digest)) => {}
            Ok(_) => {
                return Some(Change {
                    path: path.to_owned(),
                    missing: false,
                })
            }
            Err(_) => return Some(missing()),
        }
    }
    None
}

/// One input as a watch sees it: its path, and its size and modified time when it is there.
pub(crate) type Stamp = (String, Option<(u64, SystemTime)>);

/// What a watch can see of the recorded inputs without reading them: each one's size and
/// modified time (`None` when it is gone), and the newest time among them.
pub(crate) fn stamps(record: &Value, source: &Path) -> (Vec<Stamp>, Option<SystemTime>) {
    let Some((base, files)) = listed(record, source) else {
        return (Vec::new(), None);
    };
    let mut newest: Option<SystemTime> = None;
    let stamps = files
        .iter()
        .filter_map(|item| item.get("path").and_then(Value::as_str))
        .map(|path| {
            let stamp = resolve(&base, path)
                .and_then(|file| std::fs::metadata(file).ok())
                .filter(std::fs::Metadata::is_file)
                .and_then(|meta| Some((meta.len(), meta.modified().ok()?)));
            if let Some((_, time)) = stamp {
                newest = Some(newest.map_or(time, |old| old.max(time)));
            }
            (path.to_owned(), stamp)
        })
        .collect();
    (stamps, newest)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn digest(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    #[test]
    fn the_root_is_the_nearest_package_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/boards")).unwrap();
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        let entry = dir.path().join("src/boards/a.tsx");
        std::fs::write(&entry, "x").unwrap();
        assert_eq!(root_up(&entry), Some(2));
        assert_eq!(
            root(&entry, 2).unwrap(),
            std::fs::canonicalize(dir.path()).unwrap()
        );
        std::fs::remove_file(dir.path().join("package.json")).unwrap();
        // No package.json anywhere above (the temp folder's parents have none): own folder.
        assert_eq!(root_up(&entry), Some(0));
    }

    #[test]
    fn a_source_named_through_dot_dot_finds_its_inputs() {
        // A record in `out/` names its source `../board.tsx`; the root is still the project.
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join("boards/out")).unwrap();
        std::fs::write(project.join("package.json"), "{}").unwrap();
        std::fs::write(project.join("boards/board.tsx"), "board").unwrap();
        std::fs::write(project.join("boards/parts.tsx"), "parts").unwrap();
        let source = project.join("boards/out/../board.tsx");
        let report = json!({"board_source_inputs": {"files": [
            {"path": "boards/board.tsx", "sha256": digest(b"board")},
            {"path": "boards/parts.tsx", "sha256": digest(b"parts")},
            {"path": "package.json", "sha256": digest(b"{}")},
        ], "incomplete": false}});
        let record = json!({"source": {"inputs": recorded(&source, &report).unwrap()}});
        assert_eq!(changed(&record, &source), None);
        let (stamps, _) = stamps(&record, &source);
        assert!(stamps.iter().all(|(_, stamp)| stamp.is_some()));
        std::fs::write(project.join("boards/parts.tsx"), "parts, moved").unwrap();
        assert_eq!(
            changed(&record, &source),
            Some(Change {
                path: "boards/parts.tsx".to_owned(),
                missing: false
            })
        );
        assert_eq!(
            lexical(Path::new("/a/b/out/../c.tsx")),
            Path::new("/a/b/c.tsx")
        );
    }

    #[test]
    fn paths_stay_inside_the_folders_above_the_root() {
        let base = Path::new("/p/proj");
        assert_eq!(
            resolve(base, "a/b.ts").unwrap(),
            Path::new("/p/proj/a/b.ts")
        );
        assert_eq!(resolve(base, "../x.ts").unwrap(), Path::new("/p/x.ts"));
        assert_eq!(
            resolve(base, "a/../b.ts").unwrap(),
            Path::new("/p/proj/b.ts")
        );
        assert_eq!(resolve(base, "/etc/passwd"), None);
    }

    #[test]
    fn a_report_without_inputs_records_none() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("a.tsx");
        std::fs::write(&entry, "x").unwrap();
        assert_eq!(recorded(&entry, &json!({"ok": true})), None);
        assert_eq!(
            recorded(
                &entry,
                &json!({"board_source_inputs": {"files": [], "incomplete": false}})
            ),
            None
        );
        assert_eq!(changed(&json!({"source": {"sha256": "a"}}), &entry), None);
    }

    #[test]
    fn the_byte_cap_leaves_files_out_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("a.tsx");
        let big = dir.path().join("big.bin");
        std::fs::write(&entry, "x").unwrap();
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_INPUT_BYTES + 1)
            .unwrap();
        let report = json!({"board_source_inputs": {"files": [
            {"path": "a.tsx", "sha256": digest(b"x")},
            {"path": "big.bin", "sha256": digest(b"")},
        ], "incomplete": false}});
        let inputs = recorded(&entry, &report).unwrap();
        assert_eq!(inputs["files"].as_array().unwrap().len(), 1);
        assert_eq!(inputs["incomplete"], true);
    }

    #[test]
    fn the_count_cap_is_honored_when_recording_and_checking() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("a.tsx");
        std::fs::write(&entry, "x").unwrap();
        let files: Vec<_> = (0..MAX_INPUTS + 3)
            .map(|i| json!({"path": format!("f{i}.ts"), "sha256": digest(b"")}))
            .collect();
        let inputs = recorded(
            &entry,
            &json!({"board_source_inputs": {"files": files.clone(), "incomplete": false}}),
        )
        .unwrap();
        assert_eq!(inputs["files"].as_array().unwrap().len(), MAX_INPUTS);
        assert_eq!(inputs["incomplete"], true);
        // A record naming more than the cap is read only as far as the cap: the first file past
        // it is missing on disk but is not looked at.
        for i in 0..MAX_INPUTS {
            std::fs::write(dir.path().join(format!("f{i}.ts")), "").unwrap();
        }
        let record = json!({"source": {"inputs": {"root_up": 0, "files": files}}});
        assert_eq!(changed(&record, &entry), None);
    }
}
