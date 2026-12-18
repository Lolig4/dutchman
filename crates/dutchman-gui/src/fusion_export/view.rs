//! The "Export from Fusion" window: waiting for the exporter, the design picker, progress,
//! and how an export ended.
use std::collections::BTreeSet;
use std::path::PathBuf;

use eframe::egui::{self, RichText};

use super::inventory::{Folder, Hub, Project};
use super::job::Next;
use super::{Panel, Stage};
use crate::i18n::{self, Locale, Text};
use crate::theme;

impl Panel {
    /// Draws the window; returns the export folder once it is ready to convert.
    pub(crate) fn window(&mut self, ctx: &egui::Context, top: f32) -> Option<PathBuf> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut convert = None;
        let height = (ctx.content_rect().height() - top - 40.0).max(240.0);
        egui::Window::new(tr(Text::FusionWindowTitle))
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-24.0, top + 8.0))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(540.0)
            .max_height(height)
            .show(ctx, |ui| {
                ui.set_max_width(540.0);
                match self.stage {
                    Stage::NoAgent => self.no_agent_ui(ui),
                    Stage::Listing => self.listing_ui(ui),
                    Stage::ListFailed => self.list_failed_ui(ui),
                    Stage::Picking => self.picking_ui(ui, height),
                    Stage::Exporting => self.exporting_ui(ui),
                    Stage::Finished => convert = self.finished_ui(ui),
                }
                self.error_ui(ui);
            });
        self.open = open && self.open;
        convert
    }

    /// No exporter has announced itself: what is missing, and the one-click install.
    fn no_agent_ui(&mut self, ui: &mut egui::Ui) {
        self.installer.ui(ui, self.offered, &self.presence);
    }

    fn list_failed_ui(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let why = self
            .list_error
            .clone()
            .unwrap_or_else(|| tr(Text::FusionWindowListFailed).to_owned());
        ui.label(RichText::new(why).color(p.danger));
        if ui.button(tr(Text::FusionWindowTryAgain)).clicked() {
            self.list_designs();
        }
    }

    fn listing_ui(&mut self, ui: &mut egui::Ui) {
        let reading = self.reading_list;
        ui.horizontal(|ui| {
            ui.spinner();
            let text = match self.running.as_ref().and_then(|r| r.status.as_ref()) {
                _ if reading => tr(Text::FusionWindowReadingList),
                Some(status) if status.state == "running" => tr(Text::FusionWindowListing),
                _ => tr(Text::FusionWindowAsking),
            };
            ui.label(text);
        });
        if self.show_waiting_hint() {
            ui.label(tr(Text::FusionWindowWaitingHint));
        }
        if self.running.is_some() {
            self.stop_buttons(ui);
        }
    }

    /// Stop, which asks the exporter, and Stop waiting, which gives up on an answer.
    fn stop_buttons(&mut self, ui: &mut egui::Ui) {
        let stopping = self.running.as_ref().is_some_and(|r| r.stopping);
        ui.horizontal(|ui| {
            if stopping {
                ui.label(tr(Text::FusionWindowStopping));
            } else if ui.button(tr(Text::FusionWindowStop)).clicked() {
                self.stop();
            }
            if ui
                .button(tr(Text::FusionWindowStopWaiting))
                .on_hover_text(tr(Text::FusionWindowStopWaitingHelp))
                .clicked()
            {
                self.stop_waiting();
            }
        });
    }

    fn picking_ui(&mut self, ui: &mut egui::Ui, height: f32) {
        let Some(inventory) = self.inventory.take() else {
            return;
        };
        let total = inventory.count();
        if total == 0 {
            ui.label(tr(Text::FusionWindowNoDesigns));
        } else {
            ui.label(tr(Text::FusionWindowChoose));
            let search = ui.label(tr(Text::FusionWindowSearch));
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(tr(Text::FusionWindowSearchHint))
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(search.id);
            if self.shown_query.as_deref() != Some(self.query.as_str()) {
                self.shown = inventory.matching_ids(&self.query);
                self.shown_query = Some(self.query.clone());
            }
            let shown = self.shown.len();
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr(Text::FusionWindowSelectAllShown)).clicked() {
                    self.picked.extend(self.shown.iter().cloned());
                }
                if ui.button(tr(Text::FusionWindowClear)).clicked() {
                    self.picked.clear();
                }
                ui.label(shown_text(Locale::default(), shown, total));
            });
            let query = self.query.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .max_height((height - 230.0).max(120.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if self.shown.is_empty() {
                        ui.label(tr(Text::FusionWindowNoMatch));
                    }
                    for hub in &inventory.hubs {
                        hub_ui(ui, hub, &query, &mut self.picked);
                    }
                });
        }
        if inventory.unreadable > 0 {
            let p = theme::palette(ui);
            ui.label(
                RichText::new(unreadable_text(Locale::default(), inventory.unreadable))
                    .color(p.lantern_text),
            );
        }
        if inventory.stopped {
            let p = theme::palette(ui);
            ui.label(RichText::new(tr(Text::FusionWindowListStopped)).color(p.lantern_text));
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            let count = self.picked.len();
            let label = export_label(Locale::default(), count);
            if ui
                .add_enabled(count > 0, egui::Button::new(label))
                .clicked()
            {
                self.export_picked();
            }
            if ui.button(tr(Text::FusionWindowListAgain)).clicked() {
                self.list_designs();
            }
        });
        if self.inventory.is_none() {
            self.inventory = Some(inventory);
        }
    }

    fn exporting_ui(&mut self, ui: &mut egui::Ui) {
        let status = self.running.as_ref().and_then(|r| r.status.clone());
        let stopping = self.running.as_ref().is_some_and(|r| r.stopping);
        let queued = status.as_ref().is_none_or(|s| s.state == "queued");
        match &status {
            Some(status) if !queued => {
                let total = status.total.unwrap_or(0);
                let fraction = if total > 0 {
                    status.done as f32 / total as f32
                } else {
                    0.0
                };
                let text = progress_text(
                    Locale::default(),
                    status.current_number,
                    status.total,
                    status.done,
                );
                ui.add(egui::ProgressBar::new(fraction).text(text));
                if !status.message.is_empty() {
                    ui.label(&status.message);
                }
                if status.failed > 0 {
                    let p = theme::palette(ui);
                    ui.label(
                        RichText::new(failed_so_far_text(Locale::default(), status.failed))
                            .color(p.lantern_text),
                    );
                }
            }
            _ => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(Text::FusionWindowWaiting));
                });
                if let Some(status) = status.filter(|s| !s.message.is_empty()) {
                    ui.label(status.message);
                }
            }
        }
        if self.show_waiting_hint() {
            ui.label(tr(Text::FusionWindowWaitingHint));
        }
        if stopping {
            ui.label(tr(Text::FusionWindowStoppingAfter));
        }
        self.stop_buttons(ui);
    }

    fn finished_ui(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        let ended = self.ended.as_ref()?;
        let status = ended.status.clone();
        let p = theme::palette(ui);
        let kept = status.exported + status.up_to_date;
        let mut convert = false;
        let mut again = false;
        let mut choose = false;
        match status.state.as_str() {
            "done" => {
                ui.label(
                    RichText::new(some_failed_text(Locale::default(), status.failed, kept))
                        .color(p.lantern_text),
                );
                ui.label(tr(Text::FusionWindowTryFailedAgain));
                ui.horizontal_wrapped(|ui| {
                    again = ui.button(tr(Text::FusionWindowTryAgain)).clicked();
                    convert = kept > 0 && ui.button(tr(Text::FusionWindowConvert)).clicked();
                    choose = ui.button(tr(Text::FusionWindowChooseOther)).clicked();
                });
            }
            state => {
                let reason = status.reason.as_deref().unwrap_or(if state == "canceled" {
                    "canceled"
                } else {
                    "error"
                });
                let (text, next) = super::job::reason_info(reason, &status.message);
                let color = if state == "canceled" {
                    p.tide
                } else {
                    p.danger
                };
                ui.label(RichText::new(text).color(color));
                ui.horizontal_wrapped(|ui| {
                    match next {
                        Next::TryAgain => {
                            again = ui.button(tr(Text::FusionWindowTryAgain)).clicked()
                        }
                        _ if state == "canceled" => {
                            again = ui.button(tr(Text::FusionWindowContinue)).clicked();
                        }
                        _ => {}
                    }
                    if next == Next::ChooseAgain
                        && ui.button(tr(Text::FusionWindowListAgain)).clicked()
                    {
                        self.back_to_picking();
                        self.list_designs();
                    }
                    convert = kept > 0 && ui.button(tr(Text::FusionWindowConvert)).clicked();
                    if state != "failed" || next != Next::ChooseAgain {
                        choose = ui.button(tr(Text::FusionWindowChooseOther)).clicked();
                    }
                });
            }
        }
        if again {
            self.start_export();
        }
        if choose {
            self.back_to_picking();
        }
        if convert {
            return self.convert_what_exported();
        }
        None
    }

    fn error_ui(&mut self, ui: &mut egui::Ui) {
        if let Some((text, _)) = &self.error {
            let p = theme::palette(ui);
            ui.label(RichText::new(text).color(p.danger));
        }
    }
}

fn hub_ui(ui: &mut egui::Ui, hub: &Hub, query: &str, picked: &mut BTreeSet<String>) {
    let hub_hit = !query.is_empty() && hub.name.to_lowercase().contains(query);
    let visible: Vec<&Project> = hub
        .projects
        .iter()
        .filter(|p| {
            hub_hit || query.is_empty() || {
                let mut ids = Vec::new();
                p.root
                    .collect(query, p.name.to_lowercase().contains(query), &mut ids);
                !ids.is_empty()
            }
        })
        .collect();
    if visible.is_empty() {
        return;
    }
    let force = !query.is_empty();
    let mut header = egui::CollapsingHeader::new(format!("{} ({})", hub.name, hub.count()))
        .id_salt(("fx-hub", &hub.id))
        .default_open(true);
    if force {
        header = header.open(Some(true));
    }
    header.show(ui, |ui| {
        for project in visible {
            let hit = hub_hit || project.name.to_lowercase().contains(query);
            let mut header =
                egui::CollapsingHeader::new(format!("{} ({})", project.name, project.count()))
                    .id_salt(("fx-project", &hub.id, &project.id));
            if force {
                header = header.open(Some(true));
            }
            header.show(ui, |ui| {
                folder_ui(
                    ui,
                    &project.root,
                    query,
                    hit,
                    picked,
                    &(&hub.id, &project.id),
                );
            });
        }
    });
}

fn folder_ui(
    ui: &mut egui::Ui,
    folder: &Folder,
    query: &str,
    parent_hit: bool,
    picked: &mut BTreeSet<String>,
    path: &(&String, &String),
) {
    let hit = parent_hit || (!query.is_empty() && folder.name.to_lowercase().contains(query));
    if !folder.any_match(query, parent_hit) {
        return;
    }
    if !folder.name.is_empty() {
        let shown = if query.is_empty() {
            folder.count()
        } else {
            let mut here = Vec::new();
            folder.collect(query, parent_hit, &mut here);
            here.len()
        };
        let mut header = egui::CollapsingHeader::new(format!("{} ({})", folder.name, shown))
            .id_salt(("fx-folder", path.0, path.1, &folder.name));
        if !query.is_empty() {
            header = header.open(Some(true));
        }
        header.show(ui, |ui| body(ui, folder, query, hit, picked, path));
    } else {
        body(ui, folder, query, hit, picked, path);
    }
}

fn body(
    ui: &mut egui::Ui,
    folder: &Folder,
    query: &str,
    hit: bool,
    picked: &mut BTreeSet<String>,
    path: &(&String, &String),
) {
    for sub in &folder.folders {
        folder_ui(ui, sub, query, hit, picked, path);
    }
    for design in &folder.designs {
        if !(hit || query.is_empty() || design.name.to_lowercase().contains(query)) {
            continue;
        }
        let mut on = picked.contains(&design.id);
        if ui.checkbox(&mut on, &design.name).changed() {
            if on {
                picked.insert(design.id.clone());
            } else {
                picked.remove(&design.id);
            }
        }
    }
}

/// A string of this window in the app's language.
fn tr(text: Text) -> &'static str {
    i18n::text(Locale::default(), text)
}

/// How many designs the search shows, out of all of them.
fn shown_text(locale: Locale, shown: usize, total: usize) -> String {
    i18n::format(
        locale,
        Text::FusionWindowShown,
        &[("shown", &shown.to_string()), ("total", &total.to_string())],
    )
}

/// How many places in the account Fusion could not list.
fn unreadable_text(locale: Locale, count: usize) -> String {
    i18n::format(
        locale,
        Text::FusionWindowUnreadable,
        &[("count", &count.to_string())],
    )
}

/// The export button, with how many designs are picked.
fn export_label(locale: Locale, count: usize) -> String {
    match count {
        1 => i18n::text(locale, Text::FusionWindowExportOne).to_owned(),
        n => i18n::format(
            locale,
            Text::FusionWindowExportMany,
            &[("count", &n.to_string())],
        ),
    }
}

/// The progress bar's text: the design in progress, or how many are done.
fn progress_text(locale: Locale, current: Option<u64>, total: Option<u64>, done: u64) -> String {
    match (current, total) {
        (Some(n), Some(total)) => i18n::format(
            locale,
            Text::FusionWindowDesignOf,
            &[("number", &n.to_string()), ("total", &total.to_string())],
        ),
        (Some(n), None) => i18n::format(
            locale,
            Text::FusionWindowDesign,
            &[("number", &n.to_string())],
        ),
        _ => i18n::format(
            locale,
            Text::FusionWindowDone,
            &[("count", &done.to_string())],
        ),
    }
}

/// How many designs failed while the export is still running.
fn failed_so_far_text(locale: Locale, failed: u64) -> String {
    i18n::format(
        locale,
        Text::FusionWindowFailedSoFar,
        &[("count", &failed.to_string())],
    )
}

/// How a finished export with failures ended.
fn some_failed_text(locale: Locale, failed: u64, exported: u64) -> String {
    i18n::format(
        locale,
        Text::FusionWindowSomeFailed,
        &[
            ("failed", &failed.to_string()),
            ("exported", &exported.to_string()),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each string of the window with the English it had before it moved to the catalogs.
    const PLAIN: &[(Text, &str)] = &[
        (Text::FusionWindowTitle, "Export from Fusion"),
        (
            Text::FusionWindowListFailed,
            "Your Fusion designs could not be listed.",
        ),
        (Text::FusionWindowTryAgain, "Try again"),
        (
            Text::FusionWindowReadingList,
            "Reading the list of your designs…",
        ),
        (Text::FusionWindowListing, "Listing your Fusion designs…"),
        (
            Text::FusionWindowAsking,
            "Asking Fusion for the list of your designs…",
        ),
        (Text::FusionWindowStopping, "Stopping…"),
        (Text::FusionWindowStop, "Stop"),
        (Text::FusionWindowStopWaiting, "Stop waiting"),
        (
            Text::FusionWindowStopWaitingHelp,
            "Leave this step without waiting for Fusion",
        ),
        (
            Text::FusionWindowNoDesigns,
            "Fusion lists no designs in your account.",
        ),
        (
            Text::FusionWindowChoose,
            "Choose the designs to export. Everything they insert is exported with them.",
        ),
        (Text::FusionWindowSearch, "Search"),
        (
            Text::FusionWindowSearchHint,
            "Part of a hub, project, folder or design name",
        ),
        (Text::FusionWindowSelectAllShown, "Select all shown"),
        (Text::FusionWindowClear, "Clear"),
        (
            Text::FusionWindowListStopped,
            "The list is incomplete: it was stopped before every project was listed.",
        ),
        (Text::FusionWindowListAgain, "List my designs again"),
        (
            Text::FusionWindowWaiting,
            "Waiting for Fusion to take your export…",
        ),
        (
            Text::FusionWindowWaitingHint,
            "Nothing yet? In Fusion, press Shift+S (Utilities > Add-Ins), select FusionBulkExport on the Add-Ins tab and click Run, and close any open Fusion dialog: it cannot take a job while one is open.",
        ),
        (
            Text::FusionWindowStoppingAfter,
            "Stopping after the design in progress. What is finished is kept.",
        ),
        (
            Text::FusionWindowTryFailedAgain,
            "Try again to export the failed ones; the rest are kept.",
        ),
        (Text::FusionWindowConvert, "Convert what exported"),
        (Text::FusionWindowChooseOther, "Choose other designs"),
        (Text::FusionWindowContinue, "Continue the export"),
    ];

    #[test]
    fn the_window_reads_as_before_in_a_language_with_every_string_pending() {
        for locale in [Locale::En, Locale::Pending] {
            for (text, english) in PLAIN {
                assert_eq!(i18n::text(locale, *text), *english, "{text:?}");
            }
            assert_eq!(shown_text(locale, 1, 4), "1 of 4 designs shown");
            assert_eq!(
                unreadable_text(locale, 2),
                "Fusion could not list 2 places in your account; designs there are missing."
            );
            assert_eq!(export_label(locale, 0), "Export 0 designs");
            assert_eq!(export_label(locale, 1), "Export 1 design");
            assert_eq!(export_label(locale, 3), "Export 3 designs");
            assert_eq!(progress_text(locale, Some(2), Some(5), 1), "Design 2 of 5");
            assert_eq!(progress_text(locale, Some(2), None, 1), "Design 2");
            assert_eq!(progress_text(locale, None, Some(5), 1), "1 done");
            assert_eq!(failed_so_far_text(locale, 3), "3 failed so far");
            assert_eq!(
                some_failed_text(locale, 2, 7),
                "2 of your designs failed to export; 7 exported."
            );
        }
    }

    #[test]
    fn a_search_with_no_match_says_what_to_do_next_in_both_languages() {
        assert_eq!(
            i18n::text(Locale::En, Text::FusionWindowNoMatch),
            "Nothing matches your search. Clear it or try a shorter part of the name."
        );
        assert!(i18n::text(Locale::De, Text::FusionWindowNoMatch).starts_with("Nichts passt"));
    }

    #[test]
    fn the_app_language_gives_the_english_window() {
        for (text, english) in PLAIN {
            assert_eq!(tr(*text), *english, "{text:?}");
        }
    }
}
