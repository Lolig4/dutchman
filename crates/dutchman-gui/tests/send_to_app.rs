//! Synthetic Send to App window interaction and screenshot evidence.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![allow(clippy::unwrap_used, clippy::panic)]
mod screenshot_state;

use dutchman_gui::send_to_app::{Action, Design};
use eframe::egui;
use egui_kittest::{kittest::Queryable, Harness};
use std::path::{Path, PathBuf};

fn linked(folder: &Path, name: &str) -> PathBuf {
    let source = folder.join(format!("{name}.f3d"));
    let output = folder.join(format!("{name}.sc"));
    std::fs::write(&source, b"synthetic source").unwrap();
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&output).unwrap());
    for (name, bytes) in [
        (
            "container.json",
            br#"{"format":"solidcraft-container/1"}"#.as_slice(),
        ),
        ("document.json", b"{}".as_slice()),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    let mut record = dutchman::link::record(
        &source,
        &output,
        &dutchman::ConvertOptions::default(),
        &serde_json::json!({}),
        &dutchman::link::Source::read(&source),
    )
    .unwrap();
    *record.get_mut("converted_at").unwrap() = serde_json::json!("2026-11-28T18:02:00Z");
    std::fs::File::options()
        .write(true)
        .open(&source)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1795896120)),
        )
        .unwrap();
    dutchman::link::write_file(&dutchman::link::path_for(&output), &record).unwrap();
    output
}
fn harness(path: PathBuf) -> Harness<'static, (Design, Option<Action>)> {
    let h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .build_state(
            |ctx, state: &mut (Design, Option<Action>)| {
                egui::CentralPanel::default().show(ctx, |_| {});
                if state.1 == Some(Action::Close) {
                    return;
                }
                if let Some(action) = state.0.ui(ctx) {
                    state.1 = Some(action);
                }
            },
            (
                Design::open_with_time_formatter(path, |value| {
                    Some(
                        if value.starts_with('@') {
                            "Nov 28 14:42"
                        } else {
                            "Nov 28 14:02"
                        }
                        .to_owned(),
                    )
                }),
                None,
            ),
        );
    dutchman_gui::theme::install(&h.ctx);
    h
}
#[test]
fn actions_and_no_record_by_label() {
    let dir = tempfile::tempdir().unwrap();
    let path = linked(dir.path(), "Synthetic bracket");
    std::fs::write(path.with_extension("f3d"), b"changed synthetic source").unwrap();
    let mut h = harness(path.clone());
    h.run_steps(8);
    h.get_by_label("Source changed");
    h.get_by_label("Source saved Nov 28 14:42 · design converted Nov 28 14:02");
    h.get_by_label("Update from source");
    h.get_by_label("Show source");
    h.get_by_label("Convert again with other options").click();
    h.step();
    assert!(h.state().1 == Some(Action::Options));
    h.get_by_label("Report a problem").click();
    h.step();
    assert!(h.state().1 == Some(Action::Report));
    std::fs::remove_file(dutchman::link::path_for(&path)).unwrap();
    let mut h = harness(path);
    h.run_steps(8);
    h.get_by_label("This design wasn't made by Dutchman, or its link record is missing.");
    assert!(h.query_by_label("Update from source").is_none());
    assert!(h
        .query_by_label("Convert again with other options")
        .is_none());
    h.get_by_label("Report a problem").click();
    h.step();
    assert!(h.state().1 == Some(Action::Report));
}
#[test]
fn private_bundle_contains_both_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = linked(dir.path(), "Synthetic bracket");
    let source = path.with_extension("f3d");
    let (_folder, bundle) = dutchman_gui::send_to_app::report_bundle(&path, Some(&source)).unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(bundle).unwrap()).unwrap();
    use std::io::Read;
    let mut design_bytes = Vec::new();
    zip.by_name("design.sc")
        .unwrap()
        .read_to_end(&mut design_bytes)
        .unwrap();
    assert_eq!(design_bytes, std::fs::read(&path).unwrap());
    let mut source_bytes = Vec::new();
    zip.by_name("source.f3d")
        .unwrap()
        .read_to_end(&mut source_bytes)
        .unwrap();
    assert_eq!(source_bytes, std::fs::read(&source).unwrap());
}
#[test]
#[ignore = "renders GPU screenshots; set DUTCHMAN_GUI_SCREENSHOTS"]
fn screenshots() {
    let demo = screenshot_state::demo();
    if std::env::var_os("DUTCHMAN_SEND_SHOTS_CHILD").is_none() {
        std::fs::create_dir_all(&demo).unwrap();
        let screenshot_state = screenshot_state::State::new();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "screenshots"])
            .env("DUTCHMAN_SEND_SHOTS_CHILD", "1")
            .envs(screenshot_state.env())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let root = PathBuf::from(std::env::var("DUTCHMAN_GUI_SCREENSHOTS").unwrap());
    std::fs::create_dir_all(&root).unwrap();
    let mut index = String::from("# From SolidCraft\n\n1280×800 inside Dutchman, neutral /tmp/demo paths. German variants use long German design names; controls remain English.\n\n");
    for (language, name) in [
        ("en", "Synthetic bracket"),
        (
            "de",
            "Synthetische Befestigungshalterung für die Baugruppenaufnahme",
        ),
    ] {
        for (theme, preference) in [
            ("day", egui::ThemePreference::Light),
            ("night", egui::ThemePreference::Dark),
        ] {
            for state in ["current", "changed", "missing"] {
                let folder = demo.join(format!("send-to-app/{language}-{theme}-{state}"));
                std::fs::create_dir_all(&folder).unwrap();
                let path = linked(&folder, name);
                if state == "changed" {
                    std::fs::write(path.with_extension("f3d"), b"changed synthetic source")
                        .unwrap();
                }
                if state == "missing" {
                    std::fs::remove_file(dutchman::link::path_for(&path)).unwrap();
                }
                dutchman_gui::set_diagnostics_folder(demo.join("diagnostics"));
                let mut h = Harness::builder()
                    .with_size(egui::vec2(1280., 800.))
                    .build_eframe(move |cc| {
                        let mut app = dutchman_gui::App::new(cc);
                        app.open_sent_design(path.clone());
                        app
                    });
                #[cfg(feature = "test-support")]
                h.state_mut().set_checker_for_test(true);
                h.ctx.set_theme(preference);
                h.run_steps(8);
                let file = format!("{language}-{theme}-{state}.png");
                let image = h.render().unwrap();
                assert_eq!(image.dimensions(), (1280, 800));
                image.save(root.join(&file)).unwrap();
                index.push_str(&format!("- [{file}]({file})\n"));
            }
        }
    }
    std::fs::write(root.join("index.md"), index).unwrap();
}

#[test]
fn options_open_with_the_original_source_in_the_desktop_app() {
    let dir = tempfile::tempdir().unwrap();
    dutchman_gui::set_diagnostics_folder(dir.path().join("diagnostics"));
    let path = linked(dir.path(), "Synthetic bracket");
    let expected = path.with_extension("f3d");
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .build_eframe(move |cc| {
            let mut app = dutchman_gui::App::new(cc);
            app.open_sent_design(path.clone());
            app
        });
    h.run_steps(8);
    h.get_by_label("Convert again with other options").click();
    h.run_steps(3);
    assert_eq!(h.state().inputs_for_test(), &[expected]);
}

#[test]
fn recorded_choices_are_restored() {
    let dir = tempfile::tempdir().unwrap();
    let path = linked(dir.path(), "Synthetic bracket");
    let record_path = dutchman::link::path_for(&path);
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
    record["options"]["preset"] = serde_json::json!("full");
    record["options"]["sketches"] = serde_json::json!(false);
    dutchman::link::write_file(&record_path, &record).unwrap();
    let design = Design::open(path);
    let options =
        dutchman_gui::send_to_app::original_options(design.entry.as_ref().unwrap()).unwrap();
    assert_eq!(options.preset, dutchman::choices::Preset::Full);
    assert!(options.no_sketches);
}

#[test]
fn close_by_title_button_bottom_button_and_escape() {
    let dir = tempfile::tempdir().unwrap();
    let path = linked(dir.path(), "Close demo");
    for method in ["×", "Close", "Escape"] {
        let mut h = harness(path.clone());
        h.run_steps(8);
        h.get_by_label("Converted Nov 28 14:02");
        if method == "Escape" {
            h.key_press(egui::Key::Escape);
        } else {
            h.get_by_label(method).click();
        }
        h.run_steps(3);
        assert!(h.state().1 == Some(Action::Close), "{method}");
        assert!(h.query_by_label("From SolidCraft").is_none());
    }
}

#[test]
fn evidence_uses_source_mtime_and_record_time() {
    let saved = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1234);
    let format = |value: &str| match value {
        "@1234" => Some("Nov 28 14:42".into()),
        "2026-11-28T18:02:00Z" => Some("Nov 28 14:02".into()),
        _ => panic!("unexpected timestamp {value}"),
    };
    assert_eq!(
        dutchman_gui::send_to_app::evidence_with(true, saved, "2026-11-28T18:02:00Z", format)
            .unwrap(),
        "Source saved Nov 28 14:42 · design converted Nov 28 14:02"
    );
    assert_eq!(
        dutchman_gui::send_to_app::evidence_with(false, saved, "2026-11-28T18:02:00Z", format)
            .unwrap(),
        "Converted Nov 28 14:02"
    );
}

#[test]
fn onshape_uses_explicit_fetch_instead_of_update() {
    let dir = tempfile::tempdir().unwrap();
    let path = linked(dir.path(), "Synthetic bracket");
    let record = dutchman::link::path_for(&path);
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    value["source"]["path"] = serde_json::json!("missing.onshape-bundle");
    std::fs::write(&record, serde_json::to_vec(&value).unwrap()).unwrap();
    let entries = dutchman::sync::scan(dir.path());
    assert_eq!(
        entries[0].status,
        dutchman::sync::ScanStatus::Onshape,
        "{entries:?}"
    );
    let before = std::fs::read(&path).unwrap();
    let mut h = harness(path.clone());
    h.run_steps(8);
    h.get_by_label(dutchman::sync::ONSHAPE_STATUS);
    assert!(h.query_by_label("Update from source").is_none());
    h.get_by_label("Fetch again").click();
    h.step();
    assert!(h.state().1 == Some(Action::FetchAgain));
    assert_eq!(std::fs::read(path).unwrap(), before);
}
