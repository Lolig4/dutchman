//! The component files beside an Alibre assembly, which it names by bare file name.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use cadmpeg_core::decode::{Companion, Companions};

/// The files beside `input` that the placed components of `model` name, in path order.
pub(crate) fn component_files(input: &Path, model: &crate::Model) -> Vec<PathBuf> {
    let Ok(rows) = crate::assembly::products::occurrences(&model.ir.model) else {
        return Vec::new();
    };
    let beside = Beside::new(input);
    let mut found = BTreeSet::new();
    for stored in rows
        .as_array()
        .into_iter()
        .flatten()
        .take(crate::MAX_PLACEMENTS)
        .filter_map(|row| {
            row.pointer("/prototype/document/path")
                .and_then(serde_json::Value::as_str)
        })
    {
        let stem = stored.rsplit(['/', '\\']).next().unwrap_or_default();
        // Design-layer references may already carry the part's extension.
        if Path::new(stem).extension().is_some() {
            if let Ok(path) = beside.locate(None, stem) {
                found.insert(PathBuf::from(path));
                continue;
            }
        }
        // Older references name only the stem; try the codec's suffixes.
        for extension in ["AD_PRT", "AD_ASM", "ad_prt", "ad_asm"] {
            if let Ok(path) = beside.locate(None, &format!("{stem}.{extension}")) {
                found.insert(PathBuf::from(path));
                break;
            }
        }
    }
    found.into_iter().collect()
}

/// Opens the files an Alibre assembly names from the folder of the assembly (or of the file that
/// names them). A file's identity is its canonical path.
#[derive(Debug)]
pub(crate) struct Beside {
    /// The canonical path of the assembly, or `None` when it is not a file on disk.
    input: Option<PathBuf>,
}

impl Beside {
    pub(crate) fn new(input: &Path) -> Self {
        Self {
            input: input.canonicalize().ok(),
        }
    }

    /// The canonical path of the file that `name` names from `anchor`.
    fn resolve(&self, anchor: Option<&str>, name: &str) -> Result<PathBuf, String> {
        let mut parts = Path::new(name).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return Err(format!("{name}: is not a plain file name"));
        }
        let anchor = match (anchor, &self.input) {
            (Some(anchor), _) => PathBuf::from(anchor),
            (None, Some(input)) => input.clone(),
            (None, None) => {
                return Err(format!(
                    "{name}: the assembly is not a file on disk, so no file was found beside it"
                ))
            }
        };
        let folder = anchor.parent().unwrap_or(Path::new(""));
        let joined = folder.join(name);
        joined.canonicalize().or_else(|error| {
            same_name_other_case(folder, name)
                .ok_or_else(|| format!("{}: {}", joined.display(), reason(&error)))
        })
    }
}

/// `error` in words. Each system words a missing file differently, so that one is ours.
fn reason(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        "no such file".to_owned()
    } else {
        error.to_string()
    }
}

/// The one file in `folder` whose name is `name` apart from letter case: Alibre files copied from
/// Windows keep whatever case they were saved with.
fn same_name_other_case(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut found = None;
    for entry in std::fs::read_dir(folder).ok()?.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
        {
            if found.is_some() {
                return None;
            }
            found = Some(entry.path());
        }
    }
    found?.canonicalize().ok()
}

impl Companions for Beside {
    fn locate(&self, anchor: Option<&str>, path: &str) -> Result<String, String> {
        Ok(self.resolve(anchor, path)?.to_string_lossy().into_owned())
    }

    fn open(&self, anchor: Option<&str>, path: &str, max_bytes: u64) -> Result<Companion, String> {
        let resolved = self.resolve(anchor, path)?;
        let shown = resolved.display();
        let file = File::open(&resolved).map_err(|error| format!("{shown}: {}", reason(&error)))?;
        if !file
            .metadata()
            .map_err(|error| format!("{shown}: {error}"))?
            .is_file()
        {
            return Err(format!("{shown}: is not a file"));
        }
        let mut bytes = Vec::new();
        file.take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| format!("{shown}: {error}"))?;
        if bytes.len() as u64 > max_bytes {
            return Err(format!(
                "{shown} exceeds the remaining input budget of {max_bytes} bytes"
            ));
        }
        Ok(Companion {
            id: resolved.to_string_lossy().into_owned(),
            bytes,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn folder() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("asm.AD_ASM"), b"asm").unwrap();
        std::fs::write(dir.path().join("Box.AD_PRT"), b"12345").unwrap();
        dir
    }

    #[test]
    fn opens_a_file_beside_the_assembly_and_names_it_by_path() {
        let dir = folder();
        let beside = Beside::new(&dir.path().join("asm.AD_ASM"));
        let opened = beside.open(None, "Box.AD_PRT", 100).unwrap();
        assert_eq!(opened.bytes, b"12345");
        assert_eq!(beside.locate(None, "Box.AD_PRT").unwrap(), opened.id);
        // A file that names others resolves them beside itself.
        assert_eq!(
            beside.open(Some(&opened.id), "Box.AD_PRT", 100).unwrap().id,
            opened.id
        );
    }

    #[test]
    fn a_missing_file_is_reported_as_not_found() {
        let dir = folder();
        let beside = Beside::new(&dir.path().join("asm.AD_ASM"));
        let reason = beside.open(None, "Gone.AD_PRT", 100).unwrap_err();
        assert!(reason.ends_with("Gone.AD_PRT: no such file"), "{reason}");
    }

    #[test]
    fn a_missing_file_is_worded_the_same_on_every_system() {
        let windows = std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "The system cannot find the file specified.",
        );
        assert_eq!(reason(&windows), "no such file");
        let other = std::io::Error::other("the disk is busy");
        assert_eq!(reason(&other), "the disk is busy");
    }

    #[test]
    fn finds_a_file_whose_case_differs() {
        let dir = folder();
        let beside = Beside::new(&dir.path().join("asm.AD_ASM"));
        assert!(beside.open(None, "box.AD_PRT", 100).is_ok());
    }

    #[test]
    fn refuses_paths_and_oversize_files() {
        let dir = folder();
        let beside = Beside::new(&dir.path().join("asm.AD_ASM"));
        assert!(beside.open(None, "../Box.AD_PRT", 100).is_err());
        assert!(beside.open(None, "sub/Box.AD_PRT", 100).is_err());
        let reason = beside.open(None, "Box.AD_PRT", 4).unwrap_err();
        assert!(reason.contains("exceeds"), "{reason}");
    }

    #[test]
    fn an_assembly_that_is_not_on_disk_finds_nothing() {
        let beside = Beside::new(Path::new("not-on-disk.AD_ASM"));
        assert!(beside.open(None, "Box.AD_PRT", 100).is_err());
    }
}
