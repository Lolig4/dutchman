//! Resolve a design received from SolidCraft without trusting paths embedded in it.
use crate::{link, mark, sync};
use std::path::{Path, PathBuf};

/// Find a neighboring record first, then match the provenance mark in known output folders.
/// Ambiguous matches are refused rather than updating an arbitrary design.
pub fn lookup(design: &Path, folders: &[PathBuf]) -> Option<sync::Entry> {
    if !design
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case("sc"))
    {
        return None;
    }
    let absolute = std::path::absolute(design).ok()?;
    let design = absolute.as_path();
    let beside = link::path_for(design);
    if beside.is_file() {
        let entry = sync::read_entry(&beside).ok()?;
        return (entry.output == design).then_some(entry);
    }
    let mark = mark::read(design)?;
    let mut candidates = std::collections::BTreeSet::new();
    for folder in folders {
        candidates.extend(sync::find_records(folder));
    }
    let mut matches = candidates.into_iter().take(10000).filter(|path| {
        use std::io::Read;
        let Ok(file) = std::fs::File::open(path) else {
            return false;
        };
        let mut bytes = Vec::new();
        if file.take((1 << 20) + 1).read_to_end(&mut bytes).is_err() || bytes.len() > 1 << 20 {
            return false;
        }
        let Ok(record) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return false;
        };
        if record.get("schema").and_then(serde_json::Value::as_str) != Some(link::SCHEMA) {
            return false;
        }
        let Some(source) = record
            .pointer("/source/path")
            .and_then(serde_json::Value::as_str)
        else {
            return false;
        };
        let Some(folder) = path.parent() else {
            return false;
        };
        let source = folder.join(source);
        record
            .pointer("/source/sha256")
            .and_then(serde_json::Value::as_str)
            == Some(mark.source_sha256.as_str())
            && mark::path_digest(&source) == mark.source_path_sha256
    });
    let found = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    sync::read_entry(&found).ok()
}

/// Remember a record's location without storing the source path inside a shared design.
/// Separate files allow simultaneous conversions to publish locations independently.
pub(crate) fn remember(path: &Path) {
    let Some(config) = crate::sync_state::config_dir() else {
        return;
    };
    let Ok(path) = std::path::absolute(path) else {
        return;
    };
    let directory = config.join("link-locations");
    let Ok(bytes) = serde_json::to_vec(&path) else {
        return;
    };
    if std::fs::create_dir_all(&directory).is_ok() {
        let _ = crate::watch::atomic_write(
            &directory.join(format!("{}.json", mark::path_digest(&path))),
            &bytes,
        );
    }
}

/// How many remembered outputs are read, newest first.
const REMEMBERED_LIMIT: usize = 10_000;

/// Output folders remembered when Dutchman wrote a link record.
pub fn remembered_folders() -> Vec<PathBuf> {
    match crate::sync_state::config_dir() {
        Some(config) => remembered_in(&config.join("link-locations"), REMEMBERED_LIMIT),
        None => Vec::new(),
    }
}

fn remembered_in(directory: &Path, limit: usize) -> Vec<PathBuf> {
    use std::io::Read;
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    // One entry per output ever written, so the newest are read first: a long history must
    // never hide the folders converted most recently.
    let mut entries: Vec<_> = entries
        .flatten()
        .map(|entry| {
            let modified = entry.metadata().and_then(|meta| meta.modified()).ok();
            (modified, entry.path())
        })
        .collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let mut folders = std::collections::BTreeSet::new();
    for (_, entry) in entries.into_iter().take(limit) {
        let Ok(file) = std::fs::File::open(&entry) else {
            continue;
        };
        let mut bytes = Vec::new();
        if file.take(16384).read_to_end(&mut bytes).is_err() {
            continue;
        }
        match serde_json::from_slice::<PathBuf>(&bytes) {
            Ok(path) if path.is_file() => {
                if let Some(folder) = path.parent() {
                    folders.insert(folder.to_path_buf());
                }
            }
            // The output was deleted from a folder that is still there (or the entry is unreadable):
            // forget it, so entries for deleted outputs do not pile up. An output whose folder is
            // missing, such as one on an unplugged drive, is kept for when it comes back.
            Ok(path) if !path.parent().is_some_and(Path::is_dir) => {}
            _ => {
                let _ = std::fs::remove_file(&entry);
            }
        }
    }
    folders.into_iter().collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::remembered_in;
    use std::path::Path;

    fn entry(directory: &Path, name: &str, output: &Path) {
        std::fs::write(directory.join(name), serde_json::to_vec(output).unwrap()).unwrap();
    }

    #[test]
    fn deleted_outputs_are_forgotten_and_unplugged_ones_kept() {
        let root = tempfile::tempdir().unwrap();
        let entries = root.path().join("link-locations");
        std::fs::create_dir(&entries).unwrap();
        let kept = root.path().join("kept");
        std::fs::create_dir(&kept).unwrap();
        std::fs::write(kept.join("part.sc"), b"sc").unwrap();
        entry(&entries, "kept.json", &kept.join("part.sc"));
        entry(&entries, "deleted.json", &kept.join("gone.sc"));
        entry(
            &entries,
            "unplugged.json",
            &root.path().join("drive/part.sc"),
        );
        std::fs::write(entries.join("broken.json"), b"not json").unwrap();
        assert_eq!(remembered_in(&entries, 100), vec![kept]);
        let mut left: Vec<_> = std::fs::read_dir(&entries)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["kept.json", "unplugged.json"]);
    }

    #[test]
    fn the_newest_outputs_are_read_first() {
        let root = tempfile::tempdir().unwrap();
        let entries = root.path().join("link-locations");
        std::fs::create_dir(&entries).unwrap();
        let old = root.path().join("old");
        let new = root.path().join("new");
        for (folder, name) in [(&old, "old.json"), (&new, "new.json")] {
            std::fs::create_dir(folder).unwrap();
            std::fs::write(folder.join("part.sc"), b"sc").unwrap();
            entry(&entries, name, &folder.join("part.sc"));
        }
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(entries.join("old.json"))
            .unwrap()
            .set_modified(then)
            .unwrap();
        assert_eq!(remembered_in(&entries, 1), vec![new]);
    }
}
