//! Local diagnosis wizard. Every operation starts with a click; network submission is absent.
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use dutchman::diagnose::{narrow, Settings};
use eframe::egui;
use serde_json::Value;

use crate::i18n::{text, Locale, Text};

enum Message {
    Progress(String),
    Finished(Result<Value, String>),
    Checked(PathBuf, Result<Value, String>),
    Cancelled,
}

/// State retained while the wizard works off the UI thread.
pub(crate) struct Wizard {
    input: PathBuf,
    _captured_step: Option<tempfile::TempPath>,
    out: PathBuf,
    settings: narrow::NarrowSettings,
    receiver: Option<Receiver<Message>>,
    progress: String,
    recipe: String,
    summary: String,
    small: Option<PathBuf>,
    checked: bool,
    report_ready: bool,
    /// The language the window's own text is shown in.
    locale: Locale,
    /// Where the window opens, so it stays clear of the app's top row.
    pub(crate) top: f32,
}

/// One line of the recipe as it is shown: a heading, or a line of text.
#[derive(Debug, PartialEq, Eq)]
enum RecipeLine<'a> {
    Heading(&'a str),
    Text(&'a str),
}

/// The recipe's Markdown as headings and lines, leaving out headings with nothing under them
/// and blank lines.
fn recipe_lines(recipe: &str) -> Vec<RecipeLine<'_>> {
    let mut lines: Vec<RecipeLine<'_>> = Vec::new();
    for line in recipe.lines().map(str::trim_end) {
        let heading = line.trim_start_matches('#');
        if heading.len() < line.len() && heading.starts_with(' ') {
            if matches!(lines.last(), Some(RecipeLine::Heading(_))) {
                lines.pop();
            }
            lines.push(RecipeLine::Heading(heading.trim()));
        } else if !line.trim().is_empty() {
            lines.push(RecipeLine::Text(line));
        }
    }
    if matches!(lines.last(), Some(RecipeLine::Heading(_))) {
        lines.pop();
    }
    lines
}

impl Wizard {
    pub(crate) fn new(input: PathBuf, options: dutchman::ConvertOptions) -> Self {
        let name = input.file_name().unwrap_or_default().to_string_lossy();
        let out = input.with_file_name(format!("{name}.diagnosis"));
        let captured = crate::onshape::matching_step(&input);
        let step_path = captured.as_ref().map(|path| path.to_path_buf());
        Self {
            _captured_step: captured,
            input,
            out,
            settings: narrow::NarrowSettings::new(
                Settings {
                    options,
                    step_path,
                    ..Default::default()
                },
                None,
            ),
            receiver: None,
            progress: String::new(),
            recipe: String::new(),
            summary: String::new(),
            small: None,
            checked: false,
            report_ready: false,
            locale: Locale::default(),
            top: 80.0,
        }
    }

    pub(crate) fn start(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        self.receiver = Some(receive);
        self.progress = text(self.locale, Text::DiagnoseStarting).into();
        self.checked = false;
        self.report_ready = false;
        let (input, out, settings, ctx) = (
            self.input.clone(),
            self.out.clone(),
            self.settings.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            let result = narrow::run(&input, &out, &settings, &|progress| {
                let _ = send.send(Message::Progress(progress.to_string()));
                ctx.request_repaint();
            });
            let _ = send.send(Message::Finished(result));
            ctx.request_repaint();
        });
    }

    fn check(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        self.receiver = Some(receive);
        self.checked = false;
        self.report_ready = false;
        let (out, settings, ctx) = (self.out.clone(), self.settings.clone(), ctx.clone());
        let title = text(self.locale, Text::DiagnoseChooseSmallFile);
        std::thread::spawn(move || {
            let picked =
                pollster::block_on(rfd::AsyncFileDialog::new().set_title(title).pick_file());
            if let Some(file) = picked {
                let small = file.path().to_path_buf();
                let result = narrow::same_failure(&small, &out, &settings, &|progress| {
                    let _ = send.send(Message::Progress(progress.to_string()));
                    ctx.request_repaint();
                });
                let _ = send.send(Message::Checked(small, result));
            } else {
                let _ = send.send(Message::Cancelled);
            }
            ctx.request_repaint();
        });
    }

    fn report(&mut self, ctx: &egui::Context) {
        let Some(small) = self.small.clone() else {
            return;
        };
        let (send, receive) = channel();
        self.receiver = Some(receive);
        let (out, ctx) = (self.out.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = narrow::make_report(&small, &out);
            let _ = send.send(Message::Finished(result));
            ctx.request_repaint();
        });
    }

    /// Returns true when the user closes an idle wizard.
    pub(crate) fn ui(&mut self, ctx: &egui::Context) -> bool {
        let messages: Vec<_> = self
            .receiver
            .as_ref()
            .map(|r| r.try_iter().collect())
            .unwrap_or_default();
        for message in messages {
            match message {
                Message::Progress(text) => self.progress = text,
                Message::Cancelled => self.receiver = None,
                Message::Finished(result) => {
                    self.receiver = None;
                    match result {
                        Ok(value) => {
                            self.summary = value
                                .get("summary")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            if let Some(recipe) =
                                value.pointer("/result/recipe").and_then(Value::as_str)
                            {
                                self.recipe = recipe.to_owned();
                            }
                            self.report_ready = value.get("schema").and_then(Value::as_str)
                                == Some(dutchman::json::MADE_REPORT);
                        }
                        Err(message) => self.summary = message,
                    }
                }
                Message::Checked(small, result) => {
                    self.receiver = None;
                    self.small = Some(small);
                    match result {
                        Ok(value) => {
                            self.checked = matches!(
                                value.get("verdict").and_then(Value::as_str),
                                Some("same" | "too_broad")
                            );
                            self.summary = value
                                .get("summary")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                        }
                        Err(message) => self.summary = message,
                    }
                }
            }
        }
        let busy = self.receiver.is_some();
        let mut close = false;
        let locale = self.locale;
        let t = |id| text(locale, id);
        egui::Window::new(t(Text::DiagnoseTitle))
            .default_width(660.0)
            .default_pos(egui::pos2(24.0, self.top))
            .show(ctx, |ui| {
                ui.label(t(Text::DiagnoseWorksLocally));
                ui.label(t(Text::DiagnoseResumesFromCheckpoint));
                if busy {
                    ui.spinner();
                    ui.label(&self.progress);
                }
                ui.label(&self.summary);
                egui::ScrollArea::vertical()
                    .max_height(380.0)
                    .show(ui, |ui| {
                        for line in recipe_lines(&self.recipe) {
                            match line {
                                RecipeLine::Heading(text) => {
                                    ui.label(egui::RichText::new(text).strong());
                                }
                                RecipeLine::Text(text) => {
                                    ui.label(text);
                                }
                            }
                        }
                    });
                ui.add_enabled_ui(!busy, |ui| {
                    if ui.button(t(Text::DiagnoseResume)).clicked() {
                        self.start(ctx);
                    }
                    if ui
                        .add_enabled(
                            !self.recipe.is_empty(),
                            egui::Button::new(t(Text::DiagnoseCheckSmallFile)),
                        )
                        .clicked()
                    {
                        self.check(ctx);
                    }
                    if ui
                        .add_enabled(self.checked, egui::Button::new(t(Text::DiagnoseMakeReport)))
                        .clicked()
                    {
                        self.report(ctx);
                    }
                    if self.report_ready {
                        ui.label(t(Text::DiagnoseReportReady));
                    }
                    if ui.button(t(Text::DiagnoseOpenFolder)).clicked() {
                        if let Err(message) = crate::platform::reveal(&self.out) {
                            self.summary = message;
                        }
                    }
                    if ui.button(t(Text::DiagnoseClose)).clicked() {
                        close = true;
                    }
                });
            });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn the_recipe_shows_headings_without_markdown_and_drops_empty_ones() {
        let lines = recipe_lines("### Fusion\n1. Make a new sketch.\n\n### Inventor\n### SolidWorks\n2. Export it.\n### Empty\n");
        assert_eq!(
            lines,
            [
                RecipeLine::Heading("Fusion"),
                RecipeLine::Text("1. Make a new sketch."),
                RecipeLine::Heading("SolidWorks"),
                RecipeLine::Text("2. Export it."),
            ]
        );
    }

    #[test]
    fn progress_recipe_and_report_controls_follow_the_worker_results() {
        let mut wizard = Wizard::new(PathBuf::from("synthetic.f3d"), Default::default());
        let (send, receiver) = channel();
        wizard.receiver = Some(receiver);
        send.send(Message::Progress(
            "step 3 of 5: narrowing part 17 (feature 41 of 80)".into(),
        ))
        .unwrap();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(900.0, 800.0))
            .build_state(
                |ctx, wizard: &mut Wizard| {
                    wizard.ui(ctx);
                },
                wizard,
            );
        harness.run_steps(2);
        harness.get_by_label("step 3 of 5: narrowing part 17 (feature 41 of 80)");
        send.send(Message::Finished(Ok(serde_json::json!({"summary": "Failure narrowed.", "result": {"recipe": "1. Make a new sketch.\n2. Use a 20 mm rectangle."}})))).unwrap();
        harness.run_steps(2);
        harness.get_by_label("Failure narrowed.");
        harness.get_by_label("1. Make a new sketch.");
        harness.get_by_label("Check my small file");
        assert!(!harness.state().checked);
        assert!(!harness.state().report_ready);
        // Closing an idle wizard is a click; it does not start any background work.
        harness.get_by_label("Close").click();
        harness.run_steps(2);
        assert!(harness.state().receiver.is_none());
    }

    #[test]
    fn a_language_with_every_string_pending_shows_the_english_window() {
        let mut wizard = Wizard::new(PathBuf::from("synthetic.f3d"), Default::default());
        wizard.locale = Locale::Pending;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(900.0, 800.0))
            .build_state(
                |ctx, wizard: &mut Wizard| {
                    wizard.ui(ctx);
                },
                wizard,
            );
        harness.run_steps(2);
        harness.get_by_label("Diagnose this file");
        harness.get_by_label("Works locally. Keep the original and local-key.json private.");
        harness.get_by_label("Resume diagnosis");
        harness.get_by_label("Check my small file");
        harness.get_by_label("Make the report");
        harness.get_by_label("Open diagnosis folder");
        harness.get_by_label("Close");
    }
}
