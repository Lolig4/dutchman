//! Check embedded CLI strings as well as optional front-end source strings offline.
// The checker is a Python script; a test may start it directly.
#![allow(clippy::disallowed_methods, clippy::expect_used)]

#[test]
fn help_and_message_docs_links_resolve() {
    let _integration_test = crate::parallel_test();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .arg(root.join("scripts/check-help-links.py"))
        .arg("--binary")
        .arg(env!("CARGO_BIN_EXE_dutchman"))
        .output()
        .expect("run the offline documentation link checker");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
