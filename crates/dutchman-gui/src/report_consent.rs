//! Click-driven report review. Network work is always off the UI thread.
use crate::i18n::{self, Locale, Text};
use dutchman::report_send::{self, Prepared};
use eframe::egui;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

#[derive(Default)]
pub struct Consent {
    pub ids: Vec<String>,
    pub card: Option<Card>,
    #[cfg(feature = "test-support")]
    pub test_transport: Option<(String, Option<String>)>,
}

pub enum Action {
    Private(usize, Option<PathBuf>),
    Github(usize),
}

pub struct Card {
    pub row: usize,
    pub log: Option<PathBuf>,
    pub file: Option<PathBuf>,
    pub log_ready: bool,
    pub prepared: Prepared,
    pub folder: PathBuf,
    /// The language the review is drawn in.
    locale: Locale,
    summary: bool,
    public_test: bool,
    status: String,
    failed: bool,
    sent: bool,
    rx: Option<Receiver<Result<Value, String>>>,
}

impl Card {
    pub fn new(row: usize, prepared: Prepared, folder: PathBuf) -> Self {
        Self {
            row,
            log: None,
            file: None,
            log_ready: true,
            summary: prepared.bundle_sha256.is_none(),
            prepared,
            folder,
            locale: Locale::default(),
            public_test: false,
            status: String::new(),
            failed: false,
            sent: false,
            rx: None,
        }
    }
}

impl Consent {
    /// Takes the answer of a send in progress, if it has come. Called every frame, whether or
    /// not the review is in view.
    pub fn poll(&mut self) {
        let Some(card) = self.card.as_mut() else {
            return;
        };
        let Some(rx) = &card.rx else {
            return;
        };
        let locale = card.locale;
        match rx.try_recv() {
            Ok(result) => {
                card.sent = result
                    .as_ref()
                    .is_ok_and(|value| value.get("sent").and_then(Value::as_bool) == Some(true));
                card.failed = !card.sent;
                card.status = match result {
                    Ok(value) if value.get("sent").and_then(Value::as_bool) == Some(true) => {
                        i18n::text(locale, Text::ReportConsentSent).into()
                    }
                    Ok(value) => value
                        .get("summary")
                        .and_then(Value::as_str)
                        .unwrap_or(i18n::text(locale, Text::ReportConsentNotSent))
                        .into(),
                    Err(error) => error,
                };
                card.rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                card.failed = true;
                card.status = i18n::text(locale, Text::ReportConsentNotSent).into();
                card.rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// The review of the anonymous report, inside the "Is there a problem?" panel: nothing is
    /// sent until Send is clicked. Returns the way to report the person chose instead.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        self.poll();
        let ctx = ui.ctx().clone();
        let card = self.card.as_mut()?;
        let mut open = true;
        let mut private = None;
        let locale = card.locale;
        let t = |text| i18n::text(locale, text);
        ui.label(egui::RichText::new(t(Text::ReportConsentTitle)).strong());
        ui.label(i18n::format(
            locale,
            Text::ReportConsentReportId,
            &[("id", &card.prepared.report_id)],
        ));
        if report_send::is_converted_problem_signature(&card.prepared.signature) {
            ui.label(t(Text::ReportConsentConvertedWrong));
        }
        ui.label(t(Text::ReportConsentNoDescriptions));
        if let Some(log) = &card.log {
            ui.label(t(Text::ReportConsentLogPrivacy));
            if let Err(message) = crate::platform::log_controls(ui, log, card.log_ready) {
                card.status = message;
            }
        }
        if card.prepared.bundle_sha256.is_some() {
            ui.label(t(Text::ReportConsentBundlePrivacy));
            ui.radio_value(&mut card.summary, false, t(Text::ReportConsentSendBundle));
        }
        ui.radio_value(&mut card.summary, true, t(Text::ReportConsentSummaryOnly));
        if card.prepared.bundle_sha256.is_none() {
            ui.label(t(Text::ReportConsentNoBundle));
        } else {
            ui.label(i18n::format(
                locale,
                Text::ReportConsentBundleSize,
                &[
                    ("size", &card.prepared.bundle_size.to_string()),
                    ("limit", &report_send::MAX_BUNDLE.to_string()),
                ],
            ));
            if let Some(size) = card.prepared.request_size("bundle", card.public_test) {
                ui.label(i18n::format(
                    locale,
                    Text::ReportConsentRequestSize,
                    &[("size", &size.to_string())],
                ));
            }
            if card.file.is_some() {
                ui.label(t(Text::ReportConsentOnshapeBundle));
            }
            for part in &card.prepared.parts {
                ui.label(i18n::format(
                    locale,
                    Text::ReportConsentPart,
                    &[("role", &part.role), ("bytes", &part.bytes.to_string())],
                ));
            }
            if let Some(entries) = card.prepared.manifest.as_array() {
                for entry in entries {
                    ui.label(i18n::format(
                        locale,
                        Text::ReportConsentManifestEntry,
                        &[
                            (
                                "arena",
                                entry["arena"]
                                    .as_str()
                                    .unwrap_or(t(Text::ReportConsentUnnamedArena)),
                            ),
                            ("rows", &entry["rows"].to_string()),
                            ("bytes", &entry["serialized_bytes"].to_string()),
                            (
                                "description",
                                entry["description"]
                                    .as_str()
                                    .unwrap_or(t(Text::ReportConsentRetainedRecords)),
                            ),
                        ],
                    ));
                }
            }
            if !card.prepared.can_send_bundle() {
                ui.label(report_send::SIZE_NOTICE);
            }
        }
        ui.checkbox(&mut card.public_test, t(Text::ReportConsentPublicTest));
        let summary_bytes = card
            .prepared
            .metadata("summary", card.public_test)
            .to_string()
            .len()
            .to_string();
        ui.label(i18n::format(
            locale,
            Text::ReportConsentSummarySize,
            &[("bytes", &summary_bytes)],
        ));
        let choice = if card.summary { "summary" } else { "bundle" };
        egui::CollapsingHeader::new(t(Text::ReportConsentExactMetadata))
            .default_open(true)
            .show(ui, |ui| {
                let metadata = card.prepared.metadata(choice, card.public_test);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            serde_json::to_string_pretty(&metadata).unwrap_or_default(),
                        )
                        .monospace(),
                    )
                    .wrap()
                    .selectable(true),
                );
            });
        ui.label(i18n::format(
            locale,
            Text::ReportConsentKeptLocally,
            &[("path", &card.folder.display().to_string())],
        ));
        let can_send =
            card.rx.is_none() && !card.sent && (card.summary || card.prepared.can_send_bundle());
        ui.horizontal_wrapped(|ui| {
            let label = if card.failed {
                t(Text::ReportConsentRetry)
            } else {
                t(Text::ReportConsentSend)
            };
            let palette = crate::theme::palette(ui);
            if ui
                .add_enabled(can_send, crate::report_panel::filled(palette, label))
                .clicked()
            {
                let prepared = card.prepared.clone();
                let folder = card.folder.clone();
                let choice = if card.summary { "summary" } else { "bundle" };
                let public_test = card.public_test;
                let (tx, rx) = channel();
                card.rx = Some(rx);
                card.failed = false;
                card.status = t(Text::ReportConsentSending).into();
                if !self.ids.contains(&prepared.report_id) {
                    self.ids.push(prepared.report_id.clone());
                }
                let endpoint = report_send::endpoint();
                #[cfg(feature = "test-support")]
                let endpoint = self
                    .test_transport
                    .as_ref()
                    .map(|(url, _)| url.clone())
                    .or(endpoint);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let result = report_send::submit(
                        &prepared,
                        &folder,
                        choice,
                        public_test,
                        true,
                        endpoint.as_deref(),
                    );
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
            }
            if ui.button(t(Text::ReportConsentClose)).clicked() {
                open = false;
            }
        });
        ui.label(&card.status);
        // The other ways go back to the panel's steps, never to another window.
        if ui.button(t(Text::ReportConsentSendFilePrivately)).clicked() {
            private = Some(Action::Private(card.row, card.file.clone()));
        }
        if card.prepared.bundle_sha256.is_some()
            && ui
                .button(t(Text::ReportConsentSendBundlePrivately))
                .clicked()
        {
            private = Some(Action::Private(
                card.row,
                Some(
                    card.file
                        .clone()
                        .unwrap_or_else(|| card.folder.join("bundle.json.gz")),
                ),
            ));
        }
        if ui.button(t(Text::ReportConsentDiscordUpdates)).clicked() {
            ctx.copy_text(card.prepared.claim());
            ctx.open_url(egui::OpenUrl::new_tab(
                dutchman::report_policy::ReportPolicy::bundled().dm_url(),
            ));
            card.status = t(Text::ReportPanelUpdatesCopied).into();
        }
        if ui
            .button(dutchman::present::REPORT_BUTTON)
            .on_hover_text(dutchman::present::REPORT_HELP)
            .clicked()
        {
            private = Some(Action::Github(card.row));
        }

        if private.is_some() {
            open = false;
        }
        if !open {
            self.card = None;
        }
        private
    }
}

/// The heading of the review, at the top of it, in English: `report_consent.title` in the
/// catalogs. Tests outside the crate look for it.
pub const REVIEW_TITLE: &str = "Send a problem report";
/// The button that closes the review without sending, in English: `report_consent.close`.
pub const CLOSE_REVIEW: &str = "Close the review";

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{
        kittest::{NodeT, Queryable},
        Harness,
    };

    #[test]
    fn run_log_is_named_in_review_without_an_unreviewed_upload() {
        run_log_review("failed");
    }

    #[test]
    fn written_incomplete_log_and_legacy_failed_log_are_offered_for_review() {
        run_log_review("failed");
        run_log_review("incomplete");
    }

    fn run_log_review(result: &str) {
        let dir = tempfile::tempdir().unwrap();
        let log = dir
            .path()
            .join(format!("2026-11-02_163710_dutchman-0.2.5_{result}.jsonl"));
        std::fs::write(&log, "{\"dutchman\":\"0.2.5\"}\n").unwrap();
        let prepared =
            Prepared::new("0123456789abcdef", "f3d", "decode", None, dir.path()).unwrap();
        let mut card = Card::new(0, prepared, dir.path().to_path_buf());
        card.log = Some(log.clone());
        card.log_ready = false;
        let state = Consent {
            card: Some(card),
            ..Default::default()
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 1000.0))
            .build_state(
                |ctx, state: &mut Consent| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| state.ui(ui));
                    });
                },
                state,
            );
        harness.run_steps(3);
        harness.get_by_label(&format!("Run log: {}", crate::platform::display_path(&log)));
        harness.get_by_label("Show this run's log");
        assert!(harness
            .get_by_label("Copy log to…")
            .accesskit_node()
            .is_disabled());
        harness.state_mut().card.as_mut().unwrap().log_ready = true;
        harness.run_steps(2);
        assert!(!harness
            .get_by_label("Copy log to…")
            .accesskit_node()
            .is_disabled());
        harness.get_by_label(&format!(
            "This log is from Dutchman 0.2.5; this is {}.",
            dutchman::BUILD_VERSION
        ));
        assert!(!harness.get_by_label("Send").accesskit_node().is_disabled());
        let card = harness.state().card.as_ref().unwrap();
        assert!(!card
            .prepared
            .metadata("summary", false)
            .to_string()
            .contains("jsonl"));
        assert!(!card.folder.join("submission.json").exists());
    }

    #[test]
    fn the_english_names_other_tests_look_for_match_the_catalog() {
        assert_eq!(
            i18n::text(Locale::En, Text::ReportConsentTitle),
            REVIEW_TITLE
        );
        assert_eq!(
            i18n::text(Locale::En, Text::ReportConsentClose),
            CLOSE_REVIEW
        );
    }

    #[test]
    fn a_language_with_every_string_pending_shows_the_english_review() {
        struct Synthetic;
        impl dutchman::report_send::BundleSource for Synthetic {
            fn parts(&self) -> Result<Vec<dutchman::report_send::BundlePart>, String> {
                Ok(vec![dutchman::report_send::BundlePart {
                    role: "CADIR fragment".into(),
                    bytes: b"synthetic numbers".to_vec(),
                }])
            }
            fn manifest(&self) -> Value {
                serde_json::json!([
                    {"arena": "model.points", "rows": 2, "serialized_bytes": 100, "description": "Point positions"},
                    {"rows": 1, "serialized_bytes": 8}
                ])
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let prepared = Prepared::new(
            "0123456789abcdef",
            "f3d",
            "check",
            Some(&Synthetic),
            dir.path(),
        )
        .unwrap();
        let mut card = Card::new(0, prepared, dir.path().into());
        card.locale = Locale::Pending;
        card.file = Some(dir.path().join("synthetic.onshape-bundle"));
        let report = format!("Report {}", card.prepared.report_id);
        let bundle = format!(
            "Gzip bundle: {} bytes (send limit {} bytes)",
            card.prepared.bundle_size,
            report_send::MAX_BUNDLE
        );
        let request = card
            .prepared
            .request_size("bundle", false)
            .map(|size| format!("Upload request: {size} bytes (limit 25 MiB, including overhead)"));
        let part = card
            .prepared
            .parts
            .first()
            .map(|part| format!("{}: {} bytes", part.role, part.bytes))
            .unwrap();
        let summary = format!("Anonymous summary: {} bytes — app version, operating system, file format, source app, problem signature, your sharing choices, and a code for updates", card.prepared.metadata("summary", false).to_string().len());
        let kept = format!("Kept locally: {}", dir.path().display());
        let state = Consent {
            card: Some(card),
            ..Default::default()
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 1400.0))
            .build_state(
                |ctx, state: &mut Consent| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| state.ui(ui));
                    });
                },
                state,
            );
        harness.run_steps(3);
        for label in [
            REVIEW_TITLE,
            &report,
            "Descriptions are not supported by anonymous reports yet. Describe the problem in the private DM or GitHub form; leave out private names and paths.",
            "Bundles contain geometry and are used privately to reproduce the problem.",
            "Send the bundle",
            "Anonymous summary only",
            &bundle,
            "Onshape bundles contain the document. To share a document with us, send the .onshape-bundle; never send your keys.",
            &part,
            "model.points: 2 rows, 100 bytes — Point positions",
            "arena: 1 rows, 8 bytes — retained records",
            "You may use this report in a public test case",
            &summary,
            "Exact metadata to send",
            &kept,
            "Send",
            CLOSE_REVIEW,
            "Send the whole file privately",
            "Send this bundle privately",
            "Get updates on Discord",
        ] {
            harness.get_by_label(label);
        }
        if let Some(request) = &request {
            harness.get_by_label(request);
        }
    }

    #[test]
    fn the_end_of_a_send_reads_as_before_in_a_language_with_every_string_pending() {
        let dir = tempfile::tempdir().unwrap();
        let prepared =
            Prepared::new("0123456789abcdef", "f3d", "decode", None, dir.path()).unwrap();
        let mut card = Card::new(0, prepared, dir.path().to_path_buf());
        card.locale = Locale::Pending;
        let mut consent = Consent {
            card: Some(card),
            ..Default::default()
        };
        let mut status_after = |answer: Option<Result<Value, String>>| {
            let (tx, rx) = channel();
            if let Some(answer) = answer {
                tx.send(answer).unwrap();
            }
            drop(tx);
            let card = consent.card.as_mut().unwrap();
            card.rx = Some(rx);
            consent.poll();
            let card = consent.card.as_ref().unwrap();
            (card.status.clone(), card.failed)
        };
        assert_eq!(
            status_after(Some(Ok(serde_json::json!({"sent": true})))),
            ("Sent. The report was received.".to_string(), false)
        );
        let not_sent = "It did not go through. Your report is kept locally.".to_string();
        assert_eq!(
            status_after(Some(Ok(serde_json::json!({"sent": false})))),
            (not_sent.clone(), true)
        );
        assert_eq!(status_after(None), (not_sent, true));
    }

    #[test]
    fn consent_with_bundle_selects_it_without_public_permission() {
        let dir = tempfile::tempdir().unwrap();
        let mut prepared =
            Prepared::new("0123456789abcdef", "f3d", "decode", None, dir.path()).unwrap();
        prepared.bundle_sha256 = Some("synthetic-bundle".into());
        let card = Card::new(0, prepared, dir.path().to_path_buf());
        assert!(!card.summary);
        assert!(!card.public_test);
    }

    #[test]
    fn consent_without_bundle_selects_summary_and_an_unticked_permission() {
        let dir = tempfile::tempdir().unwrap();
        let prepared =
            Prepared::new("0123456789abcdef", "f3d", "decode", None, dir.path()).unwrap();
        let state = Consent {
            ids: Vec::new(),
            card: Some(Card::new(0, prepared, dir.path().to_path_buf())),
            #[cfg(feature = "test-support")]
            test_transport: None,
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 1000.0))
            .build_state(
                |ctx, state: &mut Consent| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| state.ui(ui));
                    });
                },
                state,
            );
        harness.run_steps(3);
        assert!(harness.state().card.as_ref().unwrap().summary);
        assert!(harness.query_by_label("Send the bundle").is_none());
        harness.get_by_label("Send");
        assert!(harness.query_by_label("Retry").is_none());
        assert!(!harness.state().card.as_ref().unwrap().public_test);
        harness
            .get_by_label("Anonymous summary only")
            .click_accesskit();
        harness.step();
        assert!(harness.state().card.as_ref().unwrap().summary);
        harness
            .get_by_label("You may use this report in a public test case")
            .click_accesskit();
        harness.step();
        assert!(harness.state().card.as_ref().unwrap().public_test);
        let metadata = harness
            .state()
            .card
            .as_ref()
            .unwrap()
            .prepared
            .metadata("summary", true);
        assert_eq!(metadata["consent"]["choice"], "summary");
        assert_eq!(metadata["consent"]["public_test"], true);
        harness.get_by_label(&serde_json::to_string_pretty(&metadata).unwrap());
        assert!(harness.state().ids.is_empty());
        assert!(!dir.path().join("submission.json").exists());
    }
    #[test]
    fn saved_bundle_is_default_and_manifest_has_no_contents() {
        struct Synthetic;
        impl dutchman::report_send::BundleSource for Synthetic {
            fn parts(&self) -> Result<Vec<dutchman::report_send::BundlePart>, String> {
                Ok(vec![dutchman::report_send::BundlePart {
                    role: "CADIR fragment".into(),
                    bytes: b"private numeric geometry".to_vec(),
                }])
            }
            fn manifest(&self) -> Value {
                serde_json::json!([{"arena": "model.points", "rows": 2, "serialized_bytes": 100, "description": "Point positions"}])
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let prepared = Prepared::new(
            "0123456789abcdef",
            "f3d",
            "check",
            Some(&Synthetic),
            dir.path(),
        )
        .unwrap();
        let state = Consent {
            ids: vec![],
            card: Some(Card::new(0, prepared, dir.path().into())),
            #[cfg(feature = "test-support")]
            test_transport: None,
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 1000.0))
            .build_state(
                |ctx, state: &mut Consent| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| state.ui(ui));
                    });
                },
                state,
            );
        harness.run_steps(3);
        assert!(!harness.state().card.as_ref().unwrap().summary);
        harness.get_by_label("Send the bundle");
        harness.get_by_label("Send");
        harness.get_by_label("model.points: 2 rows, 100 bytes — Point positions");
        harness
            .get_by_label("Anonymous summary only")
            .click_accesskit();
        harness.step();
        assert!(harness.state().card.as_ref().unwrap().summary);
    }
    #[test]
    fn oversized_bundle_offers_private_send_and_summary_without_enabling_bundle_send() {
        let dir = tempfile::tempdir().unwrap();
        let mut prepared =
            Prepared::new("0123456789abcdef", "f3d", "check", None, dir.path()).unwrap();
        prepared.bundle_sha256 = Some("0".repeat(64));
        prepared.bundle_size = report_send::MAX_REQUEST;
        let state = Consent {
            ids: vec![],
            card: Some(Card::new(0, prepared, dir.path().into())),
            #[cfg(feature = "test-support")]
            test_transport: None,
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 1000.0))
            .build_state(
                |ctx, state: &mut Consent| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| state.ui(ui));
                    });
                },
                state,
            );
        harness.run_steps(3);
        harness.get_by_label("Send the bundle");
        harness.get_by_label(report_send::SIZE_NOTICE);
        harness.get_by_label("Send this bundle privately");
        assert!(harness.get_by_label("Send").accesskit_node().is_disabled());
        harness
            .get_by_label("Anonymous summary only")
            .click_accesskit();
        harness.step();
        assert!(!harness.get_by_label("Send").accesskit_node().is_disabled());
        harness.get_by_label("Send the bundle").click_accesskit();
        harness.step();
        assert!(harness.get_by_label("Send").accesskit_node().is_disabled());
    }
}

/// A bounded original attachment, using the same report envelope as an Onshape archive.
pub(crate) struct Source(pub Vec<u8>, String);
impl Source {
    pub fn onshape(bytes: Vec<u8>) -> Self {
        Self(bytes, "Onshape bundle".into())
    }
    pub fn read(path: &std::path::Path) -> Result<Option<Self>, String> {
        use std::io::Read;
        const CAP: u64 = 128 * 1024 * 1024;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(CAP + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("Could not read the source file: {e}. Check that it is still available and retry."))?;
        if bytes.len() as u64 > CAP {
            return Err(format!("Too large: {} Use the original file with the private-send card's DM/upload-link route.", report_send::SIZE_NOTICE));
        }
        let role = if crate::onshape::is_bundle(path) {
            "Onshape bundle"
        } else {
            "Source file"
        };
        Ok(Some(Self(bytes, role.into())))
    }
}
impl report_send::BundleSource for Source {
    fn parts(&self) -> Result<Vec<report_send::BundlePart>, String> {
        Ok(vec![report_send::BundlePart {
            role: self.1.clone(),
            bytes: self.0.clone(),
        }])
    }
}

fn readable_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.0} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

#[derive(Default)]
pub(crate) struct Batch {
    pub entries: Vec<BatchEntry>,
    started: bool,
}
pub(crate) struct BatchEntry {
    pub file: PathBuf,
    pub card: Option<Card>,
    error: Option<String>,
}
impl BatchEntry {
    pub fn new(file: PathBuf, card: Option<Card>, error: Option<String>) -> Self {
        Self {
            file,
            error: error.or_else(|| {
                card.is_none()
                    .then(|| "No report is available; prepare this file’s report and retry.".into())
            }),
            card,
        }
    }
}
impl Batch {
    /// One explicit consent applies only to the frozen list shown in this review.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        locale: Locale,
        endpoint: Option<String>,
        ids: &mut Vec<String>,
    ) -> bool {
        let t = |text| i18n::text(locale, text);
        ui.heading(t(Text::BatchReviewTitle));
        ui.label(t(Text::BatchConsent));
        for (index, entry) in self.entries.iter_mut().enumerate() {
            ui.push_id(("batch-review", index), |ui| {
                ui.separator();
                ui.label(entry.file.display().to_string());
                if let Some(error) = &entry.error {
                    ui.label(error);
                }
                let mut consent = Consent {
                    card: entry.card.take(),
                    ..Default::default()
                };
                consent.poll();
                entry.card = consent.card;
                if let Some(card) = &mut entry.card {
                    ui.label(i18n::format(
                        locale,
                        Text::BatchAttachedSource,
                        &[
                            ("size", &readable_size(card.prepared.bundle_size)),
                            ("limit", &readable_size(report_send::MAX_REQUEST)),
                        ],
                    ));
                    ui.collapsing(t(Text::BatchSummary), |ui| {
                        ui.label(card.prepared.metadata("bundle", false).to_string());
                    });
                    if !card.prepared.can_send_bundle() {
                        ui.label(crate::i18n::format(
                            crate::i18n::current_locale(),
                            crate::i18n::Text::TooLargeUseThisOriginalFileWith,
                            &[("a0", report_send::SIZE_NOTICE)],
                        ));
                    } else if card.sent {
                        ui.label(t(Text::BatchReady));
                    } else if !card.status.is_empty() {
                        ui.label(&card.status);
                    } else {
                        ui.label(t(Text::BatchUnsent));
                    }
                }
            });
        }
        if ui
            .add_enabled(!self.started, egui::Button::new(t(Text::BatchConfirm)))
            .clicked()
        {
            self.started = true;
            for entry in &mut self.entries {
                let Some(card) = &mut entry.card else {
                    continue;
                };
                if !card.prepared.can_send_bundle() {
                    continue;
                }
                let prepared = card.prepared.clone();
                let folder = card.folder.clone();
                let endpoint = endpoint.clone();
                let ctx = ui.ctx().clone();
                let (tx, rx) = channel();
                card.rx = Some(rx);
                card.status = "Sending…".into();
                if !ids.contains(&prepared.report_id) {
                    ids.push(prepared.report_id.clone());
                }
                std::thread::spawn(move || {
                    let result = report_send::submit(
                        &prepared,
                        &folder,
                        "bundle",
                        false,
                        true,
                        endpoint.as_deref(),
                    );
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
            }
        }
        ui.add_enabled(
            !self
                .entries
                .iter()
                .any(|entry| entry.card.as_ref().is_some_and(|card| card.rx.is_some())),
            egui::Button::new(t(Text::BatchCancel)),
        )
        .clicked()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod batch_tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};

    #[test]
    fn batch_requires_send_and_skips_oversized_sources() {
        let dir = tempfile::tempdir().unwrap();
        let source = Source(
            b"synthetic source attachment".to_vec(),
            "Source file".into(),
        );
        let mut batch = Batch::default();
        for (id, oversized) in [("0123456789abcdef", false), ("1123456789abcdef", true)] {
            let folder = dir.path().join(id);
            let mut prepared =
                Prepared::new(id, "step", "converted-with-problem", Some(&source), &folder)
                    .unwrap();
            if oversized {
                prepared.bundle_size = report_send::MAX_REQUEST;
            }
            batch.entries.push(BatchEntry::new(
                PathBuf::from(id),
                Some(Card::new(0, prepared, folder)),
                None,
            ));
        }
        let mut h = Harness::builder()
            .with_size(egui::vec2(1280.0, 1200.0))
            .build_state(
                |ctx, state: &mut Batch| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        state.ui(ui, Locale::default(), None, &mut Vec::new());
                    });
                },
                batch,
            );
        h.run_steps(3);
        for entry in &h.state().entries {
            assert!(!entry
                .card
                .as_ref()
                .unwrap()
                .folder
                .join("submission.json")
                .exists());
        }
        let summaries: Vec<_> = h
            .state()
            .entries
            .iter()
            .map(|entry| {
                entry
                    .card
                    .as_ref()
                    .unwrap()
                    .prepared
                    .metadata("bundle", false)
                    .to_string()
            })
            .collect();
        assert_eq!(h.query_all_by_label("Summary to send").count(), 2);
        for summary in &summaries {
            assert!(h.query_by_label(summary).is_none());
        }
        h.query_all_by_label("Summary to send")
            .next()
            .unwrap()
            .click();
        h.run_steps(8);
        assert!(h.query_by_label(&summaries[0]).is_some());
        assert!(h.query_by_label(&summaries[1]).is_none());
        h.query_all_by_label("Summary to send")
            .nth(1)
            .unwrap()
            .click();
        h.run_steps(8);
        for summary in &summaries {
            assert!(h.query_by_label(summary).is_some());
        }
        // Restore the compact review before sending.
        h.query_all_by_label("Summary to send")
            .next()
            .unwrap()
            .click();
        h.query_all_by_label("Summary to send")
            .nth(1)
            .unwrap()
            .click();
        h.run_steps(8);
        h.get_by_label("Send").click();
        h.run_steps(3);
        assert!(h.state().started);
        // Wait for the worker so the temporary report folder outlives the attempt.
        let card = h.state_mut().entries[0].card.as_mut().unwrap();
        if let Some(rx) = card.rx.take() {
            let result = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap()
                .unwrap();
            assert_eq!(result.get("sent").and_then(Value::as_bool), Some(false));
        }
        assert!(card.folder.join("submission.json").exists());
        let metadata: Value =
            serde_json::from_slice(&std::fs::read(card.folder.join("submission.json")).unwrap())
                .unwrap();
        assert_eq!(
            metadata.pointer("/consent/choice").and_then(Value::as_str),
            Some("bundle")
        );
        assert!(h.state().entries[1].card.as_ref().unwrap().rx.is_none());
        assert!(!h.state().entries[1]
            .card
            .as_ref()
            .unwrap()
            .folder
            .join("submission.json")
            .exists());
    }
}
