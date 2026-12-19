//! Hidden state is unique to each child; visible design and output paths stay neutral.
// This shared test helper previously inherited these allowances from its callers.
#![allow(
    clippy::disallowed_methods,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::path::PathBuf;

pub struct State(tempfile::TempDir, tempfile::TempDir);

impl State {
    pub fn new() -> Self {
        std::fs::create_dir_all("/tmp/demo").unwrap();
        Self(
            tempfile::tempdir().unwrap(),
            tempfile::Builder::new()
                .prefix("screenshot-")
                .tempdir_in("/tmp/demo")
                .unwrap(),
        )
    }

    pub fn env(&self) -> Vec<(&'static str, PathBuf)> {
        let root = self.0.path();
        [
            ("HOME", PathBuf::from("/tmp/demo")),
            ("DUTCHMAN_SCREENSHOT_DEMO", self.1.path().to_path_buf()),
            ("XDG_CONFIG_HOME", root.join("config")),
            ("XDG_DATA_HOME", root.join("data")),
            ("XDG_STATE_HOME", root.join("state")),
            ("XDG_CACHE_HOME", root.join("cache")),
            ("LOCALAPPDATA", root.join("local")),
            ("APPDATA", root.join("roaming")),
            ("DUTCHMAN_USER_DIR", root.join("user")),
            ("DUTCHMAN_SYNC_STATE", root.join("sync-state.json")),
        ]
        .into_iter()
        .collect()
    }
}

/// All visible fixture paths are neutral, even when screenshots run in parallel.
pub fn demo() -> PathBuf {
    std::env::var_os("DUTCHMAN_SCREENSHOT_DEMO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/demo"))
}

// The app keeps the first diagnostics folder for the whole process. Normal tests
// agree on a folder that outlives individual tests and their TempDirs.
pub fn isolate_diagnostics() {
    static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let folder = FOLDER.get_or_init(|| {
        std::env::temp_dir().join(format!(
            "dutchman-gui-test-diagnostics-{}",
            std::process::id()
        ))
    });
    dutchman_gui::set_diagnostics_folder(folder.clone());
}
