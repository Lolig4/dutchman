//! Windows release downloads: verify first, then install or replace the portable programs.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{Install, Spec};
use crate::i18n::{self, Locale, Text};
use crate::update::{version, Timeouts, RELEASES};
use crate::updates::say;

/// Largest download accepted; release ZIPs and AppImages are about 170 MB.
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
/// Largest total unpacked from an update ZIP. The three release programs alone unpack to
/// about 575 MB, so this is separate from, and larger than, the download limit.
const MAX_UNPACKED: u64 = 2 * 1024 * 1024 * 1024;
const GUIDES: [&str; 3] = ["AGENTS.md", "docs", "skills"];
const PROGRAMS: [&str; 3] = ["dutchman-gui.exe", "dutchman.exe", "dutchman-mcp.exe"];

pub(super) struct Verified {
    pub(super) folder: tempfile::TempDir,
    pub(super) path: PathBuf,
}

fn asset_url(tag: &str, extension: &str) -> Result<String, String> {
    version(tag).ok_or_else(|| say(Text::UpdatePackageReleaseNoVersion, &[]))?;
    Ok(format!(
        "{RELEASES}/download/{tag}/dutchman-{}-x86_64-pc-windows-msvc.{extension}",
        tag.trim_start_matches('v')
    ))
}

fn allowed_url(url: &str) -> bool {
    // Tests talk to a local server.
    #[cfg(test)]
    if url.starts_with("http://127.0.0.1:") {
        return true;
    }
    url.starts_with("https://github.com/dutchman-cad/dutchman-electronics/releases/")
        || url.starts_with(crate::updates::sources::lifeboat::DOWNLOADS)
        || url.starts_with(&format!("{RELEASES}/download/"))
        || [
            "release-assets.githubusercontent.com",
            "objects.githubusercontent.com",
        ]
        .iter()
        .any(|host| url.starts_with(&format!("https://{host}/")))
}

/// Said whenever GitHub cannot be reached or stops answering; the installed copy is untouched.
pub(super) fn unreachable() -> &'static str {
    i18n::text(Locale::default(), Text::UpdatePackageReleaseUnreachable)
}

/// Downloads up to this size are checksums and the like, not packages.
const SMALL_LIMIT: u64 = 64 * 1024;

/// Said when a read or write timed out or no connection could be made.
fn interrupted(detail: &dyn std::fmt::Display) -> String {
    say(
        Text::UpdatePackageReleaseInterrupted,
        &[("detail", &detail.to_string())],
    )
}

/// Said when a file for the update could not be made, written or read.
fn prepare_failed(e: impl std::fmt::Display) -> String {
    say(
        Text::UpdatePackageReleasePrepareFailed,
        &[("reason", &e.to_string())],
    )
}

fn timed_out(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    )
}

pub(crate) fn download(url: &str, limit: u64, out: &mut dyn Write) -> Result<(), String> {
    // Bound even a peer that keeps dripping bytes. Small metadata has a shorter deadline.
    let timeouts = if limit <= SMALL_LIMIT {
        Timeouts::SMALL
    } else {
        Timeouts {
            total: Some(std::time::Duration::from_secs(30 * 60)),
            ..Timeouts::DEFAULT
        }
    };
    download_with(url, limit, out, timeouts)
}

pub(super) fn download_with(
    url: &str,
    limit: u64,
    out: &mut dyn Write,
    timeouts: Timeouts,
) -> Result<(), String> {
    let deadline = timeouts
        .total
        .map(|total| std::time::Instant::now() + total);
    let mut url = url.to_owned();
    for _ in 0..6 {
        if !allowed_url(&url) {
            return Err(say(Text::UpdatePackageReleaseHostNotAllowed, &[]));
        }
        let mut step = timeouts;
        if let Some(deadline) = deadline {
            step.total = Some(
                deadline
                    .checked_duration_since(std::time::Instant::now())
                    .filter(|remaining| !remaining.is_zero())
                    .ok_or_else(|| unreachable().to_owned())?,
            );
        }
        let agent = crate::update::agent(step, 0);
        dutchman_core::activity::request(&url, "download an update");
        let response = match agent
            .get(&url)
            .set(
                "User-Agent",
                concat!("Dutchman-update-check/", env!("CARGO_PKG_VERSION")),
            )
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(code, _)) => {
                return Err(say(
                    Text::UpdatePackageReleaseRefused,
                    &[("code", &code.to_string())],
                ))
            }
            Err(ureq::Error::Transport(t)) => {
                use std::error::Error;
                // Only a failed lookup or connection and a timeout look like a block; a reset or
                // a TLS error says what it was.
                let blocked = matches!(
                    t.kind(),
                    ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed
                ) || t
                    .source()
                    .and_then(|s| s.downcast_ref::<std::io::Error>())
                    .is_some_and(timed_out);
                return Err(if blocked {
                    unreachable().to_owned()
                } else {
                    interrupted(&t)
                });
            }
        };
        if matches!(response.status(), 301 | 302 | 303 | 307 | 308) {
            url = response
                .header("Location")
                .ok_or_else(|| say(Text::UpdatePackageReleaseNoLocation, &[]))?
                .to_owned();
            continue;
        }
        if response.status() != 200 {
            return Err(say(Text::UpdatePackageReleaseNotFinished, &[]));
        }
        let mut reader = response.into_reader().take(limit + 1);
        let mut buffer = [0; 64 * 1024];
        let mut count = 0u64;
        loop {
            // A read that fails is the network; a write that fails is the disk.
            let n = reader.read(&mut buffer).map_err(|e| {
                if timed_out(&e) {
                    unreachable().to_owned()
                } else {
                    interrupted(&e)
                }
            })?;
            if n == 0 {
                break;
            }
            out.write_all(
                buffer
                    .get(..n)
                    .ok_or_else(|| say(Text::UpdatePackageReleaseDownloadUnread, &[]))?,
            )
            .map_err(prepare_failed)?;
            count += n as u64;
        }
        if count > limit {
            return Err(say(Text::UpdatePackageReleaseTooLarge, &[]));
        }
        return Ok(());
    }
    Err(say(Text::UpdatePackageReleaseTooManyRedirects, &[]))
}

fn checksum(bytes: &[u8], name: &str) -> Result<String, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| say(Text::UpdatePackageReleaseChecksumEncoding, &[]))?;
    let mut fields = text.split_whitespace();
    let hash = fields.next().unwrap_or("");
    if hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || fields.next() != Some(name)
        || fields.next().is_some()
    {
        return Err(say(Text::UpdatePackageReleaseChecksumUnread, &[]));
    }
    Ok(hash.to_ascii_lowercase())
}

pub(super) fn prepare(
    install: &Install,
    tag: &str,
    fetch: &impl Fn(&str, u64, &mut dyn Write) -> Result<(), String>,
) -> Result<Option<Verified>, String> {
    prepare_in(
        install,
        tag,
        &dutchman::diagnostics::default_folder()?,
        fetch,
    )
}

fn prepare_in(
    install: &Install,
    tag: &str,
    logs: &Path,
    fetch: &impl Fn(&str, u64, &mut dyn Write) -> Result<(), String>,
) -> Result<Option<Verified>, String> {
    let url = match install {
        Install::Msi(_) => asset_url(tag, "msi")?,
        Install::Zip(_) => asset_url(tag, "zip")?,
        Install::AppImage(_) => super::appimage::asset_url(tag, std::env::consts::ARCH)?,
        _ => return Err(say(Text::UpdatePackageReleaseNoPackage, &[])),
    };
    let name = url
        .rsplit('/')
        .next()
        .ok_or_else(|| say(Text::UpdatePackageReleaseNoFileName, &[]))?;
    std::fs::create_dir_all(logs).map_err(prepare_failed)?;
    let folder = tempfile::Builder::new()
        .prefix("windows-update-")
        .tempdir_in(logs)
        .map_err(prepare_failed)?;
    let mut hash = Vec::new();
    fetch(&format!("{url}.sha256"), 4096, &mut hash)?;
    if hash.len() > 4096 {
        return Err(say(Text::UpdatePackageReleaseChecksumTooLarge, &[]));
    }
    let expected = checksum(&hash, name)?;
    let path = folder.path().join(name);
    let mut file = std::fs::File::create(&path).map_err(prepare_failed)?;
    fetch(&url, MAX_PACKAGE, &mut file)?;
    drop(file);
    verify(&path, &expected)?;
    if let Install::AppImage(target) = install {
        super::appimage::replace(&path, target)?;
        Ok(None)
    } else if let Install::Zip(installed) = install {
        let stem = name
            .strip_suffix(".zip")
            .ok_or_else(|| say(Text::UpdatePackageZipNotZip, &[]))?;
        apply_zip(&path, stem, installed)?;
        Ok(None)
    } else {
        Ok(Some(Verified { folder, path }))
    }
}

fn apply_zip(path: &Path, stem: &str, installed: &Path) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(prepare_failed)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        say(
            Text::UpdatePackageZipOpenFailed,
            &[("reason", &e.to_string())],
        )
    })?;
    if archive.len() > 1000 {
        return Err(say(Text::UpdatePackageZipTooManyEntries, &[]));
    }
    // Stage on the destination volume so every rename stays on one filesystem.
    let stage = tempfile::Builder::new()
        .prefix("dutchman-update-")
        .tempdir_in(installed)
        .map_err(|e| {
            say(
                Text::UpdatePackageZipWriteBesideFailed,
                &[("reason", &e.to_string())],
            )
        })?;
    let mut remaining = MAX_UNPACKED;
    for name in PROGRAMS {
        if !installed.join(name).is_file() || installed.join(backup_name(name)).exists() {
            return Err(say(Text::UpdatePackageZipFolderInUse, &[]));
        }
        let mut entry = archive
            .by_name(&format!("{stem}/{name}"))
            .map_err(|_| say(Text::UpdatePackageZipMissing, &[("name", name)]))?;
        if entry.size() > remaining {
            return Err(say(Text::UpdatePackageZipTooBig, &[]));
        }
        if !entry.is_file()
            || entry.size() == 0
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
        {
            return Err(say(Text::UpdatePackageZipProgramEntry, &[]));
        }
        let expected = entry.size();
        let mut file = std::fs::File::create(stage.path().join(name)).map_err(prepare_failed)?;
        let size = std::io::copy(&mut entry.by_ref().take(remaining + 1), &mut file)
            .map_err(prepare_failed)?;
        if size != expected {
            return Err(say(Text::UpdatePackageZipProgramSize, &[]));
        }
        remaining = remaining.saturating_sub(size);
    }
    // Refresh bundled guidance along with the programs, including older portable copies
    // that did not yet contain it. Only the files the package lists are replaced, one by
    // one, so a folder of the user's own (a `docs` they made, say) keeps everything else.
    let mut guides = [false; 3];
    let mut guide_files: Vec<String> = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(prepare_failed)?;
        let name = entry.name().map_err(prepare_failed)?.into_owned();
        let Some(relative) = name.strip_prefix(&format!("{stem}/")) else {
            continue;
        };
        let selected = relative == "AGENTS.md"
            || relative.starts_with("docs/")
            || relative.starts_with("skills/");
        if !selected || entry.is_dir() {
            continue;
        }
        if relative.contains('\\')
            || Path::new(relative)
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
            || entry.size() > remaining
        {
            return Err(say(Text::UpdatePackageZipGuideEntry, &[]));
        }
        for (present, name) in guides.iter_mut().zip(GUIDES) {
            if relative == name || relative.starts_with(&format!("{name}/")) {
                *present = true;
            }
        }
        let target = stage.path().join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(prepare_failed)?;
        }
        let expected = entry.size();
        let mut file = std::fs::File::create(target).map_err(prepare_failed)?;
        let size = std::io::copy(&mut entry.by_ref().take(remaining + 1), &mut file)
            .map_err(prepare_failed)?;
        if size != expected {
            return Err(say(Text::UpdatePackageZipGuideSize, &[]));
        }
        remaining = remaining.saturating_sub(size);
        guide_files.push(relative.to_owned());
    }
    if guides.iter().any(|v| *v) && !guides.iter().all(|v| *v) {
        return Err(say(Text::UpdatePackageZipGuidesIncomplete, &[]));
    }
    let mut targets: Vec<String> = PROGRAMS.iter().map(|n| (*n).to_owned()).collect();
    if guides.iter().all(|v| *v) {
        targets.extend(guide_files);
    }
    if installed.join(STATE).exists()
        || targets
            .iter()
            .any(|name| installed.join(backup_name(name)).exists())
    {
        return Err(say(Text::UpdatePackageZipFolderInUse, &[]));
    }
    // Written before anything moves: the next start deletes exactly these backups and nothing else.
    let listed: Vec<String> = targets
        .iter()
        .filter(|name| installed.join(name).is_file())
        .map(|name| backup_name(name))
        .collect();
    std::fs::write(installed.join(STATE), listed.join("\n")).map_err(prepare_failed)?;
    let mut renamed: Vec<&str> = Vec::new();
    let mut replaced: Vec<&str> = Vec::new();
    let result = (|| {
        for name in &targets {
            if installed.join(name).is_file() {
                std::fs::rename(installed.join(name), installed.join(backup_name(name)))?;
                renamed.push(name);
            }
        }
        for name in &targets {
            let to = installed.join(name);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::rename(stage.path().join(name), to)?;
            replaced.push(name);
        }
        Ok::<_, std::io::Error>(())
    })();
    if let Err(error) = result {
        for name in replaced {
            let _ = std::fs::remove_file(installed.join(name));
        }
        let mut restore_errors = Vec::new();
        for name in renamed.into_iter().rev() {
            if let Err(e) = std::fs::rename(installed.join(backup_name(name)), installed.join(name))
            {
                restore_errors.push(format!("{name}: {e}"));
            }
        }
        if restore_errors.is_empty() {
            let _ = std::fs::remove_file(installed.join(STATE));
        }
        let reason = error.to_string();
        return Err(if restore_errors.is_empty() {
            say(
                Text::UpdatePackageZipReplaceFailedRestored,
                &[("reason", &reason)],
            )
        } else {
            say(
                Text::UpdatePackageZipReplaceFailedBackups,
                &[("reason", &reason), ("backups", &restore_errors.join("; "))],
            )
        });
    }
    Ok(())
}

/// Lists the backups of the last update, one relative path per line. Only these are ever
/// deleted, so a user's own `.old` files and folders are never touched.
const STATE: &str = ".dutchman-update-state";

/// The name a replaced file is parked under until the next start.
fn backup_name(name: &str) -> String {
    format!("{name}.dutchman-old")
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn cleanup(install: &Install) {
    let Install::Zip(folder) = install else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(folder.join(STATE)) else {
        return;
    };
    let mut kept = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let path = Path::new(line);
        let safe = line.ends_with(".dutchman-old")
            && path
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)));
        if safe && path.components().count() > 0 {
            let full = folder.join(path);
            if full.is_file() && std::fs::remove_file(&full).is_err() {
                kept.push(line);
            }
        }
    }
    if kept.is_empty() {
        let _ = std::fs::remove_file(folder.join(STATE));
    } else {
        let _ = std::fs::write(folder.join(STATE), kept.join("\n"));
    }
}

pub(super) fn restart(install: &Install) -> Result<(), String> {
    let Install::Zip(installed) = install else {
        return Err(say(Text::UpdatePackageZipNotPortable, &[]));
    };
    let folder = dutchman::diagnostics::default_folder()?;
    std::fs::create_dir_all(&folder).map_err(prepare_failed)?;
    let helper = folder.join("zip-restart.ps1");
    std::fs::write(&helper, include_str!("zip-restart.ps1")).map_err(prepare_failed)?;
    let mut spec = Spec::new(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ],
    );
    spec.args.extend([
        helper.into_os_string(),
        "-ParentProcessId".into(),
        std::process::id().to_string().into(),
        "-GuiPath".into(),
        installed.join("dutchman-gui.exe").into_os_string(),
    ]);
    spec.detached = true;
    dutchman_core::activity::launch(&mut spec.command(), super::RESTART).map_err(|e| {
        say(
            Text::UpdatePackageZipRestartFailed,
            &[("reason", &e.to_string())],
        )
    })
}

#[cfg(test)]
mod tests;

/// Verify before changing any installed file.
pub(crate) fn verify(path: &Path, expected: &str) -> Result<(), String> {
    let mut file = std::fs::File::open(path).map_err(prepare_failed)?;
    if file.metadata().map_err(prepare_failed)?.len() > MAX_PACKAGE {
        return Err(say(Text::UpdatePackageReleaseVerifyTooLarge, &[]));
    }
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buffer).map_err(prepare_failed)?;
        if n == 0 {
            break;
        }
        digest.update(
            buffer
                .get(..n)
                .ok_or_else(|| say(Text::UpdatePackageReleaseDownloadUnread, &[]))?,
        );
    }
    let actual: String = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    drop(file);
    if actual != expected {
        return Err(say(Text::UpdatePackageReleaseChecksumMismatch, &[]));
    }
    Ok(())
}
