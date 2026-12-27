//! Metadata used only by the batch journal, never added to a per-file report.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Job;

type Stamp = (u64, u64, u32);

#[derive(Deserialize, Serialize)]
struct Sources {
    project: Option<PathBuf>,
    also: Vec<PathBuf>,
    roots: BTreeSet<PathBuf>,
    files: BTreeMap<PathBuf, Stamp>,
    missing: BTreeSet<String>,
    /// No reusable result when the report cannot tell us all the dependencies.
    unknown: bool,
}

// ZIP members are covered by the original archive's identity. Its private extraction
// folder and freshly extracted modification times must not invalidate a journal entry.
fn extracted(job: &Job, path: &Path) -> bool {
    job.project_files
        .as_ref()
        .is_some_and(|files| path.starts_with(files.path()))
}

fn project(job: &Job) -> Option<PathBuf> {
    job.search.project.clone().filter(|p| !extracted(job, p))
}

fn absolute(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .ok()
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let changed = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some((meta.len(), changed.as_secs(), changed.subsec_nanos()))
}

pub(super) fn snapshot(job: &Job, report: &Value) -> Option<Value> {
    let mut saved = Sources {
        project: project(job),
        also: job.search.also.clone(),
        roots: BTreeSet::new(),
        files: BTreeMap::new(),
        missing: BTreeSet::new(),
        unknown: false,
    };
    let assembly =
        report.get("completeness").is_some() || crate::json::has_missing_linked_parts(report);
    if assembly {
        saved
            .roots
            .extend(job.input.parent().map(Path::to_path_buf));
        saved.roots.extend(job.search.project.iter().cloned());
        saved.roots.extend(job.search.also.iter().cloned());
        // The shared finder records resolved part paths, project files, and search roots
        // in names. Read metadata for those paths only; never discover sources by walking.
        let names = report.get("names").and_then(Value::as_array);
        // Report::saw caps names at 100,000. At that cap we cannot prove none were lost.
        saved.unknown = names.is_none_or(|names| names.len() >= 100_000);
        for name in names.into_iter().flatten().filter_map(Value::as_str) {
            let path = Path::new(name);
            if !path.is_absolute() || extracted(job, path) {
                continue;
            }
            match std::fs::metadata(path) {
                Ok(meta) if meta.is_dir() => {
                    saved.roots.insert(absolute(path)?);
                }
                Ok(meta) if meta.is_file() && is_source(path) => {
                    let path = absolute(path)?;
                    if path != absolute(&job.input)? {
                        saved.roots.extend(path.parent().map(Path::to_path_buf));
                        match stamp(&path) {
                            Some(stamp) => {
                                saved.files.insert(path, stamp);
                            }
                            None => saved.unknown = true,
                        }
                    }
                }
                Err(error) if error.kind() != std::io::ErrorKind::NotFound || is_source(path) => {
                    // A resolved file may have disappeared before this record was written.
                    saved.unknown = true;
                }
                Err(_) => {
                    // Keep named search folders even if they disappeared after conversion.
                    saved.roots.insert(absolute(path)?);
                }
                _ => {}
            }
        }
        if let Some(groups) = report
            .pointer("/completeness/left_out")
            .and_then(Value::as_array)
        {
            for group in groups {
                match group
                    .get("file")
                    .and_then(Value::as_str)
                    .and_then(file_name)
                {
                    Some(name) => {
                        // A file found but left out while reading or mapping is already
                        // covered by its stamp; it was not a failed filename lookup.
                        let used = saved.files.keys().any(|path| {
                            path.file_name()
                                .and_then(|name| file_name(&name.to_string_lossy()))
                                .is_some_and(|used| used == name)
                        });
                        if !used {
                            saved.missing.insert(name);
                        }
                    }
                    None => saved.unknown = true,
                }
            }
        }
        // Inserted designs and parts without filenames cannot be found by a filename search.
        if report
            .pointer("/missing_linked_components/count")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            > 0
            || (crate::json::has_missing_linked_parts(report)
                && report.pointer("/completeness/left_out").is_none())
        {
            saved.unknown = true;
        }
    }
    saved.roots.retain(|path| !extracted(job, path));
    saved.roots = saved
        .roots
        .iter()
        .map(|path| absolute(path))
        .collect::<Option<_>>()?;
    serde_json::to_value(saved).ok()
}

/// One lazy index for the whole resume pass. Both roots and directory listings are cached:
/// overlapping search roots still read each directory at most once in this run.
#[derive(Default)]
pub(super) struct Resume {
    roots: BTreeMap<PathBuf, Option<BTreeSet<String>>>,
    folders: BTreeMap<PathBuf, Option<Arc<Folder>>>,
    entries: usize,
    #[cfg(test)]
    walks: usize,
}

struct Folder {
    entries: Vec<(PathBuf, bool)>,
    project: bool,
}

impl Resume {
    pub(super) fn unchanged(&mut self, job: &Job, value: &Value) -> bool {
        let Ok(saved) = serde_json::from_value::<Sources>(value.clone()) else {
            return false;
        };
        if saved.unknown
            || saved.project != project(job)
            || saved.also != job.search.also
            || saved
                .files
                .iter()
                .any(|(path, saved)| stamp(path) != Some(*saved))
        {
            return false;
        }
        if saved.missing.is_empty() {
            return true;
        }
        for root in &saved.roots {
            if !self.roots.contains_key(root) {
                let names = self.scan(root);
                self.roots.insert(root.clone(), names);
            }
            let Some(Some(names)) = self.roots.get(root) else {
                return false;
            };
            if !names.is_disjoint(&saved.missing) {
                return false;
            }
        }
        true
    }

    fn folder(&mut self, path: &Path) -> Option<Arc<Folder>> {
        if let Some(saved) = self.folders.get(path) {
            return saved.clone();
        }
        #[cfg(test)]
        {
            self.walks += 1;
        }
        let folder = self.read_folder(path).map(Arc::new);
        self.folders.insert(path.to_path_buf(), folder.clone());
        folder
    }

    fn read_folder(&mut self, path: &Path) -> Option<Folder> {
        let mut folder = Folder {
            entries: Vec::new(),
            project: false,
        };
        let entries = match std::fs::read_dir(path) {
            Ok(entries) => entries,
            // A search folder that is not here yet contains no missing parts.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(folder),
            Err(_) => return None,
        };
        for entry in entries {
            self.entries = self.entries.checked_add(1)?;
            if self.entries > dutchman_core::MAX_SEARCHED {
                return None;
            }
            let entry = entry.ok()?;
            let kind = entry.file_type().ok()?;
            let name = entry.file_name().to_string_lossy().to_lowercase();
            folder.project |= kind.is_file() && name.ends_with(".ipj");
            // Do not follow links, just as the part finder's recursive index does not.
            if kind.is_file() || kind.is_dir() {
                folder.entries.push((entry.path(), kind.is_dir()));
            }
        }
        Some(folder)
    }

    fn scan(&mut self, root: &Path) -> Option<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        let mut pending = vec![(root.to_path_buf(), 0usize, false)];
        let mut left = dutchman_core::MAX_SEARCHED;
        while let Some((path, depth, backups)) = pending.pop() {
            let folder = self.folder(&path)?;
            // A folder with its own project is outside this search, as in Finder's index.
            if depth > 0 && folder.project {
                continue;
            }
            left = left.checked_sub(folder.entries.len())?;
            for (path, directory) in &folder.entries {
                let name = path.file_name()?.to_string_lossy().to_lowercase();
                if *directory {
                    if name.starts_with('.') {
                        continue;
                    }
                    if depth >= 32 {
                        return None;
                    }
                    pending.push((
                        path.clone(),
                        depth.checked_add(1)?,
                        backups || name == "oldversions",
                    ));
                } else if let Some(name) = file_name(&name) {
                    // Only Inventor searches OldVersions and strips numbered backup revisions.
                    if !backups || inventor(&name) {
                        names.insert(name);
                    }
                }
            }
        }
        Some(names)
    }
}

fn inventor(name: &str) -> bool {
    name.ends_with(".ipt") || name.ends_with(".iam")
}

// Use either stored separator and Unicode lowercase, as Finder::split and Index do.
fn file_name(stored: &str) -> Option<String> {
    let name = stored
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty() && *part != ".")?
        .to_lowercase();
    let (stem, ext) = name.rsplit_once('.')?;
    if !matches!(
        ext,
        "ipt" | "iam" | "sldprt" | "sldasm" | "fcstd" | "par" | "psm" | "asm"
    ) {
        return None;
    }
    if inventor(&name) {
        if let Some((base, revision)) = stem.rsplit_once('.') {
            if revision.len() == 4 && revision.bytes().all(|b| b.is_ascii_digit()) {
                return Some(format!("{base}.{ext}"));
            }
        }
    }
    Some(name)
}

fn is_source(path: &Path) -> bool {
    dutchman_core::Format::from_path(path).is_some()
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ipj"))
        || path
            .file_name()
            .is_some_and(|name| name == dutchman_core::EXPORT_MANIFEST)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use serde_json::json;

    fn job(root: &Path, name: &str) -> Job {
        let mut job = Job {
            checked_output: None,
            project_files: None,
            fallback: None,
            input: root.join(name),
            output: root.join(name).with_extension("sc"),
            replace: false,
            requested: None,
            planned_output: None,
            search: crate::PartSearch::default(),
        };
        job.search.project = Some(root.to_path_buf());
        job
    }

    fn report(root: &Path, used: &[&str], missing: &[&str]) -> Value {
        let names: Vec<_> = std::iter::once(root.to_path_buf())
            .chain(used.iter().map(|name| root.join(name)))
            .collect();
        let missing: Vec<_> = missing
            .iter()
            .map(|name| json!({"file": name, "stage": "input", "count": 1}))
            .collect();
        json!({"names": names, "completeness": {"left_out": missing}})
    }

    #[test]
    fn batch_incomplete_sources_track_parts_but_ignore_generated_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("part.ipt"), b"synthetic metadata placeholder").unwrap();
        std::fs::write(root.join("other.ipt"), b"other synthetic source").unwrap();
        let jobs = [
            job(root, "first.iam"),
            job(root, "second.iam"),
            job(root, "third.iam"),
        ];
        let reports = [
            report(root, &["part.ipt"], &["Missing.ipt"]),
            report(root, &["part.ipt"], &[]),
            report(root, &["other.ipt"], &[]),
        ];
        let saved: Vec<_> = jobs
            .iter()
            .zip(&reports)
            .map(|(job, report)| snapshot(job, report).unwrap())
            .collect();
        let unchanged = || {
            let mut resume = Resume::default();
            jobs.iter()
                .zip(&saved)
                .map(|(job, saved)| resume.unchanged(job, saved))
                .collect::<Vec<_>>()
        };
        assert_eq!(unchanged(), [true, true, true]);
        // Neither generated outputs nor unrelated CAD files affect an assembly's record.
        for name in [
            "part.sc",
            "part.report.json",
            "journal.jsonl",
            "dutchman.log",
            "unrelated.ipt",
        ] {
            std::fs::write(root.join(name), b"output placeholder").unwrap();
        }
        for n in 0..200 {
            std::fs::write(root.join(format!("unrelated-{n}.ipt")), b"").unwrap();
        }
        assert_eq!(unchanged(), [true, true, true]);
        for ((job, report), before) in jobs.iter().zip(&reports).zip(&saved) {
            assert_eq!(
                &snapshot(job, report).unwrap(),
                before,
                "record size must not depend on other files"
            );
            assert_eq!(before["files"].as_object().unwrap().len(), 1);
        }
        std::fs::write(root.join("unrelated.ipt"), b"changed unrelated file").unwrap();
        assert_eq!(unchanged(), [true, true, true]);
        // Case and Windows separators match the part finder, including on Linux.
        std::fs::write(
            root.join("mISSING.IPT"),
            b"new synthetic source placeholder",
        )
        .unwrap();
        assert_eq!(unchanged(), [false, true, true]);
        std::fs::remove_file(root.join("mISSING.IPT")).unwrap();
        assert_eq!(unchanged(), [true, true, true]);
        std::fs::write(
            root.join("part.ipt"),
            b"changed synthetic source with a different size",
        )
        .unwrap();
        assert_eq!(unchanged(), [false, false, true]);
        std::fs::remove_file(root.join("other.ipt")).unwrap();
        assert_eq!(unchanged(), [false, false, false]);
        assert_eq!(
            file_name("C:\\Parts\\MiSsInG.IPT"),
            Some("missing.ipt".into())
        );

        // Complete results never build a name index. Search option changes still count.
        let mut resume = Resume::default();
        assert!(resume.unchanged(&jobs[1], &snapshot(&jobs[1], &reports[1]).unwrap()));
        assert_eq!(resume.walks, 0);
        let unreadable = report(root, &["part.ipt"], &["part.ipt"]);
        let tracked = snapshot(&jobs[1], &unreadable).unwrap();
        assert_eq!(tracked["missing"], json!([]));
        assert!(resume.unchanged(&jobs[1], &tracked));
        assert_eq!(resume.walks, 0);
        let mut changed = jobs[1].clone();
        changed.search.also.push(root.join("more-parts"));
        assert!(!resume.unchanged(&changed, &saved[1]));
        changed = jobs[1].clone();
        changed.search.project = Some(root.join("new-project"));
        assert!(!resume.unchanged(&changed, &saved[1]));
    }

    #[test]
    fn batch_incomplete_sources_notice_a_missing_search_folder_appearing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let folder = root.join("parts");
        let mut job = job(root, "assembly.iam");
        job.search.also.push(folder.clone());
        let report = report(root, &[], &["part.ipt"]);
        let saved = snapshot(&job, &report).unwrap();
        let mut resume = Resume::default();
        for n in 0..10 {
            let mut assembly = job.clone();
            assembly.input = root.join(format!("assembly-{n}.iam"));
            assert!(resume.unchanged(&assembly, &saved));
        }
        assert_eq!(resume.walks, 2, "all assemblies share each root's walk");
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(folder.join("nested")).unwrap();
        std::fs::write(
            folder.join("nested/PART.IPT"),
            b"synthetic source placeholder",
        )
        .unwrap();
        assert!(!Resume::default().unchanged(&job, &saved));
        // Overlapping roots share directory listings too, not just identical roots.
        let report = self::report(root, &[], &["absent.ipt"]);
        let saved = snapshot(&job, &report).unwrap();
        let mut resume = Resume::default();
        for n in 0..10 {
            let mut assembly = job.clone();
            assembly.input = root.join(format!("assembly-{n}.iam"));
            assert!(resume.unchanged(&assembly, &saved));
        }
        assert_eq!(resume.walks, 3);
        let mut named = report.clone();
        let named_folder = root.join("project-named-folder");
        named["names"]
            .as_array_mut()
            .unwrap()
            .push(json!(named_folder));
        let saved = snapshot(&job, &named).unwrap();
        assert!(Resume::default().unchanged(&job, &saved));
        std::fs::create_dir(&named_folder).unwrap();
        std::fs::write(named_folder.join("absent.ipt"), b"").unwrap();
        assert!(!Resume::default().unchanged(&job, &saved));
        std::fs::remove_file(named_folder.join("absent.ipt")).unwrap();
        // Not a readable search folder: the old result must not be reused.
        job.search.also.push(root.join("not-a-folder"));
        std::fs::write(root.join("not-a-folder"), b"placeholder").unwrap();
        let saved = snapshot(&job, &report).unwrap();
        assert!(!Resume::default().unchanged(&job, &saved));
        job.search.also.pop();
        let mut unknown = report.clone();
        unknown["completeness"]["left_out"][0]["file"] = Value::Null;
        let saved = snapshot(&job, &unknown).unwrap();
        assert_eq!(saved["unknown"], true);
        assert!(!Resume::default().unchanged(&job, &saved));
        // An old broad snapshot lacks missing-name tracking and cannot be reused.
        assert!(!Resume::default().unchanged(&job, &json!({"project": job.search.project, "also": job.search.also, "roots": [], "files": {}})));

        for name in [".hidden", "OldVersions", "other-project"] {
            std::fs::create_dir(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("absent.sldprt"), b"").unwrap();
        }
        std::fs::write(root.join("other-project/other.ipj"), b"").unwrap();
        let report = self::report(root, &[], &["absent.sldprt"]);
        assert!(Resume::default().unchanged(&job, &snapshot(&job, &report).unwrap()));
        // Inventor also accepts numbered backups; the ordinary index ignores OldVersions.
        std::fs::write(root.join("OldVersions/backup.0001.IPT"), b"").unwrap();
        let report = self::report(root, &[], &["backup.ipt"]);
        assert!(!Resume::default().unchanged(&job, &snapshot(&job, &report).unwrap()));
        let mut limited = Resume {
            entries: dutchman_core::MAX_SEARCHED,
            ..Resume::default()
        };
        assert!(!limited.unchanged(&job, &snapshot(&job, &report).unwrap()));
        let mut path = folder;
        for _ in 0..33 {
            path.push("deep");
        }
        std::fs::create_dir_all(path).unwrap();
        let report = self::report(root, &[], &["absent.ipt"]);
        assert!(!Resume::default().unchanged(&job, &snapshot(&job, &report).unwrap()));
    }
}
