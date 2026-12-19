//! Checks the archive's programs with synthetic executables, without a release build.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

fn archive(target: &str, web: bool) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir_all(dir.join("scripts")).unwrap();
    fs::write(
        dir.join("scripts/package-archive.sh"),
        include_str!("../../../../scripts/package-archive.sh"),
    )
    .unwrap();
    fs::write(
        dir.join("scripts/archive-readme.py"),
        include_str!("../../../../scripts/archive-readme.py"),
    )
    .unwrap();
    fs::write(
        dir.join("scripts/package-docs.py"),
        include_str!("../../../../scripts/package-docs.py"),
    )
    .unwrap();
    for (name, contents) in [
        (
            "AGENTS.md",
            "Contributor instructions must not be shipped.\n",
        ),
        ("assets/install/AGENTS.md", "Installed guidance fixture\n"),
        ("docs/guide.md", "Offline documentation fixture\n"),
        (
            "skills/dutchman-converting/SKILL.md",
            "Read ../../docs/guide.md.\n",
        ),
        (
            "skills/dutchman-converting/resource.txt",
            "Local skill resource\n",
        ),
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    for name in ["LICENSE", "NOTICE", "README.md"] {
        fs::write(dir.join(name), "Archive fixture\n").unwrap();
    }
    let fonts = dir.join("crates/dutchman-gui/assets/fonts");
    fs::create_dir_all(&fonts).unwrap();
    fs::write(fonts.join("licence.txt"), "Font license fixture\n").unwrap();
    let licences = dir.join("licences");
    fs::create_dir_all(&licences).unwrap();
    fs::write(
        licences.join("dependency-MIT.txt"),
        "Dependency license fixture\n",
    )
    .unwrap();
    let release = dir.join("target").join(target).join("release");
    fs::create_dir_all(&release).unwrap();
    for name in [
        "dutchman",
        "dutchman-mcp",
        "dutchman-gui",
        "dutchman-sync",
        "dutchman-web",
    ] {
        // Non-Linux fixtures deliberately omit the web program.
        if name == "dutchman-web" && !web {
            continue;
        }
        let program = release.join(name);
        let input = if name == "dutchman-mcp" {
            "read -r request\n"
        } else {
            ""
        };
        fs::write(
            &program,
            format!("#!/bin/sh\n{input}printf '%s\\n' '{{\"result\":{{}}}}'\n"),
        )
        .unwrap();
        fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let module = dir.join("electronics stub");
    let notices = module.join("THIRD-PARTY/dutchman-electronics");
    fs::create_dir_all(&notices).unwrap();
    fs::write(notices.join("LICENSE"), "Module license fixture\n").unwrap();
    let executable = module.join("dutchman-electronics");
    fs::write(&executable, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    let output = Command::new("bash")
        .arg(dir.join("scripts/package-archive.sh"))
        .env("DUTCHMAN_ELECTRONICS_DIR", &module)
        .args([target, "fixture", "test-ref"])
        .current_dir(dir.join("scripts"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listing = Command::new("tar")
        .args(["tzf", "dist/fixture.tar.gz"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(listing.status.success());
    let files = String::from_utf8(listing.stdout).unwrap();
    for name in ["dutchman", "dutchman-mcp", "dutchman-gui", "dutchman-sync"] {
        assert!(files.lines().any(|path| path == format!("fixture/{name}")));
    }
    assert_eq!(
        files.lines().any(|path| path == "fixture/dutchman-web"),
        web
    );
    assert!(files
        .lines()
        .any(|path| path == "fixture/licences/dependency-MIT.txt"));
    for name in [
        "AGENTS.md",
        "docs/guide.md",
        "skills/dutchman-converting/SKILL.md",
        "skills/dutchman-converting/resource.txt",
    ] {
        assert!(
            files.lines().any(|path| path == format!("fixture/{name}")),
            "Missing bundled guide: {name}"
        );
    }
    for (name, expected) in [
        ("dutchman-electronics", "#!/bin/sh\nexit 0\n"),
        (
            "THIRD-PARTY/dutchman-electronics/LICENSE",
            "Module license fixture\n",
        ),
    ] {
        assert!(files.lines().any(|path| path == format!("fixture/{name}")));
        let contents = Command::new("tar")
            .args(["xzOf", "dist/fixture.tar.gz", &format!("fixture/{name}")])
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(contents.status.success());
        assert_eq!(contents.stdout, expected.as_bytes());
    }
    assert_ne!(
        fs::metadata(dir.join("dist/fixture/dutchman-electronics"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0
    );
    let guide = Command::new("tar")
        .args(["xzOf", "dist/fixture.tar.gz", "fixture/AGENTS.md"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(guide.status.success());
    assert_eq!(guide.stdout, b"Installed guidance fixture\n");
    assert!(dir.join("dist/fixture.tar.gz.sha256").is_file());
}

#[test]
fn linux_archives_include_the_web_server() {
    for target in ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"] {
        archive(target, true);
    }
}

#[test]
fn macos_archives_keep_their_existing_programs() {
    archive("aarch64-apple-darwin", false);
}
