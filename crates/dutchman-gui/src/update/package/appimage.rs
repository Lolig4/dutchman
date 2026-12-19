//! Updating a Linux AppImage in place: the new file is downloaded and checked like the other
//! release packages (windows.rs), written beside the running one and renamed over it. Nothing
//! inside the AppImage's read-only mount is touched, and the old file stays until the rename.
#[cfg(any(target_os = "linux", test))]
use std::ffi::OsStr;
use std::path::Path;
#[cfg(any(target_os = "linux", test))]
use std::path::PathBuf;
use std::process::Stdio;

use super::{Install, Spec};
use crate::i18n::Text;
use crate::update::{version, RELEASES};
use crate::updates::say;

/// Starts the new file once this process has exited (the window closes when the restart is
/// reported); `$0` is the AppImage's path.
const WAIT_THEN_START: &str = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec "$0""#;

/// The AppImage this process runs from. `APPIMAGE` and `APPDIR` are inherited by anything
/// started from an AppImage app's terminal, so they count only when they describe this very
/// process: the file exists and is named for Dutchman, `APPDIR` is a mount of that file, and
/// the running executable lives under `APPDIR`. Anything else is not an AppImage install.
#[cfg(any(target_os = "linux", test))]
pub(super) fn detect(env: Option<&OsStr>, appdir: Option<&OsStr>, exe: &Path) -> Install {
    let (Some(image), Some(appdir)) = (env.map(PathBuf::from), appdir.map(PathBuf::from)) else {
        return Install::Direct;
    };
    // The file's own name, or (for a renamed file) the program inside it.
    let is_dutchman = |p: &Path| {
        p.file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|n| n.to_ascii_lowercase().contains("dutchman"))
    };
    let named = is_dutchman(&image) || is_dutchman(exe);
    let inside = appdir.is_absolute()
        && appdir
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|n| n.starts_with(".mount_"))
        && std::fs::canonicalize(&appdir)
            .and_then(|a| std::fs::canonicalize(exe).map(|e| e.starts_with(a)))
            .unwrap_or(false);
    if image.is_absolute() && image.is_file() && named && inside {
        Install::AppImage(image)
    } else {
        Install::Direct
    }
}

/// The release's AppImage for a processor, as the release workflow names it.
pub(super) fn asset_name(tag: &str, arch: &str) -> Result<String, String> {
    version(tag).ok_or_else(|| say(Text::UpdatePackageAppImageNoVersion, &[]))?;
    if !matches!(arch, "x86_64" | "aarch64") {
        return Err(say(
            Text::UpdatePackageAppImageNoProcessor,
            &[("arch", arch)],
        ));
    }
    Ok(format!(
        "dutchman-{}-{arch}.AppImage",
        tag.trim_start_matches('v')
    ))
}

pub(super) fn asset_url(tag: &str, arch: &str) -> Result<String, String> {
    Ok(format!(
        "{RELEASES}/download/{tag}/{}",
        asset_name(tag, arch)?
    ))
}

/// Writes the verified download beside `target`, makes it executable and renames it over
/// `target`. Any failure leaves `target` as it was.
pub(crate) fn replace(downloaded: &Path, target: &Path) -> Result<(), String> {
    let folder = target
        .parent()
        .ok_or_else(|| say(Text::UpdatePackageAppImageNoFolder, &[]))?;
    let mut stage = tempfile::Builder::new()
        .prefix(".dutchman-update-")
        .tempfile_in(folder)
        .map_err(|e| {
            say(
                Text::UpdatePackageAppImageWriteFailed,
                &[
                    ("folder", &folder.display().to_string()),
                    ("reason", &e.to_string()),
                ],
            )
        })?;
    let mut source = std::fs::File::open(downloaded).map_err(|e| {
        say(
            Text::UpdatePackageAppImagePrepareFailed,
            &[("reason", &e.to_string())],
        )
    })?;
    std::io::copy(&mut source, stage.as_file_mut()).map_err(|e| {
        say(
            Text::UpdatePackageAppImagePrepareFailed,
            &[("reason", &e.to_string())],
        )
    })?;
    stage.as_file().sync_all().map_err(|e| {
        say(
            Text::UpdatePackageAppImagePrepareFailed,
            &[("reason", &e.to_string())],
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        stage
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o755))
            .map_err(|e| {
                say(
                    Text::UpdatePackageAppImagePrepareFailed,
                    &[("reason", &e.to_string())],
                )
            })?;
    }
    stage.persist(target).map_err(|e| {
        say(
            Text::UpdatePackageAppImageReplaceFailed,
            &[("reason", &e.error.to_string())],
        )
    })?;
    Ok(())
}

pub(super) fn restart(install: &Install) -> Result<(), String> {
    let Install::AppImage(path) = install else {
        return Err(say(Text::UpdatePackageAppImageNotAppImage, &[]));
    };
    let mut spec = Spec::new("/bin/sh", &["-c", WAIT_THEN_START]);
    spec.args.extend([
        path.clone().into_os_string(),
        std::process::id().to_string().into(),
    ]);
    spec.detached = true;
    let mut command = spec.command();
    command
        .env_remove("ARGV0")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    dutchman_core::activity::launch(&mut command, super::RESTART).map_err(|e| {
        say(
            Text::UpdatePackageAppImageRestartFailed,
            &[("reason", &e.to_string())],
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_asset_is_the_release_appimage_for_the_processor() {
        assert_eq!(
            asset_name("v1.2.3", "x86_64").unwrap(),
            "dutchman-1.2.3-x86_64.AppImage"
        );
        assert_eq!(
            asset_url("v1.2.3", "aarch64").unwrap(),
            format!("{RELEASES}/download/v1.2.3/dutchman-1.2.3-aarch64.AppImage")
        );
        assert!(asset_name("v1.2.3", "riscv64").is_err());
        assert!(asset_name("1.2.3", "x86_64").is_err());
        assert!(asset_name("v1.2.3-rc.1", "x86_64").is_err());
    }

    #[test]
    fn detection_needs_this_process_to_run_from_the_named_appimage() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("Dutchman.AppImage");
        let other = folder.path().join("Other-App.AppImage");
        let mount = folder.path().join(".mount_Dutchm1x2y3");
        std::fs::create_dir_all(mount.join("usr/bin")).unwrap();
        let exe = mount.join("usr/bin/dutchman-gui");
        std::fs::write(&exe, b"x").unwrap();
        std::fs::write(&other, b"other").unwrap();
        let d = |image: Option<&Path>, dir: Option<&Path>, exe: &Path| {
            detect(image.map(Path::as_os_str), dir.map(Path::as_os_str), exe)
        };
        assert_eq!(d(None, None, &exe), Install::Direct);
        assert_eq!(d(Some(&file), Some(&mount), &exe), Install::Direct);
        std::fs::write(&file, b"old").unwrap();
        assert_eq!(
            d(Some(&file), Some(&mount), &exe),
            Install::AppImage(file.clone())
        );
        assert_eq!(d(Some(&file), None, &exe), Install::Direct);
        assert_eq!(
            detect(
                Some(OsStr::new("relative.AppImage")),
                Some(mount.as_os_str()),
                &exe
            ),
            Install::Direct
        );
    }

    #[test]
    fn an_inherited_appimage_for_another_app_is_ignored() {
        let folder = tempfile::tempdir().unwrap();
        let other = folder.path().join("Other-App.AppImage");
        std::fs::write(&other, b"other").unwrap();
        let mount = folder.path().join(".mount_Other1x2y3");
        std::fs::create_dir_all(&mount).unwrap();
        // An Arch or tarball Dutchman run from that app's terminal.
        let exe = folder.path().join("usr/bin/dutchman-gui");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"x").unwrap();
        assert_eq!(
            detect(Some(other.as_os_str()), Some(mount.as_os_str()), &exe),
            Install::Direct
        );
        // Even a Dutchman-named file does not count when the executable is outside the mount.
        let named = folder.path().join("dutchman-old.AppImage");
        std::fs::write(&named, b"x").unwrap();
        assert_eq!(
            detect(Some(named.as_os_str()), Some(mount.as_os_str()), &exe),
            Install::Direct
        );
        // A renamed AppImage still counts when the running program inside its mount is ours.
        let inside = mount.join("dutchman-gui");
        std::fs::write(&inside, b"x").unwrap();
        assert_eq!(
            detect(Some(other.as_os_str()), Some(mount.as_os_str()), &inside),
            Install::AppImage(other)
        );
    }

    #[test]
    fn replacing_swaps_the_file_and_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("Dutchman.AppImage");
        let downloaded = folder.path().join("download");
        std::fs::write(&target, b"old").unwrap();
        std::fs::write(&downloaded, b"new").unwrap();
        replace(&downloaded, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o755
            );
        }
        let names: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn a_failed_replace_keeps_the_old_file() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("Dutchman.AppImage");
        std::fs::write(&target, b"old").unwrap();
        // The download is missing, so nothing may replace the file.
        assert!(replace(&folder.path().join("missing"), &target).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        // A folder that does not exist cannot be written beside.
        let gone = folder.path().join("gone/Dutchman.AppImage");
        let error = replace(&target, &gone).unwrap_err();
        assert!(error.contains("release page"), "{error}");
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
    }
}
