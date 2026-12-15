//! Electronics updates own only the executable in the per-user modules folder.
use crate::i18n::{self, Locale, Text};
#[cfg(test)]
use crate::update::package::replace;
use crate::update::package::{download, verify};
use crate::updates::say;
use serde::Deserialize;
use std::{collections::BTreeMap, io::Read, path::Path};

const RELEASES: &str = "https://github.com/dutchman-cad/dutchman-electronics/releases";
const LIMIT: u64 = 256 << 20;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Asset {
    pub(crate) file: String,
    pub(crate) sha256: String,
}
#[derive(Clone, Deserialize)]
pub(crate) struct Manifest {
    name: String,
    pub(crate) version: String,
    interface: u64,
    assets: BTreeMap<String, Asset>,
}
fn version(v: &str) -> Option<(u64, u64, u64)> {
    if !v
        .split('.')
        .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let mut parts = v.split('.');
    let result = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(result)
}
fn target(os: &str, arch: &str, env: &str) -> Option<&'static str> {
    match (os, arch, env) {
        ("windows", "x86_64", "msvc") => Some("x86_64-pc-windows-msvc"),
        ("macos", "x86_64" | "aarch64", _) => Some("macos-universal"),
        ("linux", "x86_64", "gnu") => Some("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64", "gnu") => Some("aarch64-unknown-linux-gnu"),
        _ => None,
    }
}
pub(crate) fn platform() -> Option<&'static str> {
    let env = if cfg!(target_env = "gnu") {
        "gnu"
    } else if cfg!(target_env = "msvc") {
        "msvc"
    } else {
        ""
    };
    target(std::env::consts::OS, std::env::consts::ARCH, env)
}
impl Manifest {
    pub(crate) fn newer(&self, current: &str) -> Result<bool, String> {
        if self.name != "dutchman-electronics" || self.interface != dutchman_core::module::INTERFACE
        {
            return Err(say(Text::ModuleUpdateNeedsOtherDutchman, &[]));
        }
        // Only a plain release version is offered: a candidate (`0.2.0-rc.1`) is refused, as no
        // channel opts anyone into candidates. The installed module may be one, and sorts below.
        version(&self.version)
            .ok_or_else(|| say(Text::ModuleUpdateReleaseVersionUnsupported, &[]))?;
        if current.is_empty() {
            return Ok(true);
        }
        if dutchman_launcher::parse_version(current).is_none() {
            return Err(say(Text::ModuleUpdateInstalledVersionUnsupported, &[]));
        }
        Ok(dutchman_launcher::is_newer(&self.version, current))
    }
    pub(crate) fn asset(&self, target: &str) -> Result<&Asset, String> {
        let a = self
            .assets
            .get(target)
            .ok_or("no update for this platform")?;
        let ext = if target.contains("windows") {
            "zip"
        } else {
            "tar.gz"
        };
        if a.file != format!("dutchman-electronics-{}-{target}.{ext}", self.version)
            || a.sha256.len() != 64
            || !a.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(say(Text::ModuleUpdateAssetUnsupported, &[]));
        }
        Ok(a)
    }
}
/// The module the app found, and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed {
    NotFound,
    Included(String),
    ModulesFolder(String),
}
impl Installed {
    pub(crate) fn version(&self) -> &str {
        match self {
            Installed::NotFound => "",
            Installed::Included(version) | Installed::ModulesFolder(version) => version,
        }
    }
    pub(crate) fn label(&self, locale: Locale) -> String {
        match self {
            Installed::NotFound => i18n::text(locale, Text::ModuleUpdateNotFound).into(),
            Installed::Included(version) => {
                i18n::format(locale, Text::ModuleUpdateIncluded, &[("version", version)])
            }
            Installed::ModulesFolder(version) => i18n::format(
                locale,
                Text::ModuleUpdateModulesFolder,
                &[("version", version)],
            ),
        }
    }
}
pub(crate) fn current() -> Result<Installed, String> {
    let Some(p) = dutchman_core::module::find() else {
        return Ok(Installed::NotFound);
    };
    let info = dutchman_core::module::info(&p, &Default::default())
        .map_err(|_| say(Text::ModuleUpdateInstalledNotRunnable, &[]))?;
    Ok(
        if dutchman_launcher::modules_folder().is_some_and(|d| p.starts_with(d)) {
            Installed::ModulesFolder(info.version)
        } else {
            Installed::Included(info.version)
        },
    )
}
#[cfg(test)]
fn offer(
    m: Manifest,
    installed: Result<String, String>,
    t: &str,
) -> Result<Option<Manifest>, String> {
    m.asset(t)?;
    let current = installed.unwrap_or_default();
    Ok(m.newer(&current)?.then_some(m))
}
fn downloaded_info(path: &Path) -> Result<dutchman_core::module::Info, String> {
    dutchman_core::module::info(path, &Default::default())
        .map_err(|_| say(Text::ModuleUpdateDownloadedNotRunnable, &[]))
}
fn extract(archive: &Path, expected: &str, zip: bool) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    if zip {
        let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        if zip.len() > 1024 {
            return Err(say(Text::ModuleUpdateArchiveTooManyEntries, &[]));
        }
        let entry = zip.by_name(expected).map_err(|e| e.to_string())?;
        if !entry.is_file() {
            return Err(say(Text::ModuleUpdateProgramMissing, &[]));
        }
        let mut bytes = Vec::new();
        entry
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > LIMIT {
            return Err(say(Text::ModuleUpdateProgramTooLarge, &[]));
        }
        return Ok(bytes);
    }
    // Read bounded tar records, never unpack paths or links onto disk.
    let mut tar = flate2::read::GzDecoder::new(file).take(LIMIT + 1);
    let mut total = 0u64;
    for _ in 0..1024 {
        let mut header = [0u8; 512];
        tar.read_exact(&mut header).map_err(|e| e.to_string())?;
        total = total
            .checked_add(512)
            .filter(|n| *n <= LIMIT)
            .ok_or_else(|| say(Text::ModuleUpdateArchiveTooLarge, &[]))?;
        if header.iter().all(|b| *b == 0) {
            return Err(say(Text::ModuleUpdateProgramMissing, &[]));
        }
        let field = |start, end| {
            header
                .get(start..end)
                .ok_or_else(|| say(Text::ModuleUpdateArchiveUnreadable, &[]))
        };
        let name = std::str::from_utf8(field(0, 100)?)
            .map_err(|e| e.to_string())?
            .trim_end_matches('\0');
        let size = u64::from_str_radix(
            std::str::from_utf8(field(124, 136)?)
                .map_err(|e| e.to_string())?
                .trim_matches(['\0', ' ']),
            8,
        )
        .map_err(|e| e.to_string())?;
        let padded = size
            .checked_add(511)
            .map(|n| n / 512 * 512)
            .ok_or_else(|| say(Text::ModuleUpdateArchiveTooLarge, &[]))?;
        total = total
            .checked_add(padded)
            .filter(|n| *n <= LIMIT)
            .ok_or_else(|| say(Text::ModuleUpdateArchiveTooLarge, &[]))?;
        if name == expected {
            if !matches!(header.get(156), Some(0 | b'0')) {
                return Err(say(Text::ModuleUpdateProgramNotRegular, &[]));
            }
            let mut bytes = Vec::new();
            tar.take(size)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 != size {
                return Err(say(Text::ModuleUpdateDownloadEndedEarly, &[]));
            }
            return Ok(bytes);
        }
        std::io::copy(&mut tar.by_ref().take(padded), &mut std::io::sink())
            .map_err(|e| e.to_string())?;
    }
    Err(say(Text::ModuleUpdateArchiveTooManyEntries, &[]))
}
fn install(m: &Manifest, folder: &Path) -> Result<(), String> {
    if !m.newer(current().as_ref().map_or("", Installed::version))? {
        return Err(say(Text::ModuleUpdateAlreadyUpToDate, &[]));
    }
    let t = platform().ok_or("no update for this platform")?;
    install_checked(
        m,
        folder,
        t,
        &download,
        &crate::updates::desktop::fusion_busy,
    )
}
type Fetch<'a> = dyn Fn(&str, u64, &mut dyn std::io::Write) -> Result<(), String> + 'a;
#[cfg(test)]
fn install_with(m: &Manifest, folder: &Path, t: &str, fetch: &Fetch<'_>) -> Result<(), String> {
    install_checked(m, folder, t, fetch, &|| false)
}
fn install_checked(
    m: &Manifest,
    folder: &Path,
    t: &str,
    fetch: &Fetch<'_>,
    busy: &dyn Fn() -> bool,
) -> Result<(), String> {
    m.newer("")?;
    let a = m.asset(t)?;
    let program = if t.contains("windows") {
        "dutchman-electronics.exe"
    } else {
        "dutchman-electronics"
    };
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|_| say(Text::ModuleUpdateIncludedFolderMissing, &[]))?;
    let bundled = exe
        .parent()
        .ok_or_else(|| say(Text::ModuleUpdateIncludedFolderMissing, &[]))?
        .join(program);
    let target = owned_target(folder, program, &bundled)?;
    std::fs::create_dir_all(folder).map_err(|_| say(Text::ModuleUpdateFolderNotCreated, &[]))?;
    let stage = download_stage(&std::env::temp_dir())?;
    let archive = stage.path().join("archive");
    let mut file = std::fs::File::create(&archive).map_err(|e| e.to_string())?;
    fetch(
        &format!("{RELEASES}/download/v{}/{}", m.version, a.file),
        LIMIT,
        &mut file,
    )?;
    drop(file);
    verify(&archive, &a.sha256.to_ascii_lowercase())?;
    let bytes = extract(
        &archive,
        &format!("dutchman-electronics-{}-{t}/{program}", m.version),
        t.contains("windows"),
    )?;
    let mut staged = tempfile::Builder::new()
        .prefix(".dutchman-module-")
        .suffix(std::env::consts::EXE_SUFFIX)
        .tempfile_in(folder)
        .map_err(|_| say(Text::ModuleUpdateStageFailed, &[]))?;
    std::io::Write::write_all(&mut staged, &bytes)
        .map_err(|_| say(Text::ModuleUpdateWriteFailed, &[]))?;
    staged
        .as_file()
        .sync_all()
        .map_err(|_| say(Text::ModuleUpdateWriteFailed, &[]))?;
    // Close the writable handle before executing (ETXTBSY on Unix).
    let unpacked = staged.into_temp_path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&unpacked, std::fs::Permissions::from_mode(0o755))
            .map_err(|_| say(Text::ModuleUpdatePrepareFailed, &[]))?;
    }
    let info = downloaded_info(&unpacked)?;
    if info.version != m.version || info.interface != dutchman_core::module::INTERFACE {
        return Err(say(Text::ModuleUpdateDownloadMismatch, &[]));
    }
    if busy() {
        return Err(crate::i18n::text(
            crate::i18n::Locale::default(),
            crate::i18n::Text::UpdatesExportBusy,
        )
        .into());
    }
    unpacked
        .persist(&target)
        .map_err(|_| say(Text::ModuleUpdateReplaceFailed, &[]))
}
fn download_stage(root: &Path) -> Result<tempfile::TempDir, String> {
    tempfile::Builder::new()
        .prefix("dutchman-download-")
        .tempdir_in(root)
        .map_err(|_| say(Text::ModuleUpdateDownloadPrepareFailed, &[]))
}
fn future_path(path: &Path) -> Result<std::path::PathBuf, String> {
    if let Ok(path) = path.canonicalize() {
        return Ok(path);
    }
    let parent = path
        .parent()
        .ok_or_else(|| say(Text::ModuleUpdateFolderNotResolved, &[]))?;
    let name = path
        .file_name()
        .ok_or_else(|| say(Text::ModuleUpdateFolderNotResolved, &[]))?;
    Ok(future_path(parent)?.join(name))
}
fn owned_target(
    folder: &Path,
    program: &str,
    bundled: &Path,
) -> Result<std::path::PathBuf, String> {
    let folder = future_path(folder)?;
    let target = folder.join(program);
    let included_folder = bundled.parent().and_then(|p| future_path(p).ok());
    let same_program = target
        .canonicalize()
        .ok()
        .zip(bundled.canonicalize().ok())
        .is_some_and(|(a, b)| a == b);
    if included_folder.as_ref() == Some(&folder) || same_program {
        return Err(say(Text::ModuleUpdateWouldReplaceIncluded, &[]));
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn manifest() -> Manifest {
        serde_json::from_value(serde_json::json!({
            "name":"dutchman-electronics","version":"0.2.0","interface":1,
            "assets":{"x86_64-unknown-linux-gnu":{
                "file":"dutchman-electronics-0.2.0-x86_64-unknown-linux-gnu.tar.gz",
                "sha256":"a".repeat(64)
            }}
        }))
        .unwrap()
    }
    #[test]
    fn failed_installed_info_offers_repair() {
        assert!(offer(
            manifest(),
            Err("private path".into()),
            "x86_64-unknown-linux-gnu"
        )
        .unwrap()
        .is_some());
    }
    #[test]
    fn installed_suffixes_are_accepted_but_release_suffixes_are_rejected() {
        let mut m = manifest();
        m.version = "0.4.0".into();
        for v in ["0.3.0-rc.1", "0.3.0+build", "v0.3.0"] {
            assert!(m.newer(v).unwrap());
        }
        // the installed module is a candidate of the very release on offer: that release replaces it
        assert!(m.newer("0.4.0-rc.1").unwrap());
        assert!(m.newer("v0.4.0-rc.2+build").unwrap());
        assert!(!m.newer("0.4.0+build").unwrap());
        for v in ["v0.4.0", "0.4.0-rc.1", "0.4.0+build", "+0.4.0", "0.4"] {
            m.version = v.into();
            assert!(m.newer("").is_err());
        }
    }
    #[test]
    fn preparation_and_info_errors_hide_paths() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("private-missing-program");
        assert_eq!(
            downloaded_info(&missing).unwrap_err(),
            "The downloaded module could not be run. Try installing the update again."
        );
        let file = dir.path().join("private-file");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            download_stage(&file).unwrap_err(),
            "The module download could not be prepared."
        );
        let folder = file.join("modules");
        let err = install_with(
            &manifest(),
            &folder,
            "x86_64-unknown-linux-gnu",
            &|_, _, _| Err("Download must not start.".into()),
        )
        .unwrap_err();
        assert_eq!(err, "Your modules folder could not be created.");
        assert!(!folder.exists());
    }
    #[test]
    fn refused_update_does_not_create_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("not-created");
        let mut m = manifest();
        m.version = "v0.2.0".into();
        assert!(
            install_with(&m, &folder, "x86_64-unknown-linux-gnu", &|_, _, _| Err(
                "Download must not start.".into()
            ))
            .is_err()
        );
        assert!(!folder.exists());
        let bundled = folder.join("dutchman-electronics");
        assert!(owned_target(&folder, "dutchman-electronics", &bundled).is_err());
        assert!(!folder.exists());
    }
    #[test]
    fn manifest_compares_versions_and_interface() {
        let mut m = manifest();
        assert!(m.newer("0.1.0").unwrap());
        assert!(!m.newer("0.2.0").unwrap());
        assert!(!m.newer("0.3.0").unwrap());
        assert!(!m.newer("0.10.0").unwrap());
        m.interface = 2;
        assert!(m.newer("0.1.0").is_err());
    }
    #[test]
    fn module_updates_order_candidates_below_their_final_release() {
        // 0.2.0-rc.1 < 0.2.0-rc.2 < 0.2.0 < 0.2.1
        let mut m = manifest();
        m.version = "0.2.0".into();
        assert!(m.newer("0.2.0-rc.1").unwrap());
        assert!(m.newer("0.2.0-rc.2").unwrap());
        assert!(!m.newer("0.2.0").unwrap());
        assert!(!m.newer("0.2.1").unwrap());
        m.version = "0.2.1".into();
        assert!(m.newer("0.2.0").unwrap());
        assert!(m.newer("0.2.0-rc.2").unwrap());
        // a final module is never offered a candidate, and a candidate manifest is refused
        m.version = "0.2.0-rc.2".into();
        assert!(m.newer("0.2.0").is_err());
        assert!(m.newer("").is_err());
    }
    #[test]
    fn assets_follow_the_manifest_and_platform() {
        for (os, arch, env, want) in [
            ("windows", "x86_64", "msvc", "x86_64-pc-windows-msvc"),
            ("macos", "aarch64", "", "macos-universal"),
            ("linux", "x86_64", "gnu", "x86_64-unknown-linux-gnu"),
            ("linux", "aarch64", "gnu", "aarch64-unknown-linux-gnu"),
        ] {
            assert_eq!(target(os, arch, env), Some(want));
        }
        assert_eq!(target("linux", "riscv64", "gnu"), None);
        assert_eq!(target("linux", "x86_64", "musl"), None);
        assert!(manifest()
            .asset("unknown")
            .unwrap_err()
            .contains("no update"));
        assert!(manifest().asset("x86_64-unknown-linux-gnu").is_ok());
    }
    #[test]
    fn checksum_failure_keeps_user_and_bundled_files() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("archive");
        let user = dir.path().join("dutchman-electronics");
        let bundled = dir.path().join("bundled");
        std::fs::write(&archive, b"download").unwrap();
        std::fs::write(&user, b"old user").unwrap();
        std::fs::write(&bundled, b"bundle").unwrap();
        let mut m = manifest();
        m.assets.get_mut("x86_64-unknown-linux-gnu").unwrap().sha256 = "0".repeat(64);
        let result = install_with(&m, dir.path(), "x86_64-unknown-linux-gnu", &|_, _, out| {
            out.write_all(b"download").map_err(|e| e.to_string())
        });
        assert!(result.unwrap_err().contains("checksum"));
        assert_eq!(std::fs::read(&user).unwrap(), b"old user");
        assert_eq!(std::fs::read(&bundled).unwrap(), b"bundle");
    }
    #[test]
    fn zip_reads_only_the_expected_program() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("module.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let path = "dutchman-electronics-0.2.0-x86_64-pc-windows-msvc/dutchman-electronics.exe";
        zip.start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"synthetic program").unwrap();
        zip.finish().unwrap();
        assert_eq!(extract(&archive, path, true).unwrap(), b"synthetic program");
        assert!(extract(&archive, "unexpected.exe", true).is_err());
        assert!(!dir.path().join(path).exists());
    }
    #[test]
    fn atomic_replace_only_changes_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("new");
        let user = dir.path().join("dutchman-electronics");
        let bundled = dir.path().join("bundled");
        std::fs::write(&source, b"new module").unwrap();
        std::fs::write(&user, b"old module").unwrap();
        std::fs::write(&bundled, b"bundle").unwrap();
        replace(&source, &user).unwrap();
        assert_eq!(std::fs::read(&user).unwrap(), b"new module");
        assert_eq!(std::fs::read(&bundled).unwrap(), b"bundle");
        assert!(replace(&dir.path().join("missing"), &user).is_err());
        assert_eq!(std::fs::read(&user).unwrap(), b"new module");
    }

    #[test]
    fn the_module_lines_read_as_before_in_a_language_with_every_string_pending() {
        for (installed, label) in [
            (Installed::NotFound, "Electronics module: not found"),
            (
                Installed::Included("0.1.0".into()),
                "Version 0.1.0 (included)",
            ),
            (
                Installed::ModulesFolder("0.2.0".into()),
                "Version 0.2.0 (your modules folder)",
            ),
        ] {
            assert_eq!(installed.label(Locale::Pending), label);
        }
        assert_eq!(
            i18n::format(
                Locale::Pending,
                Text::ModuleUpdateAvailable,
                &[("version", "0.2.0")]
            ),
            "Version 0.2.0 is available."
        );
        assert_eq!(
            i18n::format(
                Locale::Pending,
                Text::ModuleUpdateUpdated,
                &[("version", "0.2.0")]
            ),
            "Updated to 0.2.0."
        );
        assert_eq!(
            i18n::text(Locale::Pending, Text::ModuleUpdateUpToDate),
            "Electronics module is up to date."
        );
        assert_eq!(
            i18n::text(Locale::Pending, Text::ModuleUpdateFailed),
            "The module update failed."
        );
    }

    #[test]
    fn the_module_panel_shows_its_english_buttons_in_a_language_with_every_string_pending() {
        use crate::updates::model::*;
        use egui_kittest::{kittest::Queryable, Harness};
        let mut snapshot = Snapshot {
            generation: 1,
            electronics: Some(Installed::Included("0.1.0".into())),
            ..Default::default()
        };
        snapshot.offers.insert(
            "electronics".into(),
            Offer {
                item: "electronics".into(),
                installed: "0.1.0".into(),
                version: "0.2.0".into(),
                summary: "A newer electronics module is available.".into(),
                action: Action::Releases(RELEASES.into()),
            },
        );
        let mut h = Harness::builder().build_ui(move |ui| {
            crate::updates::settings::check(ui, true, true, Locale::Pending);
            crate::updates::settings::show(
                ui,
                &snapshot,
                &Preferences::default(),
                true,
                false,
                Locale::Pending,
            );
        });
        h.run_steps(3);
        for label in [
            "0.1.0 → 0.2.0",
            "Check now",
            "Update Electronics module",
            "Skip Electronics module",
        ] {
            h.get_by_label(label);
        }
    }

    #[test]
    fn module_update_errors_keep_their_english_for_a_pending_locale() {
        let messages = [
            (
                Text::ModuleUpdateNeedsOtherDutchman,
                "This module update needs another version of Dutchman.",
            ),
            (
                Text::ModuleUpdateReleaseVersionUnsupported,
                "The module release version is not supported yet.",
            ),
            (
                Text::ModuleUpdateInstalledVersionUnsupported,
                "The installed module version is not supported yet.",
            ),
            (
                Text::ModuleUpdateAssetUnsupported,
                "The module release asset is not supported yet.",
            ),
            (
                Text::ModuleUpdateAlreadyUpToDate,
                "The electronics module is already up to date.",
            ),
            (
                Text::ModuleUpdateInstalledNotRunnable,
                "The installed module could not be run. Check for an update to repair it.",
            ),
            (
                Text::ModuleUpdateDownloadedNotRunnable,
                "The downloaded module could not be run. Try installing the update again.",
            ),
            (
                Text::ModuleUpdateDownloadMismatch,
                "The downloaded module does not match its release.",
            ),
            (
                Text::ModuleUpdateDownloadEndedEarly,
                "The module download ended early.",
            ),
            (
                Text::ModuleUpdateArchiveTooManyEntries,
                "The module archive has too many entries.",
            ),
            (
                Text::ModuleUpdateArchiveTooLarge,
                "The module archive is too large.",
            ),
            (
                Text::ModuleUpdateArchiveUnreadable,
                "The module archive could not be read.",
            ),
            (
                Text::ModuleUpdateProgramMissing,
                "The module program is missing.",
            ),
            (
                Text::ModuleUpdateProgramTooLarge,
                "The module program is too large.",
            ),
            (
                Text::ModuleUpdateProgramNotRegular,
                "The module program must be a regular file.",
            ),
            (
                Text::ModuleUpdateIncludedFolderMissing,
                "The included program folder could not be found.",
            ),
            (
                Text::ModuleUpdateFolderNotCreated,
                "Your modules folder could not be created.",
            ),
            (
                Text::ModuleUpdateFolderNotResolved,
                "Your modules folder could not be resolved.",
            ),
            (
                Text::ModuleUpdateWouldReplaceIncluded,
                "The module update would replace the included copy. Use a separate modules folder and try again.",
            ),
            (
                Text::ModuleUpdateDownloadPrepareFailed,
                "The module download could not be prepared.",
            ),
            (
                Text::ModuleUpdateStageFailed,
                "The module update could not be prepared in your modules folder.",
            ),
            (
                Text::ModuleUpdatePrepareFailed,
                "The module update could not be prepared.",
            ),
            (
                Text::ModuleUpdateWriteFailed,
                "The module update could not be written.",
            ),
            (
                Text::ModuleUpdateReplaceFailed,
                "The module could not be replaced. Close other programs using it and try again.",
            ),
        ];
        for (text, english) in &messages {
            for locale in [Locale::En, Locale::Pending] {
                assert_eq!(i18n::text(locale, *text), *english);
            }
            assert_eq!(say(*text, &[]), *english);
        }
    }
}

#[cfg(all(test, unix))]
mod install_tests {
    use super::*;
    use sha2::Digest;
    use std::io::Write;
    #[test]
    fn a_modules_link_cannot_replace_the_included_program() {
        let dir = tempfile::tempdir().unwrap();
        let included = dir.path().join("included");
        std::fs::create_dir(&included).unwrap();
        let program = included.join("dutchman-electronics");
        std::fs::write(&program, b"included module").unwrap();
        let user = dir.path().join("modules");
        std::os::unix::fs::symlink(&included, &user).unwrap();
        assert!(owned_target(&user, "dutchman-electronics", &program).is_err());
        assert_eq!(std::fs::read(&program).unwrap(), b"included module");
        let separate = dir.path().join("separate");
        std::fs::create_dir(&separate).unwrap();
        std::os::unix::fs::symlink(&program, separate.join("dutchman-electronics")).unwrap();
        assert!(owned_target(&separate, "dutchman-electronics", &program).is_err());
        assert_eq!(std::fs::read(&program).unwrap(), b"included module");
    }
    #[test]
    fn local_manifest_archive_installs_only_the_user_program() {
        let target = "x86_64-unknown-linux-gnu";
        let program =
            b"#!/bin/sh\ncase \"$0\" in */modules/.dutchman-module-*) ;; *) exit 8;; esac\necho '{\"name\":\"electronics\",\"version\":\"0.2.0\",\"interface\":1}'\n";
        let name = format!("dutchman-electronics-0.2.0-{target}/dutchman-electronics");
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let size = format!("{:011o}\0", program.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        header[148..156].fill(b' ');
        let sum: u64 = header.iter().map(|b| u64::from(*b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(&header).unwrap();
        gzip.write_all(program).unwrap();
        gzip.write_all(&vec![0; 512 - program.len()]).unwrap();
        gzip.write_all(&[0; 1024]).unwrap();
        let archive = gzip.finish().unwrap();
        let sha: String = sha2::Sha256::digest(&archive)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let m: Manifest = serde_json::from_value(serde_json::json!({
            "name":"dutchman-electronics","version":"0.2.0","interface":1,
            "assets":{"x86_64-unknown-linux-gnu":{"file":format!("dutchman-electronics-0.2.0-{target}.tar.gz"),"sha256":sha}}
        })).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("included");
        std::fs::write(&bundle, b"bundle").unwrap();
        let user = dir.path().join("modules");
        let fetch = |url: &str, _limit, out: &mut dyn Write| {
            assert_eq!(
                url,
                format!("{RELEASES}/download/v0.2.0/dutchman-electronics-0.2.0-{target}.tar.gz")
            );
            out.write_all(&archive).map_err(|e| e.to_string())
        };
        std::fs::create_dir_all(&user).unwrap();
        std::fs::write(user.join("dutchman-electronics"), b"previous copy").unwrap();
        let error = install_checked(&m, &user, target, &fetch, &|| true).unwrap_err();
        assert!(error.contains("Finish the Fusion export"));
        assert_eq!(
            std::fs::read(user.join("dutchman-electronics")).unwrap(),
            b"previous copy"
        );
        assert_eq!(std::fs::read(&bundle).unwrap(), b"bundle");
        install_with(&m, &user, target, &fetch).unwrap();
        assert_eq!(
            std::fs::read(user.join("dutchman-electronics")).unwrap(),
            program
        );
        assert_eq!(std::fs::read(&bundle).unwrap(), b"bundle");
        let fail = |_: &str, _, _: &mut dyn Write| Err("Offline. Try again later.".into());
        assert!(install_with(&m, &user, target, &fail).is_err());
        assert_eq!(
            std::fs::read(user.join("dutchman-electronics")).unwrap(),
            program
        );
        assert_eq!(std::fs::read(&bundle).unwrap(), b"bundle");
    }
}

pub(crate) fn install_offer(offer: &crate::updates::model::Offer) -> Result<(), String> {
    let crate::updates::model::Action::Install { url, sha256 } = &offer.action else {
        return Err(crate::i18n::text(
            crate::i18n::Locale::default(),
            crate::i18n::Text::UpdatesChooseModule,
        )
        .into());
    };
    let target = platform().ok_or(crate::i18n::text(
        crate::i18n::Locale::default(),
        crate::i18n::Text::UpdatesModulePlatform,
    ))?;
    let file = url.rsplit('/').next().ok_or(crate::i18n::text(
        crate::i18n::Locale::default(),
        crate::i18n::Text::UpdatesModuleDownload,
    ))?;
    let manifest = Manifest {
        name: "dutchman-electronics".into(),
        version: offer.version.clone(),
        interface: dutchman_core::module::INTERFACE,
        assets: BTreeMap::from([(
            target.into(),
            Asset {
                file: file.into(),
                sha256: sha256.clone(),
            },
        )]),
    };
    let folder = dutchman_launcher::modules_folder().ok_or(crate::i18n::text(
        crate::i18n::Locale::default(),
        crate::i18n::Text::UpdatesModuleFolder,
    ))?;
    install(&manifest, &folder)
}
