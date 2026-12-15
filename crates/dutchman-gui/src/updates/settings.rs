//! Settings rows use the same snapshot and preferences as the prompt.
use super::{
    model::{Preferences, Snapshot},
    prompt::{name, NamePlace},
};
use crate::i18n::{self, Locale, Text};
use eframe::egui;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Update(String),
    Skip(String),
}

pub(crate) fn check(ui: &mut egui::Ui, allowed: bool, automatic: bool, locale: Locale) -> bool {
    ui.add_enabled(
        allowed && automatic,
        egui::Button::new(i18n::text(locale, Text::UpdatesCheck)),
    )
    .clicked()
}

pub(crate) fn show(
    ui: &mut egui::Ui,
    snapshot: &Snapshot,
    preferences: &Preferences,
    allowed: bool,
    busy: bool,
    locale: Locale,
) -> Option<Action> {
    let mut action = None;
    let ids: Vec<&str> = ["app", "electronics", "lifeboat", "solidcraft"]
        .into_iter()
        .filter(|id| snapshot.applicable(id))
        .collect();
    let versions_text = |id: &str| match snapshot.offers.get(id) {
        Some(offer) => i18n::format(
            locale,
            Text::UpdatesSettingsVersions,
            &[
                ("installed", snapshot.installed(id)),
                ("version", &offer.version),
            ],
        ),
        None if id == "lifeboat" && snapshot.installed(id) == "—" => {
            i18n::text(locale, Text::UpdatesLifeboatInstalled).to_owned()
        }
        None => snapshot.installed(id).to_owned(),
    };
    let update = if locale == Locale::De {
        "aktualisieren"
    } else {
        "Update "
    };
    let skip = i18n::text(locale, Text::UpdatesRowSkip);
    let button_width = |ui: &egui::Ui, label: &str| {
        ui.fonts_mut(|fonts| {
            fonts.layout_no_wrap(
                label.into(),
                egui::TextStyle::Button.resolve(ui.style()),
                ui.visuals().text_color(),
            )
        })
        .size()
        .x + 2.0 * ui.spacing().button_padding.x
    };
    // Base every row on the viewport width. A wider translated button can expand
    // an earlier row's minimum rect; that must not widen each following row.
    let available_width = ui.available_width();
    for id in ids.iter().copied() {
        ui.push_id(id, |ui| {
            let frame = egui::Frame::group(ui.style());
            let width = (available_width - frame.total_margin().sum().x).max(0.0);
            frame.show(ui, |ui| {
                ui.set_width(width);
                ui.set_min_height(
                    crate::theme::control_height(ui).max(ui.spacing().interact_size.y),
                );
                let left_width = super::prompt::left_column_width(
                    ui,
                    width,
                    ids.iter().map(|id| {
                        (
                            name(id, locale, NamePlace::Settings).to_owned(),
                            versions_text(id),
                            super::prompt::note_text(id, locale).to_owned(),
                        )
                    }),
                    0.0,
                );
                let offer = snapshot.offers.get(id);
                let gap = ui.spacing().item_spacing.x;
                let (update_width, skip_width) = (button_width(ui, update), button_width(ui, skip));
                // Side by side while they leave the text room; stacked in narrow windows.
                let stacked = update_width + skip_width + gap > width * 0.32;
                let right_width = if snapshot.errors.contains_key(id) || offer.is_none() {
                    0.0
                } else if stacked {
                    update_width.max(skip_width)
                } else {
                    update_width + skip_width + gap
                };
                super::prompt::columns(
                    ui,
                    left_width,
                    right_width,
                    |ui| {
                        let heading = ui.label(
                            egui::RichText::new(name(id, locale, NamePlace::Settings))
                                .heading()
                                .size(15.0)
                                .strong(),
                        );
                        heading.ctx.accesskit_node_builder(heading.id, |node| {
                            node.set_role(egui::accesskit::Role::Heading);
                            node.set_label(name(id, locale, NamePlace::Settings));
                        });
                        super::prompt::note_label(ui, id, locale, 0.0);
                        let version = ui.label(versions_text(id));
                        if id == "electronics" {
                            if let Some(origin) = &snapshot.electronics {
                                version.on_hover_text(origin.label(locale));
                            }
                        }
                    },
                    |ui| {
                        if let Some(error) = snapshot.errors.get(id) {
                            ui.label(if id == "electronics" && error.trim().is_empty() {
                                i18n::text(locale, Text::ModuleUpdateFailed)
                            } else if id == "app" {
                                crate::update::package::failure_headline(error)
                            } else {
                                error
                            });
                        } else if let Some(offer) = offer {
                            let notes = offer.summary.trim();
                            let summary = super::model::summary(notes);
                            let summary = if summary.is_empty() {
                                i18n::text(locale, Text::UpdatesSettingsFallback).to_owned()
                            } else {
                                summary
                            };
                            super::prompt::summary_label(ui, &summary, notes);
                        } else if id == "lifeboat" && snapshot.installed(id) == "—" {
                            ui.label(i18n::text(locale, Text::UpdatesLifeboatUnknown));
                        } else if snapshot.generation > 0 && (id != "app" || allowed) {
                            let recommended = (id == "solidcraft")
                                .then(|| {
                                    super::sources::solidcraft::recommended_for(
                                        snapshot.installed(id),
                                    )
                                })
                                .flatten();
                            ui.label(match recommended {
                                Some([major, minor]) => i18n::format(
                                    locale,
                                    Text::UpdatesCurrentRecommended,
                                    &[("version", &format!("{major}.{minor}"))],
                                ),
                                None => i18n::text(locale, Text::UpdatesCurrent).to_owned(),
                            });
                        } else {
                            ui.label(i18n::text(locale, Text::UpdatesUnchecked));
                        }
                    },
                    |ui| {
                        let Some(offer) = offer else { return };
                        let mut buttons = |ui: &mut egui::Ui| {
                            if action_button(
                                ui,
                                allowed && preferences.automatic && !busy,
                                locale,
                                Text::UpdatesRowUpdate,
                                Text::UpdatesRowUpdateAccessible,
                                id,
                            )
                            .clicked()
                            {
                                action = Some(Action::Update(id.into()));
                            }
                            let skipped = preferences.is_skipped(id, &offer.version);
                            let response = action_button(
                                ui,
                                !skipped,
                                locale,
                                Text::UpdatesRowSkip,
                                Text::UpdatesRowSkipAccessible,
                                id,
                            );
                            if response.clicked() {
                                action = Some(Action::Skip(id.into()));
                            }
                            if skipped {
                                response.on_disabled_hover_text(i18n::format(
                                    locale,
                                    Text::UpdatesSkipped,
                                    &[("version", &offer.version)],
                                ));
                            }
                        };
                        if stacked {
                            buttons(ui);
                        } else {
                            ui.horizontal_top(buttons);
                        }
                    },
                );
            });
        });
    }
    for id in ["install", "storage"] {
        if let Some(error) = snapshot.errors.get(id) {
            ui.label(error);
        }
    }
    action
}

fn action_button(
    ui: &mut egui::Ui,
    enabled: bool,
    locale: Locale,
    text: Text,
    accessible: Text,
    id: &str,
) -> egui::Response {
    let label = i18n::format(
        locale,
        accessible,
        &[("name", name(id, locale, NamePlace::Settings))],
    );
    let response = ui.add_enabled(enabled, egui::Button::new(i18n::text(locale, text)));
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_label(label.clone()));
    response.on_hover_text(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::model::{Action as InstallAction, Offer};
    use egui_kittest::kittest::Queryable;
    fn snapshot() -> Snapshot {
        Snapshot {
            generation: 1,
            offers: ["app", "electronics", "lifeboat"]
                .into_iter()
                .map(|id| {
                    (
                        id.into(),
                        Offer {
                            item: id.into(),
                            installed: "0.1.3".into(),
                            version: "0.1.4".into(),
                            summary: "Preserve names when exporting assemblies.".into(),
                            action: InstallAction::Releases("https://example.test".into()),
                        },
                    )
                })
                .collect(),
            installed: [("lifeboat".to_owned(), "0.1.3".to_owned())].into(),
            ..Default::default()
        }
    }
    #[test]
    fn an_installed_lifeboat_without_a_readable_version_is_listed_as_installed_only() {
        for locale in [Locale::En, Locale::De] {
            let snapshot = Snapshot {
                generation: 1,
                installed: [("lifeboat".to_owned(), String::new())].into(),
                ..Default::default()
            };
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(800.0, 800.0))
                .build_ui(move |ui| {
                    show(ui, &snapshot, &Preferences::default(), true, false, locale);
                });
            h.run_steps(3);
            h.get_by_label("CAD Lifeboat");
            h.get_by_label(i18n::text(locale, Text::UpdatesLifeboatInstalled));
            h.get_by_label(i18n::text(locale, Text::UpdatesLifeboatUnknown));
            assert_eq!(
                h.query_all_by_label_contains(if locale == Locale::De {
                    "aktualisieren"
                } else {
                    "Update "
                })
                .count(),
                0
            );
        }
    }
    #[test]
    fn every_available_row_has_installed_version_summary_and_its_own_actions() {
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 800.0))
            .build_state(
                |ctx, state: &mut (Snapshot, Option<Action>)| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        if let Some(action) = show(
                            ui,
                            &state.0,
                            &Preferences::default(),
                            true,
                            false,
                            Locale::En,
                        ) {
                            state.1 = Some(action);
                        }
                    });
                },
                (snapshot(), None),
            );
        h.run_steps(3);
        assert_eq!(h.query_all_by_label("0.1.3 → 0.1.4").count(), 3);
        assert_eq!(
            h.query_all_by_label("Preserve names when exporting assemblies.")
                .count(),
            3
        );
        for (index, id) in ["app", "electronics", "lifeboat"].into_iter().enumerate() {
            let y = h
                .get_by_label(name(id, Locale::En, NamePlace::Settings))
                .rect()
                .center()
                .y;
            let version = h
                .query_all_by_label("0.1.3 → 0.1.4")
                .nth(index)
                .unwrap()
                .rect();
            let name = h
                .get_by_label(name(id, Locale::En, NamePlace::Settings))
                .rect();
            assert!(
                version.top() >= name.bottom() - 1.0,
                "{id}: version sits under the name"
            );
            assert!((version.left() - name.left()).abs() < 4.0);
            let summary = h
                .query_all_by_label("Preserve names when exporting assemblies.")
                .nth(index)
                .unwrap()
                .rect();
            assert!(
                (summary.center().y - y).abs() < 6.0,
                "{id}: text starts level with the name"
            );
            assert!(
                summary.left() > version.right(),
                "{id}: text is its own column"
            );
        }
        for (id, source) in [
            ("app", "Dutchman"),
            ("electronics", "Electronics module"),
            ("lifeboat", "CAD Lifeboat"),
        ] {
            let y = h
                .get_by_label(name(id, Locale::En, NamePlace::Settings))
                .rect()
                .center()
                .y;
            for action in ["Update", "Skip"] {
                let other = h
                    .get_by_label(&format!("{action} {source}"))
                    .rect()
                    .center()
                    .y;
                assert!(
                    (other - y).abs() < 4.0,
                    "{source}: {action} wrapped at normal width"
                );
            }
        }
        assert_eq!(h.query_all_by_label_contains("Update ").count(), 3);
        assert_eq!(h.query_all_by_label_contains("Skip ").count(), 3);
        h.query_all_by_label_contains("Update ")
            .nth(2)
            .unwrap()
            .click_accesskit();
        h.run_steps(3);
        assert_eq!(h.state().1, Some(Action::Update("lifeboat".into())));
        h.query_all_by_label_contains("Skip ")
            .nth(1)
            .unwrap()
            .click_accesskit();
        h.run_steps(3);
        assert_eq!(h.state().1, Some(Action::Skip("electronics".into())));
        h.state_mut().0.offers.clear();
        h.run_steps(3);
        assert_eq!(h.query_all_by_label("Up to date").count(), 4);
        assert_eq!(h.query_all_by_label_contains("Update ").count(), 0);
        assert_eq!(h.query_all_by_label_contains("Skip ").count(), 0);
    }
    #[test]
    fn skipped_rows_keep_the_offer_and_busy_rows_disable_update() {
        use egui_kittest::kittest::NodeT;
        let snapshot = snapshot();
        let mut prefs = Preferences::default();
        prefs.skip("lifeboat", "0.1.4");
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 800.0))
            .build_ui(move |ui| {
                show(ui, &snapshot, &prefs, true, true, Locale::En);
            });
        h.run_steps(3);
        assert_eq!(h.query_all_by_label("0.1.3 → 0.1.4").count(), 3);
        for update in h.query_all_by_label_contains("Update ") {
            assert!(update.accesskit_node().is_disabled());
        }
        let skip = h.query_all_by_label_contains("Skip ").nth(2).unwrap();
        assert!(skip.accesskit_node().is_disabled());
    }
    #[test]
    fn solidcraft_on_the_recommended_minor_reads_up_to_date_with_that_number() {
        let [dm, dn] = dutchman_solidcraft::DEFAULT_SOLIDCRAFT;
        let behind =
            dutchman_solidcraft::DEFAULT_SOLIDCRAFT < dutchman_solidcraft::NEWEST_SOLIDCRAFT;
        for locale in [Locale::En, Locale::De] {
            let snapshot = Snapshot {
                generation: 1,
                installed: [("solidcraft".to_owned(), format!("{dm}.{dn}.7"))].into(),
                ..Default::default()
            };
            let mut h = egui_kittest::Harness::builder()
                .with_size(egui::vec2(800.0, 800.0))
                .build_ui(move |ui| {
                    show(ui, &snapshot, &Preferences::default(), true, false, locale);
                });
            h.run_steps(3);
            let note = i18n::format(
                locale,
                Text::UpdatesCurrentRecommended,
                &[("version", &format!("{dm}.{dn}"))],
            );
            assert_eq!(h.query_all_by_label(&note).count(), usize::from(behind));
            assert_eq!(
                h.query_all_by_label_contains(if locale == Locale::De {
                    "aktualisieren"
                } else {
                    "Update "
                })
                .count(),
                0
            );
        }
    }
}
