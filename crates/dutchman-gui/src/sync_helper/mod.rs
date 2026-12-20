//! Dutchman Sync: the small background helper that keeps converted designs up to date with
//! their source files. It is the `dutchman-sync` program; the code lives here so it can be
//! tested.
//!
//! - [`engine`] runs `dutchman::sync::watch` for every folder the shared state turns on.
//! - [`controller`] is the loop behind the tray menu.
//! - [`tray`] is the icon and menu; [`notify`] the desktop notifications.
//! - [`identity`] is its Windows AppUserModelID (toast sender).
//! - [`instance`] keeps it to one copy; [`login`] writes the start-at-login entry.
//! - [`window`] is the first-run window; [`app`] puts it all together.
//!
//! What the app, the tray and this program agree on is the shared state file,
//! [`dutchman::sync_state`].

pub mod app;
pub mod controller;
pub mod engine;
pub mod icon;
pub mod identity;
pub mod instance;
pub mod login;
pub mod notify;
pub mod tray;
pub mod window;

use crate::i18n::{self, Locale, Text};

/// A Sync startup or engine error from the catalog, in English for now.
pub(crate) fn say(text: Text, values: &[(&str, &str)]) -> String {
    i18n::format(Locale::default(), text, values)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Values = &'static [(&'static str, &'static str)];

    #[test]
    fn the_startup_and_engine_errors_keep_their_english_and_have_german() {
        let cases: [(Text, Values, &str); 8] = [
            (
                Text::SyncStartupNoProgram,
                &[("reason", "access denied")],
                "cannot find the program: access denied",
            ),
            (
                Text::SyncStartupNoConfigFolder,
                &[],
                "cannot find the per-user config folder",
            ),
            (
                Text::SyncStartupNoStateFolder,
                &[],
                "the state file has no folder",
            ),
            (
                Text::SyncStartupAlreadyRunning,
                &[("reason", "access denied")],
                "cannot tell whether Dutchman Sync is already running: access denied",
            ),
            (
                Text::SyncStartupSecondLaunch,
                &[("reason", "address in use")],
                "cannot listen for a second launch: address in use",
            ),
            (
                Text::SyncStartupWindow,
                &[("reason", "no renderer")],
                "cannot open the window: no renderer",
            ),
            (
                Text::SyncEngineOutputFolder,
                &[("reason", "access denied")],
                "cannot create the output folder: access denied",
            ),
            (
                Text::SyncEngineConverter,
                &[("reason", "no such file")],
                "cannot start the converter: no such file",
            ),
        ];
        for (text, values, english) in cases {
            assert_eq!(say(text, values), english);
            let german = i18n::format(Locale::De, text, values);
            assert_ne!(german, english, "{text:?} has no German");
            for (_, value) in values {
                assert!(german.contains(value), "{german}");
            }
        }
    }
}
