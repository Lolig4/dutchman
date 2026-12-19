//! The shared Sync state file: written atomically, read back whole, edited under a lock.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use dutchman::sync_state::{self, Folder, State, FILE_NAME};

#[test]
fn the_state_file_round_trips_and_updates() {
    let _integration_test = crate::parallel_test();
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("new").join(FILE_NAME);
    let mut state = State::default();
    state.folders.push(Folder::new(temp.path().join("output")));
    sync_state::write_to(&file, &state).unwrap();
    assert_eq!(sync_state::load(&file), state);
    sync_state::update_at(&file, |s| s.paused = true).unwrap();
    assert!(sync_state::read_from(&file).paused);
}

#[test]
fn a_missing_or_foreign_file_reads_as_the_empty_state() {
    let _integration_test = crate::parallel_test();
    let temp = tempfile::tempdir().unwrap();
    let existing = temp.path().join("existing.json");
    std::fs::write(&existing, b"leave this untouched").unwrap();
    assert_eq!(sync_state::load(&existing), State::default());
    assert_eq!(
        sync_state::read_from(&temp.path().join("none").join(FILE_NAME)),
        State::default()
    );
    assert_eq!(std::fs::read(&existing).unwrap(), b"leave this untouched");
}
