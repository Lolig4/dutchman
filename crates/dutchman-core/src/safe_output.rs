//! The one way Dutchman writes a file the user keeps: a design, a report, a log.
//!
//! Every write is atomic (a temporary file in the same folder, written and synced, then moved
//! into place), so a failure or a stop part-way leaves the user's files as they were and no
//! stray temporary file. A file is never truncated in place, and nothing is replaced unless the
//! caller passes `replace`, which only the user's explicit opt-in sets.
//!
//! Output slots: the design file a conversion writes and the side files kept beside it
//! (`.report.json`, `.failed.json`, `.replay.json`). A conversion never replaces a file
//! Dutchman did not write in that slot: when the name is taken it uses the next free one,
//! `name (2).sc`, `name (3).sc`, and so on, with its side files carrying the same number.

use std::path::{Path, PathBuf};

// Resolve only the folder: resolving the destination would follow an output symlink.
// canonicalize supplies Windows' extended-length prefix, also for relative folders.
#[cfg(any(windows, test))]
fn resolved_output(path: &Path) -> std::io::Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let folder = std::fs::canonicalize(parent)?;
    Ok(folder.join(
        path.file_name()
            .ok_or_else(|| std::io::Error::other("Choose an output file name"))?,
    ))
}

fn filesystem_path(path: &Path) -> std::io::Result<std::borrow::Cow<'_, Path>> {
    #[cfg(windows)]
    {
        resolved_output(path).map(std::borrow::Cow::Owned)
    }
    #[cfg(not(windows))]
    {
        Ok(std::borrow::Cow::Borrowed(path))
    }
}

// Registration and publication share a lock so cancellation cannot race a rename.
static PENDING: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Remove pending temporary outputs before the CLI exits on a handled signal.
/// Called on an ordinary handler thread, never in a raw signal handler.
pub fn cancel_pending() {
    let pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
    for path in pending.iter() {
        let _ = std::fs::remove_file(path);
    }
}

struct Pending(PathBuf);
impl Drop for Pending {
    fn drop(&mut self) {
        let mut pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
        pending.retain(|path| path != &self.0);
    }
}

/// The side files kept beside a design, by the suffix that replaces its extension.
pub const SIDE_SUFFIXES: [&str; 3] = ["report.json", "failed.json", "replay.json"];

/// A name folded the way the strictest filesystem folds it: Unicode-normalized (the accented
/// `e` as one character or as `e` plus a combining accent is one name on macOS) and
/// case-folded (macOS and Windows keep one file for `Part.sc` and `part.sc`). Two names with
/// the same key must never be two output files, so the output is the same on every system.
pub fn portable_key(name: &str) -> String {
    let nfd = icu_normalizer::DecomposingNormalizer::new_nfd();
    nfd.normalize(&nfd.normalize(name).to_lowercase())
        .into_owned()
}

/// [`portable_key`] of a whole path, folder names included. The key is made from the path's
/// components, so `out/part.sc` and `out\part.sc` (what Windows makes of it) are one key.
pub fn portable_path_key(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .map(|part| match part {
            std::path::Component::RootDir => String::new(),
            other => other.as_os_str().to_string_lossy().into_owned(),
        })
        .collect();
    portable_key(&parts.join("/"))
}

/// Whether something is already at `path`, by the filesystem's own answer, or a file in that
/// folder has a name that is `path`'s apart from normalization and case (the same file on
/// macOS and Windows). A path that cannot be checked counts as taken.
pub fn present(path: &Path) -> bool {
    let path = match filesystem_path(path) {
        Ok(path) => path,
        Err(error) => return error.kind() != std::io::ErrorKind::NotFound,
    };
    let path = path.as_ref();
    match path.try_exists() {
        Ok(true) | Err(_) => return true,
        Ok(false) => {}
    }
    let Some(name) = path.file_name() else {
        return false;
    };
    let wanted = portable_key(&name.to_string_lossy());
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match std::fs::read_dir(folder) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .any(|entry| portable_key(&entry.file_name().to_string_lossy()) == wanted),
        // A folder that is not there holds nothing; one that cannot be listed might.
        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Whether the design at `path`, or any side file beside it, already exists.
pub fn slot_taken(path: &Path) -> bool {
    present(path)
        || SIDE_SUFFIXES
            .iter()
            .any(|suffix| present(&path.with_extension(suffix)))
}

/// `path` with ` (n)` added to its name before the extension: `part.sc` is `part (2).sc`.
pub fn numbered(path: &Path, n: u32) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut name = std::ffi::OsString::from(format!("{stem} ({n})"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

/// `path` when `taken` does not hold it, else the first of `path (2)`, `path (3)`, ... that
/// `taken` does not hold.
pub fn next_free(path: &Path, taken: &dyn Fn(&Path) -> bool) -> PathBuf {
    if !taken(path) {
        return path.to_path_buf();
    }
    let mut n = 2_u32;
    loop {
        let candidate = numbered(path, n);
        if !taken(&candidate) || n == u32::MAX {
            return candidate;
        }
        n += 1;
    }
}

/// The design path to write: `path` when its slot is free, else the next free numbered one.
pub fn free_slot(path: &Path) -> PathBuf {
    next_free(path, &slot_taken)
}

/// Whether `candidate` is `base`, or `base` numbered, in the same folder: the places one
/// input's output can have landed in an earlier run.
pub fn is_variant_of(candidate: &Path, base: &Path) -> bool {
    let key = |p: Option<&Path>| p.map(portable_path_key);
    let ext = |p: &Path| p.extension().map(|e| portable_key(&e.to_string_lossy()));
    if key(candidate.parent()) != key(base.parent()) || ext(candidate) != ext(base) {
        return false;
    }
    let (Some(name), Some(stem)) = (candidate.file_stem(), base.file_stem()) else {
        return false;
    };
    let (name, stem) = (
        portable_key(&name.to_string_lossy()),
        portable_key(&stem.to_string_lossy()),
    );
    name == stem
        || name
            .strip_prefix(&*stem)
            .and_then(|rest| rest.strip_prefix(" ("))
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `a` and `b` are the same file: the same path once symlinks are followed, or two
/// names of one file (a hard link). A `b` that does not exist yet is the same as `a` only when
/// its folder and name are.
pub fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(first), Some(second)) = (
        std::fs::canonicalize(a),
        std::fs::canonicalize(b).ok().or_else(|| {
            let parent = b.parent().filter(|p| !p.as_os_str().is_empty());
            let folder = std::fs::canonicalize(parent.unwrap_or(Path::new("."))).ok()?;
            Some(folder.join(b.file_name()?))
        }),
    ) else {
        return false;
    };
    if first == second {
        return true;
    }
    // Names that differ only in normalization or case in one folder are one file on macOS and
    // Windows, so they count as one here too (the safe side for "never write over the input").
    if first.parent() == second.parent()
        && first
            .file_name()
            .zip(second.file_name())
            .is_some_and(|(x, y)| {
                portable_key(&x.to_string_lossy()) == portable_key(&y.to_string_lossy())
            })
    {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if let (Ok(x), Ok(y)) = (std::fs::metadata(&first), std::fs::metadata(&second)) {
            return x.dev() == y.dev() && x.ino() == y.ino();
        }
    }
    false
}

/// What happens to a file a write replaces: it is moved out of the way, never destroyed.
pub type Retire = fn(&Path) -> std::io::Result<()>;

static RETIRE: std::sync::OnceLock<Retire> = std::sync::OnceLock::new();

/// Sets what becomes of a replaced file (the program sends it to the trash); once only.
pub fn set_retire(retire: Retire) {
    let _ = RETIRE.set(retire);
}

/// Keeps `path` beside itself as `<name>.replaced-<time>.<extension>`. The default, and what
/// the trash falls back to.
pub fn keep_as_replaced(path: &Path) -> std::io::Result<()> {
    let path = filesystem_path(path)?;
    let path = path.as_ref();
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut n = 0_u32;
    loop {
        let mut name = std::ffi::OsString::from(format!("{stem}.replaced-{seconds}"));
        if n > 0 {
            name.push(format!("-{n}"));
        }
        if let Some(extension) = path.extension() {
            name.push(".");
            name.push(extension);
        }
        let target = path.with_file_name(name);
        if !present(&target) {
            return std::fs::rename(path, target);
        }
        n += 1;
    }
}

fn retire(path: &Path) -> std::io::Result<()> {
    // Retire a snapshot, keeping the destination present until the atomic rename.
    let parent = path.parent().unwrap_or(Path::new("."));
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let suffix = path.extension().unwrap_or_default().to_string_lossy();
    let backup = tempfile::Builder::new()
        .prefix(&format!("{stem}.replaced-"))
        .suffix(&format!(".{suffix}"))
        .tempfile_in(parent)?;
    std::fs::copy(path, backup.path())?;
    backup.as_file().sync_all()?;
    let (_, backup_path) = backup.keep().map_err(|error| error.error)?;
    if let Some(retire) = RETIRE.get() {
        retire(&backup_path)?;
    }
    Ok(())
}

/// The exact file approved for automatic replacement.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CheckedOutput {
    digest: Vec<u8>,
    identity: String,
}

impl CheckedOutput {
    pub fn capture(path: &Path) -> Option<Self> {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let path = filesystem_path(path).ok()?;
        let mut file = std::fs::File::open(path).ok()?;
        let metadata = file.metadata().ok()?;
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            format!("{}:{}", metadata.dev(), metadata.ino())
        };
        #[cfg(not(unix))]
        let identity = format!("{:?}", metadata.created().ok()?);
        let mut digest = Sha256::new();
        let mut buffer = [0_u8; 65536];
        loop {
            let count = file.read(&mut buffer).ok()?;
            if count == 0 {
                break;
            }
            digest.update(buffer.get(..count)?);
        }
        Some(Self {
            digest: digest.finalize().to_vec(),
            identity,
        })
    }
}

thread_local! {
    static CHECKED: std::cell::RefCell<Option<(std::path::PathBuf, CheckedOutput)>> = const { std::cell::RefCell::new(None) };
}

/// Keeps a checked replacement condition active through encoding and publication.
pub fn with_checked<T>(path: &Path, checked: Option<&CheckedOutput>, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<(std::path::PathBuf, CheckedOutput)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CHECKED.with(|slot| {
                slot.replace(self.0.take());
            });
        }
    }
    let _restore = Restore(
        CHECKED.with(|slot| slot.replace(checked.map(|value| (path.to_path_buf(), value.clone())))),
    );
    run()
}

// Inspect permissions only after a write fails: Unix can replace a read-only file.
fn write_error(path: &Path, error: std::io::Error) -> std::io::Error {
    if error.kind() == std::io::ErrorKind::StorageFull {
        return std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            format!(
                "The disk is full while writing {}. Free space on that disk and try again.",
                path.display()
            ),
        );
    }
    if error.kind() == std::io::ErrorKind::PermissionDenied
        && filesystem_path(path)
            .and_then(std::fs::metadata)
            .is_ok_and(|metadata| metadata.permissions().readonly())
    {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "{}: the file is read-only; make it writable or choose another output",
                path.display()
            ),
        )
    } else {
        error
    }
}

/// Fills a new temporary file beside `path` with `fill`, syncs it, and moves it to `path`:
/// over what is there when `replace` is set (atomically), else only if nothing is there
/// ([`std::io::ErrorKind::AlreadyExists`] otherwise). The temporary file is removed on any
/// failure, and `path` is then as it was. A file replaced is retired first (see [`set_retire`]),
/// never overwritten in place.
pub fn write_with(
    path: &Path,
    replace: bool,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    write_with_mode(path, replace, true, None, fill)
}

fn write_with_mode(
    path: &Path,
    replace: bool,
    retire_old: bool,
    private: Option<u32>,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    // Only looked at while the activity log records, so the usual write is unchanged.
    let filesystem_path = filesystem_path(path)?;
    let replacing =
        replace && crate::activity::recording() && filesystem_path.try_exists().unwrap_or(false);
    write_unrecorded(path, replace, retire_old, private, fill)
        .map_err(|error| write_error(path, error))?;
    // Publish first, then record the user's destination exactly once. Never record the
    // staging file created by write_unrecorded, or a write that failed to publish.
    crate::activity::record(&if replacing {
        crate::activity::Event::Replace { path }
    } else {
        crate::activity::Event::Write { path }
    });
    Ok(())
}

fn write_unrecorded(
    path: &Path,
    replace: bool,
    retire_old: bool,
    private: Option<u32>,
    fill: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let destination = filesystem_path(path)?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::Builder::new()
        .prefix(".dutchman-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    let registered = Pending(temporary.path().to_path_buf());
    PENDING
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push(registered.0.clone());
    #[cfg(debug_assertions)]
    pause_test_conversion(path, temporary.as_file_mut())?;
    fill(temporary.as_file_mut())?;
    // A temporary file is private to its owner; the design is not. A replaced file keeps its mode.
    #[cfg(not(unix))]
    let _ = private;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if let Some(private) = private {
            private
        } else if replace {
            std::fs::metadata(destination.as_ref())
                .map_or(0o644, |m| m.permissions().mode() & 0o7777)
        } else {
            0o644
        };
        temporary
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    temporary.as_file().sync_all()?;
    let _publication = PENDING.lock().unwrap_or_else(|error| error.into_inner());
    if replace && !retire_old {
        return temporary
            .persist(destination.as_ref())
            .map(drop)
            .map_err(|e| e.error);
    }
    // A name that only matches an existing file apart from case is that file on macOS and
    // Windows, where it exists; on a case-sensitive filesystem there is nothing to move.
    let changed = CHECKED.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|(approved_path, approved)| {
                approved_path == path && CheckedOutput::capture(path).as_ref() != Some(approved)
            })
    });
    if changed {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "The output changed while converting. Choose whether to replace it or keep both.",
        ));
    }
    if replace && destination.try_exists().unwrap_or(true) {
        retire(destination.as_ref())?;
    }
    if replace {
        temporary
            .persist(destination.as_ref())
            .map(drop)
            .map_err(|e| e.error)
    } else {
        temporary
            .persist_noclobber(destination.as_ref())
            .map(drop)
            .map_err(|e| e.error)
    }
}

// An opt-in debug hook lets the CLI regression test interrupt a real conversion with
// bytes on disk, before publication. Match the exact output so side files never pause.
#[cfg(debug_assertions)]
fn pause_test_conversion(path: &Path, file: &mut std::fs::File) -> std::io::Result<()> {
    use std::io::{Seek, Write};
    if std::env::var_os("DUTCHMAN_TEST_SLOW_OUTPUT").as_deref() != Some(path.as_os_str()) {
        return Ok(());
    }
    file.write_all(b"partial test design")?;
    file.sync_all()?;
    // Bound the hook so an accidentally inherited test setting cannot hang forever.
    std::thread::sleep(std::time::Duration::from_secs(30));
    file.set_len(0)?;
    file.rewind()?;
    Ok(())
}

// Test-only fault injection is scoped to one thread and one output path.
#[cfg(feature = "write-failure-tests")]
thread_local! {
    static WRITE_FAILURE: std::cell::RefCell<Option<(PathBuf, usize)>> = const { std::cell::RefCell::new(None) };
}

/// Runs a cross-crate regression test with a disk-full failure after `bytes` bytes.
#[cfg(feature = "write-failure-tests")]
pub fn with_write_failure<T>(path: &Path, bytes: usize, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<(PathBuf, usize)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            WRITE_FAILURE.with(|slot| slot.replace(self.0.take()));
        }
    }
    let _restore = Restore(WRITE_FAILURE.with(|slot| slot.replace(Some((path.to_owned(), bytes)))));
    run()
}

fn write_bytes(file: &mut std::fs::File, _path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    #[cfg(feature = "write-failure-tests")]
    if let Some(limit) = WRITE_FAILURE.with(|slot| {
        slot.borrow()
            .as_ref()
            .filter(|(path, _)| path == _path)
            .map(|(_, limit)| *limit)
    }) {
        if let Some(prefix) = bytes.get(..limit) {
            file.write_all(prefix)?;
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "simulated disk full",
            ));
        }
    }
    file.write_all(bytes)
}

/// For a file Dutchman owns outright (a report it regenerates): replaced in one atomic step, with
/// no retired copy.
pub fn write_own(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_with_mode(path, true, false, None, |file| {
        write_bytes(file, path, bytes)
    })
}

/// [`write_own`], readable by its owner only (a private report or key file).
pub fn write_own_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_with_mode(path, true, false, Some(0o600), |file| {
        write_bytes(file, path, bytes)
    })
}

#[cfg(test)]
type MidWriteHook = Option<Box<dyn FnOnce()>>;

// Thread-local so parallel tests cannot pause an unrelated output. Absent from production.
#[cfg(test)]
thread_local! {
    pub(crate) static MID_WRITE: std::cell::RefCell<MidWriteHook> = const { std::cell::RefCell::new(None) };
}

/// Writes `bytes` to exactly `path`, atomically (see [`write_with`]).
pub fn write(path: &Path, bytes: &[u8], replace: bool) -> std::io::Result<()> {
    #[cfg(test)]
    use std::io::Write as _;
    write_with(path, replace, |file| {
        #[cfg(test)]
        {
            let (first, rest) = bytes.split_at(bytes.len() / 2);
            file.write_all(first)?;
            MID_WRITE.with(|slot| {
                if let Some(pause) = slot.take() {
                    pause();
                }
            });
            write_bytes(file, path, rest)
        }
        #[cfg(not(test))]
        write_bytes(file, path, bytes)
    })
}

/// Writes `bytes` to `path`, which is replaced only when `replace` is set; otherwise to the
/// first free numbered name. Returns where it was written.
pub fn write_new(path: &Path, bytes: &[u8], replace: bool) -> std::io::Result<PathBuf> {
    if replace {
        write(path, bytes, true)?;
        return Ok(path.to_path_buf());
    }
    let mut candidate = path.to_path_buf();
    let mut n = 2_u32;
    loop {
        if n < u32::MAX && present(&candidate) {
            candidate = numbered(path, n);
            n += 1;
            continue;
        }
        match write(&candidate, bytes, false) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && n < u32::MAX => {
                candidate = numbered(path, n);
                n += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_output_relative_long_path_resolves_both_names() {
        // Only the folder exists: resolving the final name must not require a file.
        let root = tempfile::tempdir_in(".").unwrap();
        // The temporary folder may be named absolutely; name it from the working folder.
        let relative_folder = Path::new(root.path().file_name().unwrap())
            .join("folder with spaces")
            .join("a".repeat(90))
            .join("b".repeat(90))
            .join("c".repeat(90));
        std::fs::create_dir_all(&relative_folder).unwrap();
        let relative = relative_folder.join("design.sc");
        assert!(relative.is_relative());
        assert!(relative.as_os_str().len() > 260);
        let final_path = resolved_output(&relative).unwrap();
        let temporary = final_path.parent().unwrap().join(".dutchman-test.tmp");
        assert!(final_path.is_absolute());
        assert!(temporary.is_absolute());
        assert_eq!(
            final_path.parent(),
            Some(std::fs::canonicalize(relative_folder).unwrap().as_path())
        );
        assert_eq!(temporary.parent(), final_path.parent());
        assert_eq!(final_path.file_name(), relative.file_name());
        #[cfg(windows)]
        for path in [&final_path, &temporary] {
            assert!(path.as_os_str().to_string_lossy().starts_with(r"\\?\"));
        }
    }

    #[test]
    fn numbers_before_the_extension() {
        assert_eq!(
            numbered(Path::new("a/bracket.sc"), 2),
            Path::new("a/bracket (2).sc")
        );
    }

    #[test]
    fn side_files_take_a_slot() {
        let dir = tempfile::tempdir().unwrap();
        let design = dir.path().join("part.sc");
        assert_eq!(free_slot(&design), design);
        std::fs::write(dir.path().join("part.report.json"), b"mine").unwrap();
        assert_eq!(free_slot(&design), dir.path().join("part (2).sc"));
        std::fs::write(&design, b"mine").unwrap();
        std::fs::write(dir.path().join("part (2).failed.json"), b"mine").unwrap();
        assert_eq!(free_slot(&design), dir.path().join("part (3).sc"));
    }

    #[test]
    fn variants_are_the_base_or_numbered() {
        let base = Path::new("o/part.sc");
        assert!(is_variant_of(Path::new("o/part.sc"), base));
        assert!(is_variant_of(Path::new("o/part (12).sc"), base));
        assert!(!is_variant_of(Path::new("o/part (x).sc"), base));
        assert!(!is_variant_of(Path::new("o/part2.sc"), base));
        assert!(!is_variant_of(Path::new("p/part.sc"), base));
    }

    #[test]
    fn a_write_that_fails_part_way_leaves_the_file_and_no_temporary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sc");
        std::fs::write(&path, b"mine").unwrap();
        for replace in [false, true] {
            let err = write_with(&path, replace, |file| {
                use std::io::Write as _;
                file.write_all(b"half of a new design")?;
                assert_eq!(std::fs::read(&path).unwrap(), b"mine");
                Err(std::io::Error::other(
                    "stopped after the temporary file was written",
                ))
            })
            .unwrap_err();
            assert_eq!(
                err.to_string(),
                "stopped after the temporary file was written"
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"mine");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn replacing_never_writes_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.sc");
        std::fs::write(&real, b"the user's file").unwrap();
        // A hard link keeps the old bytes: the new file is a new file.
        let linked = dir.path().join("linked.sc");
        std::fs::hard_link(&real, &linked).unwrap();
        write(&real, b"new", true).unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        assert_eq!(std::fs::read(&linked).unwrap(), b"the user's file");
        // A symlink is replaced, and what it pointed to is unchanged.
        let target = dir.path().join("target.sc");
        std::fs::write(&target, b"elsewhere").unwrap();
        let link = dir.path().join("link.sc");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write(&link, b"new", true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"elsewhere");
        assert_eq!(std::fs::read(&link).unwrap(), b"new");
        assert!(!std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn the_same_file_is_found_through_links_and_new_names() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.f3d");
        std::fs::write(&a, b"x").unwrap();
        let hard = dir.path().join("hard.f3d");
        std::fs::hard_link(&a, &hard).unwrap();
        let soft = dir.path().join("soft.f3d");
        std::os::unix::fs::symlink(&a, &soft).unwrap();
        assert!(same_file(&a, &a));
        assert!(same_file(&a, &hard));
        assert!(same_file(&a, &soft));
        assert!(same_file(&a, &dir.path().join("./a.f3d")));
        assert!(!same_file(&a, &dir.path().join("b.sc")));
        assert!(!same_file(&a, &dir.path().join("missing").join("a.f3d")));
    }

    #[test]
    fn a_replaced_file_is_kept_beside_the_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sc");
        write(&path, b"old", false).unwrap();
        write(&path, b"new", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let kept: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("a.replaced-") && name.ends_with(".sc"))
            .collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read(dir.path().join(&kept[0])).unwrap(), b"old");
        // A file Dutchman owns is replaced in one step, with no copy.
        write_own(&path, b"newer").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"newer");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn write_never_replaces_unless_asked_and_replaces_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sc");
        write(&path, b"first", false).unwrap();
        let err = write(&path, b"second", false).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        write(&path, b"second", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
    }

    const NFC: &str = "caf\u{e9}";
    const NFD: &str = "cafe\u{301}";

    #[test]
    fn a_path_key_ignores_separators() {
        assert_eq!(
            portable_path_key(Path::new("out/part.sc")),
            portable_path_key(&Path::new("out").join("part.sc"))
        );
        assert_ne!(
            portable_path_key(Path::new("out/part.sc")),
            portable_path_key(Path::new("out/other.sc"))
        );
    }

    #[test]
    fn portable_keys_fold_normalization_and_case() {
        assert_eq!(portable_key(NFC), portable_key(NFD));
        assert_eq!(portable_key("Part.SC"), portable_key("part.sc"));
        assert_eq!(portable_key("CAF\u{c9}"), portable_key(NFD));
        assert_ne!(portable_key("part.sc"), portable_key("part2.sc"));
    }

    #[test]
    fn a_name_that_differs_by_normalization_or_case_takes_the_slot() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(format!("{NFC}.sc")), b"mine").unwrap();
        std::fs::write(dir.path().join("Part.sc"), b"mine").unwrap();
        // NFD asks for the NFC file's slot; a lower-case name asks for the capitalised one's.
        assert_eq!(
            free_slot(&dir.path().join(format!("{NFD}.sc"))),
            dir.path().join(format!("{NFD} (2).sc"))
        );
        assert_eq!(
            free_slot(&dir.path().join("part.sc")),
            dir.path().join("part (2).sc")
        );
        // A side file with a variant name takes the slot too.
        std::fs::write(dir.path().join("Other.REPORT.json"), b"mine").unwrap();
        assert!(slot_taken(&dir.path().join("other.sc")));
        assert!(!slot_taken(&dir.path().join("another.sc")));
    }

    #[test]
    fn write_new_never_lands_on_a_variant_name() {
        let dir = tempfile::tempdir().unwrap();
        let first = write_new(&dir.path().join(format!("{NFC}.txt")), b"one", false).unwrap();
        let second = write_new(&dir.path().join(format!("{NFD}.txt")), b"two", false).unwrap();
        let third = write_new(
            &dir.path().join(format!("{}.TXT", NFC.to_uppercase())),
            b"x",
            false,
        )
        .unwrap();
        assert_eq!(first, dir.path().join(format!("{NFC}.txt")));
        assert_eq!(second, dir.path().join(format!("{NFD} (2).txt")));
        assert_ne!(third, first);
        assert_ne!(third, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
    }

    #[test]
    fn variants_and_same_file_ignore_normalization_and_case() {
        let base = PathBuf::from(format!("o/{NFC}.sc"));
        assert!(is_variant_of(Path::new(&format!("o/{NFD}.sc")), &base));
        assert!(is_variant_of(Path::new(&format!("o/{NFD} (3).SC")), &base));
        assert!(!is_variant_of(Path::new(&format!("o/{NFD}2.sc")), &base));
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join(format!("{NFC}.f3d"));
        std::fs::write(&a, b"x").unwrap();
        assert!(same_file(&a, &dir.path().join(format!("{NFD}.f3d"))));
        assert!(same_file(
            &a,
            &dir.path().join(format!("{}.F3D", NFC.to_uppercase()))
        ));
        assert!(!same_file(&a, &dir.path().join(format!("{NFD}x.f3d"))));
    }

    #[test]
    fn write_new_keeps_what_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, b"old").unwrap();
        let second = write_new(&path, b"new", false).unwrap();
        assert_eq!(second, dir.path().join("a (2).txt"));
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(write_new(&path, b"new", true).unwrap(), path);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn writes_are_in_the_activity_log_only_while_it_records() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("activity.log");
        let path = dir.path().join("a.txt");
        crate::activity::with_log(None, || write(&path, b"one", false).unwrap());
        assert!(!log.exists());
        std::fs::remove_file(&path).unwrap();
        crate::activity::with_log(Some(log.clone()), || {
            write(&path, b"one", false).unwrap();
            write_own(&path, b"two").unwrap();
            assert!(write(&path, b"three", false).is_err());
            let numbered = write_new(&path, b"three", false).unwrap();
            assert_eq!(numbered, dir.path().join("a (2).txt"));
            assert!(write_with(&dir.path().join("failed.txt"), false, |_| {
                Err(std::io::Error::other("synthetic write failure"))
            })
            .is_err());
        });
        let lines = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = lines.lines().collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].ends_with(" file write: a.txt"), "{lines:?}");
        assert!(lines[1].ends_with(" file replace: a.txt"), "{lines:?}");
        assert!(lines[2].ends_with(" file write: a (2).txt"), "{lines:?}");
        assert!(!lines.iter().any(|line| line.contains(".dutchman-")));
    }
}

#[cfg(test)]
mod checked_tests {
    use super::*;
    #[test]
    fn checked_replacement_preserves_edits_and_foreign_swaps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("design.sc");
        for swap in [false, true] {
            std::fs::write(&path, b"original").unwrap();
            let checked = CheckedOutput::capture(&path).unwrap();
            let result = with_checked(&path, Some(&checked), || {
                write_with(&path, true, |file| {
                    use std::io::Write;
                    file.write_all(b"conversion")?;
                    if swap {
                        let foreign = dir.path().join("foreign.sc");
                        std::fs::write(&foreign, b"foreign")?;
                        std::fs::rename(foreign, &path)?;
                    } else {
                        std::fs::write(&path, b"edited")?;
                    }
                    Ok(())
                })
            });
            assert_eq!(
                result.unwrap_err().kind(),
                std::io::ErrorKind::AlreadyExists
            );
            assert_eq!(
                std::fs::read(&path).unwrap(),
                if swap {
                    b"foreign".as_slice()
                } else {
                    b"edited".as_slice()
                }
            );
        }
    }
}

#[cfg(test)]
mod absent_output_contract {
    #[test]
    fn failed_writer_does_not_publish_a_new_output() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("output.sc");
        assert!(super::write_with(&output, false, |file| {
            use std::io::Write;
            file.write_all(b"partial")?;
            Err(std::io::Error::other("simulated interrupted write"))
        })
        .is_err());
        assert!(!output.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[cfg(test)]
mod readonly_tests {
    #[test]
    fn permission_denied_on_a_readonly_target_has_a_plain_message() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.sc");
        std::fs::write(&path, b"original").unwrap();
        let original = std::fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly).unwrap();
        let error = super::write_error(
            &path,
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        );
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(
            error.to_string(),
            format!(
                "{}: the file is read-only; make it writable or choose another output",
                path.display()
            )
        );
        let error = super::write_error(&path, std::io::Error::from_raw_os_error(2));
        assert_eq!(error.raw_os_error(), Some(2));
        std::fs::set_permissions(&path, original).unwrap();
        let error = super::write_error(&path, std::io::Error::from_raw_os_error(13));
        assert_eq!(error.raw_os_error(), Some(13));
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[test]
    fn readonly_mode_allows_atomic_replacement() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.sc");
        std::fs::write(&path, b"original").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        super::write(&path, b"converted", true).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"converted");
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o444
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
}
