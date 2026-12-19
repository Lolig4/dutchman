//! Keep new background processes from flashing a console on Windows.
use std::path::Path;

fn violations(source: &str, allow_helper: bool) -> Vec<usize> {
    let mut previous = "";
    let mut helper = false;
    let mut found = Vec::new();
    for (index, line) in source.lines().enumerate() {
        // Only the shared constructors may create a raw Command.
        if allow_helper
            && (line.starts_with("pub fn background_command_with_flags(")
                || line.starts_with("pub fn visible_command("))
        {
            helper = true;
        }
        if line.contains("Command::new(")
            && !line.contains("clap::Command::new(")
            && !helper
            && !previous.starts_with("// visible:")
            && !previous.starts_with("// not windows")
        {
            found.push(index + 1);
        }
        if helper && line == "}" {
            helper = false;
        }
        if !line.trim().is_empty() {
            previous = line.trim();
        }
    }
    found
}

fn walk(path: &Path, root: &Path, failures: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(path)? {
        let path = entry?.path();
        if path.is_dir() {
            walk(&path, root, failures)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let source = std::fs::read_to_string(&path)?;
            for line in violations(&source, path.ends_with("dutchman-launcher/src/lib.rs")) {
                failures.push(format!(
                    "{}:{line}",
                    path.strip_prefix(root).unwrap_or(&path).display()
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn background_commands_use_shared_helper() -> std::io::Result<()> {
    let _integration_test = crate::parallel_test();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(root.join("crates"))? {
        let src = entry?.path().join("src");
        if src.is_dir() {
            walk(&src, &root, &mut failures)?;
        }
    }
    assert!(
        failures.is_empty(),
        "Use background_command or explain visibility:\n{}",
        failures.join("\n")
    );
    Ok(())
}

#[test]
fn guard_rejects_unmarked_commands() {
    let _integration_test = crate::parallel_test();
    assert_eq!(
        violations("let c = Command::new(\"tool\");", false),
        vec![1]
    );
    assert_eq!(
        violations("let c = std::process::Command::new(\"tool\");", false),
        vec![1]
    );
    assert!(violations(
        "// visible: Open the requested app.\n\nCommand::new(\"app\");",
        false
    )
    .is_empty());
    assert!(violations("// not windows: Unix only.\nCommand::new(\"open\");", false).is_empty());
}
