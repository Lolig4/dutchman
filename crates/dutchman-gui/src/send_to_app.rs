//! The design actions offered when SolidCraft sends a design to Dutchman.
use eframe::egui;
use std::borrow::Cow;
use std::path::PathBuf;

use crate::i18n::{self, Locale, Text};

pub struct Design {
    pub path: PathBuf,
    pub entry: Option<dutchman::sync::Entry>,
    message: Message,
    evidence: Option<Evidence>,
    focus_pending: bool,
    update: Option<std::sync::mpsc::Receiver<Message>>,
    locale: Locale,
}
#[derive(PartialEq, Eq)]
pub enum Action {
    Close,
    Options,
    FetchAgain,
    Report,
}

/// What the dialog says about the design, drawn in the dialog's language.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Message {
    UpToDate,
    SourceChanged,
    InputMissing,
    InputChanged,
    Unavailable,
    NotMade,
    DesignUnreadable,
    DesignNotSupported,
    /// The source isn't where the link record says; both paths are shown.
    Missing {
        source: String,
        record: String,
    },
    Checking,
    /// Text from the sync engine or the system, which stays English for now.
    Plain(String),
}

impl Message {
    fn text(&self, locale: Locale) -> Cow<'_, str> {
        let id = match self {
            Self::UpToDate => Text::SendToAppStatusUpToDate,
            Self::SourceChanged => Text::SendToAppSourceChanged,
            Self::InputMissing => Text::SendToAppInputMissing,
            Self::InputChanged => Text::SendToAppInputChanged,
            Self::Unavailable => Text::SendToAppSourceUnavailable,
            Self::NotMade => Text::SendToAppNotMadeExplained,
            Self::DesignUnreadable => Text::SendToAppDesignUnreadable,
            Self::DesignNotSupported => Text::SendToAppDesignNotSupported,
            Self::Checking => Text::SendToAppChecking,
            Self::Missing { source, record } => {
                return Cow::Owned(i18n::format(
                    locale,
                    Text::SendToAppSourceMissing,
                    &[("source", source), ("record", record)],
                ));
            }
            Self::Plain(text) => return Cow::Borrowed(text),
        };
        Cow::Borrowed(i18n::text(locale, id))
    }
}

/// When the source was saved and the design converted, already formatted as dates.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Evidence {
    /// Set only when the source changed after the conversion.
    saved: Option<String>,
    converted: String,
}

impl Evidence {
    fn text(&self, locale: Locale) -> String {
        match &self.saved {
            Some(saved) => i18n::format(
                locale,
                Text::SendToAppEvidenceChanged,
                &[("saved", saved), ("converted", &self.converted)],
            ),
            None => i18n::format(
                locale,
                Text::SendToAppEvidence,
                &[("converted", &self.converted)],
            ),
        }
    }
}

impl Design {
    pub fn open(path: PathBuf) -> Self {
        Self::open_with_time_formatter(path, local_time)
    }
    /// Inject date formatting for deterministic UI tests.
    pub fn open_with_time_formatter(
        path: PathBuf,
        format: impl Fn(&str) -> Option<String>,
    ) -> Self {
        let mut folders = dutchman::sync_state::read()
            .folders
            .into_iter()
            .map(|f| f.output)
            .collect::<Vec<_>>();
        folders.extend(dutchman::from_solidcraft::remembered_folders());
        folders.sort();
        folders.dedup();
        let problem = check_design(&path).err();
        let entry = if problem.is_none() {
            dutchman::from_solidcraft::lookup(&path, &folders)
        } else {
            None
        };
        let message = match entry.as_ref() {
            Some(entry) => match entry.status {
                dutchman::sync::ScanStatus::Current => Message::UpToDate,
                dutchman::sync::ScanStatus::Changed => match &entry.input_change {
                    None => Message::SourceChanged,
                    Some(change) if change.missing => Message::InputMissing,
                    Some(_) => Message::InputChanged,
                },
                dutchman::sync::ScanStatus::Onshape => {
                    Message::Plain(dutchman::sync::ONSHAPE_STATUS.to_owned())
                }
                dutchman::sync::ScanStatus::Missing => Message::Missing {
                    source: entry.source.display().to_string(),
                    record: entry.record.display().to_string(),
                },
                _ => Message::Unavailable,
            },
            None => problem.unwrap_or(Message::NotMade),
        };
        let evidence = entry.as_ref().and_then(|entry| evidence(entry, &format));
        Self {
            evidence,
            focus_pending: true,
            path,
            entry,
            message,
            update: None,
            locale: Locale::default(),
        }
    }
    pub fn ui(&mut self, ctx: &egui::Context) -> Option<Action> {
        if let Some(receiver) = &self.update {
            if let Ok(message) = receiver.try_recv() {
                if message == Message::UpToDate {
                    let refreshed = Self::open(self.path.clone());
                    self.entry = refreshed.entry;
                    self.evidence = refreshed.evidence;
                }
                self.message = message;
                self.update = None;
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let locale = self.locale;
        let t = |id| i18n::text(locale, id);
        let mut action = None;
        let modal = egui::Modal::new(egui::Id::new("from-solidcraft")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.horizontal(|ui| {
                ui.strong(t(Text::SendToAppTitle));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let close = ui.button("×").on_hover_text(t(Text::SendToAppCloseDialog));
                    if self.focus_pending {
                        close.request_focus();
                        self.focus_pending = false;
                    }
                    if close.clicked() {
                        action = Some(Action::Close);
                    }
                });
            });
            ui.separator();
            ui.heading(self.path.file_name().unwrap_or_default().to_string_lossy());
            let p = crate::theme::palette(ui);
            let (status, color) = if self.entry.is_none() && self.message == Message::NotMade {
                (Cow::Borrowed(t(Text::SendToAppNotMade)), p.lantern_text)
            } else if self.message == Message::UpToDate {
                (self.message.text(locale), p.spectre)
            } else {
                (self.message.text(locale), p.lantern_text)
            };
            egui::Frame::new()
                .fill(color.gamma_multiply(0.12))
                .corner_radius(12)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.colored_label(color, status);
                });
            if let Some(evidence) = &self.evidence {
                ui.label(evidence.text(locale));
            }
            ui.add_space(12.0);
            if self.entry.is_none() {
                ui.label(self.message.text(locale));
            }
            if let Some(entry) = &self.entry {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        entry
                            .source
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy(),
                    );
                    if ui.link(t(Text::SendToAppShowSource)).clicked() {
                        if let Err(message) = crate::platform::reveal(&entry.source) {
                            self.message = Message::Plain(message);
                        }
                    }
                });
                ui.add_space(12.0);
                let current = self.message == Message::UpToDate;
                let onshape = entry.status == dutchman::sync::ScanStatus::Onshape;
                if ui
                    .add_enabled(
                        self.update.is_none() && !current,
                        egui::Button::new(
                            egui::RichText::new(t(if onshape {
                                Text::SendToAppFetchAgain
                            } else if current {
                                Text::SendToAppUpToDateButton
                            } else {
                                Text::SendToAppUpdate
                            }))
                            .color(p.on_spectre),
                        )
                        .fill(p.spectre)
                        .min_size(egui::vec2(160.0, 32.0)),
                    )
                    .clicked()
                {
                    if onshape {
                        action = Some(Action::FetchAgain);
                    } else {
                        let path = self.path.clone();
                        let (send, receive) = std::sync::mpsc::channel();
                        self.update = Some(receive);
                        self.message = Message::Checking;
                        std::thread::spawn(move || {
                            let design = Self::open(path);
                            let message = match design.entry {
                                Some(entry)
                                    if matches!(
                                        entry.status,
                                        dutchman::sync::ScanStatus::Current
                                    ) =>
                                {
                                    Message::UpToDate
                                }
                                Some(entry) => {
                                    let context = dutchman::sync::Context {
                                        program: std::env::current_exe().ok(),
                                        limits: dutchman::worker::Limits::default(),
                                        no_verify: false,
                                        solidcraft: None,
                                    };
                                    match dutchman::sync::update(&entry, &context, None, &|_| {}) {
                                        Ok(_) => Message::UpToDate,
                                        Err((why, _)) => Message::Plain(why),
                                    }
                                }
                                None => design.message,
                            };
                            let _ = send.send(message);
                        });
                    }
                }
                if ui.button(t(Text::SendToAppConvertAgain)).clicked() {
                    action = Some(Action::Options);
                }
            }
            if ui.button(t(Text::SendToAppReport)).clicked() {
                action = Some(Action::Report);
            }
            ui.separator();
            if ui.button(t(Text::SendToAppClose)).clicked() {
                action = Some(Action::Close);
            }
        });
        if modal.is_top_modal && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            action = Some(Action::Close);
        }
        action
    }
}

/// Check only SolidCraft's public container metadata, with bounded JSON reads.
fn check_design(path: &std::path::Path) -> Result<(), Message> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|_| Message::DesignUnreadable)?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|_| Message::DesignUnreadable)?;
    let mut bytes = Vec::new();
    archive
        .by_name("container.json")
        .map_err(|_| Message::DesignUnreadable)?
        .take((1 << 20) + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Message::DesignUnreadable)?;
    if bytes.len() > 1 << 20 {
        return Err(Message::DesignUnreadable);
    }
    let container: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| Message::DesignUnreadable)?;
    let format = container
        .get("format")
        .and_then(serde_json::Value::as_str)
        .ok_or(Message::DesignUnreadable)?;
    if format != "solidcraft-container/1" {
        return Err(Message::DesignNotSupported);
    }
    if archive.by_name("document.json").is_err() {
        return Err(Message::DesignUnreadable);
    }
    Ok(())
}

/// Read only the bounded link sidecar and source metadata; never inspect native bytes.
fn evidence(
    entry: &dutchman::sync::Entry,
    format: &impl Fn(&str) -> Option<String>,
) -> Option<Evidence> {
    use std::io::Read;
    let file = std::fs::File::open(&entry.record).ok()?;
    let mut bytes = Vec::new();
    file.take((1 << 20) + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 1 << 20 {
        return None;
    }
    let record: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let converted = record.get("converted_at")?.as_str()?;
    let saved = std::fs::metadata(&entry.source).ok()?.modified().ok()?;
    evidence_of(
        entry.status == dutchman::sync::ScanStatus::Changed,
        saved,
        converted,
        format,
    )
}

/// Formatter seam keeps tests independent of the machine's clock and timezone. The line is in
/// English; the dialog draws it in its own language.
pub fn evidence_with(
    changed: bool,
    saved: std::time::SystemTime,
    converted: &str,
    format: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    evidence_of(changed, saved, converted, format).map(|evidence| evidence.text(Locale::En))
}

fn evidence_of(
    changed: bool,
    saved: std::time::SystemTime,
    converted: &str,
    format: impl Fn(&str) -> Option<String>,
) -> Option<Evidence> {
    let converted = format(converted)?;
    let saved = if changed {
        let seconds = saved.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        Some(format(&format!("@{seconds}"))?)
    } else {
        None
    };
    Some(Evidence { saved, converted })
}

// Use the operating system's timezone database (including historical daylight saving).
fn local_time(value: &str) -> Option<String> {
    const LOCAL_TIME: &str = "show a time in local time";
    #[cfg(target_os = "windows")]
    let output = {
        // Values come from a sidecar: pass as an environment value, never as script code.
        let mut command = dutchman_core::background_command("powershell.exe");
        command.env("DUTCHMAN_DATE", value).args(["-NoProfile", "-Command", "$v=$env:DUTCHMAN_DATE; if ($v.StartsWith('@')) { $d=[DateTimeOffset]::FromUnixTimeSeconds([long]$v.Substring(1)) } else { $d=[DateTimeOffset]::Parse($v) }; $d.LocalDateTime.ToString('MMM d HH:mm', [Globalization.CultureInfo]::InvariantCulture)"]);
        dutchman_core::activity::output(&mut command, LOCAL_TIME).ok()?
    };
    #[cfg(target_os = "macos")]
    let output = {
        let mut command = dutchman_core::background_command("date");
        command.env("LC_ALL", "C");
        if let Some(seconds) = value.strip_prefix('@') {
            command.args(["-r", seconds]);
        } else {
            command.args([
                "-j",
                "-f",
                "%Y-%m-%dT%H:%M:%S%z",
                &value.replace('Z', "+0000"),
            ]);
        }
        command.arg("+%b %e %H:%M");
        dutchman_core::activity::output(&mut command, LOCAL_TIME).ok()?
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let output = {
        let mut command = dutchman_core::background_command("date");
        command
            .env("LC_ALL", "C")
            .args(["-d", value, "+%b %-d %H:%M"]);
        dutchman_core::activity::output(&mut command, LOCAL_TIME).ok()?
    };
    if !output.status.success() {
        return None;
    }
    Some(
        String::from_utf8(output.stdout)
            .ok()?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Prepare a local attachment for the existing private report step; sends nothing.
pub fn report_bundle(
    design: &std::path::Path,
    source: Option<&std::path::Path>,
) -> Result<(tempfile::TempDir, PathBuf), String> {
    let folder = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = folder.path().join("design-and-source.zip");
    let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    for (name, input) in [("design", Some(design)), ("source", source)] {
        if let Some(input) = input {
            let mut file = std::fs::File::open(input).map_err(|e| {
                i18n::format(
                    Locale::default(),
                    Text::SendToAppAttachFailed,
                    &[
                        ("path", &input.display().to_string()),
                        ("reason", &e.to_string()),
                    ],
                )
            })?;
            if file.metadata().map_err(|e| e.to_string())?.len() > dutchman_core::MAX_INPUT_BYTES {
                return Err(
                    i18n::text(Locale::default(), Text::SendToAppAttachmentTooLarge).into(),
                );
            }
            let suffix = input.extension().unwrap_or_default().to_string_lossy();
            zip.start_file(
                format!("{name}.{suffix}"),
                zip::write::SimpleFileOptions::default(),
            )
            .map_err(|e| e.to_string())?;
            std::io::copy(&mut file, &mut zip).map_err(|e| e.to_string())?;
        }
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok((folder, path))
}

/// Restore the recorded choices, bounding the amount read from the sidecar.
pub fn original_options(entry: &dutchman::sync::Entry) -> Result<dutchman::ConvertOptions, String> {
    use std::io::Read;
    let folder = entry
        .record
        .parent()
        .ok_or_else(|| i18n::text(Locale::default(), Text::SendToAppRecordNoFolder).to_owned())?;
    let file = std::fs::File::open(&entry.record).map_err(record_unreadable)?;
    let mut bytes = Vec::new();
    file.take((1 << 20) + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 1 << 20 {
        return Err(i18n::text(Locale::default(), Text::SendToAppRecordTooLarge).into());
    }
    let record = serde_json::from_slice(&bytes).map_err(record_unreadable)?;
    dutchman::link::options_from_record(&record, folder)
}

/// The link record could not be opened or parsed.
fn record_unreadable(e: impl std::fmt::Display) -> String {
    i18n::format(
        Locale::default(),
        Text::SendToAppRecordUnreadable,
        &[("reason", &e.to_string())],
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

    use super::*;

    fn synthetic_design(path: &std::path::Path, format: &str) {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, value) in [
            ("container.json", serde_json::json!({"format": format})),
            ("document.json", serde_json::json!({})),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&serde_json::to_vec(&value).unwrap()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn from_solidcraft_reports_unreadable_paths_and_non_design_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.sc");
        for exists in [false, true] {
            if exists {
                std::fs::write(&path, b"This is not a design").unwrap();
            }
            let design = Design::open(path.clone());
            assert!(design.entry.is_none());
            assert_eq!(design.message, Message::DesignUnreadable);
            assert!(design.message.text(Locale::En).contains("Check"));
        }
    }

    #[test]
    fn from_solidcraft_requests_an_update_for_a_newer_format() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("future.sc");
        synthetic_design(&path, "solidcraft-container/2");
        let design = Design::open(path);
        assert!(design.entry.is_none());
        assert_eq!(design.message, Message::DesignNotSupported);
        assert!(design.message.text(Locale::En).contains("Update Dutchman"));
    }

    #[test]
    fn from_solidcraft_preserves_spaces_and_unicode_in_paths() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Pièces 日本語");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("Design café.sc");
        synthetic_design(&path, "solidcraft-container/1");
        let design = Design::open(path.clone());
        assert_eq!(design.path, path);
        assert_eq!(design.message, Message::NotMade);
    }

    /// Each string of the dialog with the English it had before it moved to the catalogs.
    const PLAIN: &[(Text, &str)] = &[
        (Text::SendToAppTitle, "From SolidCraft"),
        (Text::SendToAppCloseDialog, "Close dialog"),
        (Text::SendToAppNotMade, "Not made by Dutchman"),
        (Text::SendToAppStatusUpToDate, "Up to date"),
        (Text::SendToAppSourceChanged, "Source changed"),
        (Text::SendToAppInputMissing, "Input file missing"),
        (Text::SendToAppInputChanged, "Input file changed"),
        (
            Text::SendToAppSourceUnavailable,
            "Source unavailable. Check its location and try again.",
        ),
        (
            Text::SendToAppNotMadeExplained,
            "This design wasn't made by Dutchman, or its link record is missing.",
        ),
        (Text::SendToAppShowSource, "Show source"),
        (Text::SendToAppFetchAgain, "Fetch again"),
        (Text::SendToAppUpToDateButton, "Up to date"),
        (Text::SendToAppUpdate, "Update from source"),
        (Text::SendToAppChecking, "Checking source…"),
        (
            Text::SendToAppConvertAgain,
            "Convert again with other options",
        ),
        (Text::SendToAppReport, "Report a problem"),
        (Text::SendToAppClose, "Close"),
    ];

    #[test]
    fn the_dialog_reads_as_before_in_a_language_with_every_string_pending() {
        for locale in [Locale::En, Locale::Pending] {
            for (text, english) in PLAIN {
                assert_eq!(i18n::text(locale, *text), *english, "{text:?}");
            }
            let missing = Message::Missing {
                source: "/tmp/demo/Synthetic bracket.f3d".into(),
                record: "/tmp/demo/Synthetic bracket.sc.dutchman.json".into(),
            };
            assert_eq!(
                missing.text(locale),
                "Source unavailable. Looked for /tmp/demo/Synthetic bracket.f3d relative to \
                 /tmp/demo/Synthetic bracket.sc.dutchman.json, then the stored original path \
                 and registered Sync output folders. Restore the source or convert it again."
            );
            let changed = Evidence {
                saved: Some("Nov 28 14:42".into()),
                converted: "Nov 28 14:02".into(),
            };
            assert_eq!(
                changed.text(locale),
                "Source saved Nov 28 14:42 · design converted Nov 28 14:02"
            );
            let current = Evidence {
                saved: None,
                converted: "Nov 28 14:02".into(),
            };
            assert_eq!(current.text(locale), "Converted Nov 28 14:02");
            assert_eq!(
                Message::Plain("Onshape design".into()).text(locale),
                "Onshape design"
            );
        }
    }

    /// Each error of the link record, design handoff and SolidCraft open with the English it had
    /// before it moved to the catalogs, and sample values for its placeholders.
    type Values = &'static [(&'static str, &'static str)];
    const ERRORS: &[(Text, Values, &str)] = &[
        (
            Text::SendToAppAttachFailed,
            &[("path", "/tmp/demo/part.f3d"), ("reason", "denied")],
            "Cannot attach /tmp/demo/part.f3d: denied",
        ),
        (
            Text::SendToAppAttachmentTooLarge,
            &[],
            "The report attachment is too large. Share a smaller reproduction privately.",
        ),
        (
            Text::SendToAppRecordNoFolder,
            &[],
            "The link record has no folder. Convert the source again to create a new record.",
        ),
        (
            Text::SendToAppRecordUnreadable,
            &[("reason", "denied")],
            "Cannot read the link record: denied. Convert the source again to create a new record.",
        ),
        (
            Text::SendToAppRecordTooLarge,
            &[],
            "The link record is too large. Convert the source again to create a new record.",
        ),
        (
            Text::PlatformCliOnly,
            &[("cli", "/opt/sc/solidcraft-cli")],
            "The SolidCraft you chose (/opt/sc/solidcraft-cli) is a command-line install with no \
             SolidCraft app next to it, so Dutchman cannot open the design in it. Install the \
             SolidCraft app of that release, or choose a different solidcraft-cli in the \
             SolidCraft version window.",
        ),
        (
            Text::PlatformStartFailed,
            &[("program", "xdg-open"), ("reason", "not found")],
            "could not start xdg-open: not found",
        ),
        (
            Text::DesktopInstancePathTooLong,
            &[],
            "The design path is too long. Move it to a shorter folder path and try again.",
        ),
        (
            Text::InstanceNotAnswering,
            &[],
            "Another Dutchman instance is not answering. Close it and try again.",
        ),
    ];

    #[test]
    fn the_handoff_errors_read_as_before_and_have_german() {
        for (text, values, english) in ERRORS {
            for locale in [Locale::En, Locale::Pending, Locale::default()] {
                assert_eq!(i18n::format(locale, *text, values), *english, "{text:?}");
            }
            let german = i18n::format(Locale::De, *text, values);
            assert_ne!(german, *english, "{text:?}");
            assert!(!german.contains('{'), "{text:?}: {german}");
            for (_, value) in *values {
                assert!(german.contains(value), "{text:?}: {german}");
            }
        }
        assert_eq!(
            record_unreadable("denied"),
            "Cannot read the link record: denied. Convert the source again to create a new record."
        );
    }

    #[test]
    fn a_language_with_every_string_pending_shows_the_english_dialog() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Unlinked.sc");
        synthetic_design(&path, "solidcraft-container/1");
        let mut design = Design::open_with_time_formatter(path, |_| Some("Nov 28 14:02".into()));
        design.locale = Locale::Pending;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1280.0, 800.0))
            .build_state(
                |ctx, design: &mut Design| {
                    egui::CentralPanel::default().show(ctx, |_| {});
                    design.ui(ctx);
                },
                design,
            );
        harness.run_steps(4);
        use egui_kittest::kittest::Queryable;
        harness.get_by_label(i18n::text(Locale::En, Text::SendToAppTitle));
        harness.get_by_label("Not made by Dutchman");
        harness.get_by_label("This design wasn't made by Dutchman, or its link record is missing.");
        harness.get_by_label("Report a problem");
        harness.get_by_label("Close");
    }
}
