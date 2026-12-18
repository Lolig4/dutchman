//! Desktop notifications: Windows toasts, the macOS notification center, the freedesktop
//! notification service on Linux.

use super::engine::Notifier;

/// Shows notifications through the system.
pub struct Desktop;

impl Notifier for Desktop {
    fn notify(&self, title: &str, body: &str) {
        let (title, body) = (title.to_owned(), body.to_owned());
        // Native notification services may wait indefinitely. Never hold up a scan or Start.
        dispatch(move || show(&title, &body));
    }
}

/// Hand a picker notification to the tray, which outlives the closing window.
pub struct Relay(pub std::path::PathBuf);

impl Notifier for Relay {
    fn notify(&self, _title: &str, body: &str) {
        let pending = self.0.with_extension("notification-pending");
        if std::fs::write(&pending, body).is_ok() {
            let _ = std::fs::rename(pending, self.0.with_extension("notification"));
        }
    }
}

/// Consume a pending picker announcement once, from the persistent tray process.
pub fn drain(state: &std::path::Path, notifier: &dyn Notifier) {
    use std::io::Read;
    let path = state.with_extension("notification");
    let Ok(file) = std::fs::File::open(&path) else {
        return;
    };
    let mut body = String::new();
    let read = file.take(8192).read_to_string(&mut body);
    if std::fs::remove_file(path).is_ok() && read.is_ok() && !body.is_empty() {
        notifier.notify("Dutchman Sync", &body);
    }
}

fn show(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        // Set the identity before show(): the crate's default is the literal
        // "use_default", which LaunchServices can try to resolve interactively.
        static READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !READY.get_or_init(|| {
            // An unbundled development executable has no registered identity. Do not
            // ask LaunchServices to locate an application on the user's behalf.
            let bundled = std::env::current_exe().is_ok_and(|exe| {
                exe.ancestors().any(|path| {
                    path.file_name()
                        .is_some_and(|name| name == "Dutchman Sync.app")
                })
            });
            bundled && notify_rust::set_application("io.github.dutchman-cad.dutchman-sync").is_ok()
        }) {
            return;
        }
    }
    let mut notification = notify_rust::Notification::new();
    notification.summary(title).body(body);
    #[cfg(target_os = "linux")]
    {
        notification
            .appname(super::login::NAME)
            .icon("dutchman-sync");
    }
    #[cfg(windows)]
    {
        // Send under Dutchman Sync's own AppUserModelID, not PowerShell's (the default).
        notification.app_id(super::identity::APP_USER_MODEL_ID);
    }
    // A desktop without a notification service is not an error worth stopping for.
    if let Err(e) = notification.show() {
        eprintln!("dutchman-sync: cannot show a notification: {e}");
    }
}

fn dispatch(send: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("sync-notification".into())
        .spawn(send);
}

#[cfg(test)]
mod tests {
    #[test]
    fn picker_announcement_survives_window_and_is_consumed_once() {
        use super::super::engine::Notifier;
        struct Notes(std::sync::Mutex<Vec<String>>);
        impl Notifier for Notes {
            fn notify(&self, _: &str, body: &str) {
                self.0.lock().unwrap().push(body.into());
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("sync-state.json");
        {
            super::Relay(state.clone()).notify("Dutchman Sync", "Keeping CAD up to date");
        }
        let notes = Notes(Default::default());
        super::drain(&state, &notes);
        super::drain(&state, &notes);
        assert_eq!(*notes.0.lock().unwrap(), ["Keeping CAD up to date"]);
    }

    #[test]
    fn blocked_notification_does_not_block_caller() {
        let (release, wait) = std::sync::mpsc::channel();
        let (entered, received) = std::sync::mpsc::channel();
        super::dispatch(move || {
            entered.send(()).unwrap();
            let _ = wait.recv();
        });
        received
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        release.send(()).unwrap();
    }
}
