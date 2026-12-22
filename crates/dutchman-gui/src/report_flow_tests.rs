//! Synthetic report-flow layout, routing and color regressions.
use super::*;
use egui_kittest::{kittest::Queryable, Harness};
use serde_json::json;

fn report(case: usize) -> Value {
    match case {
        1 => json!({"ok":true,"mode":"history","history":{"mapped":4,"total":4},"losses":[]}),
        2 => {
            json!({"ok":true,"mode":"partial_history","history":{"mapped":2,"total":3},"losses":[{"level":"Degraded","message":"Chamfer is not supported yet.","subject":"history"}]})
        }
        3 => json!({"ok":true,"mode":"import","losses":[]}),
        _ => {
            json!({"ok":false,"error":{"message":"The design could not be read. Try exporting it again.","kind":"decode","stage":"decode"}})
        }
    }
}

fn row(case: usize) -> Row {
    let mut report = report(case);
    if let Some(fields) = report.as_object_mut() {
        fields.insert(
            "input".into(),
            json!({"path": format!("synthetic-{case}.f3d"), "format":"fusion_archive"}),
        );
        if case == 1 {
            fields.insert("verification".into(), json!({"status":"verified"}));
            fields.insert("solidcraft".into(), json!({"found":"0.44.1"}));
        }
    }
    Row {
        input: PathBuf::from(format!("synthetic-{case}.f3d")),
        output: (case < 4).then(|| PathBuf::from(format!("converted/synthetic-{case}.sc"))),
        status: if case < 4 {
            Status::Converted
        } else {
            Status::Failed
        },
        progress: None,
        job: None,
        size: Some(100_000),
        report: Some(report),
    }
}

fn harness(cases: &[usize], dark: bool) -> Harness<'static, App> {
    harness_at(cases, dark, 1180.0)
}

fn harness_at(cases: &[usize], dark: bool, width: f32) -> Harness<'static, App> {
    let cases = cases.to_vec();
    let mut h = Harness::builder()
        .with_size(egui::vec2(width, 800.0))
        .build_eframe(move |cc| {
            let mut app = App::new(cc);
            // Keep the selected test theme independent of the user's shared settings.
            app.sync_state_path = None;
            app.rows = cases.into_iter().map(row).collect();
            app.inputs = app.rows.iter().map(|row| row.input.clone()).collect();
            app.size_inputs = Some(app.inputs.clone());
            app.out_dir = Some(PathBuf::from("converted"));
            app.found_version = Some("0.44.1".into());
            app.checker = Ok(PathBuf::from("solidcraft-cli"));
            app.estimate_key = Some(app.current_estimate_key());
            app
        });
    h.ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    h.state_mut().set_file_manager(|_| Ok(()));
    h.run_steps(16);
    h
}

fn expand(h: &mut Harness<'static, App>) {
    h.state_mut().output_expanded = true;
    h.run_steps(8);
    h.get_by_label("Advanced").click_accesskit();
    h.run_steps(16);
}

#[test]
fn report_question_and_actions_stay_inside_the_wide_window() {
    for dark in [false, true] {
        let mut h = harness(&[1, 2, 3], dark);
        expand(&mut h);
        let window = egui::Rect::from_min_max(
            egui::pos2(0.0, 80.0),
            egui::pos2(1180.0, h.get_by_label("Convert").rect().top()),
        );
        // The left column scrolls as one page, so the report panel is reached by scrolling.
        h.get_by_label(report_panel::QUESTION).scroll_to_me();
        h.run_steps(12);
        for label in [
            report_panel::QUESTION,
            present::SEND_JOIN_BUTTON,
            present::SEND_DM_BUTTON,
            present::SEND_STEP_TITLE,
        ] {
            let rect = h.get_by_label(label).rect();
            assert!(
                window.contains_rect(rect),
                "{label}: {rect:?} outside {window:?}"
            );
        }
        assert!(h.query_by_label("Feature history").is_some());
        h.get_by_label("Report a problem").click_accesskit();
        h.run_steps(12);
        assert!(window.contains_rect(h.get_by_label(report_panel::QUESTION).rect()));
        h.query_all_by_label(REPORT_THIS_FILE)
            .last()
            .unwrap()
            .click_accesskit();
        h.run_steps(12);
        assert_eq!(h.state().report_row, Some(2));
        let question = h.get_by_label(report_panel::QUESTION).rect();
        assert!(window.contains_rect(question));
        h.get_by_label(report_panel::MORE).click_accesskit();
        h.run_steps(12);
        h.get_by_label(report_panel::CLOUD_REPORT_BUTTON)
            .scroll_to_me();
        h.run_steps(12);
        let button = h.get_by_label(report_panel::CLOUD_REPORT_BUTTON).rect();
        assert!(
            window.contains_rect(button),
            "{button:?} outside {window:?}"
        );
    }
}

#[test]
fn converted_results_with_missing_history_or_degraded_losses_use_warning_color() {
    for p in [theme::DAY, theme::NIGHT] {
        let degraded = json!({"ok":true,"mode":"history","losses":[{"level":"Degraded","subject":"body","message":"Color is missing."}]});
        let info = json!({"ok":true,"mode":"history","losses":[{"level":"Info","subject":"body","message":"Converted."}]});
        for (report, expected) in [
            (report(1), p.spectre),
            (report(2), p.lantern_text),
            (report(3), p.lantern_text),
            (degraded, p.lantern_text),
            (info, p.spectre),
            (report(4), p.danger),
        ] {
            let view = FileView::from_report(&report);
            assert_eq!(
                result_colour(&p, Some(&report), &view),
                expected,
                "{report}"
            );
        }
    }
}

#[test]
fn rendered_partial_and_geometry_results_are_amber_in_both_themes() {
    for dark in [false, true] {
        let p = if dark { theme::NIGHT } else { theme::DAY };
        for (case, label) in [
            (1, "Converted"),
            (2, "Partly converted"),
            (3, "Converted, no history"),
        ] {
            let h = harness(&[case], dark);
            let expected = if case == 1 { p.spectre } else { p.lantern_text };
            let text = h
                .output()
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => Some(text),
                    _ => None,
                })
                .unwrap();
            for section in &text.galley.job.sections {
                let colour = text.override_text_color.unwrap_or_else(|| {
                    if section.format.color == egui::Color32::PLACEHOLDER {
                        text.fallback_color
                    } else {
                        section.format.color
                    }
                });
                assert_eq!(colour, expected, "case {case}, dark {dark}");
            }
        }
    }
}

// Screenshot evidence uses synthetic reports only, without opening or sending a design.
#[test]
#[ignore = "renders GPU screenshots; set DUTCHMAN_GUI_SCREENSHOTS"]
fn report_panel_release_screenshots() {
    let dir = PathBuf::from(std::env::var_os("DUTCHMAN_GUI_SCREENSHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let before = std::env::var_os("DUTCHMAN_SCREENSHOT_BEFORE").is_some();
    let mut index = String::from(
        "# Report panel screenshots\n\nSynthetic reports and held progress; every PNG is 1180 × 800. No design was decoded or sent.\n\n| Image | Panel visible | Partial / geometry amber | Selected file route |\n|---|---|---|---|\n",
    );
    for dark in [false, true] {
        if before && dark {
            continue;
        }
        let theme = if dark { "dark" } else { "light" };
        for (cases, name) in [
            (vec![1], "C1-full-success"),
            (vec![2], "C2-partial-history"),
            (vec![3], "C3-geometry-only"),
            (vec![4], "C4-failure"),
            (vec![5], "C5-slow-progress"),
            (vec![1, 2, 3], "C6-three-results-expanded"),
        ] {
            let mut h = harness(&cases, dark);
            if name == "C5-slow-progress" {
                let mut running = row(5);
                running.input = PathBuf::from("synthetic-large-assembly.f3z");
                running.status = Status::Converting;
                running.report = None;
                running.size = Some(65_000_000);
                running.progress = Some(dutchman_core::ProgressEvent {
                    stage: dutchman_core::Stage::Decode,
                    elapsed_ms: 179_000,
                    designs_read: 0,
                    designs_total: None,
                    job: None,
                    assembly: None,
                    heartbeat: true,
                    running: None,
                });
                h.state_mut().preview_running_for_test(running);
                h.run_steps(16);
                h.get_by_label("Stop");
            }
            if cases.len() == 3 {
                expand(&mut h);
            }
            save_report_panel_shot(
                &mut h,
                &dir,
                &format!("{name}-{theme}"),
                "not clicked",
                &mut index,
            )
            .unwrap();
            if cases.len() == 3 {
                assert!(h.state().output_expanded);
                h.get_by_label("Feature history").scroll_to_me();
                h.run_steps(16);
                save_report_panel_shot(
                    &mut h,
                    &dir,
                    &format!("{name}-controls-{theme}"),
                    "not clicked; Advanced open, output choices expanded",
                    &mut index,
                )
                .unwrap();
            }
            if name != "C5-slow-progress" {
                for (position, case) in cases.iter().enumerate() {
                    h.query_all_by_label(REPORT_THIS_FILE)
                        .nth(position)
                        .unwrap()
                        .click_accesskit();
                    h.run_steps(16);
                    assert_eq!(h.state().report_row, Some(position));
                    assert_eq!(
                        h.state().rows.get(position).unwrap().input,
                        PathBuf::from(format!("synthetic-{case}.f3d"))
                    );
                    save_report_panel_shot(
                        &mut h,
                        &dir,
                        &format!("{name}-route-{case}-{theme}"),
                        &format!("PASS: synthetic-{case}.f3d"),
                        &mut index,
                    )
                    .unwrap();
                }
            }
        }
    }
    std::fs::write(dir.join("index.md"), index).unwrap();
}

fn save_report_panel_shot(
    h: &mut Harness<'static, App>,
    dir: &std::path::Path,
    name: &str,
    route: &str,
    index: &mut String,
) -> Result<(), Box<dyn std::error::Error>> {
    let viewport = egui::Rect::from_min_max(
        egui::pos2(0.0, 80.0),
        egui::pos2(
            1180.0,
            h.query_by_label("Convert")
                .or_else(|| h.query_by_label("Stop"))
                .ok_or("The footer has neither Convert nor Stop")?
                .rect()
                .top(),
        ),
    );
    let question = h
        .query_by_label(report_panel::QUESTION)
        .map(|node| node.rect());
    let dm = h
        .query_by_label(present::SEND_DM_BUTTON)
        .map(|node| node.rect());
    let visible = question.is_some_and(|rect| viewport.contains_rect(rect))
        && dm.is_some_and(|rect| viewport.contains_rect(rect));
    let p = if h.ctx.style().visuals.dark_mode {
        theme::NIGHT
    } else {
        theme::DAY
    };
    let amber = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text)
                if matches!(
                    text.galley.job.text.as_str(),
                    "Converted" | "Partly converted" | "Converted, no history"
                ) =>
            {
                Some(text)
            }
            _ => None,
        })
        .filter(|text| {
            text.galley.job.sections.iter().any(|section| {
                text.override_text_color.unwrap_or_else(|| {
                    if section.format.color == egui::Color32::PLACEHOLDER {
                        text.fallback_color
                    } else {
                        section.format.color
                    }
                }) == p.lantern_text
            })
        })
        .count();
    let file = format!("{name}.png");
    let image = h.render()?;
    assert_eq!(image.dimensions(), (1180, 800));
    image.save(dir.join(&file))?;
    index.push_str(&format!("| [{file}]({file}) | {} (question {question:?}; DM {dm:?}) | {amber} amber result labels | {route} |\n", if visible { "Yes" } else { "No" }));
    Ok(())
}

// Opt-in evidence from the same synthetic main-panel setup used by the layout checks.
#[test]
fn control_row_screenshots() {
    let Some(dir) = std::env::var_os("DUTCHMAN_CONTROL_SCREENSHOTS") else {
        return;
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut index = String::from("# Control rows\n\nSynthetic reports only. Each image includes the Designs box, Output folder and a result card.\n\n");
    for width in [900, 1180] {
        for dark in [false, true] {
            let mut h = harness_at(&[2], dark, width as f32);
            h.set_size(egui::vec2(width as f32, 1100.0));
            h.run_steps(16);
            let theme = if dark { "dark" } else { "light" };
            let name = format!("controls-{width}-{theme}.png");
            h.render().unwrap().save(dir.join(&name)).unwrap();
            index.push_str(&format!("- [{name}]({name})\n"));
        }
    }
    std::fs::write(dir.join("index.md"), index).unwrap();
}

fn assert_separate(rects: &[(String, egui::Rect)]) {
    for (i, (name, rect)) in rects.iter().enumerate() {
        for (other, other_rect) in rects.iter().skip(i + 1) {
            assert!(
                !rect.shrink(0.25).intersects(other_rect.shrink(0.25)),
                "{name} {rect:?} overlaps {other} {other_rect:?}"
            );
        }
    }
}

fn assert_control_rows(rects: &[(String, egui::Rect)]) {
    for (i, (name, rect)) in rects.iter().enumerate() {
        for (other, other_rect) in rects.iter().skip(i + 1) {
            assert!(
                (rect.height() - other_rect.height()).abs() <= 0.5,
                "{name} {rect:?} and {other} {other_rect:?} differ in height"
            );
            if rect.y_range().intersects(other_rect.y_range()) {
                assert!(
                    (rect.center().y - other_rect.center().y).abs() <= 0.5,
                    "{name} {rect:?} and {other} {other_rect:?} differ in center line"
                );
            }
        }
    }
}

#[test]
fn main_panel_control_rows_align_without_overlaps() {
    for width in [900.0, 1180.0, 1600.0, 460.0] {
        for dark in [false, true] {
            let mut h = harness_at(&[2], dark, width);
            h.set_size(egui::vec2(width, 1400.0));
            h.run_steps(16);
            let hint = if cfg!(target_os = "macos") {
                "Drop, or paste files or links (⌘V)"
            } else {
                "Drop, or paste files or links (Ctrl+V)"
            };
            let designs = [
                "Add link",
                "Connect Onshape",
                "Add files…",
                "Check a folder",
                "Add folder…",
            ];
            let mut controls: Vec<_> = designs
                .iter()
                .map(|label| (label.to_string(), h.get_by_label(label).rect()))
                .collect();
            let field = h.get_by_role(egui::accesskit::Role::TextInput).rect();
            controls.push(("Link field".into(), field));
            assert_control_rows(&controls);
            if width == 460.0 {
                assert!(
                    h.get_by_label("Connect Onshape").rect().top() > field.bottom(),
                    "The narrow case must exercise wrapping"
                );
            }
            for (name, rect) in &controls {
                assert!(
                    rect.left() >= 0.0 && rect.right() <= width,
                    "{name} outside width {width}: {rect:?}"
                );
            }
            let last = controls
                .iter()
                .map(|(_, rect)| rect.bottom())
                .fold(0.0_f32, f32::max);
            let hint_rect = h.get_by_label(hint).rect();
            assert!(hint_rect.top() >= last + theme::SPACE_2 - 0.5);
            assert!(hint_rect.bottom() < h.get_by_label("Convert").rect().top());
            controls.push((hint.into(), hint_rect));
            assert_separate(&controls);
            // All accessible widget allocations in each box, including text and headings.
            // Query widget roles only; exclude containers and their inline text nodes.
            let sections = [
                (
                    h.get_by_label("1. ADD YOUR DESIGNS").rect().bottom(),
                    hint_rect.bottom(),
                ),
                (
                    h.get_by_label("2. CHOOSE WHERE TO SAVE THEM")
                        .rect()
                        .bottom(),
                    h.get_by_label("Change…").rect().bottom(),
                ),
                (
                    h.get_by_label("Partly converted").rect().top(),
                    h.get_by_label(REPORT_THIS_FILE).rect().bottom(),
                ),
            ];
            for (top, bottom) in sections {
                let widgets: Vec<_> = h
                    .query_all(egui_kittest::kittest::By::new().predicate(|node| {
                        matches!(
                            node.role(),
                            egui::accesskit::Role::Button
                                | egui::accesskit::Role::Label
                                | egui::accesskit::Role::TextInput
                                | egui::accesskit::Role::CheckBox
                                | egui::accesskit::Role::ComboBox
                                | egui::accesskit::Role::Link
                        )
                    }))
                    .filter_map(|node| {
                        let rect = node.rect();
                        (rect.top() >= top - 0.5
                            && rect.bottom() <= bottom + 0.5
                            && rect.is_positive())
                        .then(|| (format!("{node:?}"), rect))
                    })
                    .collect();
                assert!(!widgets.is_empty());
                assert_separate(&widgets);
            }
            for labels in [
                vec!["converted", "Change…"],
                vec!["Open in SolidCraft", "Show in folder", "Add matching STEP"],
                vec!["Save the full log…", REPORT_THIS_FILE],
            ] {
                let rects: Vec<_> = labels
                    .iter()
                    .map(|label| (label.to_string(), h.get_by_label(label).rect()))
                    .collect();
                assert_control_rows(&rects);
                assert_separate(&rects);
            }
        }
    }
}

#[test]
fn shared_theme_changes_preserve_explicit_choices_until_a_new_publication() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sync-state.json");
    dutchman::sync_state::update_at(&path, |state| state.theme = "dark".into()).unwrap();
    let mut h = harness(&[1], false);
    assert!(h.state().sync_state_path.is_none());
    h.state_mut().show_keep_switch_for_test(path.clone());
    h.run_steps(8);
    assert_eq!(
        h.ctx.options(|o| o.theme_preference),
        egui::ThemePreference::Light
    );
    // Folder publications with the same theme must also preserve the local choice.
    dutchman::sync_state::update_at(&path, |state| state.paused = true).unwrap();
    h.run_steps(8);
    assert_eq!(
        h.ctx.options(|o| o.theme_preference),
        egui::ThemePreference::Light
    );
    dutchman::sync_state::update_at(&path, |state| state.theme = "light".into()).unwrap();
    h.run_steps(8);
    dutchman::sync_state::update_at(&path, |state| state.theme = "dark".into()).unwrap();
    h.run_steps(8);
    assert_eq!(
        h.ctx.options(|o| o.theme_preference),
        egui::ThemePreference::Dark
    );
}

#[test]
fn format_expectations_follow_selection_and_language() {
    const ONSHAPE_NOTE: &str =
        "* Assembly instances keep their saved positions; Onshape mates aren't converted yet.";
    let mut h = harness(&[], false);
    for (path, label) in [
        (
            "design.f3d",
            Some("* Linked components need a .f3z export."),
        ),
        (
            "design.F3Z",
            Some("* Linked components need a .f3z export."),
        ),
        ("design.onshape-bundle", Some(ONSHAPE_NOTE)),
        ("design.step", None),
    ] {
        h.state_mut().inputs = vec![PathBuf::from(path)];
        h.run_steps(3);
        assert_eq!(
            h.state().expectation_notes().count(),
            usize::from(label.is_some())
        );
        if let Some(label) = label {
            assert!(h.get_by_label(label).rect().top() > h.get_by_label("Convert").rect().bottom());
        }
    }
    h.state_mut().onshape.link = "https://cad.onshape.com/documents/example".into();
    h.run_steps(3);
    assert!(h.query_by_label(ONSHAPE_NOTE).is_some());
    h.state_mut().onshape.link.clear();
    h.state_mut().inputs = vec![PathBuf::from("design.f3d")];
    h.state_mut().onshape_locale = crate::i18n::Locale::De;
    h.run_steps(3);
    assert!(h
        .query_by_label("* Verknüpfte Komponenten benötigen einen .f3z-Export.")
        .is_some());
    assert_eq!(
        crate::i18n::text(
            crate::i18n::Locale::De,
            crate::i18n::Text::ExpectOnshapeMore
        ),
        "Mehr zum Exportieren aus Onshape"
    );
}

#[test]
#[ignore = "renders GPU screenshots; set DUTCHMAN_GUI_SCREENSHOTS"]
fn format_expectation_screenshots() {
    let dir = PathBuf::from(std::env::var_os("DUTCHMAN_GUI_SCREENSHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    for (lang, locale) in [
        ("en", crate::i18n::Locale::En),
        ("de", crate::i18n::Locale::De),
    ] {
        for ext in ["f3d", "onshape-bundle"] {
            let mut h = harness_at(&[], false, 1280.0);
            h.state_mut().preview_solidcraft(Some("0.57.0"));
            h.state_mut().inputs = vec![PathBuf::from(format!("design.{ext}"))];
            h.state_mut().onshape_locale = locale;
            h.run_steps(6);
            h.render()
                .unwrap()
                .save(dir.join(format!("expectations-{ext}-{lang}.png")))
                .unwrap();
        }
    }
}
