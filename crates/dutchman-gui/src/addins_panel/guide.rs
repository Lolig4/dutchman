//! The timeline export guide shares Settings' installer, never the bulk-export add-in.
use super::*;

impl Panel {
    #[cfg(feature = "test-support")]
    pub(crate) fn preview_guide(&mut self, version: Option<String>) {
        self.solidcraft_version = version;
        self.open_guide();
    }

    pub(crate) fn open_guide(&mut self) {
        self.guide_open = true;
        self.read_at = None;
    }

    /// One result card for the whole batch. Dismissal is persisted by the app.
    pub(crate) fn suggestion(&mut self, ui: &mut egui::Ui, locale: Locale) -> bool {
        self.receive();
        self.refresh(ui.ctx());
        let t = |key| i18n::text(locale, key);
        let mut dismissed = false;
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.strong(t(Text::FusionSuggestTitle));
            ui.label(t(Text::FusionSuggestBody));
            match self.fusion_state() {
                Some(state) if local_fusion(state) => {
                    if ui.button(t(Text::FusionSuggestUse)).clicked() {
                        self.open_guide();
                    }
                }
                Some(_) => {
                    ui.weak(t(Text::FusionSuggestElsewhere));
                    ui.hyperlink_to(
                        t(Text::FusionGuideReleases),
                        dutchman::fusion_advice::RELEASES,
                    );
                }
                None => {
                    ui.spinner();
                }
            }
            if ui.small_button(t(Text::FusionSuggestNotNow)).clicked() {
                dismissed = true;
            }
        });
        dismissed
    }

    fn fusion_state(&self) -> Option<&State> {
        self.states
            .iter()
            .find(|(p, _)| *p == Program::Fusion)
            .map(|(_, state)| state)
    }

    /// Drawn only after an explicit request. Polls local folders and the existing CLI finder
    /// off the UI thread; no release request is made until Check for updates is pressed.
    pub(crate) fn guide_window(
        &mut self,
        ctx: &egui::Context,
        locale: Locale,
        checking: dutchman_solidcraft::Verification,
    ) -> bool {
        self.receive();
        self.guide_checking = checking;
        if !self.guide_open {
            return false;
        }
        self.refresh(ctx);
        self.receive_release();
        let t = |key| i18n::text(locale, key);
        let mut open = self.guide_open;
        let mut report = false;
        egui::Window::new(t(Text::FusionGuideTitle))
            .id(egui::Id::new("fusion-timeline-guide"))
            .open(&mut open)
            .collapsible(false)
            .default_width(540.0)
            .vscroll(true)
            .show(ctx, |ui| {
                self.guide_steps(ui, locale, &mut report);
            });
        self.guide_open = open && !report;
        report
    }

    fn guide_steps(&mut self, ui: &mut egui::Ui, locale: Locale, report: &mut bool) {
        let t = |key| i18n::text(locale, key);
        let state = self.fusion_state().cloned();
        step(
            ui,
            locale,
            Text::FusionGuideStep1,
            match state.as_ref() {
                Some(state) if local_fusion(state) => Text::FusionGuideDone,
                Some(State::ProgramNotFound) => Text::FusionGuideTodo,
                _ => Text::FusionGuideUnknown,
            },
        );
        // An installed add-in's version belongs to step 2; here it would read as Fusion's own.
        if let Some(state) = state.as_ref().filter(|state| !local_fusion(state)) {
            ui.label(state_text(locale, Program::Fusion, state));
        }
        self.addin_step(ui, locale, state.as_ref());
        step(
            ui,
            locale,
            Text::FusionGuideStep3,
            solidcraft_state(self.solidcraft_version.as_deref()),
        );
        if let Some(version) = &self.solidcraft_version {
            ui.label(i18n::format(
                locale,
                Text::FusionGuideVersion,
                &[("version", version)],
            ));
        }
        if solidcraft_state(self.solidcraft_version.as_deref()) != Text::FusionGuideDone {
            ui.label(t(Text::FusionGuideUnchecked));
            ui.hyperlink_to(
                t(Text::FusionGuideSolidCraft),
                dutchman::json::SOLIDCRAFT_DOWNLOAD,
            );
        }
        // Done in another program, where Dutchman can't see them: instructions without a state.
        for title in [
            Text::FusionGuideStep4,
            Text::FusionGuideStep5,
            Text::FusionGuideStep6,
        ] {
            title_line(ui, locale, title);
        }
        title_line(ui, locale, Text::FusionGuideStep7);
        ui.label(t(Text::FusionGuideReportNote));
        if ui.button(t(Text::FusionGuideTellUs)).clicked() {
            *report = true;
        }
    }

    fn addin_step(&mut self, ui: &mut egui::Ui, locale: Locale, state: Option<&State>) {
        let t = |key| i18n::text(locale, key);
        step(
            ui,
            locale,
            Text::FusionGuideStep2,
            match state {
                Some(State::Installed { .. }) => Text::FusionGuideDone,
                Some(State::NotInstalled) => Text::FusionGuideTodo,
                _ => Text::FusionGuideUnknown,
            },
        );
        if let Some(state) = state.filter(|state| local_fusion(state)) {
            ui.label(state_text(locale, Program::Fusion, state));
            if self.running == Some(Program::Fusion) {
                ui.spinner();
                ui.label(t(Text::AddinsInstalling));
            } else if state.can_install() {
                self.install_controls(ui, locale, state);
            }
        }
        if let Some(version) = &self.latest_release {
            ui.label(i18n::format(
                locale,
                Text::FusionGuideLatest,
                &[("version", version)],
            ));
        }
        if let Some(problem) = &self.release_problem {
            ui.label(problem_text(locale, Program::Fusion, problem));
        }
        if let Some((_, Outcome::Failed(problem))) =
            self.outcomes.iter().find(|(p, _)| *p == Program::Fusion)
        {
            ui.colored_label(
                theme::palette(ui).danger,
                problem_text(locale, Program::Fusion, problem),
            );
        }
    }

    fn install_controls(&mut self, ui: &mut egui::Ui, locale: Locale, state: &State) {
        let t = |key| i18n::text(locale, key);
        let update = self
            .latest_release
            .as_deref()
            .zip(state.version())
            .is_some_and(|(latest, installed)| addins::newer_release(latest, installed));
        let label = if update {
            Text::FusionGuideUpdate
        } else if matches!(state, State::Installed { .. }) {
            Text::AddinsReinstall
        } else {
            Text::FusionGuideInstall
        };
        if ui
            .add_enabled(self.running.is_none(), egui::Button::new(t(label)))
            .clicked()
        {
            self.start(Program::Fusion, ui.ctx());
        }
        if ui
            .add_enabled(
                self.release_check.is_none(),
                egui::Button::new(t(Text::FusionGuideCheckUpdates)),
            )
            .clicked()
        {
            self.check_release(ui.ctx());
        }
    }

    fn check_release(&mut self, ctx: &egui::Context) {
        if self.frozen || self.release_check.is_some() {
            return;
        }
        let Some(platform) = Program::Fusion.platform() else {
            return;
        };
        let (sender, receiver) = channel();
        self.release_check = Some(receiver);
        self.release_problem = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let release = addins::latest(Program::Fusion, platform, &addins::Http);
            sender.send(release.map(|release| release.tag)).ok();
            ctx.request_repaint();
        });
    }

    fn receive_release(&mut self) {
        let Some(receiver) = &self.release_check else {
            return;
        };
        match receiver.try_recv() {
            Ok(result) => {
                match result {
                    Ok(version) => self.latest_release = Some(version),
                    Err(problem) => self.release_problem = Some(problem),
                }
                self.release_check = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.release_check = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }
}

fn local_fusion(state: &State) -> bool {
    matches!(state, State::NotInstalled | State::Installed { .. })
}

fn solidcraft_state(version: Option<&str>) -> Text {
    match version.and_then(crate::updates::sources::solidcraft::minor_of) {
        Some(version) if version >= [0, 62] => Text::FusionGuideDone,
        Some(_) => Text::FusionGuideTodo,
        None => Text::FusionGuideUnknown,
    }
}

fn title_line(ui: &mut egui::Ui, locale: Locale, title: Text) {
    ui.add_space(theme::SPACE_2);
    ui.strong(i18n::text(locale, title));
}

fn step(ui: &mut egui::Ui, locale: Locale, title: Text, state: Text) {
    title_line(ui, locale, title);
    ui.weak(i18n::text(locale, state));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guide_states_follow_only_fake_places_and_known_versions() {
        let root = tempfile::tempdir().unwrap();
        let addins = root.path().join("API/AddIns");
        let places = Places {
            fusion_addins: Some(addins.clone()),
            platform: Some("windows"),
            ..Places::default()
        };
        assert_eq!(
            addins::status(Program::Fusion, &places),
            State::ProgramNotFound
        );
        std::fs::create_dir_all(addins.parent().unwrap()).unwrap();
        assert_eq!(
            addins::status(Program::Fusion, &places),
            State::NotInstalled
        );
        assert!(local_fusion(&addins::status(Program::Fusion, &places)));
        let folder = addins.join(addins::FUSION_FOLDER);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("DutchmanExport.manifest"),
            br#"{"version":"0.1.0-preview.2"}"#,
        )
        .unwrap();
        assert_eq!(
            addins::status(Program::Fusion, &places),
            State::Installed {
                version: Some("0.1.0-preview.2".into())
            }
        );
        assert!(!local_fusion(&State::ProgramNotFound));
        assert!(!local_fusion(&State::NotAvailable));
        let linux = Places {
            platform: Some("linux"),
            ..places
        };
        assert_eq!(addins::status(Program::Fusion, &linux), State::NotAvailable);
        for (version, expected) in [
            (None, Text::FusionGuideUnknown),
            (Some("unreadable"), Text::FusionGuideUnknown),
            (Some("0.61.9"), Text::FusionGuideTodo),
            (Some("0.62.0"), Text::FusionGuideDone),
            (Some("0.69.0"), Text::FusionGuideDone),
        ] {
            assert_eq!(solidcraft_state(version), expected);
        }
        assert!(addins::newer_release(
            "v0.1.0-preview.10",
            "0.1.0-preview.2"
        ));
        assert!(!addins::newer_release("v0.1.0-preview.2", "0.1.0"));
    }

    #[test]
    fn batch_offer_dismisses_only_this_version() {
        let failed = serde_json::json!({"ok": false, "input": {"path": "design.f3d"}});
        assert!(offer_for_batch([&failed, &failed], None));
        assert!(!offer_for_batch([&failed], Some(dutchman::BUILD_VERSION)));
        assert!(offer_for_batch([&failed], Some("an older version")));
        assert!(!offer_for_batch([], None));
    }

    #[test]
    fn closed_guide_does_not_start_a_probe() {
        let mut panel = Panel::new(Places::default());
        assert!(!panel.guide_window(
            &egui::Context::default(),
            Locale::En,
            dutchman_solidcraft::Verification::Off,
        ));
        assert!(panel.probe.is_none());
        assert!(panel.release_check.is_none());
    }
}

#[cfg(test)]
mod install_tests {
    use super::*;

    #[test]
    fn fusion_install_opens_guide_but_failure_and_inventor_do_not() {
        let mut panel = Panel::new(Places::default());
        panel
            .sender
            .send((Program::Fusion, Err(Problem::InUse)))
            .unwrap();
        panel.receive();
        assert!(!panel.guide_open);
        panel
            .sender
            .send((Program::Inventor, Ok("0.1.0".into())))
            .unwrap();
        panel.receive();
        assert!(!panel.guide_open);
        panel
            .sender
            .send((Program::Fusion, Ok("0.1.0".into())))
            .unwrap();
        panel.receive();
        assert!(panel.guide_open);
        assert!(panel.release_check.is_none());
    }
}
