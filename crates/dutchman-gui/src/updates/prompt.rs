//! Shared presentation state for automatic prompts and Settings.
use super::model::{Offer, Preferences, Snapshot};
use crate::i18n::{self, Locale, Text};
use eframe::egui;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Prompt {
    offers: BTreeMap<String, Offer>,
    selected: BTreeSet<String>,
    seen: BTreeSet<(String, String)>,
    pub open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Update,
    Remind,
    Skip,
}

impl Prompt {
    pub(super) fn dismiss(&mut self) {
        self.seen.extend(
            self.offers
                .iter()
                .map(|(id, offer)| (id.clone(), offer.version.clone())),
        );
        self.open = false;
    }

    pub(crate) fn allow_reminder(&mut self, item: &str, version: &str) {
        self.seen.remove(&(item.into(), version.into()));
    }

    /// Keep pending offers while work is active. New versions start checked.
    pub fn refresh(
        &mut self,
        snapshot: &Snapshot,
        preferences: &Preferences,
        now: u64,
        busy: bool,
    ) {
        let offers: BTreeMap<_, _> = snapshot
            .offers
            .iter()
            .filter(|(id, offer)| {
                snapshot.applicable(id)
                    && preferences.automatic
                    && preferences.eligible(id, &offer.version, now)
            })
            .map(|(id, offer)| (id.clone(), offer.clone()))
            .collect();
        for (id, offer) in &offers {
            if self
                .offers
                .get(id)
                .is_none_or(|old| old.version != offer.version)
            {
                self.selected.insert(id.clone());
            }
        }
        self.selected.retain(|id| offers.contains_key(id));
        self.offers = offers;
        if busy || self.offers.is_empty() {
            self.open = false;
        } else if self
            .offers
            .iter()
            .any(|(id, offer)| !self.seen.contains(&(id.clone(), offer.version.clone())))
        {
            self.open = true;
        }
    }

    /// Recheck activity on click, then return an immutable ordered installation plan.
    pub fn decide(
        &mut self,
        decision: Decision,
        preferences: &mut Preferences,
        now: u64,
        busy: bool,
    ) -> Vec<Offer> {
        if busy {
            self.open = false;
            return Vec::new();
        }
        let mut plan = Vec::new();
        for (id, offer) in &self.offers {
            match decision {
                Decision::Skip => preferences.skip(id, &offer.version),
                Decision::Remind => preferences.remind(id, &offer.version, now),
                Decision::Update if self.selected.contains(id) => plan.push(offer.clone()),
                Decision::Update => {}
            }
            if decision == Decision::Update {
                self.seen.insert((id.clone(), offer.version.clone()));
            }
        }
        // Modules and exporter finish before the app can restart.
        plan.sort_by_key(|offer| offer.item == "app");
        self.open = false;
        plan
    }

    pub(crate) fn window(
        &mut self,
        ctx: &egui::Context,
        busy: bool,
        locale: Locale,
    ) -> Option<Decision> {
        if !self.open || busy {
            return None;
        }
        let mut decision = None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("combined-updates-prompt"))
            .area(
                egui::Modal::default_area(egui::Id::new("combined-updates-prompt")).fade_in(false),
            )
            .frame(
                egui::Frame::popup(&ctx.style())
                    .fill(ctx.style().visuals.window_fill().to_opaque()),
            )
            .show(ctx, |ui| {
                ui.set_width(520.0_f32.min(ctx.content_rect().width() - 48.0).max(200.0));
                ui.horizontal(|ui| {
                    ui.heading(i18n::text(locale, Text::UpdatesTitle));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (rect, response) = ui.allocate_exact_size(
                            egui::Vec2::splat(ui.spacing().icon_width),
                            egui::Sense::click(),
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Button,
                                ui.is_enabled(),
                                i18n::text(locale, Text::UpdatesClose),
                            )
                        });
                        let visuals = ui.style().interact(&response);
                        let icon = rect.shrink(2.0).expand(visuals.expansion);
                        ui.painter().line_segment(
                            [icon.left_top(), icon.right_bottom()],
                            visuals.fg_stroke,
                        );
                        ui.painter().line_segment(
                            [icon.right_top(), icon.left_bottom()],
                            visuals.fg_stroke,
                        );
                        let response =
                            response.on_hover_text(i18n::text(locale, Text::UpdatesClose));
                        close = response.clicked();
                    });
                });
                ui.separator();
                let total = ui.available_width();
                let left_width = left_column_width(
                    ui,
                    total,
                    self.offers.iter().map(|(id, offer)| {
                        (
                            name(id, locale, NamePlace::Prompt).to_owned(),
                            i18n::format(
                                locale,
                                Text::UpdatesPromptVersions,
                                &[("installed", &offer.installed), ("version", &offer.version)],
                            ),
                            note_text(id, locale).to_owned(),
                        )
                    }),
                    ui.spacing().icon_width + ui.spacing().item_spacing.x,
                );
                for (id, offer) in &self.offers {
                    let notes = offer.summary.trim();
                    let summary = super::model::summary(notes);
                    let summary = if summary.is_empty() {
                        i18n::text(locale, Text::UpdatesPromptFallback).to_owned()
                    } else {
                        summary
                    };
                    columns(
                        ui,
                        left_width,
                        0.0,
                        |ui| {
                            let mut checked = self.selected.contains(id);
                            if ui
                                .checkbox(
                                    &mut checked,
                                    egui::RichText::new(name(id, locale, NamePlace::Prompt))
                                        .heading()
                                        .size(15.0)
                                        .strong(),
                                )
                                .changed()
                            {
                                if checked {
                                    self.selected.insert(id.clone());
                                } else {
                                    self.selected.remove(id);
                                }
                            }
                            let indent = ui.spacing().icon_width + ui.spacing().item_spacing.x;
                            note_label(ui, id, locale, indent);
                            ui.horizontal(|ui| {
                                ui.add_space(indent);
                                ui.label(i18n::format(
                                    locale,
                                    Text::UpdatesPromptVersions,
                                    &[("installed", &offer.installed), ("version", &offer.version)],
                                ));
                            });
                        },
                        |ui| summary_label(ui, &summary, notes),
                        |_| {},
                    );
                    ui.separator();
                }
                if self.selected.contains("app") {
                    ui.label(i18n::text(locale, Text::UpdatesRestart));
                }
                if self.offers.contains_key("solidcraft") {
                    ui.label(i18n::text(locale, Text::UpdatesSolidCraftHint));
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !self.selected.is_empty(),
                            egui::Button::new(i18n::text(locale, Text::UpdatesUpdate)),
                        )
                        .clicked()
                    {
                        decision = Some(Decision::Update);
                    }
                    if ui.button(i18n::text(locale, Text::UpdatesRemind)).clicked() {
                        decision = Some(Decision::Remind);
                    }
                    if ui.button(i18n::text(locale, Text::UpdatesSkip)).clicked() {
                        decision = Some(Decision::Skip);
                    }
                });
            });
        if decision.is_none() && (close || modal.should_close()) {
            self.dismiss();
        }
        decision
    }
}

/// The smaller gray note under a row's name, for the one row that needs it (the CAD Lifeboat app,
/// "Fusion and Onshape export").
pub(super) fn note_label(ui: &mut egui::Ui, id: &str, locale: Locale, indent: f32) {
    let note = note_text(id, locale);
    if note.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        ui.add_space(indent);
        ui.label(egui::RichText::new(note).small().weak());
    });
}

/// The note's text; empty for every row but the exporter's.
pub(super) fn note_text(id: &str, locale: Locale) -> &str {
    if id == "lifeboat" {
        i18n::text(locale, Text::UpdatesFusionNote)
    } else {
        ""
    }
}

/// The release-note summary in full, wrapped over as many lines as it needs. The complete notes
/// are on hover when they say more.
pub(super) fn summary_label(ui: &mut egui::Ui, summary: &str, notes: &str) {
    // Level the first line with the checkbox or button beside it.
    let line = ui.spacing().interact_size.y;
    let text = ui.text_style_height(&egui::TextStyle::Body);
    ui.add_space(((line - text) / 2.0).max(0.0));
    let response = ui.add(egui::Label::new(summary).wrap());
    if notes != summary {
        response.on_hover_text(notes);
    }
}

/// Width for the name/version column: the widest name or version line, at most 40% of the row.
pub(super) fn left_column_width(
    ui: &egui::Ui,
    total: f32,
    lines: impl Iterator<Item = (String, String, String)>,
    name_indent: f32,
) -> f32 {
    let measure = |text: String, size: f32| {
        ui.fonts_mut(|fonts| {
            let mut font = egui::TextStyle::Body.resolve(ui.style());
            font.size = size;
            fonts
                .layout_no_wrap(text, font, ui.visuals().text_color())
                .size()
                .x
        })
    };
    let widest = lines
        .map(|(name, versions, note)| {
            (measure(name, 15.0) + 8.0 + name_indent)
                .max(measure(versions, ui.text_style_height(&egui::TextStyle::Body)) + name_indent)
                .max(measure(note, ui.text_style_height(&egui::TextStyle::Small)) + name_indent)
        })
        .fold(0.0, f32::max);
    widest.clamp(96.0, (total * 0.4).max(96.0))
}

/// One top-aligned row: a left column, a middle column that takes the rest and wraps, and an
/// optional right column of fixed width (zero for none).
pub(super) fn columns(
    ui: &mut egui::Ui,
    left_width: f32,
    right_width: f32,
    left: impl FnOnce(&mut egui::Ui),
    middle: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui),
) {
    let gap = ui.spacing().item_spacing.x;
    let used = left_width
        + gap
        + if right_width > 0.0 {
            right_width + gap
        } else {
            0.0
        };
    let middle_width = (ui.available_width() - used).max(48.0);
    fn column(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(width);
                add(ui);
            },
        );
    }
    ui.horizontal_top(|ui| {
        column(ui, left_width, left);
        column(ui, middle_width, middle);
        if right_width > 0.0 {
            column(ui, right_width, right);
        }
    });
}

pub(crate) enum NamePlace {
    Prompt,
    Settings,
    Progress,
}
pub(crate) fn name(id: &str, locale: Locale, place: NamePlace) -> &str {
    let text = match (place, id) {
        (NamePlace::Prompt, "app") => Text::UpdatesPromptAppName,
        (NamePlace::Prompt, "electronics") => Text::UpdatesPromptElectronicsName,
        (NamePlace::Prompt, "lifeboat") => Text::UpdatesPromptFusionName,
        (NamePlace::Prompt, "solidcraft") => Text::UpdatesPromptSolidCraftName,
        (NamePlace::Settings, "app") => Text::UpdatesSettingsAppName,
        (NamePlace::Settings, "electronics") => Text::UpdatesSettingsElectronicsName,
        (NamePlace::Settings, "lifeboat") => Text::UpdatesSettingsFusionName,
        (NamePlace::Settings, "solidcraft") => Text::UpdatesSettingsSolidCraftName,
        (NamePlace::Progress, "app") => Text::UpdatesProgressAppName,
        (NamePlace::Progress, "electronics") => Text::UpdatesProgressElectronicsName,
        (NamePlace::Progress, "lifeboat") => Text::UpdatesProgressFusionName,
        (NamePlace::Progress, "solidcraft") => Text::UpdatesProgressSolidCraftName,
        (_, other) => return other,
    };
    i18n::text(locale, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::model::Action;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn escape_and_close_dismiss_without_skip_or_reminder() {
        for escape in [true, false] {
            let mut snapshot = snapshot(&["app"]);
            let preferences = Preferences::default();
            let before = serde_json::to_value(&preferences).unwrap();
            let mut prompt = Prompt::default();
            prompt.refresh(&snapshot, &preferences, 100, false);
            let mut h = egui_kittest::Harness::builder().build_state(
                |ctx, prompt: &mut Prompt| {
                    assert!(prompt.window(ctx, false, Locale::En).is_none());
                },
                prompt,
            );
            h.run_steps(3);
            if escape {
                h.key_press(egui::Key::Escape);
            } else {
                h.get_by_label("Close").click_accesskit();
            }
            h.run_steps(3);
            assert!(!h.state().open);
            h.state_mut().refresh(&snapshot, &preferences, 101, false);
            assert!(!h.state().open);
            assert_eq!(serde_json::to_value(&preferences).unwrap(), before);
            assert!(preferences.eligible("app", "0.4.4", 101));
            snapshot.offers.get_mut("app").unwrap().version = "0.5.0".into();
            h.state_mut().refresh(&snapshot, &preferences, 101, false);
            assert!(h.state().open);
        }
    }

    #[test]
    fn lifeboat_app_row_is_cad_lifeboat_with_its_note_in_both_places() {
        use egui_kittest::kittest::Queryable;
        for locale in [Locale::En, Locale::De] {
            let snapshot = snapshot(&["app", "electronics", "lifeboat"]);
            let prefs = Preferences::default();
            let mut prompt = Prompt::default();
            prompt.refresh(&snapshot, &prefs, 0, false);
            let mut window = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1280.0, 800.0))
                .build_state(
                    move |ctx, prompt: &mut Prompt| {
                        prompt.window(ctx, false, locale);
                    },
                    prompt,
                );
            window.run_steps(4);
            window.get_by_label("CAD Lifeboat");
            window.get_by_label(i18n::text(locale, Text::UpdatesFusionNote));
            assert!(window.query_by_label("Fusion exporter").is_none());
            let mut settings = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1280.0, 800.0))
                .build_ui(move |ui| {
                    super::super::settings::show(ui, &snapshot, &prefs, true, false, locale);
                });
            settings.run_steps(3);
            settings.get_by_label("CAD Lifeboat");
            settings.get_by_label(i18n::text(locale, Text::UpdatesFusionNote));
            assert!(settings.query_by_label("Fusion exporter").is_none());
            // The note widens the shared name column; the buttons stay lined up and visible.
            let skip = |source: &str| {
                settings
                    .get_by_label(&i18n::format(
                        locale,
                        Text::UpdatesRowSkipAccessible,
                        &[("name", source)],
                    ))
                    .rect()
            };
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
            for source in [
                "Dutchman",
                "CAD Lifeboat",
                i18n::text(locale, Text::UpdatesSettingsElectronicsName),
            ] {
                let rect = skip(source);
                assert!(screen.contains_rect(rect), "{locale:?}: {source}: {rect:?}");
                assert!(
                    (rect.right() - skip("Dutchman").right()).abs() < 1.0,
                    "{locale:?}: buttons line up in every row: {source}: {rect:?}"
                );
            }
        }
    }

    #[test]
    fn the_lifeboat_row_is_in_both_views_only_where_the_app_is_installed() {
        for installed in [false, true] {
            let ids: &[&str] = if installed {
                &["app", "electronics", "lifeboat"]
            } else {
                &["app", "electronics"]
            };
            let snapshot = snapshot(ids);
            let prefs = Preferences::default();
            let mut prompt = Prompt::default();
            prompt.refresh(&snapshot, &prefs, 0, false);
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(800.0, 800.0))
                .build_ui(move |ui| {
                    super::super::settings::show(ui, &snapshot, &prefs, true, false, Locale::En);
                });
            h.run_steps(3);
            for id in ["app", "electronics", "lifeboat"] {
                let in_settings = h
                    .query_by_label(name(id, Locale::En, NamePlace::Settings))
                    .is_some();
                assert_eq!(
                    in_settings,
                    prompt.offers.contains_key(id),
                    "{id}, installed={installed}"
                );
            }
        }
    }

    #[test]
    fn restart_line_tracks_the_dutchman_checkbox_live() {
        let mut prompt = Prompt::default();
        prompt.refresh(
            &snapshot(&["app", "electronics", "lifeboat"]),
            &Preferences::default(),
            0,
            false,
        );
        let mut h = egui_kittest::Harness::builder().build_state(
            |ctx, prompt: &mut Prompt| {
                prompt.window(ctx, false, Locale::En);
            },
            prompt,
        );
        h.run_steps(3);
        let restart = "Dutchman restarts at the end to finish its own update.";
        h.get_by_label(restart);
        h.get_by_label("Dutchman").click_accesskit();
        h.run_steps(3);
        assert!(h.query_by_label(restart).is_none());
        h.get_by_label("Dutchman").click_accesskit();
        h.run_steps(3);
        h.get_by_label(restart);
    }

    const LONG: &str =
        "Updates now arrive together in one window, so you choose what to install once. \
Each source keeps its own version and release notes. Nothing installs until you press Update.";

    fn long_snapshot() -> Snapshot {
        let mut snapshot = snapshot(&["app", "electronics", "lifeboat"]);
        for offer in snapshot.offers.values_mut() {
            offer.summary = format!("{LONG}\n\nFull notes follow here.");
        }
        snapshot
    }

    fn overlap(a: egui::Rect, b: egui::Rect) -> bool {
        a.shrink(0.5).intersects(b.shrink(0.5))
    }

    /// Nothing is shortened, clipped or covered at 1280x800 or at the smallest window.
    #[test]
    fn long_summaries_show_whole_without_clipping_or_overlap() {
        use egui_kittest::kittest::Queryable;
        for locale in [Locale::En, Locale::De] {
            for size in [egui::vec2(1280.0, 800.0), egui::vec2(520.0, 420.0)] {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                // The window.
                let mut prompt = Prompt::default();
                prompt.refresh(&long_snapshot(), &Preferences::default(), 0, false);
                let mut h = egui_kittest::Harness::builder()
                    .with_size(size)
                    .build_state(
                        move |ctx, prompt: &mut Prompt| {
                            prompt.window(ctx, false, locale);
                        },
                        prompt,
                    );
                h.run_steps(4);
                assert_eq!(h.query_all_by_label_contains("…").count(), 0);
                let sentences: Vec<_> = h.query_all_by_label(LONG).map(|n| n.rect()).collect();
                assert_eq!(sentences.len(), 3, "{locale:?} {size:?}");
                for (i, rect) in sentences.iter().enumerate() {
                    assert!(rect.height() > 30.0, "wrapped over several lines");
                    assert!(screen.contains_rect(*rect), "text clipped: {rect:?}");
                    for other in &sentences[i + 1..] {
                        assert!(!overlap(*rect, *other), "rows overlap");
                    }
                }
                for key in [Text::UpdatesUpdate, Text::UpdatesRemind, Text::UpdatesSkip] {
                    let button = i18n::text(locale, key);
                    let rect = h.get_by_label(button).rect();
                    assert!(screen.contains_rect(rect), "{button} not visible: {rect:?}");
                }
                // Settings.
                let snapshot = long_snapshot();
                let prefs = Preferences::default();
                let mut h = egui_kittest::Harness::builder()
                    .with_size(size)
                    .build_ui(move |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            super::super::settings::show(
                                ui, &snapshot, &prefs, true, false, locale,
                            );
                        });
                    });
                h.run_steps(4);
                assert_eq!(h.query_all_by_label_contains("…").count(), 0);
                let sentences: Vec<_> = h.query_all_by_label(LONG).map(|n| n.rect()).collect();
                assert_eq!(sentences.len(), 3, "{locale:?} {size:?}");
                let buttons: Vec<_> = h
                    .query_all_by_label_contains(if locale == Locale::De {
                        "aktualisieren"
                    } else {
                        "Update "
                    })
                    .chain(h.query_all_by_label_contains(if locale == Locale::De {
                        "überspringen"
                    } else {
                        "Skip "
                    }))
                    .map(|n| n.rect())
                    .collect();
                assert_eq!(buttons.len(), 6);
                for text in &sentences {
                    assert!(screen.contains_rect(*text), "text clipped: {text:?}");
                    for button in &buttons {
                        assert!(!overlap(*text, *button), "button covers text");
                    }
                }
                for button in &buttons {
                    assert!(button.right() <= size.x && button.left() >= 0.0);
                    assert!(button.top() >= 0.0);
                }
            }
        }
    }

    fn snapshot(ids: &[&str]) -> Snapshot {
        Snapshot {
            offers: ids
                .iter()
                .map(|id| {
                    (
                        (*id).into(),
                        Offer {
                            item: (*id).into(),
                            installed: "0.4.1".into(),
                            version: "0.4.4".into(),
                            summary: "New release".into(),
                            action: Action::Releases("https://example.test".into()),
                        },
                    )
                })
                .collect(),
            ..Snapshot::default()
        }
    }

    #[test]
    fn one_and_many_defer_until_idle_and_recheck_on_click() {
        for ids in [vec!["app"], vec!["app", "electronics", "lifeboat"]] {
            let mut prompt = Prompt::default();
            let mut prefs = Preferences::default();
            let snapshot = snapshot(&ids);
            prompt.refresh(&snapshot, &prefs, 0, true);
            assert!(!prompt.open);
            prompt.refresh(&snapshot, &prefs, 0, false);
            assert!(prompt.open);
            assert!(prompt
                .decide(Decision::Update, &mut prefs, 0, true)
                .is_empty());
            prompt.refresh(&snapshot, &prefs, 0, false);
            assert!(prompt.open);
            let plan = prompt.decide(Decision::Update, &mut prefs, 0, false);
            assert_eq!(plan.len(), ids.len());
            assert_eq!(plan.last().unwrap().item, "app");
        }
    }

    #[test]
    fn reminders_and_skips_are_per_version_and_survive_serialization() {
        for decision in [Decision::Skip, Decision::Remind] {
            let mut prompt = Prompt::default();
            let mut prefs = Preferences::default();
            let mut snapshot = snapshot(&["app", "electronics"]);
            prompt.refresh(&snapshot, &prefs, 100, false);
            prompt.decide(decision, &mut prefs, 100, false);
            let prefs: Preferences =
                serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
            assert!(!prefs.eligible("app", "0.4.4", 101));
            assert!(prefs.eligible("app", "0.4.5", 101));
            assert_eq!(
                prefs.eligible("app", "0.4.4", 100 + 3 * 86400),
                decision == Decision::Remind
            );
            snapshot.offers.get_mut("app").unwrap().version = "0.4.5".into();
            prompt.refresh(&snapshot, &prefs, 101, false);
            assert!(prompt.open);
        }
    }

    #[test]
    fn empty_snapshot_has_no_window_and_partial_error_keeps_healthy_offer() {
        let mut prompt = Prompt::default();
        let prefs = Preferences::default();
        prompt.refresh(&Snapshot::default(), &prefs, 0, false);
        assert!(!prompt.open);
        let mut snapshot = snapshot(&["electronics"]);
        snapshot
            .errors
            .insert("app".into(), "Try again later.".into());
        prompt.refresh(&snapshot, &prefs, 0, false);
        assert!(prompt.open);
        assert_eq!(prompt.offers.len(), 1);
    }
}

#[cfg(all(test, feature = "test-support"))]
mod screenshots {
    use super::super::model::Action;
    use super::*;
    #[cfg(feature = "test-support")]
    #[test]
    #[ignore = "renders GPU screenshots; set DUTCHMAN_GUI_SCREENSHOTS"]
    fn combined_update_screenshots() {
        let directory =
            std::path::PathBuf::from(std::env::var_os("DUTCHMAN_GUI_SCREENSHOTS").unwrap());
        let directory = if directory.is_absolute() {
            directory
        } else {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(directory)
        };
        std::fs::create_dir_all(&directory).unwrap();
        for (language, locale) in [("en", Locale::En), ("de-DE", Locale::De)] {
            for (theme, dark) in [("day", false), ("night", true)] {
                for view in ["three", "one", "settings"] {
                    let mut snapshot = Snapshot {
                        generation: 1,
                        installed: [
                            ("solidcraft".into(), "0.52.0".into()),
                            ("lifeboat".into(), "0.1.0".into()),
                        ]
                        .into(),
                        ..Snapshot::default()
                    };
                    if view != "one" {
                        snapshot.electronics =
                            Some(crate::module_update::Installed::Included("0.1.3".into()));
                    }
                    for id in if view == "one" {
                        vec!["app"]
                    } else {
                        vec!["app", "electronics", "lifeboat"]
                    } {
                        snapshot.offers.insert(
                            id.into(),
                            Offer {
                                item: id.into(),
                                installed: match id { "app" => "0.4.0", "electronics" => "0.1.3", _ => "0.1.0" }.into(),
                                version: match id { "app" => "0.5.0", "electronics" => "0.1.4", _ => "0.2.0" }.into(),
                                summary: match id {
                                    "app" => "Choose and install desktop updates together in one window.",
                                    "electronics" => "Keep component names and board placements when exporting assemblies. Circuit boards now keep their models in the finished design. Nothing changes for designs without boards.",
                                    _ => "The CAD Lifeboat app now shows one progress list for Fusion and Onshape exports. It keeps finished designs when you close its window.",
                                }.into(),
                                action: Action::Releases("https://example.test/releases".into()),
                            },
                        );
                    }
                    let preferences = Preferences::default();
                    let mut prompt = Prompt::default();
                    prompt.refresh(&snapshot, &preferences, 0, false);
                    let updater = crate::update::Updater::preview_updates(snapshot.clone(), locale);
                    struct Preview {
                        app: crate::App,
                        updater: crate::update::Updater,
                        prompt: Prompt,
                        locale: Locale,
                        settings: bool,
                    }
                    impl eframe::App for Preview {
                        fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
                            self.app.ui(ctx);
                            if self.settings {
                                self.updater.windows(ctx, true, 72.0);
                            } else {
                                self.prompt.window(ctx, false, self.locale);
                            }
                        }
                    }
                    let mut harness = egui_kittest::Harness::builder()
                        .with_size(egui::vec2(1280.0, 800.0))
                        .build_eframe(move |cc| {
                            crate::worker::convert_in_process_for_tests();
                            crate::set_diagnostics_folder(std::path::PathBuf::from(
                                "/tmp/demo/diagnostics",
                            ));
                            let mut app = crate::App::new(cc);
                            app.preview_solidcraft(Some("0.52.0"));
                            Preview {
                                app,
                                updater,
                                prompt,
                                locale,
                                settings: view == "settings",
                            }
                        });
                    harness.ctx.set_theme(if dark {
                        egui::Theme::Dark
                    } else {
                        egui::Theme::Light
                    });
                    harness.run_steps(8);
                    let image = harness.render().unwrap();
                    assert_eq!(image.dimensions(), (1280, 800));
                    image
                        .save(directory.join(format!("{language}-{theme}-{view}.png")))
                        .unwrap();
                }
            }
        }
    }
}
