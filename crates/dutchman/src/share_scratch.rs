//! CLI share downloads need cleanup even when an intentional exit bypasses destructors.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

pub(super) fn install_handler() -> Result<(), String> {
    static HANDLER: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    HANDLER
        .get_or_init(|| {
            ctrlc::set_handler(|| {
                if let Some(stop) = crate::shutdown::graceful_flag() {
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
                dutchman_core::safe_output::cancel_pending();
                if let Ok(message) = BATCH_RESUME.lock() {
                    if let Some(message) = message.as_ref() {
                        eprintln!("dutchman: {message}");
                    }
                }
                exit(i32::from(crate::exit_codes::CANCELLED));
            })
            .map_err(|error| format!("Cannot listen for cancellation: {error}. Retry the command."))
        })
        .clone()
}

static BATCH_RESUME: Mutex<Option<String>> = Mutex::new(None);

/// Keep interruption guidance active only while the CLI batch command runs.
pub(super) struct BatchResume;

impl BatchResume {
    pub(super) fn new(journal: Option<&Path>) -> Self {
        let message = if journal.is_some() {
            "Conversion interrupted. Finished outputs and journal entries are kept. Run the same convert-all command again with the same --journal path to resume."
        } else {
            "Conversion interrupted. Finished outputs are kept. Run the same convert-all command again to retry; without --journal, finished files are converted again. Use --journal FILE to resume future batches."
        };
        if let Ok(mut active) = BATCH_RESUME.lock() {
            *active = Some(message.into());
        }
        Self
    }
}

impl Drop for BatchResume {
    fn drop(&mut self) {
        if let Ok(mut active) = BATCH_RESUME.lock() {
            *active = None;
        }
    }
}

static ACTIVE: Mutex<Option<PathBuf>> = Mutex::new(None);

pub(super) struct Scratch(tempfile::TempDir);

impl Scratch {
    pub(super) fn new() -> Result<Self, String> {
        install_handler()?;
        let mut active = ACTIVE.lock().unwrap_or_else(|error| error.into_inner());
        let folder = tempfile::Builder::new()
            .prefix("dutchman-share-cli-")
            .tempdir()
            .map_err(|_| {
                "Cannot create a temporary download folder. Check free disk space.".to_owned()
            })?;
        *active = Some(folder.path().to_path_buf());
        Ok(Self(folder))
    }

    pub(super) fn path(&self) -> &Path {
        self.0.path()
    }
}

/// Also used before broken-pipe and memory-refusal exits. Only the private scratch root
/// is registered here; converted outputs are never owned by this cleanup path.
pub(super) fn cleanup() {
    let mut active = ACTIVE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(path) = active.as_ref() {
        // Keep the path registered if removal fails, so Drop can retry it.
        if std::fs::remove_dir_all(path).is_ok() || !path.exists() {
            *active = None;
        }
    }
}

pub(super) fn exit(code: i32) -> ! {
    cleanup();
    std::process::exit(code)
}

impl Drop for Scratch {
    fn drop(&mut self) {
        cleanup();
        // TempDir's destructor is the final backstop, including after a failed removal.
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod cancellation_contract {
    #[test]
    fn interrupted_writer_child() {
        let Some(folder) = std::env::var_os("DUTCHMAN_SIGNAL_TEST_DIR") else {
            return;
        };
        super::install_handler().unwrap();
        let folder = std::path::PathBuf::from(folder);
        let _ = dutchman_core::safe_output::write_with(&folder.join("output.sc"), false, |file| {
            use std::io::Write;
            file.write_all(b"partial container")?;
            std::fs::write(folder.join("ready"), b"ready")?;
            loop {
                std::thread::park();
            }
        });
    }

    #[test]
    fn unix_signals_remove_pending_output() {
        for signal in ["-TERM", "-INT"] {
            let folder = tempfile::tempdir().unwrap();
            let mut child = dutchman_core::background_command(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "share_scratch::cancellation_contract::interrupted_writer_child",
                ])
                .env("DUTCHMAN_SIGNAL_TEST_DIR", folder.path())
                .spawn()
                .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !folder.path().join("ready").exists() {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("writer did not become ready");
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(dutchman_core::background_command("kill")
                .args([signal, &child.id().to_string()])
                .status()
                .unwrap()
                .success());
            assert_eq!(child.wait().unwrap().code(), Some(130));
            assert!(!folder.path().join("output.sc").exists());
            assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        }
    }
}
