//! Local folder checks and matching STEP controls, using the CLI's shared engine.
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui;
use serde_json::Value;

use crate::i18n::{self, Locale, Text};

enum Message {
    Input(PathBuf),
    Step(PathBuf),
    Progress(usize, usize),
    Finished(Result<Value, String>),
    Preview(String, egui::ColorImage),
    Plan(String),
}

pub(crate) struct Page {
    input: Option<PathBuf>,
    step: Option<PathBuf>,
    _captured_step: Option<tempfile::TempPath>,
    jobs: usize,
    memory_mb: u64,
    running: bool,
    status: String,
    report: Option<Value>,
    report_folder: Option<PathBuf>,
    target: usize,
    previews: Vec<(String, egui::TextureHandle)>,
    plan: Option<String>,
    locale: Locale,
    sender: Sender<Message>,
    receiver: Receiver<Message>,
}

impl Page {
    pub(crate) fn new(input: Option<PathBuf>) -> Self {
        let captured = input.as_deref().and_then(crate::onshape::matching_step);
        let step = captured
            .as_ref()
            .map(|path| path.to_path_buf())
            .or_else(|| {
                input
                    .as_deref()
                    .and_then(dutchman::diagnose::step::matching)
            });
        let (sender, receiver) = channel();
        Self {
            input,
            step,
            _captured_step: captured,
            jobs: 1,
            memory_mb: 8192,
            running: false,
            status: String::new(),
            report: None,
            report_folder: None,
            target: 1,
            previews: Vec::new(),
            plan: None,
            locale: Locale::default(),
            sender,
            receiver,
        }
    }

    fn pick(&self, step: bool, ctx: &egui::Context) {
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        let locale = self.locale;
        std::thread::spawn(move || {
            let picked = if step {
                rfd::FileDialog::new()
                    .set_title(i18n::text(locale, Text::DoctorStepDialogTitle))
                    .add_filter(
                        i18n::text(locale, Text::DoctorStepFilter),
                        &crate::file_filters::extensions([dutchman_core::Format::Step]),
                    )
                    .pick_file()
            } else {
                rfd::FileDialog::new()
                    .set_title(i18n::text(locale, Text::DoctorFolderDialogTitle))
                    .pick_folder()
            };
            if let Some(path) = picked {
                let _ = sender.send(if step {
                    Message::Step(path)
                } else {
                    Message::Input(path)
                });
            }
            ctx.request_repaint();
        });
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(input) = self.input.clone() else {
            return;
        };
        let folder = input.is_dir() || dutchman::batch::extension_of(&input) == "zip";
        let out = dutchman::doctor::default_output(&input);
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        let settings = dutchman::doctor::Settings {
            jobs: std::num::NonZeroUsize::new(self.jobs),
            memory: self.memory_mb.saturating_mul(1 << 20),
            diagnose: dutchman::diagnose::Settings {
                step_path: self.step.clone(),
                target_part: Some(self.target),
                memory_limit: Some(self.memory_mb.saturating_mul(1 << 20)),
                ..dutchman::diagnose::Settings::default()
            },
        };
        let locale = self.locale;
        self.running = true;
        self.status = i18n::text(locale, Text::DoctorChecking).into();
        self.report = None;
        self.previews.clear();
        std::thread::spawn(move || {
            let report = if folder {
                dutchman::doctor::run(&input, &out, &settings, &|done, total| {
                    let _ = sender.send(Message::Progress(done, total));
                    ctx.request_repaint();
                })
            } else {
                // Keep each explicit matching-STEP check separate from previous diagnose runs.
                let next = dutchman::batch::default_output(&out);
                dutchman::diagnose::run(&input, &next, &settings.diagnose, &|_| {})
            };
            if let Ok(report) = &report {
                if folder {
                    if let Ok(bytes) = std::fs::read(out.join("local-key.json")) {
                        if let Ok(key) = serde_json::from_slice::<Value>(&bytes) {
                            for file in key
                                .get("files")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .take(16)
                            {
                                if let Some(checkpoint) =
                                    file.get("checkpoint").and_then(Value::as_str)
                                {
                                    let number = file
                                        .get("file")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(0)
                                        .to_string();
                                    send_previews(
                                        &PathBuf::from(checkpoint).join("diagnose/preview"),
                                        &i18n::format(
                                            locale,
                                            Text::DoctorPreviewFile,
                                            &[("number", &number)],
                                        ),
                                        locale,
                                        &sender,
                                    );
                                }
                            }
                        }
                    }
                } else if let Some(path) = report.pointer("/paths/report").and_then(Value::as_str) {
                    if let Some(parent) = std::path::Path::new(path).parent() {
                        send_previews(
                            &parent.join("preview"),
                            i18n::text(locale, Text::DoctorPreviewDesign),
                            locale,
                            &sender,
                        );
                    }
                }
            }
            let _ = sender.send(Message::Finished(report));
            ctx.request_repaint();
        });
    }

    /// Returns true after the user chooses to leave the page.
    pub(crate) fn ui(&mut self, ctx: &egui::Context) -> bool {
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                Message::Input(input) => {
                    self.step = None;
                    self.input = Some(input.clone());
                    self.plan = None;
                    let sender = self.sender.clone();
                    let ctx = ctx.clone();
                    let locale = self.locale;
                    std::thread::spawn(move || {
                        let plan = dutchman::batch::plan(
                            std::slice::from_ref(&input),
                            &dutchman::doctor::default_output(&input),
                        );
                        let mut summary = plan.description;
                        for job in plan.jobs.iter().take(100) {
                            if let Some(step) = &job.fallback {
                                summary.push('\n');
                                summary.push_str(&i18n::format(
                                    locale,
                                    Text::DoctorMatchingStepPath,
                                    &[("path", &step.display().to_string())],
                                ));
                            }
                        }
                        let _ = sender.send(Message::Plan(summary));
                        ctx.request_repaint();
                    });
                    self.report = None;
                }
                Message::Plan(text) => self.plan = Some(text),
                Message::Preview(label, image) => {
                    let texture =
                        ctx.load_texture(label.clone(), image, egui::TextureOptions::LINEAR);
                    self.previews.push((label, texture));
                }
                Message::Step(step) => {
                    self.step = Some(step);
                    self.report = None;
                }
                Message::Progress(done, total) => {
                    self.status = i18n::format(
                        self.locale,
                        Text::DoctorProgress,
                        &[("done", &done.to_string()), ("total", &total.to_string())],
                    )
                }
                Message::Finished(result) => {
                    self.running = false;
                    match result {
                        Ok(report) => {
                            self.status = i18n::text(self.locale, Text::DoctorFinished).into();
                            self.report_folder = report
                                .pointer("/paths/report")
                                .and_then(Value::as_str)
                                .and_then(|p| std::path::Path::new(p).parent())
                                .map(std::path::Path::to_path_buf);
                            self.report = Some(report);
                        }
                        Err(why) => self.status = why,
                    }
                }
            }
        }
        let mut close = false;
        let mut selected = None;
        let locale = self.locale;
        let t = |text| i18n::text(locale, text);
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading(t(Text::DoctorTitle));
            ui.label(t(Text::DoctorIntro));
            ui.label(t(Text::DoctorPrivacy));
            ui.add_enabled_ui(!self.running, |ui| {
                if ui.button(t(Text::DoctorChooseFolder)).clicked() {
                    self.pick(false, ctx);
                }
                if let Some(input) = &self.input {
                    ui.label(input.display().to_string());
                }
                if let Some(plan) = &self.plan {
                    ui.label(plan);
                }
                ui.horizontal(|ui| {
                    ui.label(t(Text::DoctorConcurrentDesigns));
                    ui.add(egui::DragValue::new(&mut self.jobs).range(1..=64));
                    ui.label(t(Text::DoctorTotalMemory));
                    ui.add(egui::DragValue::new(&mut self.memory_mb).range(256..=1_048_576));
                });
                let file = self
                    .input
                    .as_ref()
                    .is_some_and(|p| p.is_file() && dutchman::batch::extension_of(p) != "zip");
                if file {
                    if ui.button(t(Text::DoctorAddMatchingStep)).clicked() {
                        self.pick(true, ctx);
                    }
                    if let Some(step) = &self.step {
                        ui.label(i18n::format(
                            locale,
                            Text::DoctorMatchingStepPath,
                            &[("path", &step.display().to_string())],
                        ));
                    }
                    ui.horizontal(|ui| {
                        ui.label(t(Text::DoctorPartToCheck));
                        ui.add(egui::DragValue::new(&mut self.target).range(1..=100_000));
                    });
                }
                if ui
                    .add_enabled(
                        self.input.is_some(),
                        egui::Button::new(t(Text::DoctorStart)),
                    )
                    .clicked()
                {
                    self.start(ctx);
                }
                if ui.button(t(Text::DoctorBack)).clicked() {
                    close = true;
                }
            });
            ui.label(&self.status);
            for pair in self.previews.chunks(2) {
                ui.columns(2, |columns| {
                    for ((label, texture), column) in pair.iter().zip(columns.iter_mut()) {
                        column.label(label);
                        column.add(
                            egui::Image::new(texture).fit_to_exact_size(egui::vec2(300.0, 225.0)),
                        );
                    }
                });
            }
            if let Some(report) = &self.report {
                for part in report
                    .pointer("/report/parts")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(number) = part
                        .get("part")
                        .and_then(Value::as_u64)
                        .and_then(|n| usize::try_from(n).ok())
                    {
                        let label = i18n::format(
                            locale,
                            Text::DoctorTargetPart,
                            &[("number", &number.to_string())],
                        );
                        if ui.selectable_label(number == self.target, label).clicked() {
                            selected = Some(number);
                        }
                    }
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if let Some(files) = report.get("files").and_then(Value::as_array) {
                        for file in files {
                            let number = file.get("file").and_then(Value::as_u64).unwrap_or(0);
                            let counts = file.get("completeness").filter(|c| c.is_object());
                            let n = |key: &str| {
                                counts
                                    .and_then(|c| c.get(key))
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0)
                            };
                            let status = if file.get("converted") != Some(&Value::Bool(true)) {
                                Text::DoctorStatusNeedsReview
                            } else if n("placed_empty") > 0 || n("left_out") > 0 {
                                Text::DoctorStatusIncomplete
                            } else {
                                Text::DoctorStatusConverted
                            };
                            ui.label(i18n::format(
                                locale,
                                Text::DoctorFileStatus,
                                &[("number", &number.to_string()), ("status", t(status))],
                            ));
                            if counts.is_some() {
                                ui.label(i18n::format(
                                    locale,
                                    Text::DoctorPlacements,
                                    &[
                                        ("placed", &n("placed").to_string()),
                                        ("placements", &n("placements").to_string()),
                                        ("placed_empty", &n("placed_empty").to_string()),
                                        ("left_out", &n("left_out").to_string()),
                                    ],
                                ));
                            }
                        }
                    }
                    let anonymous = report.get("report").unwrap_or(report);
                    let step = t(Text::DoctorComparisonStep);
                    comparison_ui(ui, locale, step, anonymous.get("step_comparison"));
                    for file in anonymous
                        .get("files")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        comparison_ui(ui, locale, step, file.get("step_comparison"));
                        comparison_ui(
                            ui,
                            locale,
                            t(Text::DoctorComparisonGeometry),
                            file.get("geometry_checks"),
                        );
                    }
                    for finding in anonymous
                        .get("findings")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        let count = finding.get("count").and_then(Value::as_u64).unwrap_or(0);
                        let codes = finding
                            .pointer("/signature/error/codes")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ");
                        let codes = if codes.is_empty() {
                            t(Text::DoctorConversionStopped)
                        } else {
                            &codes
                        };
                        ui.label(i18n::format(
                            locale,
                            Text::DoctorOccurrences,
                            &[("count", &count.to_string()), ("codes", codes)],
                        ));
                    }
                    ui.collapsing(t(Text::DoctorReportDetails), |ui| {
                        ui.monospace(serde_json::to_string_pretty(anonymous).unwrap_or_default());
                    });
                });
            }
        });
        if let (Some(number), Some(folder)) = (selected, self.report_folder.as_ref()) {
            match dutchman::diagnose::select_target(folder, number) {
                Ok(report) => {
                    self.target = number;
                    if let Some(field) = self.report.as_mut().and_then(|r| r.get_mut("report")) {
                        *field = report;
                    }
                }
                Err(why) => self.status = why,
            }
        }
        close
    }
}

fn comparison_ui(ui: &mut egui::Ui, locale: Locale, title: &str, comparison: Option<&Value>) {
    let Some(comparison) = comparison.filter(|v| !v.is_null()) else {
        return;
    };
    ui.separator();
    ui.label(title);
    ui.label(i18n::text(locale, Text::DoctorAdvisory));
    if comparison.get("status").and_then(Value::as_str) != Some("measured") {
        ui.label(i18n::text(locale, Text::DoctorMeasurementsUnavailable));
    }
    for row in comparison
        .get("parts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(100)
    {
        let body = row.get("body").and_then(Value::as_u64).map_or_else(
            || i18n::text(locale, Text::DoctorUnmatchedReference).to_owned(),
            |n| i18n::format(locale, Text::DoctorBody, &[("number", &n.to_string())]),
        );
        let status = if row.get("looks_wrong") == Some(&Value::Bool(true)) {
            Text::DoctorReviewDifference
        } else if row.get("status").and_then(Value::as_str) == Some("incomplete") {
            Text::DoctorMeasurementsIncomplete
        } else {
            Text::DoctorWithinThresholds
        };
        ui.label(i18n::format(
            locale,
            Text::DoctorBodyStatus,
            &[("body", &body), ("status", i18n::text(locale, status))],
        ));
        let volume = row
            .pointer("/differences/volume_relative")
            .and_then(Value::as_f64);
        let placement = row
            .pointer("/differences/placement_mm")
            .and_then(Value::as_f64);
        if let (Some(volume), Some(placement)) = (volume, placement) {
            ui.label(i18n::format(
                locale,
                Text::DoctorDifferences,
                &[
                    ("volume", &format!("{:.2}", volume * 100.0)),
                    ("placement", &format!("{placement:.3}")),
                ],
            ));
        }
    }
}

fn send_previews(folder: &std::path::Path, label: &str, locale: Locale, sender: &Sender<Message>) {
    let captions = [
        ("step", Text::DoctorPreviewStep),
        ("geometry", Text::DoctorPreviewConverted),
    ];
    for (kind, caption) in captions {
        for (name, side) in [
            ("original", Text::DoctorStoredSource),
            ("converted", caption),
        ] {
            let path = folder.join(kind).join(format!("{name}.png"));
            if !std::fs::metadata(&path).is_ok_and(|m| m.len() <= (4 << 20)) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(mut reader) =
                image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()
            else {
                continue;
            };
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(640);
            limits.max_image_height = Some(480);
            limits.max_alloc = Some(16 << 20);
            reader.limits(limits);
            let Ok(image) = reader.decode() else { continue };
            let image = image.to_rgba8();
            let size = [image.width() as usize, image.height() as usize];
            let _ = sender.send(Message::Preview(
                i18n::format(
                    locale,
                    Text::DoctorPreviewCaption,
                    &[("label", label), ("side", i18n::text(locale, side))],
                ),
                egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;
    #[test]
    fn page_exposes_local_controls_without_starting_work() {
        let mut harness = egui_kittest::Harness::new_state(
            |ctx, page: &mut Page| {
                page.ui(ctx);
            },
            Page::new(None),
        );
        harness.run_steps(2);
        harness.get_by_label("Check a folder");
        harness.get_by_label("Start local checks");
        assert!(!harness.state().running);
    }

    #[test]
    fn progress_and_the_end_of_a_check_read_as_before() {
        let page = Page::new(None);
        page.sender.send(Message::Progress(1, 3)).unwrap();
        let mut harness = egui_kittest::Harness::new_state(
            |ctx, page: &mut Page| {
                page.ui(ctx);
            },
            page,
        );
        harness.run_steps(2);
        harness.get_by_label("Checked 1 of 3 designs");
        let sender = harness.state().sender.clone();
        sender
            .send(Message::Finished(Ok(serde_json::json!({}))))
            .unwrap();
        harness.run_steps(2);
        harness.get_by_label("Checks finished. Review findings; nothing was sent.");
    }

    #[test]
    fn doctor_shows_empty_placements_as_incomplete() {
        let mut page = Page::new(None);
        page.report = Some(serde_json::json!({"files": [{"file": 1, "converted": true,
            "completeness": {"placed": 67, "placed_empty": 13, "placements": 88, "left_out": 8}}]}));
        let mut harness = egui_kittest::Harness::new_state(
            |ctx, page: &mut Page| {
                page.ui(ctx);
            },
            page,
        );
        harness.run_steps(2);
        harness.get_by_label("File 1: Incomplete");
        harness.get_by_label("67 of 88 placements placed; 13 placed empty; 8 left out");
    }

    #[test]
    fn a_language_with_every_string_pending_shows_the_english_page() {
        let mut page = Page::new(None);
        page.locale = Locale::Pending;
        page.report = Some(serde_json::json!({
            "files": [{"file": 2, "converted": false}],
            "report": {
                "step_comparison": {"status": "measured", "parts": [{"body": 1,
                    "looks_wrong": true,
                    "differences": {"volume_relative": 0.0125, "placement_mm": 0.04}}]},
                "findings": [{"count": 3}],
            },
        }));
        let mut harness = egui_kittest::Harness::new_state(
            |ctx, page: &mut Page| {
                page.ui(ctx);
            },
            page,
        );
        harness.run_steps(2);
        harness.get_by_label("Check a folder");
        harness.get_by_label("File 2: Needs review");
        harness.get_by_label("Matching STEP");
        harness.get_by_label("Body 1: Review difference");
        harness.get_by_label("Volume difference 1.25%; position difference 0.040 mm");
        harness.get_by_label("3 occurrence(s): Conversion stopped");
    }

    #[test]
    fn clicking_a_part_saves_the_local_report_target() {
        let dir = tempfile::tempdir().unwrap();
        let report = serde_json::json!({"schema": dutchman::diagnose::SCHEMA,
            "parts": [{"part":1,"outcome":"ok"},{"part":2,"outcome":"ok"}], "summary": {"parts":2}});
        std::fs::write(dir.path().join("report.json"), report.to_string()).unwrap();
        let mut page = Page::new(None);
        page.report = Some(serde_json::json!({"report":report}));
        page.report_folder = Some(dir.path().to_path_buf());
        let mut harness = egui_kittest::Harness::new_state(
            |ctx, page: &mut Page| {
                page.ui(ctx);
            },
            page,
        );
        harness.run_steps(2);
        harness.get_by_label("Target part 2").click();
        harness.step();
        assert_eq!(harness.state().target, 2);
        assert_eq!(
            dutchman::diagnose::report_from(dir.path()).unwrap()["target_part"],
            2
        );
    }
}

#[cfg(test)]
mod captured_step_tests {
    #[test]
    fn onshape_attachment_is_selected_without_a_sidecar() {
        use std::io::Write;
        for present in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let input = dir.path().join("Sketch.onshape-bundle");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&input).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(br#"{"root_element":"studio"}"#).unwrap();
            if present {
                zip.start_file("partstudios/studio/export.step", options)
                    .unwrap();
                zip.write_all(b"synthetic STEP").unwrap();
            }
            zip.finish().unwrap();
            let page = super::Page::new(Some(input));
            assert_eq!(page.step.is_some(), present);
            if let Some(step) = page.step {
                assert_eq!(std::fs::read(step).unwrap(), b"synthetic STEP");
            }
        }
    }
}
