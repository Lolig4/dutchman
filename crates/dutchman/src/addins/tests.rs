use super::*;
use std::collections::BTreeMap;

/// Serves fixed bodies by URL and records what was asked for.
struct Fake {
    bodies: BTreeMap<String, Vec<u8>>,
}

impl Fetch for Fake {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, String> {
        let body = self
            .bodies
            .get(url)
            .cloned()
            .ok_or("the server answered 404")?;
        if body.len() as u64 > limit {
            return Err("the file is larger than expected".into());
        }
        Ok(body)
    }
}

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o644);
    for (name, bytes) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

const TAG: &str = "v0.2.0-preview.1";

fn fusion_zip() -> Vec<u8> {
    let top = "dutchman-export-fusion-0.2.0-preview.1-macos";
    let files: Vec<(String, &[u8])> = vec![
        (format!("{top}/bin/dutchman-export-fusion"), &b"program"[..]),
        (format!("{top}/README.md"), &b"readme"[..]),
        (
            format!("{top}/DutchmanExport/DutchmanExport.manifest"),
            &br#"{"version": "0.2.0"}"#[..],
        ),
        (
            format!("{top}/DutchmanExport/DutchmanExport.py"),
            &b"run()"[..],
        ),
        (
            format!("{top}/DutchmanExport/extract/model.py"),
            &b"model"[..],
        ),
    ];
    let named: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (n.as_str(), *b)).collect();
    zip_of(&named)
}

/// A release listing with one draft (skipped) and one release carrying `zip` for `platform`.
fn release(program: Program, platform: &str, zip: &[u8], digest: Option<String>) -> Fake {
    let repo = program.repository();
    let name = format!("{repo}-0.2.0-preview.1-{platform}.zip");
    let list = json!([
        {"tag_name": "v9.0.0", "draft": true, "assets": [{"name": "SHA256SUMS"}]},
        {"tag_name": TAG, "draft": false, "prerelease": true,
         "assets": [{"name": name}, {"name": "SHA256SUMS"}]},
    ]);
    let sums = format!(
        "{}  {name}\n0000  other.zip\n",
        digest.unwrap_or_else(|| sha256(zip))
    );
    let downloads = format!("https://github.com/dutchman-cad/{repo}/releases/download/{TAG}/");
    Fake {
        bodies: BTreeMap::from([
            (
                format!("https://api.github.com/repos/dutchman-cad/{repo}/releases?per_page=20"),
                list.to_string().into_bytes(),
            ),
            (format!("{downloads}SHA256SUMS"), sums.into_bytes()),
            (format!("{downloads}{name}"), zip.to_vec()),
        ]),
    }
}

fn fusion_places(root: &Path) -> Places {
    Places {
        fusion_addins: Some(root.join("API/AddIns")),
        platform: Some("macos"),
        ..Places::default()
    }
}

#[test]
fn fusion_states_follow_its_folders() {
    let dir = tempfile::tempdir().unwrap();
    let places = fusion_places(dir.path());
    assert_eq!(status(Program::Fusion, &places), State::ProgramNotFound);
    std::fs::create_dir_all(dir.path().join("API")).unwrap();
    assert_eq!(status(Program::Fusion, &places), State::NotInstalled);
    let folder = dir.path().join("API/AddIns/DutchmanExport");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("DutchmanExport.manifest"),
        r#"{"version": "0.1.0"}"#,
    )
    .unwrap();
    assert_eq!(
        status(Program::Fusion, &places),
        State::Installed {
            version: Some("0.1.0".into())
        }
    );
    let linux = Places {
        platform: Some("linux"),
        ..places
    };
    assert_eq!(status(Program::Fusion, &linux), State::NotAvailable);
    assert_eq!(status(Program::Inventor, &linux), State::NotAvailable);
}

#[test]
fn installing_fusion_writes_the_add_in_and_program_and_records_the_release() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("API")).unwrap();
    let places = fusion_places(dir.path());
    let zip = fusion_zip();
    let fake = release(Program::Fusion, "macos", &zip, None);
    let done = install(Program::Fusion, &places, &fake).unwrap();
    let folder = dir.path().join("API/AddIns/DutchmanExport");
    assert_eq!(done.folder, folder);
    assert_eq!(done.release, "0.2.0-preview.1");
    assert_eq!(
        std::fs::read(folder.join("DutchmanExport.py")).unwrap(),
        b"run()"
    );
    assert!(folder.join("extract/model.py").is_file());
    assert_eq!(
        std::fs::read(folder.join("bin/dutchman-export-fusion")).unwrap(),
        b"program"
    );
    assert!(!folder.join("README.md").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(folder.join("bin/dutchman-export-fusion"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);
    }
    assert_eq!(
        status(Program::Fusion, &places),
        State::Installed {
            version: Some("0.2.0-preview.1".into())
        }
    );
    // Installing again replaces the folder, and leaves no staging copies.
    std::fs::write(folder.join("stale.py"), b"old").unwrap();
    install(Program::Fusion, &places, &fake).unwrap();
    assert!(!folder.join("stale.py").exists());
    let left: Vec<_> = std::fs::read_dir(dir.path().join("API/AddIns"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["DutchmanExport"]);
}

#[test]
fn a_download_that_does_not_match_its_checksum_installs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("API")).unwrap();
    let places = fusion_places(dir.path());
    let fake = release(
        Program::Fusion,
        "macos",
        &fusion_zip(),
        Some("ab".repeat(32)),
    );
    assert_eq!(
        install(Program::Fusion, &places, &fake),
        Err(Problem::Checksum)
    );
    assert!(!dir.path().join("API/AddIns/DutchmanExport").exists());
    assert_eq!(status(Program::Fusion, &places), State::NotInstalled);
}

#[test]
fn a_zip_without_the_add_in_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("API")).unwrap();
    let places = fusion_places(dir.path());
    let zip = zip_of(&[("top/README.md", &b"readme"[..])]);
    let fake = release(Program::Fusion, "macos", &zip, None);
    assert!(matches!(
        install(Program::Fusion, &places, &fake),
        Err(Problem::Package(_))
    ));
    assert!(!dir.path().join("API/AddIns/DutchmanExport").exists());
}

#[test]
fn a_zip_path_outside_its_folder_is_refused() {
    let zip = zip_of(&[("top/../../outside.py", &b"x"[..])]);
    assert!(matches!(unpack(&zip), Err(Problem::Package(_))));
}

#[test]
fn a_missing_program_or_release_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let places = fusion_places(dir.path());
    let fake = release(Program::Fusion, "macos", &fusion_zip(), None);
    assert_eq!(
        install(Program::Fusion, &places, &fake),
        Err(Problem::ProgramNotFound)
    );
    std::fs::create_dir_all(dir.path().join("API")).unwrap();
    let windows_only = release(Program::Fusion, "windows", &fusion_zip(), None);
    assert_eq!(
        install(Program::Fusion, &places, &windows_only),
        Err(Problem::NoRelease)
    );
}

#[test]
fn a_staging_copy_left_by_an_earlier_install_is_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let addins = dir.path().join("AddIns");
    let folder = addins.join("DutchmanExport");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("DutchmanExport.manifest"), "{}").unwrap();
    let release = Release {
        tag: TAG.into(),
        url: String::new(),
        sha256: String::new(),
    };
    let files = unpack(&fusion_zip()).unwrap();
    std::fs::create_dir_all(addins.join(".DutchmanExport-old/blocker")).unwrap();
    // An interrupted earlier install left its set-aside copy; it is cleared, and the add-in replaced.
    install_fusion(&addins, &files, &release).unwrap();
    assert!(folder.join("DutchmanExport.py").is_file());
    assert!(!addins.join(".DutchmanExport-old").exists());
}

#[test]
fn inventor_states_follow_its_folders() {
    let dir = tempfile::tempdir().unwrap();
    let places = Places {
        inventor_settings: Some(dir.path().join("Roaming/Autodesk")),
        inventor_programs: Some(dir.path().join("Programs/Autodesk")),
        platform: Some("windows"),
        ..Places::default()
    };
    assert_eq!(status(Program::Inventor, &places), State::ProgramNotFound);
    std::fs::create_dir_all(dir.path().join("Programs/Autodesk/Inventor 2024")).unwrap();
    std::fs::create_dir_all(dir.path().join("Programs/Autodesk/Inventor View 2024")).unwrap();
    assert_eq!(status(Program::Inventor, &places), State::NotInstalled);
    let folder = dir
        .path()
        .join("Roaming/Autodesk/Inventor 2024/Addins/DutchmanExport");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("dutchman-export-inventor.dll"), b"dll").unwrap();
    assert_eq!(
        status(Program::Inventor, &places),
        State::Installed { version: None }
    );
    std::fs::write(folder.join(MARKER), r#"{"release": "v0.1.0-preview.2"}"#).unwrap();
    assert_eq!(
        status(Program::Inventor, &places),
        State::Installed {
            version: Some("0.1.0-preview.2".into())
        }
    );
    let mac = Places {
        platform: Some("macos"),
        ..places
    };
    assert_eq!(status(Program::Inventor, &mac), State::NotAvailable);
}

#[test]
fn the_newest_release_with_a_zip_for_this_computer_is_chosen() {
    let fake = release(Program::Inventor, "windows", b"zip", None);
    let found = latest(Program::Inventor, "windows", &fake).unwrap();
    assert_eq!(found.tag, TAG);
    assert_eq!(
        found.url,
        format!(
            "https://github.com/dutchman-cad/dutchman-export-inventor/releases/download/{TAG}/dutchman-export-inventor-0.2.0-preview.1-windows.zip"
        )
    );
    assert_eq!(found.sha256, sha256(b"zip"));
}

#[test]
fn only_github_addresses_are_downloaded() {
    assert!(allowed("https://github.com/dutchman-cad/x/releases/download/v1/a.zip").is_ok());
    assert!(allowed("https://objects.githubusercontent.com/a").is_ok());
    assert!(allowed("http://github.com/a").is_err());
    assert!(allowed("https://example.com/a").is_err());
}

#[test]
fn the_command_reports_states_and_installs_as_json() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("API")).unwrap();
    let places = fusion_places(dir.path());
    let fake = release(Program::Fusion, "macos", &fusion_zip(), None);
    let mut out = Vec::new();
    let status_command = Command {
        action: Action::Status { program: None },
        json: true,
    };
    assert!(run_with(&status_command, &places, &fake, &mut out).unwrap());
    let value: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(value["schema"], SCHEMA);
    assert_eq!(value["addins"][0]["program"], "fusion");
    assert_eq!(value["addins"][0]["state"], "not_installed");
    assert_eq!(value["addins"][1]["state"], "not_available");
    let mut out = Vec::new();
    let install_command = Command {
        action: Action::Install {
            program: Program::Fusion,
        },
        json: true,
    };
    assert!(run_with(&install_command, &places, &fake, &mut out).unwrap());
    let value: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["version"], "0.2.0-preview.1");
    assert_eq!(value["next_step"], Program::Fusion.next_step());
    let mut out = Vec::new();
    let text = Command {
        action: Action::Status {
            program: Some(Program::Fusion),
        },
        json: false,
    };
    run_with(&text, &places, &fake, &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Fusion add-in: installed (0.2.0-preview.1)\n"
    );
}

#[test]
fn release_versions_order_like_semantic_versions() {
    let order = [
        "v0.1.0-preview.2",
        "v0.1.0-preview.9",
        "v0.1.0-preview.10",
        "v0.1.0-rc.1",
        "v0.1.0",
        "v0.1.1",
        "v0.10.0",
    ];
    for pair in order.windows(2) {
        let older = version_key(pair[0]).unwrap();
        let newer = version_key(pair[1]).unwrap();
        assert!(
            newer > older,
            "{} should be newer than {}",
            pair[1],
            pair[0]
        );
    }
    assert!(version_key("nightly").is_none());
    assert!(version_key("v1.2").is_none());
}

#[test]
fn latest_takes_the_highest_version_not_the_first_listed() {
    let repo = Program::Fusion.repository();
    let platform = "windows";
    let release = |tag: &str| {
        let name = format!("{repo}-{}-{platform}.zip", tag.trim_start_matches('v'));
        json!({"tag_name": tag, "draft": false, "prerelease": true,
               "assets": [{"name": name}, {"name": "SHA256SUMS"}]})
    };
    // GitHub's own order: preview.10 listed after preview.9 and preview.6.
    let list = json!([
        release("v0.1.0-preview.9"),
        release("v0.1.0-preview.6"),
        release("v0.1.0-preview.10"),
        release("v0.1.0-preview.5"),
    ]);
    let newest = "v0.1.0-preview.10";
    let name = format!("{repo}-0.1.0-preview.10-{platform}.zip");
    let downloads = format!("https://github.com/dutchman-cad/{repo}/releases/download/{newest}/");
    let fake = Fake {
        bodies: BTreeMap::from([
            (
                format!("https://api.github.com/repos/dutchman-cad/{repo}/releases?per_page=20"),
                list.to_string().into_bytes(),
            ),
            (
                format!("{downloads}SHA256SUMS"),
                format!("abcd  {name}\n").into_bytes(),
            ),
        ]),
    };
    let found = latest(Program::Fusion, platform, &fake).unwrap();
    assert_eq!(found.tag, newest);
    assert_eq!(found.url, format!("{downloads}{name}"));
    assert_eq!(found.sha256, "abcd");
}
