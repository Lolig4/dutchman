//! The first-start notice, Settings > Privacy and the pending-report viewer, driven as a person
//! would. The app's own window is built in a temporary folder with injected controls, so nothing
//! here reads or writes the real per-user folder.
//!
//! `privacy_screenshots` renders the three screens at 1280x800 (it needs a GPU, so it is ignored
//! by default): `DUTCHMAN_GUI_SCREENSHOTS=<dir> cargo test -p dutchman-gui --features
//! test-support --test privacy -- --ignored privacy_screenshots`.
// Tests run their programs directly.
#![allow(clippy::disallowed_methods)]
#![cfg(feature = "test-support")]
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

mod screenshot_state;

use std::path::{Path, PathBuf};

use dutchman_gui::App;
use eframe::egui::{self, ThemePreference};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;

const NOTICE: &str = "Dutchman can send daily counts of your conversions, so we can see which formats need fixing. A count is a format, an outcome, and a rough size and time. Dutchman never sends your files, file names, paths, or design content. Nothing is sent unless you say yes, and you can turn it off at any time in Settings > Privacy.";
const YES: &str = "Send daily conversion counts";

fn test_app(cc: &eframe::CreationContext<'_>) -> App {
    dutchman_gui::worker::convert_in_process_for_tests();
    static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let folder = FOLDER.get_or_init(|| {
        std::env::temp_dir().join(format!(
            "dutchman-gui-privacy-diagnostics-{}",
            std::process::id()
        ))
    });
    dutchman_gui::set_diagnostics_folder(folder.clone());
    let mut app = App::new(cc);
    app.ignore_shared_settings_for_test();
    app
}

fn today() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 86400
}

fn env(dir: &Path) -> dutchman_telemetry::TelemetryEnv {
    dutchman_telemetry::TelemetryEnv {
        enabled_build: true,
        config: dir.join("config"),
        policy: dir.join("policy.json"),
        do_not_track: None,
        no_telemetry: None,
        today: today(),
    }
}

// The viewer refreshes asynchronously; wait for its contents rather than one refresh period.
fn wait_for_report(h: &mut Harness<'static, App>) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while h.query_by_label_contains("\"install_id\"").is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "report viewer never loaded"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        h.step();
    }
}

fn window(
    dir: &Path,
    controls: (Option<String>, Option<String>),
    german: bool,
    size: egui::Vec2,
) -> Harness<'static, App> {
    let mut h = Harness::builder()
        .with_size(size)
        .build_eframe(|cc| test_app(cc));
    h.state_mut()
        .updater
        .preview_privacy(dir.to_owned(), controls, german);
    h.state_mut().preview_solidcraft(Some("0.52.0"));
    h.run_steps(8);
    h
}

fn telemetry_file(dir: &Path) -> PathBuf {
    dir.join("config").join("telemetry.json")
}

#[test]
fn the_notice_uses_the_specified_words_and_nothing_is_counted_before_yes() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    assert!(h.query_by_label(NOTICE).is_some());
    assert!(h.query_by_label(YES).is_some());
    assert!(h.query_by_label("No thanks").is_some());
    assert_eq!(
        h.get_all_by_label("Settings").count(),
        2,
        "header and notice"
    );
    // A conversion counted by anyone before OK leaves nothing behind.
    env(dir.path())
        .record(dutchman_telemetry::Conversion {
            format: "onshape",
            entry_point: dutchman_telemetry::EntryPoint::App,
            outcome: dutchman_telemetry::Outcome::Partial,
            loss_codes: vec![],
            size: None,
            elapsed: None,
        })
        .unwrap();
    assert!(!telemetry_file(dir.path()).exists());
    h.get_by_label(YES).click_accesskit();
    h.run_steps(6);
    assert!(h.query_by_label(NOTICE).is_none());
    assert!(std::fs::read_to_string(telemetry_file(dir.path()))
        .unwrap()
        .contains("accepted"));
}

#[test]
fn no_thanks_turns_sharing_off_and_the_notice_does_not_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    h.get_by_label("No thanks").click_accesskit();
    h.run_steps(6);
    assert!(h.query_by_label(NOTICE).is_none());
    assert!(std::fs::read_to_string(telemetry_file(dir.path()))
        .unwrap()
        .contains("\"off\""));
    env(dir.path())
        .record(dutchman_telemetry::Conversion {
            format: "onshape",
            entry_point: dutchman_telemetry::EntryPoint::App,
            outcome: dutchman_telemetry::Outcome::Partial,
            loss_codes: vec![],
            size: None,
            elapsed: None,
        })
        .unwrap();
    assert!(env(dir.path()).pending_days().unwrap().is_empty());
    let h2 = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    assert!(h2.query_by_label(NOTICE).is_none());
}

#[test]
fn closing_the_notice_with_its_x_counts_as_no_thanks() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    assert!(h.query_by_label(NOTICE).is_some());
    // The window's own close button, as a person clicks it.
    h.get_by_label("Close window").click_accesskit();
    h.run_steps(6);
    assert!(h.query_by_label(NOTICE).is_none());
    assert!(std::fs::read_to_string(telemetry_file(dir.path()))
        .unwrap()
        .contains("\"off\""));
    env(dir.path())
        .record(dutchman_telemetry::Conversion {
            format: "onshape",
            entry_point: dutchman_telemetry::EntryPoint::App,
            outcome: dutchman_telemetry::Outcome::Partial,
            loss_codes: vec![],
            size: None,
            elapsed: None,
        })
        .unwrap();
    assert!(env(dir.path()).pending_days().unwrap().is_empty());
    let h2 = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    assert!(h2.query_by_label(NOTICE).is_none(), "not asked again");
}

#[test]
fn settings_from_the_notice_opens_privacy_and_leaves_it_pending() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    let buttons: Vec<_> = h.get_all_by_label("Settings").collect();
    // The notice's button is the one drawn last; the header's comes first.
    buttons.last().unwrap().click_accesskit();
    h.run_steps(8);
    assert!(h.query_by_label(NOTICE).is_none(), "hidden for this run");
    assert!(h.query_by_label(YES).is_some());
    assert!(
        !telemetry_file(dir.path()).exists(),
        "still pending next start"
    );
    // A new start asks again.
    let h2 = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    assert!(h2.query_by_label(NOTICE).is_some());
}

#[test]
fn the_switch_in_settings_counts_as_yes_and_off_dismisses_the_notice() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    h.state_mut().updater.preview_settings();
    h.run_steps(6);
    // The notice's button and the switch in Settings carry the same words.
    h.get_all_by_label(YES).last().unwrap().click_accesskit();
    h.run_steps(6);
    assert!(h.query_by_label(NOTICE).is_none());
    assert!(std::fs::read_to_string(telemetry_file(dir.path()))
        .unwrap()
        .contains("accepted"));
    h.get_by_label("Show the pending report").click_accesskit();
    h.run_steps(6);
    assert!(h.query_by_label("Pending report").is_some());
    assert!(h.query_by_label("Nothing is waiting to be sent.").is_some());
    h.get_by_label(YES).click_accesskit();
    h.run_steps(6);
    assert!(std::fs::read_to_string(telemetry_file(dir.path()))
        .unwrap()
        .contains("\"off\""));
    assert!(h.query_by_label("Nothing is waiting to be sent.").is_none());
}

#[test]
fn the_viewer_shows_exactly_the_report_and_reset_id_replaces_the_id() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    h.state_mut().updater.preview_settings();
    h.get_all_by_label(YES).last().unwrap().click_accesskit();
    h.run_steps(6);
    let e = env(dir.path());
    e.record(dutchman_telemetry::Conversion {
        format: "onshape",
        entry_point: dutchman_telemetry::EntryPoint::App,
        outcome: dutchman_telemetry::Outcome::Partial,
        loss_codes: vec!["dutchman/appearance.other"],
        size: Some(1 << 20),
        elapsed: Some(2000),
    })
    .unwrap();
    // Use the day captured by the recorder, even if UTC midnight has since passed.
    let day = dutchman_telemetry::day_string(e.today);
    let json = dutchman_telemetry::report_json(&e.peek_report(&day).unwrap().unwrap());
    h.get_by_label("Show the pending report").click_accesskit();
    wait_for_report(&mut h);
    let shown = h
        .query_by_label_contains("\"install_id\"")
        .expect("the report text is shown");
    let node = egui_kittest::kittest::NodeT::accesskit_node(&shown);
    let text = node.label().or_else(|| node.value()).unwrap();
    assert_eq!(text, json);
    let before = e.install_id().unwrap().unwrap();
    h.get_by_label("Reset ID").click_accesskit();
    h.run_steps(6);
    assert_ne!(before, e.install_id().unwrap().unwrap());
    assert!(e.pending_days().unwrap().is_empty());
}

#[test]
fn each_control_that_turns_sharing_off_hides_the_notice_and_says_why() {
    for (controls, text) in [
        (
            (Some("1".to_owned()), None),
            "DO_NOT_TRACK is set, so usage statistics are off. Unset it to choose here.",
        ),
        (
            (None, Some("true".to_owned())),
            "DUTCHMAN_NO_TELEMETRY is set, so usage statistics are off. Unset it to choose here.",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut h = window(dir.path(), controls, false, egui::vec2(1280.0, 800.0));
        assert!(h.query_by_label(NOTICE).is_none());
        h.state_mut().updater.preview_settings();
        h.run_steps(6);
        assert!(h.query_by_label(text).is_some(), "{text}");
        assert!(h.query_by_label("Show the pending report").is_some());
        assert!(!telemetry_file(dir.path()).exists());
    }
    // An organization's policy file says so too, and cannot grant consent.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("policy.json"), r#"{"UsageStatistics": 0}"#).unwrap();
    let mut h = window(dir.path(), (None, None), false, egui::vec2(1280.0, 800.0));
    assert!(h.query_by_label(NOTICE).is_none());
    h.state_mut().updater.preview_settings();
    h.run_steps(6);
    assert!(h
        .query_by_label_contains("Your organization's policy file")
        .is_some());
}

/// The notice, Settings > Privacy and the pending-report viewer, English and German, Day and
/// Night. The app has no German interface yet, so the German set shows the catalog's German
/// where the strings are translated and English where they are still pending.
#[test]
#[ignore = "renders GPU screenshots; set DUTCHMAN_GUI_SCREENSHOTS"]
fn privacy_screenshots() {
    let demo = screenshot_state::demo();
    if std::env::var_os("DUTCHMAN_PRIVACY_SHOTS_CHILD").is_none() {
        std::fs::create_dir_all(&demo).unwrap();
        let screenshot_state = screenshot_state::State::new();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "privacy_screenshots"])
            .env("DUTCHMAN_PRIVACY_SHOTS_CHILD", "1")
            .envs(screenshot_state.env())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = PathBuf::from(std::env::var_os("DUTCHMAN_GUI_SCREENSHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let mut index = String::from("# Usage statistics screens\n\n1280x800, HOME=/tmp/demo, SolidCraft 0.52 pill. English and German, Day.\n\n");
    for (set, german) in [("en", false), ("de", true)] {
        for (theme, name) in [(ThemePreference::Light, "day")] {
            let size = egui::vec2(1280.0, 800.0);
            // 1. The first-start notice.
            let work = tempfile::tempdir().unwrap();
            let mut h = window(work.path(), (None, None), german, size);
            h.ctx.set_theme(theme);
            h.run_steps(6);
            shot(
                &mut h,
                &dir,
                &mut index,
                "notice",
                set,
                name,
                "The first-start notice: Send daily conversion counts, No thanks or Settings; nothing is counted yet",
            );
            // 2. Settings > Privacy, sharing on, with a pending day.
            let work = tempfile::tempdir().unwrap();
            let mut h = window(work.path(), (None, None), german, size);
            h.ctx.set_theme(theme);
            h.get_by_label(YES).click_accesskit();
            h.run_steps(6);
            for outcome in [
                dutchman_telemetry::Outcome::FullHistory,
                dutchman_telemetry::Outcome::Partial,
            ] {
                env(work.path())
                    .record(dutchman_telemetry::Conversion {
                        format: "freecad_document",
                        entry_point: dutchman_telemetry::EntryPoint::App,
                        outcome,
                        loss_codes: vec!["dutchman/appearance.other"],
                        size: Some(3 << 20),
                        elapsed: Some(4000),
                    })
                    .unwrap();
            }
            h.state_mut().updater.preview_settings();
            h.run_steps(6);
            shot(
                &mut h,
                &dir,
                &mut index,
                "settings-privacy",
                set,
                name,
                "Settings > Privacy with sharing on",
            );
            // 3. The pending-report viewer.
            h.get_by_label("Show the pending report").click_accesskit();
            wait_for_report(&mut h);
            shot(
                &mut h,
                &dir,
                &mut index,
                "pending-report",
                set,
                name,
                "The exact JSON that would be sent next",
            );
            // 4. Settings > Privacy with sharing turned off by the reader.
            let work = tempfile::tempdir().unwrap();
            let mut h = window(work.path(), (None, None), german, size);
            h.ctx.set_theme(theme);
            h.get_by_label("No thanks").click_accesskit();
            h.run_steps(6);
            h.state_mut().updater.preview_settings();
            h.run_steps(6);
            shot(
                &mut h,
                &dir,
                &mut index,
                "settings-privacy-off",
                set,
                name,
                "Settings > Privacy with sharing off",
            );
        }
    }
    // The switch controlled from outside.
    let work = tempfile::tempdir().unwrap();
    let mut h = window(
        work.path(),
        (Some("1".into()), None),
        false,
        egui::vec2(1280.0, 800.0),
    );
    h.state_mut().updater.preview_settings();
    h.run_steps(6);
    shot(
        &mut h,
        &dir,
        &mut index,
        "settings-do-not-track",
        "en",
        "day",
        "DO_NOT_TRACK controls the switch",
    );
    std::fs::write(dir.join("index.md"), index).unwrap();
}

fn shot(
    harness: &mut Harness<'static, App>,
    dir: &Path,
    index: &mut String,
    state: &str,
    set: &str,
    theme: &str,
    description: &str,
) {
    use image::ImageEncoder;
    let file = format!("{state}-{set}-{theme}.png");
    let image = harness.render().unwrap();
    let (width, height) = image.dimensions();
    assert!(
        height <= width,
        "{file} is {width}x{height}: render landscape"
    );
    let output = std::fs::File::create(dir.join(&file)).unwrap();
    image::codecs::png::PngEncoder::new_with_quality(
        output,
        image::codecs::png::CompressionType::Best,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(
        image.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    index.push_str(&format!("- `{file}` ({set}, {theme}): {description}\n"));
}
