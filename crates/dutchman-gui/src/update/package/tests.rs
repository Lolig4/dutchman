use super::*;

#[test]
fn installed_locations_identify_the_actual_cask_formula_and_scoop() {
    assert_eq!(Install::detect(Path::new("/opt/homebrew/Caskroom/dutchman-convert/0.2.6/Dutchman Convert.app/Contents/MacOS/dutchman-gui")), Install::Cask("/opt/homebrew".into()));
    assert_eq!(
        Install::detect(Path::new(
            "/usr/local/Cellar/dutchman/0.2.6/bin/dutchman-gui"
        )),
        Install::Formula("/usr/local".into())
    );
    assert_eq!(
        Install::detect(Path::new(
            "C:\\Users\\Owner\\scoop\\apps\\dutchman\\0.2.6\\dutchman-gui.exe"
        )),
        Install::Scoop("C:/Users/Owner/scoop/shims".into())
    );
    assert_eq!(
        Install::detect(Path::new(
            "/tmp/Caskroom/something-else/Dutchman Convert.app"
        )),
        Install::Direct
    );
    assert_eq!(
        Install::detect(Path::new(
            "/Applications/Dutchman Convert.app/Contents/MacOS/dutchman-gui"
        )),
        Install::Direct
    );
    assert!(Install::Cask("/opt/homebrew".into())
        .command()
        .unwrap()
        .contains("--cask dutchman-cad/tap/dutchman-convert"));
}

#[test]
fn package_versions_are_bounded_stable_and_do_not_evaluate_ruby() {
    let cask = Install::Cask("/opt/homebrew".into());
    let formula = Install::Formula("/opt/homebrew".into());
    let scoop = Install::Scoop("shims".into());
    for (kind, input) in [
        (&cask, "cask \"dutchman-convert\" do\n  version \"0.2.6\"\nend"),
        (&formula, "class Dutchman < Formula\n  version '0.2.6'\nend"),
        (&formula, "url \"https://github.com/dutchman-cad/dutchman/releases/download/v0.2.6/dutchman.tar.gz\""),
        (&formula, "url \"https://github.com/dutchman-cad/dutchman/archive/refs/tags/v0.2.6.tar.gz\""),
        (&scoop, "{\"version\":\"0.2.6\",\"url\":\"unused\"}"),
    ] { assert_eq!(parse_version(kind, input.as_bytes()).unwrap(), "v0.2.6"); }
    for kind in [&cask, &formula, &scoop] {
        for garbage in [
            b"".as_slice(),
            b"garbage",
            b"\xff",
            b"version :latest",
            b"version \"0.2.6",
            b"version \"0.2.6-beta\"",
            b"{\"version\":\"nightly\"}",
            b"version \"#{system('do not run')}\"",
        ] {
            assert!(parse_version(kind, garbage).is_err());
        }
        assert!(parse_version(kind, &vec![b'x'; MAX_BYTES + 1]).is_err());
    }
}

#[test]
fn injected_command_runner_transitions_and_preserves_only_the_tail() {
    for failure in [
        None,
        Some("Command was not found"),
        Some("Exited with code 1"),
        Some("Update timed out after 15 minutes"),
    ] {
        let progress = Arc::new(Mutex::new(Progress {
            phase: Phase::Running,
            tail: VecDeque::new(),
        }));
        let state = progress.clone();
        let output: Output = Arc::new(move |line| {
            if let Ok(mut p) = state.lock() {
                p.line(line);
            }
        });
        let specs = vec![
            Spec::new("test-brew", &["update"]),
            Spec::new(
                "test-brew",
                &["upgrade", "--cask", "dutchman-cad/tap/dutchman-convert"],
            ),
        ];
        let mut calls = Vec::new();
        execute(
            &progress,
            Ok(specs),
            |spec, _, output| {
                calls.push(spec.clone());
                for n in 0..30 {
                    output(format!("output {n}"));
                }
                failure.map_or(Ok(()), |message| Err(message.to_owned()))
            },
            output,
        );
        let progress = progress.lock().unwrap();
        assert_eq!(progress.tail.len(), 12);
        assert_eq!(progress.tail.back().unwrap(), "output 29");
        match failure {
            None => {
                assert_eq!(progress.phase, Phase::Installed);
                assert_eq!(calls.len(), 2);
            }
            Some(error) => {
                assert_eq!(progress.phase, Phase::Failed(error.into()));
                assert_eq!(calls.len(), 1);
            }
        }
        assert!(Install::Cask("/opt/homebrew".into()).command().is_some());
    }
}

#[test]
fn restart_uses_stable_paths_and_argument_lists() {
    let cask = Install::Cask("/opt/homebrew".into()).restart().unwrap();
    assert_eq!(cask.program, PathBuf::from("/usr/bin/open"));
    assert_eq!(
        cask.args,
        ["-n", "/Applications/Dutchman Convert.app"].map(OsString::from)
    );
    let formula = Install::Formula("/home/linuxbrew/.linuxbrew".into())
        .restart()
        .unwrap();
    assert_eq!(
        formula.program,
        PathBuf::from("/home/linuxbrew/.linuxbrew/bin/dutchman-gui")
    );
    let scoop = Install::Scoop("C:/Users/Owner/scoop/shims".into())
        .restart()
        .unwrap();
    assert_eq!(
        scoop.program,
        PathBuf::from("C:/Users/Owner/scoop/shims/dutchman-gui.exe")
    );
    let mut upgrade = Spec::new("brew", &["upgrade", "dutchman-cad/tap/dutchman"]);
    upgrade.no_auto_update = true;
    assert!(upgrade
        .command()
        .get_envs()
        .any(|(key, value)| key == "HOMEBREW_NO_AUTO_UPDATE"
            && value == Some(std::ffi::OsStr::new("1"))));
}

#[test]
fn msi_identity_requires_both_the_user_location_and_installer_registration() {
    let local = Path::new("C:/Users/Owner Name/AppData/Local");
    let registered = Path::new("C:\\Users\\Owner Name\\AppData\\Local\\Programs\\Dutchman\\");
    let exe =
        Path::new("c:\\users\\owner name\\appdata\\local\\programs\\dutchman\\DUTCHMAN-GUI.EXE");
    assert_eq!(
        Install::detect_msi(exe, local, registered),
        Install::Msi(local.join("Programs/Dutchman"))
    );
    assert!(matches!(
        Install::detect_msi(
            Path::new(r"\\?\C:\Users\Owner Name\AppData\Local\Programs\Dutchman\dutchman-gui.exe"),
            local,
            registered
        ),
        Install::Msi(_)
    ));
    for (exe, registered) in [
        (exe, Path::new("")),
        (exe, Path::new("C:/Other/Programs/Dutchman")),
        (Path::new("C:/Downloads/dutchman-gui.exe"), registered),
        (
            Path::new("C:/Users/Other/AppData/Local/Programs/Dutchman/dutchman-gui.exe"),
            registered,
        ),
        (
            Path::new("C:/Users/Owner Name/AppData/Local/Programs/Dutchman-old/dutchman-gui.exe"),
            registered,
        ),
    ] {
        assert_eq!(Install::detect_msi(exe, local, registered), Install::Direct);
    }
}

#[test]
fn update_actions_follow_install_kind() {
    let msi = Install::Msi("C:/Local/Programs/Dutchman".into());
    assert_eq!(msi.label(), "Install (closes Dutchman)");
    for (install, action) in [
        (Install::Direct, Action::Download),
        (msi.clone(), Action::Msi),
        (Install::Zip("portable".into()), Action::Zip),
        (
            Install::AppImage("Dutchman.AppImage".into()),
            Action::AppImage,
        ),
        (Install::Scoop("shims".into()), Action::Scoop),
        (Install::Cask("brew".into()), Action::Homebrew),
        (Install::Formula("brew".into()), Action::Homebrew),
    ] {
        assert_eq!(install.action(), action);
    }
    assert_eq!(Install::Direct.label(), "Download");
    assert_eq!(Install::Zip("portable".into()).label(), "Update now");
    assert!(msi.source().is_none());
    assert!(msi.command().is_none());
    assert!(plan(&msi).is_err()); // Windows updates must use the detached helper.
    assert_eq!(
        msi.restart().unwrap().program,
        PathBuf::from("C:/Local/Programs/Dutchman/dutchman-gui.exe")
    );
    assert_eq!(Install::Scoop("shims".into()).label(), "Update with Scoop");
    assert_eq!(Install::Cask("brew".into()).label(), "Update with Homebrew");
    assert!(Install::Direct.command().is_none());
    assert!(plan(&Install::Direct).is_err());
}

#[test]
fn portable_detection_requires_all_three_release_programs() {
    let folder = tempfile::tempdir().unwrap();
    let exe = folder.path().join("dutchman-gui.exe");
    for name in ["dutchman-gui.exe", "dutchman.exe"] {
        std::fs::write(folder.path().join(name), b"program").unwrap();
    }
    assert_eq!(Install::detect_zip(&exe), Install::Direct);
    std::fs::write(folder.path().join("dutchman-mcp.exe"), b"program").unwrap();
    assert_eq!(
        Install::detect_zip(&exe),
        Install::Zip(folder.path().to_owned())
    );
}

#[test]
fn closing_is_refused_except_while_only_downloading() {
    let job = Job::new();
    assert!(!job.blocks_close(), "an idle job never blocks closing");
    job.set_phase(Phase::Running);
    assert!(job.blocks_close(), "installing work blocks closing");

    let guard = Downloading::start(&job.downloading);
    let inner = |_: &str, _: u64, _: &mut dyn std::io::Write| Ok(());
    let fetch = ending_download(&guard, &inner);
    let mut sink = Vec::new();
    assert!(job.downloading() && !job.blocks_close(), "download starts");
    fetch("https://x/dutchman.zip.sha256", 4096, &mut sink).unwrap();
    assert!(
        !job.blocks_close(),
        "still downloading between the two files"
    );
    fetch("https://x/dutchman.zip", 1 << 20, &mut sink).unwrap();
    assert!(
        job.blocks_close(),
        "verifying and installing block closing again"
    );
    drop(fetch);
    drop(guard);
    assert!(job.blocks_close());
    job.set_phase(Phase::Installed);
    assert!(!job.blocks_close());

    // A failed package fetch also ends the download phase, and a panic cannot leave it set.
    let flag = Arc::new(AtomicBool::new(false));
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = Downloading::start(&flag);
        assert!(flag.load(Ordering::SeqCst));
        panic!("worker dies mid-download");
    }));
    assert!(panicked.is_err());
    assert!(!flag.load(Ordering::SeqCst));
}

#[test]
fn install_labels_and_reasons_keep_their_english_for_a_pending_locale() {
    use crate::i18n::{self, Locale};
    const PLAIN: &[(Text, &str)] = &[
        (Text::UpdatePackageWithHomebrew, "Update with Homebrew"),
        (Text::UpdatePackageWithScoop, "Update with Scoop"),
        (
            Text::UpdatePackageInstallCloses,
            "Install (closes Dutchman)",
        ),
        (Text::UpdatePackageUpdateNow, "Update now"),
        (
            Text::UpdatePackageAppImageHelper,
            "The AppImage restarts through its own helper.",
        ),
        (
            Text::UpdatePackageDirectDownload,
            "This copy uses a direct download. Download and open the new version.",
        ),
        (
            Text::UpdatePackageMetadataTooLarge,
            "Package metadata is too large. Retry, or download the installer from dutchmancad.xyz.",
        ),
        (
            Text::UpdatePackageMetadataUnread,
            "Package metadata could not be read. Retry, or download the installer from dutchmancad.xyz.",
        ),
        (
            Text::UpdatePackageNoStableVersion,
            "No stable package version was found. Try Check now later.",
        ),
        (
            Text::UpdatePackageScoopNotFound,
            "Scoop was not found. Copy the command and run it in PowerShell.",
        ),
        (
            Text::UpdatePackageHomebrewNotFound,
            "Homebrew was not found. Copy the command and run it in a terminal.",
        ),
        (
            Text::UpdatePackageMsiNeedsClose,
            "Windows installer updates need Dutchman to close. Choose Install (closes Dutchman).",
        ),
        (
            Text::UpdatePackageScoopNeedsClose,
            "Scoop needs Dutchman to close before updating. Choose Update and restart.",
        ),
        (
            Text::UpdatePackageZipUpdateNow,
            "Choose Update now to update this portable copy.",
        ),
        (
            Text::UpdatePackageAppImageUpdateNow,
            "Choose Update now to update this AppImage.",
        ),
        (
            Text::UpdatePackageUseDownload,
            "Use Download to update this copy.",
        ),
        (
            Text::UpdatePackageStdoutUncaptured,
            "Could not capture package-manager stdout. Copy the command to retry in a terminal.",
        ),
        (
            Text::UpdatePackageStderrUncaptured,
            "Could not capture package-manager stderr. Copy the command to retry in a terminal.",
        ),
        (
            Text::UpdatePackageTimedOut,
            "The update timed out after 15 minutes. Copy the command to finish in a terminal.",
        ),
        (
            Text::UpdatePackageOutputWorkerStopped,
            "The package output worker stopped. Copy the command to retry.",
        ),
        (
            Text::UpdatePackageWorkerStopped,
            "The update worker stopped. Copy the command to retry.",
        ),
        (
            Text::UpdatePackageDownloadWorkerStopped,
            "The installer download worker stopped. Retry, or download the installer from dutchmancad.xyz.",
        ),
        (
            Text::UpdatePackageInstallerWorkerStopped,
            "The installer worker stopped. Retry, or download the installer from dutchmancad.xyz.",
        ),
        (
            Text::UpdatePackageDownloadFirst,
            "Download the installer before installing.",
        ),
    ];
    let reason = "permission denied";
    let program = "/opt/homebrew/bin/brew";
    let status = "exit status: 1";
    let values = [("reason", reason), ("program", program), ("status", status)];
    let formatted: &[(Text, String)] = &[
        (
            Text::UpdatePackageOutputUnread,
            format!("Could not read package-manager output: {reason}. Copy the command to retry in a terminal."),
        ),
        (
            Text::UpdatePackageOutputUncaptured,
            format!("Could not capture package-manager output: {reason}. Copy the command to retry in a terminal."),
        ),
        (
            Text::UpdatePackageStartFailed,
            format!("Could not start {program}: {reason}. Copy the command to retry in a terminal."),
        ),
        (
            Text::UpdatePackageExited,
            format!("{program} exited with {status}. Copy the command to retry in a terminal."),
        ),
        (
            Text::UpdatePackageWaitFailed,
            format!("Could not wait for the package manager: {reason}. Copy the command to retry in a terminal."),
        ),
        (
            Text::UpdatePackageWorkerStartFailed,
            format!("Could not start the update worker: {reason}. Copy the command to retry in a terminal."),
        ),
        (
            Text::UpdatePackageDownloadWorkerStartFailed,
            format!("Could not start the download worker: {reason}. Retry, or download the installer from dutchmancad.xyz."),
        ),
        (
            Text::UpdatePackageHelperStartFailed,
            format!("Could not start the update helper: {reason}. Open the release page to retry."),
        ),
        (
            Text::UpdatePackageRestartFailed,
            format!("Could not restart Dutchman: {reason}. Open it from its installed location."),
        ),
        (
            Text::UpdatePackageRestartWorkerStartFailed,
            format!("Could not start the restart worker: {reason}. Open Dutchman from its installed location."),
        ),
    ];
    for locale in [Locale::En, Locale::Pending] {
        for (text, english) in PLAIN {
            assert_eq!(i18n::text(locale, *text), *english, "{text:?}");
        }
        for (text, english) in formatted {
            assert_eq!(i18n::format(locale, *text, &values), *english, "{text:?}");
        }
    }
    for (text, english) in formatted {
        assert_eq!(say(*text, &values), *english, "{text:?}");
    }
}

#[test]
fn install_reasons_from_the_catalog_read_as_before() {
    assert_eq!(
        plan(&Install::Direct),
        Err("Use Download to update this copy.".to_owned())
    );
    assert_eq!(
        plan(&Install::Zip("portable".into())),
        Err("Choose Update now to update this portable copy.".to_owned())
    );
    assert_eq!(
        plan(&Install::Msi("C:/Local/Programs/Dutchman".into())),
        Err(
            "Windows installer updates need Dutchman to close. Choose Install (closes Dutchman)."
                .to_owned()
        )
    );
    assert_eq!(
        Install::Direct.restart().map(|spec| spec.program),
        Err("This copy uses a direct download. Download and open the new version.".to_owned())
    );
    let scoop = Install::Scoop("shims".into());
    assert_eq!(
        parse_version(&scoop, b"not json"),
        Err("Package metadata could not be read. Retry, or download the installer from dutchmancad.xyz.".to_owned())
    );
    assert_eq!(
        parse_version(&scoop, br#"{"version":"next"}"#),
        Err("No stable package version was found. Try Check now later.".to_owned())
    );
    let missing = Spec::new("/nonexistent/dutchman-package-manager", &["update"]);
    let error = run_command(&missing, Instant::now() + TIMEOUT, Arc::new(|_| {}))
        .expect_err("a missing program can't start");
    assert!(
        error.starts_with("Could not start /nonexistent/dutchman-package-manager: "),
        "{error}"
    );
}

#[test]
fn download_heartbeat_explains_both_steps_and_keeps_elapsed_time() {
    assert_eq!(
        download_progress_line(true, 3),
        "Downloading the update: waiting for the server… (3 seconds elapsed)."
    );
    assert_eq!(
        download_progress_line(false, 6),
        "Checking the update and getting it ready… (6 seconds elapsed)."
    );
}

#[test]
fn installer_hand_off_errors_keep_their_english_and_have_german() {
    use crate::i18n::{self, Locale};
    let reason = "Access is denied. (os error 5)";
    let values = [
        ("reason", reason),
        ("arch", "riscv64"),
        ("folder", "/home/acme/Apps"),
        ("log", "C:/Users/acme/AppData/Local/Dutchman/msi-update.log"),
        ("code", "1603"),
        ("seconds", "4"),
    ];
    let retry = "Retry, or download the installer from dutchmancad.xyz.";
    let powershell = "Copy the command to retry in PowerShell.";
    let expected: &[(Text, String)] = &[
        (Text::UpdatePackageAppImageNoVersion, "No stable AppImage version was found. Open the release page.".into()),
        (Text::UpdatePackageAppImageNoProcessor, "There is no AppImage for riscv64. Open the release page.".into()),
        (Text::UpdatePackageAppImageNoFolder, "The AppImage has no folder. Open the release page for a manual update.".into()),
        (Text::UpdatePackageAppImageWriteFailed, format!("Could not write beside the AppImage (/home/acme/Apps): {reason}. Open the release page to download the new AppImage.")),
        (Text::UpdatePackageAppImagePrepareFailed, format!("Could not prepare the update: {reason}. {retry}")),
        (Text::UpdatePackageAppImageReplaceFailed, format!("Could not replace the AppImage: {reason}. Your copy is unchanged. Open the release page to download the new AppImage.")),
        (Text::UpdatePackageAppImageNotAppImage, "This copy is not an AppImage.".into()),
        (Text::UpdatePackageAppImageRestartFailed, format!("Could not restart Dutchman: {reason}. Close it and open the updated AppImage.")),
        (Text::UpdatePackageMsiNotInstaller, format!("This copy is not installed with the Windows installer. {retry}")),
        (Text::UpdatePackageMsiPrepareFailed, format!("Could not prepare the update: {reason}. {retry}")),
        (Text::UpdatePackageMsiHelperStartFailed, format!("Could not start the installer helper: {reason}. Open the release page.")),
        (Text::UpdatePackageMsiNotFinished, "The Windows update did not finish. Read C:/Users/acme/AppData/Local/Dutchman/msi-update.log and open the release page to retry.".into()),
        (Text::UpdatePackageScoopNotScoop, "This copy is not installed with Scoop.".into()),
        (Text::UpdatePackageScoopLogFolderFailed, format!("Could not create the update log folder: {reason}. {powershell}")),
        (Text::UpdatePackageScoopHelperWriteFailed, format!("Could not write the Scoop update helper: {reason}. {powershell}")),
        (Text::UpdatePackageScoopLogCreateFailed, format!("Could not create the Scoop update log: {reason}. {powershell}")),
        (Text::UpdatePackageScoopHelperStartFailed, format!("Could not start the Scoop update helper: {reason}. {powershell}")),
        (Text::UpdatePackageScoopExited, format!("Scoop update exited with code 1603. {powershell}")),
        (Text::UpdatePackageScoopNoResult, format!("Scoop did not report a completed update. {powershell}")),
        (Text::UpdatePackageScoopLogUnread, format!("Could not read the Scoop update log: {reason}. Copy the command to retry.")),
        (Text::UpdatePackageDownloadWaiting, "Downloading the update: waiting for the server… (4 seconds elapsed).".into()),
        (Text::UpdatePackageDownloadChecking, "Checking the update and getting it ready… (4 seconds elapsed).".into()),
    ];
    for (text, english) in expected {
        assert_eq!(say(*text, &values), *english, "{text:?}");
        for locale in [Locale::En, Locale::Pending] {
            assert_eq!(i18n::format(locale, *text, &values), *english, "{text:?}");
        }
        let german = i18n::format(Locale::De, *text, &values);
        assert!(
            !german.is_empty() && german != *english,
            "{text:?}: {german}"
        );
        assert!(!german.contains('{'), "{text:?}: {german}");
    }
}

#[test]
fn button_card_headlines_preserve_reasons_and_standalone_advice() {
    let catalog: serde_json::Value =
        serde_json::from_str(include_str!("../../../locales/en.json")).unwrap();
    for (key, headline) in catalog.as_object().unwrap() {
        let Some(full_key) = key.strip_suffix("_headline") else {
            continue;
        };
        if !key.starts_with("update_package.") {
            continue;
        }
        let full = catalog
            .get(full_key)
            .unwrap()
            .as_str()
            .unwrap()
            .replace("{reason}", "Failed at C:/folder.with.dots/file")
            .replace("{program}", "brew")
            .replace("{status}", "exit status: 1");
        let headline = headline
            .as_str()
            .unwrap()
            .replace("{reason}", "Failed at C:/folder.with.dots/file")
            .replace("{program}", "brew")
            .replace("{status}", "exit status: 1");
        assert_eq!(failure_headline(&full), headline, "{key}");
        assert!(full.len() > headline.len(), "standalone advice: {key}");
    }
    let full = "Could not prepare the update: disk.full. Retry, or download the installer from dutchmancad.xyz.";
    assert_eq!(
        failure_headline(full),
        "Could not prepare the update: disk.full."
    );
    assert_eq!(
        failure_headline("An unfamiliar error. More detail."),
        "An unfamiliar error. More detail."
    );
}
