//! Feedback for a synthetic Onshape browser link, with day and night evidence.
#![allow(clippy::unwrap_used)]
use eframe::egui;
use egui_kittest::{kittest::Queryable, Harness};

fn root_link(theme: egui::ThemePreference) -> Harness<'static, dutchman_gui::App> {
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .build_eframe(|cc| dutchman_gui::App::new(cc));
    h.ctx.set_theme(theme);
    h.run_steps(4);
    h.get_by_label("From a link").click();
    h.get_by_label("From a link")
        .type_text("https://cad.onshape.com/documents/aaaaaaaaaaaaaaaaaaaaaaaa");
    h.run_steps(2);
    h.get_by_label("Add link").click();
    h.run_steps(4);
    h.get_by_label("Paste your Onshape document link");
    h
}

#[test]
fn root_link_reports_which_address_to_copy() {
    root_link(egui::ThemePreference::Light);
}

#[test]
#[ignore = "renders GPU screenshots; set DUTCHMAN_GUI_SCREENSHOTS"]
fn screenshots() {
    let root = std::path::PathBuf::from(std::env::var_os("DUTCHMAN_GUI_SCREENSHOTS").unwrap());
    std::fs::create_dir_all(&root).unwrap();
    for (name, theme) in [
        ("day", egui::ThemePreference::Light),
        ("night", egui::ThemePreference::Dark),
    ] {
        let mut h = root_link(theme);
        let image = h.render().unwrap();
        assert_eq!(image.dimensions(), (1280, 800));
        image
            .save(root.join(format!("onshape-root-{name}.png")))
            .unwrap();
    }
}
