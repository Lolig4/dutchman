//! Settings > "Export from inside Fusion and Inventor": a row per export add-in with its state
//! and one button that installs it from its release (see [`dutchman::addins`]). The download and
//! install run on a background thread; the row shows a spinner meanwhile. Fusion opens the
//! shared timeline-export guide after installation; Inventor keeps its next-step line.

use std::sync::mpsc::{channel, Receiver, Sender};

use dutchman::addins::{self, Places, Problem, Program, State};
use eframe::egui;

use crate::i18n::{self, Locale, Text};
use crate::theme;

mod guide;

type LocalState = (Vec<(Program, State)>, Option<String>);

/// One suggestion per result batch, dismissed for the current Dutchman version only.
pub(crate) fn offer_for_batch<'a>(
    reports: impl IntoIterator<Item = &'a serde_json::Value>,
    dismissed: Option<&str>,
) -> bool {
    dismissed != Some(dutchman::BUILD_VERSION)
        && reports.into_iter().any(dutchman::fusion_advice::needed)
}

/// The last thing the button did for a program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Installed(String),
    Failed(Problem),
}

/// The section's state.
pub struct Panel {
    places: Places,
    states: Vec<(Program, State)>,
    running: Option<Program>,
    outcomes: Vec<(Program, Outcome)>,
    sender: Sender<(Program, Result<String, Problem>)>,
    receiver: Receiver<(Program, Result<String, Problem>)>,
    /// When the folders were last read.
    read_at: Option<std::time::Instant>,
    /// No folder reads or installs (screenshots and tests).
    frozen: bool,
    guide_open: bool,
    guide_checking: dutchman_solidcraft::Verification,
    solidcraft_version: Option<String>,
    probe: Option<Receiver<LocalState>>,
    release_check: Option<Receiver<Result<String, Problem>>>,
    latest_release: Option<String>,
    release_problem: Option<Problem>,
}

impl Default for Panel {
    fn default() -> Self {
        #[cfg(any(test, feature = "test-support"))]
        let places = Places::default();
        #[cfg(not(any(test, feature = "test-support")))]
        let places = Places::here();
        Self::new(places)
    }
}

impl Panel {
    pub(crate) fn new(places: Places) -> Self {
        let (sender, receiver) = channel();
        Self {
            places,
            states: Vec::new(),
            running: None,
            outcomes: Vec::new(),
            sender,
            receiver,
            read_at: None,
            frozen: false,
            guide_open: false,
            guide_checking: dutchman_solidcraft::Verification::Auto,
            solidcraft_version: None,
            probe: None,
            release_check: None,
            latest_release: None,
            release_problem: None,
        }
    }

    /// Shows fixed states, for previews.
    #[cfg(feature = "test-support")]
    pub(crate) fn preview(
        states: Vec<(Program, State)>,
        running: Option<Program>,
        outcomes: Vec<(Program, Outcome)>,
    ) -> Self {
        let mut panel = Self::new(Places::default());
        panel.states = states;
        panel.running = running;
        panel.outcomes = outcomes;
        panel.frozen = true;
        panel
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        if self.frozen {
            return;
        }
        if let Some(probe) = &self.probe {
            match probe.try_recv() {
                Ok((states, version)) => {
                    self.states = states;
                    if self.guide_open {
                        self.solidcraft_version = version;
                    }
                    self.probe = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.probe = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let now = std::time::Instant::now();
        let stale = self
            .read_at
            .is_none_or(|at| now.saturating_duration_since(at).as_secs() >= 5);
        if stale && self.probe.is_none() {
            let (sender, receiver) = channel();
            self.probe = Some(receiver);
            self.read_at = Some(now);
            let places = self.places.clone();
            let checking = self.guide_open.then(|| self.guide_checking.clone());
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let states = Program::ALL
                    .iter()
                    .map(|p| (*p, addins::status(*p, &places)))
                    .collect();
                let version = checking
                    .as_ref()
                    .and_then(dutchman_solidcraft::solidcraft_version)
                    .and_then(|line| dutchman::json::solidcraft_release(&line));
                sender.send((states, version)).ok();
                ctx.request_repaint();
            });
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }

    fn start(&mut self, program: Program, ctx: &egui::Context) {
        if self.frozen || self.running.is_some() {
            return;
        }
        self.running = Some(program);
        self.outcomes.retain(|(p, _)| *p != program);
        let (sender, places, ctx) = (self.sender.clone(), self.places.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = addins::install(program, &places, &addins::Http).map(|done| done.release);
            sender.send((program, result)).ok();
            ctx.request_repaint();
        });
    }

    fn receive(&mut self) {
        while let Ok((program, result)) = self.receiver.try_recv() {
            self.running = None;
            self.read_at = None;
            let outcome = match result {
                Ok(version) => {
                    if program == Program::Fusion {
                        self.open_guide();
                    }
                    Outcome::Installed(version)
                }
                Err(problem) => Outcome::Failed(problem),
            };
            self.outcomes.push((program, outcome));
        }
    }

    /// Draws the section.
    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, locale: Locale) {
        self.receive();
        self.refresh(ui.ctx());
        let t = |text: Text| i18n::text(locale, text);
        let heading = ui.heading(t(Text::AddinsHeading));
        heading.ctx.accesskit_node_builder(heading.id, |node| {
            node.set_role(egui::accesskit::Role::Heading);
            node.set_label(t(Text::AddinsHeading));
        });
        ui.label(t(Text::AddinsExplain));
        let mut clicked = None;
        for (program, state) in self.states.clone() {
            let (title, install) = match program {
                Program::Fusion => (Text::AddinsFusion, Text::AddinsInstallFusion),
                Program::Inventor => (Text::AddinsInventor, Text::AddinsInstallInventor),
            };
            ui.group(|ui| {
                ui.set_width(ui.available_width());
                theme::control_row(ui, |ui| {
                    ui.strong(t(title));
                    ui.label(state_text(locale, program, &state));
                });
                if program == Program::Fusion && ui.button(t(Text::FusionGuideHow)).clicked() {
                    self.open_guide();
                }
                let running = self.running == Some(program);
                if running {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t(Text::AddinsInstalling));
                    });
                } else if state.can_install() {
                    let label = if matches!(state, State::Installed { .. }) {
                        t(Text::AddinsReinstall)
                    } else {
                        t(install)
                    };
                    let button = ui.add_enabled(self.running.is_none(), egui::Button::new(label));
                    if button.clicked() {
                        clicked = Some(program);
                    }
                }
                if let Some((_, outcome)) = self.outcomes.iter().find(|(p, _)| *p == program) {
                    match outcome {
                        Outcome::Installed(_) if program == Program::Fusion => {}
                        Outcome::Installed(_) => {
                            ui.label(
                                egui::RichText::new(t(match program {
                                    Program::Fusion => Text::AddinsNextFusion,
                                    Program::Inventor => Text::AddinsNextInventor,
                                }))
                                .strong(),
                            );
                        }
                        Outcome::Failed(problem) => {
                            let danger = theme::palette(ui).danger;
                            ui.label(
                                egui::RichText::new(problem_text(locale, program, problem))
                                    .color(danger),
                            );
                        }
                    }
                }
            });
        }
        if let Some(program) = clicked {
            self.start(program, ui.ctx());
        }
    }
}

fn state_text(locale: Locale, program: Program, state: &State) -> String {
    match state {
        State::NotAvailable => i18n::text(locale, Text::AddinsNotAvailable).to_owned(),
        State::ProgramNotFound => i18n::format(
            locale,
            Text::AddinsProgramNotFound,
            &[("program", program.name())],
        ),
        State::NotInstalled => i18n::text(locale, Text::AddinsNotInstalled).to_owned(),
        State::Installed {
            version: Some(version),
        } => i18n::format(locale, Text::AddinsInstalled, &[("version", version)]),
        State::Installed { version: None } => {
            i18n::text(locale, Text::AddinsInstalledUnknown).to_owned()
        }
    }
}

fn problem_text(locale: Locale, program: Program, problem: &Problem) -> String {
    let with = |text: Text, detail: &str| i18n::format(locale, text, &[("detail", detail)]);
    match problem {
        Problem::NotAvailable => i18n::text(locale, Text::AddinsNotAvailable).to_owned(),
        Problem::ProgramNotFound => i18n::format(
            locale,
            Text::AddinsProgramNotFound,
            &[("program", program.name())],
        ),
        Problem::NoRelease => i18n::text(locale, Text::AddinsNoRelease).to_owned(),
        Problem::Download(why) => with(Text::AddinsDownloadFailed, why),
        Problem::Checksum => i18n::text(locale, Text::AddinsChecksum).to_owned(),
        Problem::Package(why) => with(Text::AddinsPackage, why),
        Problem::Write(why) => with(Text::AddinsWriteFailed, why),
        Problem::InUse => i18n::format(locale, Text::AddinsInUse, &[("program", program.name())]),
        Problem::Script(why) => with(Text::AddinsScript, why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_and_problem_has_words_in_both_languages() {
        let states = [
            State::NotAvailable,
            State::ProgramNotFound,
            State::NotInstalled,
            State::Installed {
                version: Some("0.1.0".into()),
            },
            State::Installed { version: None },
        ];
        let problems = [
            Problem::NotAvailable,
            Problem::ProgramNotFound,
            Problem::NoRelease,
            Problem::Download("timed out".into()),
            Problem::Checksum,
            Problem::Package("not a zip".into()),
            Problem::Write("denied".into()),
            Problem::InUse,
            Problem::Script("Inventor is running.".into()),
        ];
        for locale in [Locale::En, Locale::De] {
            for state in &states {
                assert!(!state_text(locale, Program::Fusion, state).contains('{'));
            }
            for problem in &problems {
                let text = problem_text(locale, Program::Inventor, problem);
                assert!(!text.is_empty() && !text.contains('{'), "{text}");
            }
        }
        // The English words are the command line's, so both front ends say the same thing.
        for problem in problems[2..].iter().filter(|p| **p != Problem::InUse) {
            assert_eq!(
                problem_text(Locale::En, Program::Fusion, problem),
                problem.to_string()
            );
        }
        assert_eq!(
            i18n::text(Locale::En, Text::AddinsNextFusion),
            Program::Fusion.next_step()
        );
        assert_eq!(
            i18n::text(Locale::En, Text::AddinsNextInventor),
            Program::Inventor.next_step()
        );
    }
}
