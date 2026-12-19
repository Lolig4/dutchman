//! Startup failures use a held loopback socket, with no CAD input.
#![allow(clippy::disallowed_methods)]

use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn occupied_port_explains_how_to_choose_another() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let data = tempfile::tempdir().unwrap();
    // Check both the existing address option and the suggested port override.
    for use_port in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dutchman-web"));
        command
            .arg("--data-dir")
            .arg(data.path())
            .env_remove("DUTCHMAN_WEB_OUTPUT")
            .env_remove("DUTCHMAN_WEB_BASE_PATH")
            .env_remove("DUTCHMAN_WEB_SOLIDCRAFT")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if use_port {
            command.args([
                "--listen",
                "127.0.0.1:0",
                "--port",
                &address.port().to_string(),
            ]);
        } else {
            command.args(["--listen", &address.to_string()]);
        }
        let mut child = command.spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("web startup did not exit for an occupied port");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let output = child.wait_with_output().unwrap();
        let message = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1), "{message}");
        assert!(message.contains(&address.port().to_string()), "{message}");
        assert!(message.contains("another program uses"), "{message}");
        assert!(message.contains("--port <PORT>"), "{message}");
        assert!(!message.contains("os error"), "{message}");
        assert!(output.stdout.is_empty());
    }
}
