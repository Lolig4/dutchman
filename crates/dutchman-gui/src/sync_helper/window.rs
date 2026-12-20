//! Folder picker and live Sync status window. Runs separately from the tray helper.

use std::path::{Path, PathBuf};

use dutchman::sync_state::{self, State};
use eframe::egui;

use super::login;
use crate::i18n::{self, Locale, Text};
use crate::theme;

/// The name eframe keeps the window's settings under; never shown, so never translated.
const APP_NAME: &str = "Dutchman Sync";
const SIZE: [f32; 2] = [720.0, 520.0];

/// Why a choice of folders cannot start.
pub(crate) fn check(
    locale: Locale,
    source: &str,
    output: &str,
) -> Result<(PathBuf, PathBuf), String> {
    let (source, output) = (source.trim(), output.trim());
    if source.is_empty() {
        return Err(i18n::text(locale, Text::SyncWindowChooseSource).to_owned());
    }
    if output.is_empty() {
        return Err(i18n::text(locale, Text::SyncWindowChooseOutput).to_owned());
    }
    let (source, output) = (PathBuf::from(source), PathBuf::from(output));
    let not_a_folder = |folder: &Path| {
        let folder = folder.display().to_string();
        i18n::format(locale, Text::SyncWindowNotAFolder, &[("folder", &folder)])
    };
    if !source.is_dir() {
        return Err(not_a_folder(&source));
    }
    if output.exists() && !output.is_dir() {
        return Err(not_a_folder(&output));
    }
    if output.starts_with(&source) || source.starts_with(&output) {
        return Err(i18n::text(locale, Text::SyncWindowNested).to_owned());
    }
    Ok((source, output))
}

/// Adds the chosen folders to `state`, turned on.
pub(crate) fn start(
    locale: Locale,
    state_file: &Path,
    source: PathBuf,
    output: PathBuf,
) -> Result<(), String> {
    std::fs::create_dir_all(&output).map_err(|e| {
        let (folder, reason) = (output.display().to_string(), e.to_string());
        i18n::format(
            locale,
            Text::SyncWindowCannotCreate,
            &[("folder", &folder), ("reason", &reason)],
        )
    })?;
    sync_state::update_at(state_file, |state| {
        state.add_folder(output, Some(source));
        state.paused = false;
    })
}

fn started(
    locale: Locale,
    ctx: &egui::Context,
    notifier: &dyn super::engine::Notifier,
    source: &str,
) {
    notifier.notify(
        i18n::text(locale, Text::SyncWindowStartedTitle),
        &i18n::format(locale, Text::SyncWindowStartedBody, &[("folder", source)]),
    );
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
}

/// Relative age of an engine timestamp, without depending on the machine's time zone.
fn relative(locale: Locale, timestamp: Option<&str>) -> String {
    let Some(timestamp) = timestamp else {
        return i18n::text(locale, Text::SyncWindowNever).to_owned();
    };
    let numbers: Vec<u64> = timestamp
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse().ok())
        .collect();
    let [year, month, day, hour, minute, second] = numbers.as_slice() else {
        return timestamp.to_owned();
    };
    if !(1970..=9999).contains(year) || !(1..=12).contains(month) || !(1..=31).contains(day) {
        return timestamp.to_owned();
    }
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let mut days: u64 = (1970..*year).map(|y| if leap(y) { 366 } else { 365 }).sum();
    for m in 1..*month {
        days += match m {
            2 if leap(*year) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
    }
    let then =
        (days + day - 1) * 86400 + hour.min(&23) * 3600 + minute.min(&59) * 60 + second.min(&59);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let age = now.saturating_sub(then);
    let (n, text) = if age < 60 {
        (age, Text::SyncWindowSecondsAgo)
    } else if age < 3600 {
        (age / 60, Text::SyncWindowMinutesAgo)
    } else if age < 86400 {
        (age / 3600, Text::SyncWindowHoursAgo)
    } else {
        (age / 86400, Text::SyncWindowDaysAgo)
    };
    i18n::format(locale, text, &[("count", &n.to_string())])
}

/// A design's status as its row shows it, from the engine's status word.
fn status_text(locale: Locale, status: &str, percent: u8) -> String {
    let text = match status {
        "onshape" => Text::SyncWindowStatusOnshape,
        "updating" => {
            let percent = percent.min(100).to_string();
            return i18n::format(
                locale,
                Text::SyncWindowStatusUpdating,
                &[("percent", &percent)],
            );
        }
        "changed" => Text::SyncWindowStatusChanged,
        "failed" => Text::SyncWindowStatusFailed,
        "missing" => Text::SyncWindowStatusMissing,
        "up_to_date" => Text::SyncWindowStatusUpToDate,
        _ => Text::SyncWindowStatusUnchecked,
    };
    i18n::text(locale, text).to_owned()
}

struct Window {
    /// The app language, read once when the window opens.
    locale: Locale,
    state_file: PathBuf,
    state: State,
    source: String,
    output: String,
    error: Option<String>,
    adding: bool,
}

impl Window {
    fn new(cc: &eframe::CreationContext<'_>, state_file: PathBuf) -> Self {
        cc.egui_ctx.request_repaint();
        cc.egui_ctx
            .request_repaint_after(std::time::Duration::from_millis(100));
        theme::install(&cc.egui_ctx);
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let state = sync_state::read_from(&state_file);
        let adding = state.folders.is_empty();
        Self {
            locale: i18n::current_locale(),
            adding,
            state_file,
            state,
            source: String::new(),
            output: String::new(),
            error: None,
        }
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        let state = sync_state::read_from(&self.state_file);
        if state != self.state {
            self.state = state;
            ctx.request_repaint();
        }
        if std::fs::remove_file(self.state_file.with_extension("show")).is_ok() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        let locale = self.locale;
        let t = |text| i18n::text(locale, text);
        ui.horizontal(|ui| {
            let mark = if ui.visuals().dark_mode {
                egui::include_image!("../../assets/dutchman-mark-night.svg")
            } else {
                egui::include_image!("../../assets/dutchman-mark.svg")
            };
            ui.add(egui::Image::new(mark).fit_to_exact_size(egui::vec2(40.0, 40.0)));
            ui.label(egui::RichText::new(t(Text::SyncWindowTitle)).text_style(theme::title()));
            ui.weak(dutchman::BUILD_VERSION);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let p = theme::palette(ui);
                if theme::header_button_with(
                    ui,
                    egui::Button::new(
                        egui::RichText::new(t(Text::SyncWindowAddFolder)).color(p.on_spectre),
                    )
                    .fill(p.spectre),
                )
                .clicked()
                {
                    self.adding = true;
                }
            });
        });
        ui.add_space(theme::SPACE_4);
        let mut edits = Vec::new();
        for folder in &self.state.folders {
            let p = *theme::palette(ui);
            egui::Frame::new()
                .fill(p.surface_2)
                .stroke(egui::Stroke::new(1.0_f32, p.hairline))
                .corner_radius(theme::RADIUS_LG)
                .inner_margin(16.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.heading(
                        folder
                            .source
                            .as_ref()
                            .unwrap_or(&folder.output)
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy(),
                    );
                    ui.weak(
                        folder
                            .source
                            .as_ref()
                            .unwrap_or(&folder.output)
                            .display()
                            .to_string(),
                    );
                    ui.horizontal(|ui| {
                        let mut auto = folder.auto_update;
                        if ui
                            .checkbox(&mut auto, t(Text::SyncWindowAutoUpdate))
                            .changed()
                        {
                            edits.push((folder.output.clone(), Some(auto), None));
                        }
                        if ui
                            .button(t(if folder.enabled {
                                Text::SyncWindowPause
                            } else {
                                Text::SyncWindowResume
                            }))
                            .clicked()
                        {
                            edits.push((folder.output.clone(), None, Some(!folder.enabled)));
                        }
                        let when = relative(locale, folder.last_checked.as_deref());
                        ui.label(i18n::format(
                            locale,
                            Text::SyncWindowLastChecked,
                            &[("when", &when)],
                        ));
                    });
                    let mut requests = Vec::new();
                    if ui.button(t(Text::SyncWindowUpdateAll)).clicked() {
                        requests.extend(
                            folder
                                .designs
                                .iter()
                                .filter(|d| d.status == "changed")
                                .map(|d| d.design.clone()),
                        );
                    }
                    if folder.designs.is_empty() {
                        ui.weak(t(Text::SyncWindowNoDesigns));
                    }
                    let column_width = ((ui.available_width() - 24.0) / 4.0).max(80.0);
                    egui::Grid::new((&folder.output, "designs"))
                        .num_columns(4)
                        .min_col_width(column_width)
                        .max_col_width(column_width)
                        .min_row_height(36.0)
                        .striped(true)
                        .show(ui, |ui| {
                            for heading in [
                                Text::SyncWindowColumnDesign,
                                Text::SyncWindowColumnProgram,
                                Text::SyncWindowColumnStatus,
                            ] {
                                ui.strong(t(heading));
                            }
                            ui.allocate_ui_with_layout(
                                egui::vec2(column_width, 32.0),
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.strong(t(Text::SyncWindowColumnAction));
                                },
                            );
                            ui.end_row();
                            for design in &folder.designs {
                                ui.label(
                                    design
                                        .design
                                        .file_stem()
                                        .unwrap_or_default()
                                        .to_string_lossy(),
                                );
                                ui.label(&design.program);
                                let color = match design.status.as_str() {
                                    "changed" | "missing" => theme::palette(ui).lantern_text,
                                    "failed" => theme::palette(ui).danger,
                                    "up_to_date" => theme::palette(ui).spectre,
                                    _ => theme::palette(ui).tide,
                                };
                                let text = status_text(locale, &design.status, design.percent);
                                egui::Frame::new()
                                    .fill(color.gamma_multiply(0.12))
                                    .corner_radius(12)
                                    .inner_margin(egui::Margin::symmetric(8, 4))
                                    .show(ui, |ui| {
                                        ui.colored_label(color, text);
                                    });
                                ui.allocate_ui_with_layout(
                                    egui::vec2(column_width, 32.0),
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if design.status == "onshape"
                                            && ui.button(t(Text::SyncWindowFetchAgain)).clicked()
                                        {
                                            let launched = std::env::current_exe()
                                                .map_err(|e| e.to_string())
                                                .and_then(|exe| {
                                                    let app =
                                                        exe.with_file_name(if cfg!(windows) {
                                                            "dutchman-gui.exe"
                                                        } else {
                                                            "dutchman-gui"
                                                        });
                                                    // visible: Open the app, file, folder or installer requested by the user.
                                                    let mut command =
                                                        dutchman_launcher::visible_command(app);
                                                    command.arg("--fetch-again").arg(
                                                        dutchman::link::path_for(&design.design),
                                                    );
                                                    dutchman_core::activity::launch(
                                                        &mut command,
                                                        "fetch the design again in Dutchman",
                                                    )
                                                    .map_err(|e| {
                                                        i18n::format(
                                                            locale,
                                                            Text::SyncWindowCannotOpenApp,
                                                            &[("reason", &e.to_string())],
                                                        )
                                                    })
                                                });
                                            if let Err(why) = launched {
                                                self.error = Some(why);
                                            }
                                        }
                                        if design.status == "changed"
                                            && ui.button(t(Text::SyncWindowUpdate)).clicked()
                                        {
                                            requests.push(design.design.clone());
                                        }
                                        if design.status == "failed"
                                            && ui.button(t(Text::SyncWindowWhy)).clicked()
                                        {
                                            if let Err(why) = crate::platform::open(
                                                design.report.as_deref().unwrap_or(&folder.output),
                                            ) {
                                                self.error = Some(why);
                                            }
                                        }
                                    },
                                );
                                ui.end_row();
                            }
                        });
                    if !requests.is_empty() {
                        if let Err(why) = sync_state::update_at(&self.state_file, |state| {
                            if let Some(f) = state.folder_mut(&folder.output) {
                                for d in &mut f.designs {
                                    if requests.contains(&d.design) {
                                        d.update_requested = true;
                                    }
                                }
                            }
                        }) {
                            self.error = Some(why);
                        }
                    }
                });
            ui.add_space(theme::SPACE_4);
        }
        for (output, auto, enabled) in edits {
            if let Err(why) = sync_state::update_at(&self.state_file, |state| {
                if let Some(f) = state.folder_mut(&output) {
                    if let Some(auto) = auto {
                        f.auto_update = auto;
                    }
                    if let Some(enabled) = enabled {
                        f.enabled = enabled;
                    }
                }
            }) {
                self.error = Some(why);
            }
        }
    }

    fn folder_row(
        ui: &mut egui::Ui,
        locale: Locale,
        label: &str,
        dialog_title: &str,
        value: &mut String,
    ) {
        ui.label(label);
        theme::control_row(ui, |ui| {
            let width = (ui.available_width() - 100.0).max(120.0);
            ui.add_sized(
                [width, theme::control_height(ui)],
                egui::TextEdit::singleline(&mut *value),
            );
            if ui
                .button(i18n::text(locale, Text::SyncWindowChoose))
                .clicked()
            {
                let mut dialog = rfd::FileDialog::new().set_title(dialog_title);
                if Path::new(value.as_str()).is_dir() {
                    dialog = dialog.set_directory(value.as_str());
                }
                if let Some(folder) = dialog.pick_folder() {
                    *value = folder.to_string_lossy().into_owned();
                }
            }
        });
    }
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let locale = self.locale;
        let t = |text| i18n::text(locale, text);
        self.refresh(ctx);
        theme::apply_shared(ctx, &self.state);
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        egui::CentralPanel::default().show(ctx, |ui| {
            if !self.adding {
                egui::ScrollArea::vertical().show(ui, |ui| self.status(ui));
                if let Some(error) = &self.error {
                    ui.colored_label(theme::palette(ui).danger, error);
                }
                return;
            }
            if !self.state.folders.is_empty() && ui.button(t(Text::SyncWindowBack)).clicked() {
                self.adding = false;
            }
            ui.add_space(theme::SPACE_2);
            ui.label(egui::RichText::new(t(Text::SyncWindowHeading)).text_style(theme::title()));
            ui.add_space(theme::SPACE_2);
            ui.label(t(Text::SyncWindowExplain));
            ui.add_space(theme::SPACE_4);
            Self::folder_row(
                ui,
                locale,
                t(Text::SyncWindowSourceFolder),
                t(Text::SyncWindowSourceDialog),
                &mut self.source,
            );
            ui.add_space(theme::SPACE_2);
            Self::folder_row(
                ui,
                locale,
                t(Text::SyncWindowOutputFolder),
                t(Text::SyncWindowOutputDialog),
                &mut self.output,
            );
            ui.add_space(theme::SPACE_4);
            if let Some(error) = &self.error {
                ui.colored_label(theme::palette(ui).danger, error);
                ui.add_space(theme::SPACE_2);
            }
            ui.horizontal(|ui| {
                let start_button = ui.add(
                    egui::Button::new(t(Text::SyncWindowStart))
                        .fill(ui.visuals().selection.bg_fill),
                );
                if start_button.clicked() {
                    match check(locale, &self.source, &self.output).and_then(|(source, output)| {
                        start(locale, &self.state_file, source, output)
                    }) {
                        Ok(()) => {
                            started(
                                locale,
                                ctx,
                                &super::notify::Relay(self.state_file.clone()),
                                &self.source,
                            );
                        }
                        Err(why) => self.error = Some(why),
                    }
                }
            });
            ui.add_space(theme::SPACE_4);
            let mut login_on = self.state.start_at_login;
            if ui
                .checkbox(&mut login_on, t(Text::SyncWindowStartAtLogin))
                .changed()
            {
                match login::set(login_on) {
                    Ok(()) => {
                        self.state.start_at_login = login_on;
                        self.error = sync_state::update_at(&self.state_file, |state| {
                            state.start_at_login = login_on
                        })
                        .err()
                        .map(|why| {
                            i18n::format(
                                locale,
                                Text::SyncWindowCannotSaveSetting,
                                &[("reason", &why)],
                            )
                        });
                    }
                    Err(why) => self.error = Some(why),
                }
            }
            if !self.state.folders.is_empty() {
                ui.add_space(theme::SPACE_4);
                ui.label(
                    egui::RichText::new(t(Text::SyncWindowFolders)).text_style(theme::label()),
                );
                let mut changed = None;
                for (index, folder) in self.state.folders.iter().enumerate() {
                    let mut enabled = folder.enabled;
                    if ui
                        .checkbox(&mut enabled, folder.output.display().to_string())
                        .changed()
                    {
                        changed = Some((index, enabled));
                    }
                }
                if let Some((index, enabled)) = changed {
                    if let Some(folder) = self.state.folders.get_mut(index) {
                        folder.enabled = enabled;
                        let output = folder.output.clone();
                        if let Err(why) = sync_state::update(|state| {
                            if let Some(folder) = state.folder_mut(&output) {
                                folder.enabled = enabled;
                            }
                        }) {
                            self.error = Some(i18n::format(
                                locale,
                                Text::SyncWindowCannotSaveSwitch,
                                &[("reason", &why)],
                            ));
                        }
                    }
                }
            }
        });
    }
}

/// Builds the real first screen for GPU screenshot tests without starting the tray helper.
#[cfg(feature = "test-support")]
pub fn for_screenshot(
    cc: &eframe::CreationContext<'_>,
    state_file: PathBuf,
) -> impl eframe::App + use<> {
    Window::new(cc, state_file)
}

/// Builds the real Sync window with an explicit language and isolated state for UI tests.
#[cfg(feature = "test-support")]
pub fn first_screen_for_test(
    cc: &eframe::CreationContext<'_>,
    state_file: PathBuf,
    german: bool,
) -> impl eframe::App {
    let mut window = Window::new(cc, state_file);
    window.locale = if german { Locale::De } else { Locale::En };
    window
}

/// Opens the window and returns when it is closed.
pub fn run() -> Result<(), String> {
    let state_file =
        sync_state::path().ok_or_else(|| super::say(Text::SyncStartupNoConfigFolder, &[]))?;
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(i18n::text(i18n::current_locale(), Text::SyncWindowTitle))
        .with_app_id("dutchman-sync")
        .with_inner_size(SIZE)
        .with_min_inner_size([480.0, 300.0]);
    if let Some(rgba) = super::icon::mark_rgba(64) {
        viewport = viewport.with_icon(egui::IconData {
            rgba,
            width: 64,
            height: 64,
        });
    }
    eframe::run_native(
        APP_NAME,
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| Ok(Box::new(Window::new(cc, state_file)))),
    )
    .map_err(|e| super::say(Text::SyncStartupWindow, &[("reason", &e.to_string())]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_closes_the_picker_and_announces_the_folder() {
        struct Notes(std::sync::Mutex<Vec<String>>);
        impl super::super::engine::Notifier for Notes {
            fn notify(&self, _title: &str, body: &str) {
                self.0.lock().unwrap().push(body.to_owned());
            }
        }
        let notes = Notes(Default::default());
        let ctx = egui::Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            started(Locale::En, ctx, &notes, "/demo/CAD")
        });
        assert_eq!(
            *notes.0.lock().unwrap(),
            ["Dutchman Sync is keeping /demo/CAD up to date"]
        );
        assert!(output.viewport_output.values().any(|viewport| viewport
            .commands
            .iter()
            .any(|cmd| matches!(cmd, egui::ViewportCommand::Close))));
    }

    #[test]
    fn start_needs_two_distinct_folders_and_the_source_must_exist() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("cad");
        std::fs::create_dir(&src).unwrap();
        let src_text = src.to_string_lossy().into_owned();
        let en = Locale::En;
        assert_eq!(
            check(en, "", "x").unwrap_err(),
            "Choose the folder your CAD files are in."
        );
        assert_eq!(
            check(en, &src_text, " ").unwrap_err(),
            "Choose the folder the converted designs go in."
        );
        assert_eq!(
            check(en, "/no/such/folder", "/o").unwrap_err(),
            "/no/such/folder is not a folder."
        );
        let inside = src.join("out").to_string_lossy().into_owned();
        assert_eq!(
            check(en, &src_text, &inside).unwrap_err(),
            "Choose an output folder that is not inside the source folder, nor the other way round."
        );
        let out = dir.path().join("sc").to_string_lossy().into_owned();
        assert_eq!(
            check(en, &src_text, &out).unwrap(),
            (src, PathBuf::from(out))
        );
    }

    #[test]
    fn start_writes_the_folder_into_the_shared_state_turned_on() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cfg").join(sync_state::FILE_NAME);
        let output = dir.path().join("out");
        start(Locale::En, &file, dir.path().join("cad"), output.clone()).unwrap();
        assert!(output.is_dir());
        let state = sync_state::read_from(&file);
        let folder = state.enabled().next().unwrap();
        assert_eq!(folder.output, output);
        assert_eq!(
            folder.source.as_deref(),
            Some(dir.path().join("cad").as_path())
        );
        assert!(folder.auto_update && !state.paused);
    }

    #[allow(clippy::unwrap_used)]
    fn status_fixture(file: &Path) {
        let mut state = State::default();
        state.add_folder("/demo/Converted".into(), Some("/demo/CAD".into()));
        let folder = state.folders.first_mut().unwrap();
        for (name, status) in [
            ("Bracket", "up_to_date"),
            ("Plate", "changed"),
            ("Housing", "updating"),
            ("Pin", "failed"),
            ("Cover", "missing"),
            ("Cloud", "onshape"),
        ] {
            folder.designs.push(dutchman::sync_state::DesignStatus {
                design: PathBuf::from(format!("/demo/Converted/{name}.sc")),
                program: "Fusion".into(),
                status: status.into(),
                percent: 40,
                ..Default::default()
            });
        }
        sync_state::write_to(file, &state).unwrap();
    }

    #[test]
    fn status_rows_and_controls() {
        use egui_kittest::kittest::Queryable;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(sync_state::FILE_NAME);
        status_fixture(&file);
        let path = file.clone();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1280.0, 800.0))
            .build_eframe(move |cc| Window::new(cc, path));
        harness.run_steps(3);
        for label in [
            "Design",
            "Program",
            "Status",
            "Action",
            "Up to date",
            "Source changed",
            "Updating… 40%",
            "Update failed",
            "Source missing",
            dutchman::sync::ONSHAPE_STATUS,
            "Fetch again",
            "Why?",
            "Last checked: Never",
        ] {
            assert!(harness.query_by_label(label).is_some(), "{label}");
        }
        assert!(harness.query_by_label("Deutsch").is_none());
        assert!(harness.query_by_label("English").is_none());
        harness.get_by_label("Auto-update").click();
        harness.run_steps(2);
        assert!(!sync_state::read_from(&file).folders[0].auto_update);
        harness.get_by_label("Pause").click();
        harness.run_steps(2);
        assert!(!sync_state::read_from(&file).folders[0].enabled);
        harness.get_by_label("Update").click();
        harness.run_steps(2);
        assert!(sync_state::read_from(&file).folders[0].designs[1].update_requested);
        harness.get_by_label("Update all changed").click();
        harness.run_steps(2);
        assert!(sync_state::read_from(&file).folders[0].designs[1].update_requested);
        sync_state::update_at(&file, |state| {
            state.folders.first_mut().unwrap().designs.clear()
        })
        .unwrap();
        harness.run_steps(2);
        assert!(harness
            .query_by_label("No designs in this folder yet.")
            .is_some());
        harness.get_by_label("Add folder").click();
        harness.run_steps(2);
        assert!(harness
            .query_by_label("Choose a folder of CAD files to keep converted")
            .is_some());
    }

    #[test]
    fn status_and_age_words_read_as_before_in_english() {
        let en = Locale::En;
        for (status, text) in [
            ("changed", "Source changed"),
            ("updating", "Updating\u{2026} 40%"),
            ("failed", "Update failed"),
            ("missing", "Source missing"),
            ("up_to_date", "Up to date"),
            ("", "Not checked yet"),
            ("onshape", dutchman::sync::ONSHAPE_STATUS),
        ] {
            assert_eq!(status_text(en, status, 40), text, "{status}");
        }
        assert_eq!(status_text(en, "updating", 250), "Updating\u{2026} 100%");
        assert_eq!(relative(en, None), "Never");
        assert_eq!(relative(en, Some("not a time")), "not a time");
        assert!(relative(en, Some("2000-01-01T00:00:00Z")).ends_with("d ago"));
    }

    #[test]
    fn german_sync_status_and_validation() {
        assert_eq!(
            check(Locale::De, "", ""),
            Err("Wählen Sie den Ordner mit Ihren CAD-Dateien.".into())
        );
        assert_eq!(relative(Locale::De, None), "Nie");
        for (status, expected) in [
            ("changed", "Quelle geändert"),
            ("updating", "Wird aktualisiert… 7%"),
            ("failed", "Aktualisierung fehlgeschlagen"),
            ("missing", "Quelle fehlt"),
            ("up_to_date", "Aktuell"),
            ("", "Noch nicht geprüft"),
            (
                "onshape",
                "Onshape-Quelle: Zum Aktualisieren erneut abrufen",
            ),
        ] {
            assert_eq!(status_text(Locale::De, status, 7), expected);
        }
    }

    #[test]
    fn german_first_screen_fits() {
        german_first_screen(None);
    }

    fn german_first_screen(screenshot: Option<&Path>) {
        use egui_kittest::kittest::Queryable;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(sync_state::FILE_NAME);
        let size = egui::vec2(1280.0, 800.0);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(size)
            .build_eframe(move |cc| {
                let mut window = Window::new(cc, file);
                window.locale = Locale::De;
                window
            });
        harness.run_steps(3);
        let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for label in [
            "Wählen Sie einen CAD-Ordner zum automatischen Konvertieren",
            "Quellordner",
            "Ausgabeordner",
            "Starten",
            "Dutchman Sync bei der Anmeldung starten",
        ] {
            assert!(
                bounds.contains_rect(harness.get_by_label(label).rect()),
                "{label}"
            );
        }
        assert_eq!(harness.query_all_by_label("Wählen…").count(), 2);
        for button in harness.query_all_by_label("Wählen…") {
            assert!(bounds.contains_rect(button.rect()));
        }
        harness.get_by_label("Starten").click();
        harness.run_steps(2);
        assert!(bounds.contains_rect(
            harness
                .get_by_label("Wählen Sie den Ordner mit Ihren CAD-Dateien.")
                .rect()
        ));
        if let Some(path) = screenshot {
            harness.render().unwrap().save(path).unwrap();
        }
    }

    #[test]
    #[ignore = "renders GPU screenshots; set DUTCHMAN_GUI_SCREENSHOTS"]
    fn sync_window_screenshots() {
        let out = PathBuf::from(std::env::var_os("DUTCHMAN_GUI_SCREENSHOTS").unwrap());
        std::fs::create_dir_all(&out).unwrap();
        german_first_screen(Some(&out.join("sync-first-screen-de.png")));
        for (german, code) in [(false, "en"), (true, "de")] {
            for (theme, name) in [
                (egui::ThemePreference::Light, "light"),
                (egui::ThemePreference::Dark, "dark"),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let file = dir.path().join(sync_state::FILE_NAME);
                status_fixture(&file);
                sync_state::update_at(&file, |state| {
                    state.theme = if theme == egui::ThemePreference::Light {
                        "light"
                    } else {
                        "dark"
                    }
                    .into();
                })
                .unwrap();
                let mut harness = egui_kittest::Harness::builder()
                    .with_size(egui::vec2(720.0, 520.0))
                    .build_eframe(move |cc| {
                        let mut window = Window::new(cc, file);
                        if german {
                            window.locale = Locale::De;
                            for folder in &mut window.state.folders {
                                if let Some(design) = folder.designs.first_mut() {
                                    design.design = "/demo/Converted/Befestigungswinkel.sc".into();
                                }
                            }
                            sync_state::write_to(&window.state_file, &window.state).unwrap();
                        }
                        window
                    });
                harness.run_steps(8);
                let rendered = harness.render().unwrap();
                let mut canvas =
                    image::RgbaImage::from_pixel(1280, 800, image::Rgba([100, 110, 115, 255]));
                image::imageops::overlay(&mut canvas, &rendered, 280, 140);
                canvas
                    .save(out.join(format!("sync-{code}-{name}.png")))
                    .unwrap();
            }
        }
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;

    #[test]
    fn state_change_repaints_and_show_restores_and_focuses() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sync-state.json");
        let mut window = Window {
            locale: Locale::En,
            state_file: file.clone(),
            state: State::default(),
            source: String::new(),
            output: String::new(),
            error: None,
            adding: false,
        };
        let ctx = egui::Context::default();
        let requests = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = requests.clone();
        ctx.set_request_repaint_callback(move |_| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        sync_state::update_at(&file, |state| state.paused = true).unwrap();
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            window.refresh(ctx);
        });
        assert!(window.state.paused);
        assert!(requests.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert_eq!(
            output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .unwrap()
                .repaint_delay,
            std::time::Duration::ZERO
        );
        std::fs::write(file.with_extension("show"), b"show").unwrap();
        let output = ctx.run(egui::RawInput::default(), |ctx| window.refresh(ctx));
        let commands = &output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .unwrap()
            .commands;
        assert!(commands.contains(&egui::ViewportCommand::Focus));
        assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
        assert!(!file.with_extension("show").exists());
    }
}
