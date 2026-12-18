//! Onshape connection setup. Saved keys are never retained by the form.
use std::sync::mpsc::{channel, Receiver, Sender};

use eframe::egui::{self, RichText};

use crate::i18n::{self, Text};
use crate::theme;

pub(crate) mod lifeboat;

const KEYS_URL: &str = "https://dev-portal.onshape.com/keys";

/// Settings key: whether keys were saved by this app. Not a secret; it only lets the button
/// say "connected" without opening the credential store.
pub(crate) const KEYS_SAVED_KEY: &str = "onshape_keys_saved";

/// Makes the store the panel reads, saves and forgets keys in. Tests inject a counting one.
pub(crate) type StoreFactory = std::sync::Arc<dyn Fn() -> dutchman::onshape::Store + Send + Sync>;

enum Message {
    Host(String),
    Stored(Result<(bool, bool), String>),
    Profile(Result<String, String>),
    Tested(Result<String, String>),
    Saved(Result<String, String>),
    Forgotten(Result<(), String>),
}

pub(crate) struct Panel {
    pub(crate) open: bool,
    pub(crate) assembly_step: bool,
    pub(crate) min_interval: f64,
    pub(crate) locale: crate::i18n::Locale,
    pub(crate) lifeboat: lifeboat::Request,
    /// The app's output folder, where API fetches save; CAD Lifeboat exports go there too.
    pub(crate) output_dir: Option<std::path::PathBuf>,
    connected: bool,
    /// Whether the credential store has been read this session. Until then `connected` comes
    /// from the saved marker.
    store_read: bool,
    /// Whether the window has told the user why the Keychain is read (once the read starts).
    explained: bool,
    store: StoreFactory,
    bearer: bool,
    pub(crate) bearer_token_file: Option<std::path::PathBuf>,
    user: Option<String>,
    changing_keys: bool,
    access: String,
    secret: String,
    company: String,
    keys_host: String,
    pub(crate) link: String,
    continue_link: bool,
    focus_link: bool,
    pub(crate) saved: bool,
    outcome: Option<(bool, String)>,
    busy: bool,
    sender: Sender<Message>,
    receiver: Receiver<Message>,
}

impl Panel {
    pub(crate) fn restore_settings(mut self, settings: Option<&serde_json::Value>) -> Self {
        self.assembly_step = settings
            .and_then(|value| value.get("onshape_assembly_step"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        self.min_interval = settings
            .and_then(|value| value.get("onshape_min_interval"))
            .and_then(serde_json::Value::as_f64)
            .filter(|value| dutchman::onshape::parse_min_interval(*value).is_ok())
            .unwrap_or(0.0);
        // Only the marker: the credential store stays closed until the user acts on Onshape.
        self.connected = settings
            .and_then(|value| value.get(KEYS_SAVED_KEY))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        self
    }

    /// Replaces the credential store the panel uses (tests).
    #[cfg(test)]
    pub(crate) fn set_store(&mut self, store: StoreFactory) {
        self.store = store;
    }

    /// The marker to save in settings: keys saved by this app and not since removed.
    pub(crate) fn keys_marker(&self) -> bool {
        self.connected && !self.bearer
    }

    /// The one-sentence reason to show before a fetch reads the credential store; once. Said
    /// in the window too, since reading the store can make the operating system ask for
    /// permission.
    pub(crate) fn keychain_note(&mut self) -> Option<&'static str> {
        (!self.explained).then(|| {
            self.explained = true;
            i18n::text(self.locale, Text::OnshapeKeychainNote)
        })
    }

    /// Reads the credential store the first time the user acts on Onshape.
    pub(crate) fn ensure_checked(&mut self, ctx: &egui::Context) {
        if !self.store_read && !self.busy {
            self.refresh_auth(ctx);
        }
    }

    pub(crate) fn new(ctx: &egui::Context) -> Self {
        let (sender, receiver) = channel();
        let panel = Self {
            open: false,
            assembly_step: false,
            min_interval: 0.0,
            locale: crate::i18n::Locale::default(),
            lifeboat: lifeboat::Request::default(),
            output_dir: None,
            connected: false,
            store_read: false,
            explained: false,
            store: std::sync::Arc::new(dutchman::onshape::Store::system),
            bearer: false,
            bearer_token_file: None,
            user: None,
            changing_keys: false,
            access: String::new(),
            secret: String::new(),
            company: String::new(),
            keys_host: dutchman::onshape::DEFAULT_HOST.into(),
            link: String::new(),
            continue_link: false,
            focus_link: false,
            saved: false,
            outcome: None,
            busy: false,
            sender,
            receiver,
        };
        // Launching the app touches neither Onshape nor the credential store: that waits for
        // the user to act on Onshape (`ensure_checked`).
        let _ = ctx;
        panel
    }

    /// The connected account's own name, once Onshape has confirmed the keys.
    pub(crate) fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    pub(crate) fn connected(&self) -> bool {
        self.connected
    }

    pub(crate) fn toggle(&mut self, ctx: &egui::Context, clipboard: &str) {
        self.open = !self.open;
        if self.open {
            self.ensure_checked(ctx);
        }
        self.focus_link = self.open && self.connected;
        if self.focus_link {
            crate::paste::prefill_onshape(&mut self.link, clipboard);
        }
        if self.open && self.connected && !self.bearer && self.user.is_none() && !self.busy {
            let store = self.store.clone();
            self.spawn(ctx, move |sender| {
                let result = store()
                    .load()
                    .and_then(|keys| {
                        dutchman::onshape::session_user(
                            &mut dutchman::onshape::NetworkClient::default(),
                            &keys,
                        )
                    })
                    .map_err(|why| why.message.to_owned());
                let _ = sender.send(Message::Profile(result));
            });
        }
    }

    pub(crate) fn offer_link(&mut self, clipboard: &str) {
        self.open = true;
        self.focus_link = true;
        crate::paste::prefill_onshape(&mut self.link, clipboard);
    }

    pub(crate) fn keep_link(&mut self, link: String, ctx: &egui::Context) {
        self.link = link;
        self.continue_link = true;
        self.open = true;
        self.ensure_checked(ctx);
    }

    fn spawn(&mut self, ctx: &egui::Context, work: impl FnOnce(&Sender<Message>) + Send + 'static) {
        self.busy = true;
        self.outcome = None;
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            work(&sender);
            ctx.request_repaint();
        });
    }

    fn refresh_auth(&mut self, ctx: &egui::Context) {
        let token_file = self.bearer_token_file.clone();
        self.bearer = false;
        self.user = None;
        self.store_read = true;
        self.explained = true;
        let store = self.store.clone();
        self.spawn(ctx, move |sender| {
            let result = dutchman::onshape::FetchAuth::find(&store(), token_file.as_deref())
                .map(|found| {
                    if let Some(dutchman::onshape::FetchAuth::ApiKeys(keys)) = &found {
                        let _ = sender.send(Message::Host(keys.host().into()));
                    }
                    (found.is_some(), found.is_some_and(|auth| auth.is_bearer()))
                })
                .map_err(|why| why.message.to_owned());
            let _ = sender.send(Message::Stored(result));
        });
    }

    fn keys(&self) -> Result<dutchman::onshape::Credentials, String> {
        dutchman::onshape::Credentials::new(
            self.access.trim().to_owned(),
            self.secret.trim().to_owned(),
        )
        .and_then(|keys| keys.with_host(Some(&self.company_host()?)))
        .map_err(|why| why.message.to_owned())
    }

    fn company_host(&self) -> dutchman::onshape::Result<String> {
        dutchman::onshape::validate_host(if self.company.trim().is_empty() {
            dutchman::onshape::DEFAULT_HOST
        } else {
            &self.company
        })
    }

    fn mismatch(&self) -> Option<String> {
        if self.bearer {
            return None;
        }
        let source = dutchman::onshape::DocumentUrl::parse(self.link.trim(), None).ok()?;
        dutchman::onshape::check_key_host(&self.keys_host, &source.host)
            .err()
            .map(|error| error.message)
    }

    fn test_or_save(&mut self, ctx: &egui::Context, save: bool) {
        let keys = match self.keys() {
            Ok(keys) => keys,
            Err(why) => {
                self.outcome = Some((false, why));
                return;
            }
        };
        let store = self.store.clone();
        self.spawn(ctx, move |sender| {
            let result = dutchman::onshape::session_user(
                &mut dutchman::onshape::NetworkClient::default(),
                &keys,
            )
            .and_then(|user| {
                if save {
                    store().save(&keys)?;
                }
                if save {
                    let _ = sender.send(Message::Host(keys.host().into()));
                }
                Ok(user)
            })
            .map_err(|why| why.message.to_owned());
            let _ = sender.send(if save {
                Message::Saved(result)
            } else {
                Message::Tested(result)
            });
        });
    }

    pub(crate) fn poll(&mut self) -> Option<String> {
        let mut link = None;
        while let Ok(message) = self.receiver.try_recv() {
            self.busy = false;
            match message {
                Message::Host(host) => self.keys_host = host,
                Message::Stored(Ok((connected, bearer))) => {
                    self.connected = connected;
                    self.bearer = bearer;
                    self.user = None;
                    if bearer {
                        self.changing_keys = false;
                        self.access.clear();
                        self.secret.clear();
                    }
                    if connected && self.continue_link && self.mismatch().is_none() {
                        link = Some(std::mem::take(&mut self.link));
                        self.continue_link = false;
                        self.open = false;
                    }
                }
                Message::Profile(Ok(user)) => self.user = Some(user),
                Message::Tested(Ok(user)) => {
                    self.outcome = Some((
                        true,
                        i18n::format(self.locale, Text::OnshapeKeysWork, &[("user", &user)]),
                    ));
                }
                Message::Saved(Ok(user)) => {
                    self.connected = true;
                    self.store_read = true;
                    self.user = Some(user);
                    self.access.clear();
                    self.secret.clear();
                    self.changing_keys = false;
                    self.outcome = None;
                    self.open = false;
                    self.saved = true;
                    if self.continue_link && self.mismatch().is_none() {
                        link = Some(std::mem::take(&mut self.link));
                        self.continue_link = false;
                    }
                }
                Message::Forgotten(Ok(())) => {
                    self.connected = false;
                    self.changing_keys = false;
                    self.user = None;
                    self.access.clear();
                    self.secret.clear();
                    self.outcome = None;
                }
                Message::Stored(Err(why)) => {
                    self.connected = false;
                    self.outcome = Some((false, why));
                }
                Message::Profile(Err(why))
                | Message::Tested(Err(why))
                | Message::Saved(Err(why))
                | Message::Forgotten(Err(why)) => self.outcome = Some((false, why)),
            }
        }
        link
    }

    pub(crate) fn window(
        &mut self,
        ctx: &egui::Context,
        top: f32,
        can_open: bool,
    ) -> Option<String> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut link = None;
        let height = (ctx.content_rect().height() - top - 40.0).max(240.0);
        egui::Window::new(i18n::text(self.locale, Text::OnshapeWindowTitle))
            .id(egui::Id::new("connect_onshape"))
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-24.0, top + 8.0))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .max_height(height)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height((height - 160.0).max(80.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        self.window_body(ui, ctx, can_open);
                    });
                if self.connected && !self.changing_keys {
                    ui.separator();
                    if link_open_ui(
                        ui,
                        &self.link,
                        can_open && !self.busy,
                        &mut self.assembly_step,
                        self.locale,
                        (!self.bearer).then_some(self.keys_host.as_str()),
                    ) {
                        link = Some(std::mem::take(&mut self.link));
                    }
                }
            });
        self.open = open && link.is_none() && self.open;
        link
    }

    fn window_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, can_open: bool) {
        let keyed = self.connected && !self.changing_keys;
        let locale = self.locale;
        if self.explained {
            ui.small(i18n::text(locale, Text::OnshapeKeychainNote));
        }
        // The document link comes first: both routes use it.
        if !self.connected && dutchman::onshape::DocumentUrl::parse(self.link.trim(), None).is_ok()
        {
            ui.label(crate::i18n::text(
                self.locale,
                crate::i18n::Text::OnshapeLinkKeys,
            ));
        }
        let focus = std::mem::take(&mut self.focus_link);
        let field = if keyed {
            link_field_ui(
                ui,
                &mut self.link,
                i18n::text(locale, Text::OnshapeLinkLabelKeyed),
                i18n::text(locale, Text::OnshapeLinkHint),
                focus,
                true,
            )
        } else {
            link_field_ui(
                ui,
                &mut self.link,
                i18n::text(locale, Text::OnshapeLinkLabel),
                i18n::text(locale, Text::OnshapeLinkHint),
                focus,
                true,
            )
        };
        // The route that needs no key comes first, and Enter in the link field takes it.
        ui.separator();
        ui.label(
            RichText::new(crate::i18n::text(
                locale,
                crate::i18n::Text::OnshapeNoKeyHeading,
            ))
            .strong(),
        );
        ui.label(crate::i18n::text(
            locale,
            crate::i18n::Text::OnshapeNoKeyWhy,
        ));
        let ready = can_open && !self.lifeboat.active() && lifeboat::source(&self.link).is_ok();
        let enter = ready && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let p = theme::palette(ui);
        let primary = ui.add_enabled(
            ready,
            egui::Button::new(
                RichText::new(crate::i18n::text(
                    locale,
                    crate::i18n::Text::OnshapeNoKeyButton,
                ))
                .color(p.on_spectre),
            )
            .fill(p.spectre),
        );
        if primary.clicked() || enter {
            // Like an API fetch: save into the output folder when there is one, else ask
            // for a folder.
            let folder = self.output_dir.clone().or_else(|| {
                rfd::FileDialog::new()
                    .set_title(i18n::text(locale, Text::OnshapeBundleFolderTitle))
                    .pick_folder()
            });
            if let Some(folder) = folder {
                if let Err(why) = self.lifeboat.begin(&self.link, &folder) {
                    self.lifeboat.error = Some(why);
                }
            }
        }
        self.lifeboat.poll();
        self.lifeboat.ui(ui);
        // The route with the user's own keys.
        ui.separator();
        ui.label(
            RichText::new(crate::i18n::text(
                locale,
                crate::i18n::Text::OnshapeApiHeading,
            ))
            .strong(),
        );
        if self.bearer {
            ui.label(i18n::text(locale, Text::OnshapeBearerInUse));
        }
        if self.connected && !self.bearer {
            ui.horizontal_wrapped(|ui| {
                ui.label(self.user.as_ref().map_or_else(
                    || i18n::text(locale, Text::OnshapeConnected).to_owned(),
                    |name| i18n::format(locale, Text::OnshapeConnectedAs, &[("name", name)]),
                ));
                ui.label("·");
                if ui
                    .link(i18n::text(locale, Text::OnshapeChangeKeys))
                    .clicked()
                {
                    self.changing_keys = true;
                }
                ui.label("·");
                if ui
                    .add_enabled(
                        !self.busy,
                        egui::Button::new(i18n::text(locale, Text::OnshapeDisconnect)),
                    )
                    .clicked()
                {
                    let store = self.store.clone();
                    self.spawn(ctx, move |sender| {
                        let result = store().forget().map_err(|why| why.message.to_owned());
                        let _ = sender.send(Message::Forgotten(result));
                    });
                }
            });
        }
        if (!self.connected || self.changing_keys) && !self.bearer {
            self.keys_ui(ui, ctx);
        }
        if keyed {
            if !self.bearer {
                ui.label(i18n::text(locale, Text::OnshapeKeysHost));
                ui.add_enabled(false, egui::TextEdit::singleline(&mut self.keys_host));
            }
            ui.label(i18n::text(locale, Text::OnshapeMinInterval));
            ui.add(
                egui::DragValue::new(&mut self.min_interval)
                    .range(0.0..=600.0)
                    .speed(0.1)
                    .custom_formatter(move |value, decimals| i18n::decimal(locale, value, decimals))
                    .custom_parser(move |text| i18n::parse_decimal(locale, text)),
            );
        }
        if ui
            .add_enabled(
                !self.busy,
                egui::Button::new(i18n::text(locale, Text::OnshapeBearerFile)),
            )
            .clicked()
        {
            if let Some(path) = rfd::FileDialog::new()
                .set_title(i18n::text(locale, Text::OnshapeBearerFileTitle))
                .pick_file()
            {
                self.bearer_token_file = Some(path);
                self.refresh_auth(ctx);
            }
        }
        if self.bearer_token_file.is_some()
            && ui
                .add_enabled(
                    !self.busy,
                    egui::Link::new(i18n::text(locale, Text::OnshapeClearBearerFile)),
                )
                .clicked()
        {
            self.bearer_token_file = None;
            self.refresh_auth(ctx);
        }
        if self.busy {
            ui.spinner();
        }
        if let Some((good, text)) = &self.outcome {
            let p = theme::palette(ui);
            ui.label(RichText::new(text).color(if *good { p.tide } else { p.danger }));
        }
    }

    fn keys_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let locale = self.locale;
        ui.horizontal_wrapped(|ui| {
            ui.label(i18n::text(locale, Text::OnshapeKeysWhere));
            ui.hyperlink_to(i18n::text(locale, Text::OnshapeKeysPage), KEYS_URL);
        });
        ui.label(i18n::text(locale, Text::OnshapeCompany));
        ui.add(egui::TextEdit::singleline(&mut self.company).hint_text("<company>.onshape.com"));
        if let Err(error) = self.company_host() {
            ui.label(error.message);
        }
        egui::Grid::new("onshape_keys")
            .num_columns(2)
            .show(ui, |ui| {
                let access = ui.label(i18n::text(locale, Text::OnshapeAccessKey));
                ui.add(
                    egui::TextEdit::singleline(&mut self.access)
                        .password(true)
                        .desired_width(300.0),
                )
                .labelled_by(access.id);
                ui.end_row();
                let secret = ui.label(i18n::text(locale, Text::OnshapeSecretKey));
                ui.add(
                    egui::TextEdit::singleline(&mut self.secret)
                        .password(true)
                        .desired_width(300.0),
                )
                .labelled_by(secret.id);
                ui.end_row();
            });
        ui.small(i18n::text(locale, Text::OnshapeKeysStay));
        let ready = self.company_host().is_ok()
            && !self.busy
            && !self.access.trim().is_empty()
            && !self.secret.trim().is_empty();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new(i18n::text(locale, Text::OnshapeTestConnection)),
                )
                .clicked()
            {
                self.test_or_save(ctx, false);
            }
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new(i18n::text(locale, Text::OnshapeSave)),
                )
                .clicked()
            {
                self.test_or_save(ctx, true);
            }
        });
    }

    /// Presets the Enterprise form without reading or writing credentials.
    #[cfg(feature = "test-support")]
    pub(crate) fn preview_enterprise(&mut self, link: Option<&str>, company: &str) {
        self.preview(link.map(|_| "Test designer"));
        self.open = true;
        self.keys_host = "acme.onshape.com".into();
        self.link = link.unwrap_or_default().into();
        self.company = company.into();
        self.access = "x".repeat(24);
        self.secret = "x".repeat(48);
    }

    /// Opens the panel without keys on `link`, with CAD Lifeboat's files under `cad`.
    #[cfg(feature = "test-support")]
    pub(crate) fn preview_lifeboat(&mut self, link: &str, cad: std::path::PathBuf) {
        self.preview(None);
        self.open = true;
        self.link = link.into();
        self.lifeboat = lifeboat::Request::in_folder(cad);
        // Tests never start a program.
        self.lifeboat.starter = Some(|| Err(std::io::Error::other("not started in tests")));
    }

    /// Replaces the function that starts CAD Lifeboat (UI tests only).
    #[cfg(feature = "test-support")]
    pub(crate) fn set_lifeboat_starter(&mut self, starter: fn() -> std::io::Result<()>) {
        self.lifeboat.starter = Some(starter);
    }

    pub(crate) fn preview_saved(&self, user: &str) {
        let _ = self.sender.send(Message::Saved(Ok(user.to_owned())));
    }

    pub(crate) fn preview(&mut self, user: Option<&str>) {
        let (sender, receiver) = channel();
        self.sender = sender;
        self.receiver = receiver;
        self.busy = false;
        // A preview stands in for a read that already happened.
        self.store_read = true;
        self.connected = user.is_some();
        self.user = user.map(str::to_owned);
    }
}

pub(crate) fn looks_like_link(text: &str) -> bool {
    url::Url::parse(text.trim()).ok().is_some_and(|url| {
        url.host_str()
            .is_some_and(|host| host == "onshape.com" || host.ends_with(".onshape.com"))
    })
}

#[allow(clippy::too_many_arguments)]
/// The document link field, with the parse error under it when `check` is set.
fn link_field_ui(
    ui: &mut egui::Ui,
    link: &mut String,
    label: &str,
    hint: &str,
    focus: bool,
    check: bool,
) -> egui::Response {
    let label = ui.label(label);
    let field = ui
        .add(
            egui::TextEdit::singleline(link)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(label.id);
    if focus {
        field.request_focus();
    }
    if check && !link.trim().is_empty() {
        if let Err(error) = dutchman::onshape::DocumentUrl::parse(link.trim(), None) {
            ui.label(error.message);
        }
    }
    field
}

/// The API route's own controls under the link field: key host check, the assembly choice
/// and the Open button. Enter in the link field opens with CAD Lifeboat instead.
fn link_open_ui(
    ui: &mut egui::Ui,
    link: &str,
    enabled: bool,
    assembly_step: &mut bool,
    locale: crate::i18n::Locale,
    host: Option<&str>,
) -> bool {
    let mismatch = host.and_then(|host| {
        let source = dutchman::onshape::DocumentUrl::parse(link.trim(), None).ok()?;
        dutchman::onshape::check_key_host(host, &source.host).err()
    });
    if let Some(error) = &mismatch {
        ui.label(&error.message);
    }
    ui.checkbox(
        assembly_step,
        crate::i18n::text(locale, crate::i18n::Text::OnshapeAssemblyStep),
    )
    .on_hover_text(crate::i18n::text(
        locale,
        crate::i18n::Text::OnshapeAssemblyStepHelp,
    ));
    let enabled = enabled && mismatch.is_none();
    ui.add_enabled(
        enabled && looks_like_link(link),
        egui::Button::new(i18n::text(locale, Text::OnshapeOpenLink)),
    )
    .clicked()
}

/// Calls a continued fetch may use, at most. The replies already fetched are reused and
/// cost none, so this only covers what is left.
pub(crate) const CONTINUE_CALLS: u32 = 2000;

/// What the confirmation asks, in three parts so the call count can be drawn bold: the text
/// before it, the number, and the text after it. `estimate` is the calls needed. `resume`
/// is a continued fetch; with no estimate it says how many more calls it may use at most.
pub(crate) fn approval_parts(estimate: Option<u32>, resume: bool) -> (String, String, String) {
    use dutchman::onshape::{calls_text, FREE_PLAN_YEARLY_CALLS};
    let yearly = calls_text(FREE_PLAN_YEARLY_CALLS);
    match (estimate, resume) {
        (Some(calls), false) => (
            "This document needs about ".to_owned(),
            calls_text(calls),
            format!(" of your yearly Onshape API calls ({yearly} on Free plans). Continue?"),
        ),
        (Some(calls), true) => (
            "Fetching the rest needs about ".to_owned(),
            calls_text(calls),
            format!(" more of your yearly Onshape API calls ({yearly} on Free plans); replies already fetched cost none. Continue?"),
        ),
        (None, _) => (
            "Fetching the rest may use up to ".to_owned(),
            calls_text(CONTINUE_CALLS),
            format!(" more of your yearly Onshape API calls ({yearly} on Free plans); replies already fetched cost none. Continue?"),
        ),
    }
}

/// The whole confirmation as one string.
#[cfg(test)]
pub(crate) fn approval_question(estimate: Option<u32>, resume: bool) -> String {
    let (before, number, after) = approval_parts(estimate, resume);
    format!("{before}{number}{after}")
}

/// The calls a fetch is estimated to need, worked out from the document listing, which costs
/// at most three calls. Nothing else is spent.
pub(crate) fn estimate_calls_paced(
    link: String,
    bearer_token_file: Option<std::path::PathBuf>,
    min_interval: f64,
) -> Result<u32, String> {
    dutchman::onshape::estimate(&dutchman::onshape::FetchOptions {
        assembly_step: false,
        document_url: link,
        out: None,
        version: None,
        bearer_token_file,
        max_calls: None,
        yes: false,
        json: false,
        min_interval,
    })
    .map(|estimate| estimate.calls)
    .map_err(|why| why.message.to_owned())
}

const STOP_START: &str = "Stopped after ";
const STOP_CALLS: &str = " Onshape API calls.";
const STOP_MORE: &str = " About ";
const STOP_MORE_MID: &str = " more needed, ";
const STOP_MORE_END: &str =
    " in all; choose Continue fetching to confirm them against your yearly allowance.";
const STOP_UNKNOWN: &str =
    " Choose Continue fetching to use more of your yearly allowance, after the app shows how many.";
const STOP_KEPT: &str = " What's fetched so far is kept.";

/// Shown when the fetch stops at Dutchman's limit on Onshape requests: the calls made and,
/// when known, about how many more the rest needs and how many the document needs in all.
/// The Results card offers "Continue fetching" under it, which asks before spending, so the
/// text names no command-line option.
pub(crate) fn budget_stop_text(calls: u32, remaining: Option<u32>) -> String {
    use dutchman::onshape::calls_text;
    let mut text = format!("{STOP_START}{}{STOP_CALLS}", calls_text(calls));
    match remaining {
        Some(more) => text.push_str(&format!(
            "{STOP_MORE}{}{STOP_MORE_MID}{}{STOP_MORE_END}",
            calls_text(more),
            calls_text(calls.saturating_add(more))
        )),
        None => text.push_str(STOP_UNKNOWN),
    }
    text.push_str(STOP_KEPT);
    text
}

/// The calls made and the remaining estimate in a text from [`budget_stop_text`]; `None`
/// when the text is not one.
pub(crate) fn parse_budget_stop(text: &str) -> Option<(u32, Option<u32>)> {
    let number = |digits: &str| digits.replace(',', "").parse::<u32>().ok();
    let rest = text.strip_prefix(STOP_START)?;
    let (made, rest) = rest.split_once(STOP_CALLS)?;
    let made = number(made)?;
    let remaining = rest
        .strip_prefix(STOP_MORE)
        .and_then(|rest| rest.split_once(STOP_MORE_MID))
        .and_then(|(more, _)| number(more));
    Some((made, remaining))
}

pub(crate) fn fetch(
    link: String,
    folder: &std::path::Path,
    progress: &mut dyn dutchman::onshape::FetchProgress,
) -> Result<std::path::PathBuf, String> {
    fetch_with_token_file(link, folder, None, progress)
}

/// Carries on after a stop at the request limit, with a larger limit and the cached replies.
pub(crate) fn fetch_continuing(
    link: String,
    folder: &std::path::Path,
    progress: &mut dyn dutchman::onshape::FetchProgress,
) -> Result<std::path::PathBuf, String> {
    fetch_with_budget(link, folder, None, Some(CONTINUE_CALLS), progress)
}

pub(crate) fn fetch_with_token_file(
    link: String,
    folder: &std::path::Path,
    bearer_token_file: Option<std::path::PathBuf>,
    progress: &mut dyn dutchman::onshape::FetchProgress,
) -> Result<std::path::PathBuf, String> {
    fetch_with_budget(link, folder, bearer_token_file, None, progress)
}

pub(crate) fn fetch_with_budget(
    link: String,
    folder: &std::path::Path,
    bearer_token_file: Option<std::path::PathBuf>,
    max_calls: Option<u32>,
    progress: &mut dyn dutchman::onshape::FetchProgress,
) -> Result<std::path::PathBuf, String> {
    fetch_with_step(link, folder, bearer_token_file, max_calls, progress, false)
}

pub(crate) fn step_fetch_options(
    link: String,
    folder: &std::path::Path,
    bearer_token_file: Option<std::path::PathBuf>,
    max_calls: Option<u32>,
    assembly_step: bool,
) -> Result<dutchman::onshape::FetchOptions, String> {
    let element = dutchman::onshape::DocumentUrl::parse(&link, None)
        .map_err(|why| why.message.to_owned())?
        .element;
    Ok(dutchman::onshape::FetchOptions {
        assembly_step,
        document_url: link,
        out: Some(folder.join(format!("{element}.onshape-bundle"))),
        version: None,
        bearer_token_file,
        max_calls,
        yes: true,
        json: false,
        min_interval: 0.0,
    })
}

pub(crate) fn fetch_with_step(
    link: String,
    folder: &std::path::Path,
    bearer_token_file: Option<std::path::PathBuf>,
    max_calls: Option<u32>,
    progress: &mut dyn dutchman::onshape::FetchProgress,
    assembly_step: bool,
) -> Result<std::path::PathBuf, String> {
    fetch_paced(
        link,
        folder,
        bearer_token_file,
        max_calls,
        progress,
        assembly_step,
        0.0,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn fetch_paced(
    link: String,
    folder: &std::path::Path,
    bearer_token_file: Option<std::path::PathBuf>,
    max_calls: Option<u32>,
    progress: &mut dyn dutchman::onshape::FetchProgress,
    assembly_step: bool,
    min_interval: f64,
) -> Result<std::path::PathBuf, String> {
    let mut options =
        step_fetch_options(link, folder, bearer_token_file, max_calls, assembly_step)?;
    apply_pace(&mut options, min_interval)?;
    let element = dutchman::onshape::DocumentUrl::parse(&options.document_url, None)
        .map_err(|why| why.message.to_owned())?
        .element;
    let out = folder.join(format!("{element}.onshape-bundle"));
    let report = dutchman::onshape::run_with_progress(&options, Some(progress));
    if report.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
        if let Some(note) = report
            .get("assembly_step_note")
            .and_then(serde_json::Value::as_str)
        {
            progress.note(note);
        }
        if let Some(notes) = report.get("notes").and_then(serde_json::Value::as_array) {
            for note in notes.iter().filter_map(serde_json::Value::as_str) {
                progress.note(note);
            }
        }
        // The bundle was written under the link's id; it goes by the design's name once
        // it is whole. The cache of fetched replies is elsewhere, so a resumed fetch
        // does not depend on this name. A failed rename keeps the complete id-named file.
        let titled = report
            .get("title")
            .and_then(serde_json::Value::as_str)
            .and_then(|title| dutchman::onshape::retitle(&out, title).ok());
        let final_path = titled.unwrap_or_else(|| out.clone());
        let written_step = report
            .get("assembly_step")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|written| std::path::Path::new(written) == out.with_extension("step"));
        if written_step
            && out != final_path
            && std::fs::hard_link(
                out.with_extension("step"),
                final_path.with_extension("step"),
            )
            .is_ok()
        {
            let _ = std::fs::remove_file(out.with_extension("step"));
        }
        // This GUI keeps fetched bundles beside output. Keep their matching STEP too.
        if let Err(note) = keep_step(&final_path) {
            progress.note(&note);
        }
        // Sync reads the link back to refresh the bundle; the file goes by the final name.
        dutchman_core::safe_output::write_own(
            &final_path.with_extension("onshape-source-url"),
            options.document_url.as_bytes(),
        )
        .map_err(|e| {
            format!("Could not save the source link: {e}. Fetch the link again to retry.")
        })?;
        Ok(final_path)
    } else {
        Err(failure_message(&report))
    }
}

/// A failed fetch's text, naming the connected account when Onshape answered that it could
/// not find the document or that the account has no access, so a wrong account is plain.
pub(crate) fn name_account(why: String, user: Option<&str>, locale: i18n::Locale) -> String {
    match user {
        Some(user)
            if why.contains(dutchman::onshape::NOT_FOUND)
                || why.contains(dutchman::onshape::NO_ACCESS) =>
        {
            format!(
                "{why} {}",
                i18n::format(locale, Text::OnshapeSignedInAs, &[("user", user)])
            )
        }
        _ => why,
    }
}

/// The text the Results card shows for a failed fetch.
fn failure_message(report: &serde_json::Value) -> String {
    // A fetch the user stopped is shown like a stop at the request limit: resumable.
    if matches!(
        report
            .pointer("/error/code")
            .and_then(serde_json::Value::as_str),
        Some("onshape/budget" | "onshape/stopped")
    ) {
        let calls = report
            .get("calls")
            .and_then(serde_json::Value::as_u64)
            .map_or(0, |calls| u32::try_from(calls).unwrap_or(u32::MAX));
        // The fetch's own estimate of the whole document, when it had one: what is left is
        // that less what was spent.
        let remaining = report
            .get("estimated_calls")
            .and_then(serde_json::Value::as_u64)
            .and_then(|total| u32::try_from(total).ok())
            .map(|total| total.saturating_sub(calls).max(1));
        return budget_stop_text(calls, remaining);
    }
    report
        .pointer("/error/message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("Onshape could not be fetched; check the link and retry.")
        .to_owned()
}

/// The source archive stays intact; report transport wraps it in its existing gzip envelope.
pub(crate) struct ReportBundle(pub(crate) Vec<u8>);

pub(crate) fn is_bundle(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("onshape-bundle"))
}

impl ReportBundle {
    pub(crate) fn read(path: &std::path::Path) -> Result<Option<Self>, String> {
        use std::io::Read;
        // Match the report transport's maximum uncompressed attachment size.
        const CAP: u64 = 128 * 1024 * 1024;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(CAP + 1).read_to_end(&mut bytes))
            .map_err(|_| "Could not read the Onshape bundle; check that it is still in the output folder and retry.".to_owned())?;
        // The review still offers the original file through the private-send card.
        Ok((bytes.len() as u64 <= CAP).then_some(Self(bytes)))
    }
}

impl dutchman::report_send::BundleSource for ReportBundle {
    fn parts(&self) -> Result<Vec<dutchman::report_send::BundlePart>, String> {
        Ok(vec![dutchman::report_send::BundlePart {
            role: "Onshape bundle".into(),
            bytes: self.0.clone(),
        }])
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn company_address_validation_and_saved_host_mismatch() {
        let mut panel = Panel::new(&egui::Context::default());
        panel.preview(Some("Synthetic user"));
        panel.company = "evil.example".into();
        panel.access = "synthetic-access".into();
        panel.secret = "synthetic-secret".into();
        assert_eq!(
            panel.company_host().unwrap_err().message,
            dutchman::onshape::HOST_HELP
        );
        assert!(panel.keys().is_err());
        panel.keys_host = "acme.onshape.com".into();
        panel.link = "https://cad.onshape.com/documents/111111111111111111111111/w/222222222222222222222222/e/333333333333333333333333".into();
        assert_eq!(panel.mismatch().unwrap(), "These API keys are for acme.onshape.com; this link is on cad.onshape.com. Create API keys on cad.onshape.com (My account > Developer) and connect with them.");
    }

    #[test]
    fn bearer_setup_continues_the_link_and_keeps_only_the_file_selection() {
        let mut panel = Panel::new(&egui::Context::default());
        panel.preview(None);
        panel.bearer_token_file = Some(std::path::PathBuf::from("private-token-file"));
        panel.keep_link("kept-link".into(), &egui::Context::default());
        panel
            .sender
            .send(Message::Stored(Ok((true, true))))
            .unwrap();
        assert_eq!(panel.poll().as_deref(), Some("kept-link"));
        assert!(panel.connected());
        assert!(panel.bearer);
        assert!(panel.user.is_none());
        assert!(panel.access.is_empty());
        assert!(panel.secret.is_empty());
        assert!(!panel.open);
        assert_eq!(
            panel.bearer_token_file.as_deref(),
            Some(std::path::Path::new("private-token-file"))
        );
    }

    #[test]
    fn bearer_lookup_restores_link_controls_after_abandoned_key_editing() {
        let mut panel = Panel::new(&egui::Context::default());
        panel.preview(Some("Synthetic designer"));
        panel.open = true;
        panel.changing_keys = true;
        panel.access = "synthetic-abandoned-access".into();
        panel.secret = "synthetic-abandoned-secret".into();
        panel
            .sender
            .send(Message::Stored(Ok((true, true))))
            .unwrap();
        assert!(panel.poll().is_none());
        assert!(panel.open);
        assert!(panel.connected());
        assert!(panel.bearer);
        assert!(!panel.changing_keys);
        assert!(panel.access.is_empty());
        assert!(panel.secret.is_empty());
        assert!(panel.user.is_none());
    }

    #[test]
    fn disconnect_abandons_key_editing_before_selecting_a_bearer_file() {
        let mut panel = Panel::new(&egui::Context::default());
        panel.preview(Some("Synthetic designer"));
        panel.changing_keys = true;
        panel.access = "synthetic-abandoned-access".into();
        panel.secret = "synthetic-abandoned-secret".into();
        panel.sender.send(Message::Forgotten(Ok(()))).unwrap();
        panel.poll();
        assert!(!panel.changing_keys);
        assert!(panel.access.is_empty());
        assert!(panel.secret.is_empty());
        panel.bearer_token_file = Some(std::path::PathBuf::from("synthetic-token-file"));
        panel
            .sender
            .send(Message::Stored(Ok((true, true))))
            .unwrap();
        panel.poll();
        assert!(panel.connected());
        assert!(panel.bearer);
        assert!(!panel.changing_keys);
    }

    #[test]
    fn the_approval_text_groups_thousands_and_keeps_the_number_apart() {
        let (before, number, after) = approval_parts(Some(1234), false);
        assert_eq!(number, "1,234");
        assert_eq!(
            format!("{before}{number}{after}"),
            "This document needs about 1,234 of your yearly Onshape API calls (2,500 on Free plans). Continue?"
        );
        assert_eq!(approval_parts(Some(120), false).1, "120");
        assert_eq!(approval_parts(None, true).1, "2,000");
        assert!(approval_question(Some(900), true).contains("needs about 900 more"));
    }

    #[test]
    fn a_missing_or_refused_document_names_the_connected_account() {
        let gone = "Onshape couldn't find this document (document call, HTTP 404). The link may be wrong, the document or this tab may have been deleted, or it isn't shared with the Onshape account you're signed in as. Open the link in a browser to check.";
        let refused = "HTTP 403: The Onshape account you're signed in as has no access to this document; ask its owner to share it with that account, or connect an account that can open it.";
        for message in [gone, refused] {
            assert_eq!(
                name_account(message.into(), Some("Synthetic user"), i18n::Locale::En),
                format!("{message} Signed in to Onshape as Synthetic user.")
            );
            assert_eq!(
                name_account(message.into(), None, i18n::Locale::En),
                message
            );
        }
        let other = "Onshape server error, retry later.";
        assert_eq!(
            name_account(other.into(), Some("Synthetic user"), i18n::Locale::En),
            other
        );
    }

    #[test]
    fn a_call_limit_stop_names_no_command_line_option() {
        let report = serde_json::json!({"ok": false, "calls": 50,
            "error": {"code": "onshape/budget", "message": "Onshape call budget reached; raise it with --max-calls"}});
        let text = failure_message(&report);
        assert_eq!(
            text,
            "Stopped after 50 Onshape API calls. Choose Continue fetching to use more of your yearly allowance, after the app shows how many. What's fetched so far is kept."
        );
        assert!(!text.contains("--"));
        assert_eq!(parse_budget_stop(&text), Some((50, None)));
        let known = budget_stop_text(50, Some(2500));
        assert_eq!(
            known,
            "Stopped after 50 Onshape API calls. About 2,500 more needed, 2,550 in all; choose Continue fetching to confirm them against your yearly allowance. What's fetched so far is kept."
        );
        assert_eq!(parse_budget_stop(&known), Some((50, Some(2500))));
        assert_eq!(parse_budget_stop("Keys refused"), None);
        let other = serde_json::json!({"ok": false, "error": {"code": "onshape/auth", "message": "Keys refused"}});
        assert_eq!(failure_message(&other), "Keys refused");
    }

    #[test]
    fn a_stop_one_call_short_says_what_was_spent_and_what_the_document_needs() {
        // The document needed 51 calls; the stop came at 50.
        let report = serde_json::json!({"ok": false, "calls": 50, "estimated_calls": 51,
            "error": {"code": "onshape/budget", "message": "Onshape call budget reached; raise it with --max-calls"}});
        let text = failure_message(&report);
        assert_eq!(
            text,
            "Stopped after 50 Onshape API calls. About 1 more needed, 51 in all; choose Continue fetching to confirm them against your yearly allowance. What's fetched so far is kept."
        );
        assert!(!text.contains("--max-calls"));
        assert_eq!(parse_budget_stop(&text), Some((50, Some(1))));
    }

    #[test]
    fn desktop_fetch_uses_the_selected_token_file() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("missing-token");
        let link = "https://cad.onshape.com/documents/111111111111111111111111/v/222222222222222222222222/e/333333333333333333333333";
        struct Silent;
        impl dutchman::onshape::FetchProgress for Silent {
            fn calls(&mut self, _sent: u32, _needed: Option<u32>) {}
        }
        let error = fetch_with_token_file(link.into(), folder.path(), Some(missing), &mut Silent)
            .unwrap_err();
        assert!(error.contains("bearer token file"));
        assert!(!error.contains("missing-token"));
    }

    #[test]
    fn saving_uses_the_profile_name_erases_keys_closes_setup_and_continues_the_link() {
        let mut panel = Panel::new(&egui::Context::default());
        panel.preview(None);
        panel.access = "synthetic-access".into();
        panel.secret = "synthetic-secret".into();
        panel.keep_link("kept-link".into(), &egui::Context::default());
        panel.preview_saved("Test designer");
        assert_eq!(panel.poll().as_deref(), Some("kept-link"));
        assert!(panel.connected());
        assert_eq!(panel.user.as_deref(), Some("Test designer"));
        assert!(panel.access.is_empty());
        assert!(panel.secret.is_empty());
        assert!(!panel.open);
        assert!(panel.saved);
        panel.sender.send(Message::Forgotten(Ok(()))).unwrap();
        panel.poll();
        assert!(!panel.connected());
        assert!(panel.user.is_none());
    }

    /// A credential store that only counts how often it is built and read.
    pub(crate) fn counting_store() -> (StoreFactory, std::sync::Arc<std::sync::atomic::AtomicUsize>)
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        struct Counting(Arc<AtomicUsize>);
        impl dutchman::onshape::Backend for Counting {
            fn load(&self) -> dutchman::onshape::Result<Option<dutchman::onshape::Credentials>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }
            fn save(&self, _: &dutchman::onshape::Credentials) -> dutchman::onshape::Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            fn forget(&self) -> dutchman::onshape::Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        }
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let factory: StoreFactory = Arc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
            dutchman::onshape::Store::new(|_| None, Some(Box::new(Counting(seen.clone()))), None)
        });
        (factory, count)
    }

    pub(crate) fn wait_idle(panel: &mut Panel) {
        for _ in 0..200 {
            panel.poll();
            if !panel.busy {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the panel never finished its lookup");
    }

    #[test]
    fn starting_and_painting_never_touch_the_credential_store() {
        use std::sync::atomic::Ordering;
        let ctx = egui::Context::default();
        let (factory, count) = counting_store();
        let mut panel = Panel::new(&ctx).restore_settings(Some(&serde_json::json!({
            KEYS_SAVED_KEY: true
        })));
        panel.set_store(factory);
        // The marker alone says "connected".
        assert!(panel.connected());
        for _ in 0..3 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                panel.window(ctx, 0.0, true);
            });
            panel.poll();
        }
        assert_eq!(count.load(Ordering::SeqCst), 0);
        assert!(panel.keys_marker());
    }

    #[test]
    fn the_first_action_reads_the_store_once_and_says_why() {
        use std::sync::atomic::Ordering;
        let ctx = egui::Context::default();
        let (factory, count) = counting_store();
        let mut panel = Panel::new(&ctx).restore_settings(Some(&serde_json::json!({
            KEYS_SAVED_KEY: true
        })));
        panel.set_store(factory);
        assert!(!panel.explained);
        panel.toggle(&ctx, "");
        wait_idle(&mut panel);
        assert!(count.load(Ordering::SeqCst) >= 1);
        let reads = count.load(Ordering::SeqCst);
        assert!(panel.explained);
        // Nothing was saved there, so the marker is gone.
        assert!(!panel.connected());
        assert!(!panel.keys_marker());
        // Closing and reopening does not read again.
        panel.toggle(&ctx, "");
        panel.toggle(&ctx, "");
        wait_idle(&mut panel);
        assert_eq!(count.load(Ordering::SeqCst), reads);
    }

    #[test]
    fn a_fetch_with_saved_keys_explains_the_keychain_read_once() {
        let mut panel = Panel::new(&egui::Context::default());
        assert_eq!(
            panel.keychain_note(),
            Some("Dutchman reads your Onshape keys from the Keychain to fetch from Onshape.")
        );
        assert_eq!(panel.keychain_note(), None);
    }

    #[test]
    fn no_marker_means_not_connected_and_nothing_read() {
        use std::sync::atomic::Ordering;
        let (factory, count) = counting_store();
        let mut panel = Panel::new(&egui::Context::default()).restore_settings(None);
        panel.set_store(factory);
        assert!(!panel.connected());
        assert!(!panel.keys_marker());
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    /// A line, the values it is filled in with, and the English it reads as.
    type Line = (Text, &'static [(&'static str, &'static str)], &'static str);

    /// The Connect Onshape window's own text, with the English it read before it moved into
    /// the catalogs.
    const LINES: &[Line] = &[
        (Text::OnshapeWindowTitle, &[], "Connect Onshape"),
        (
            Text::OnshapeKeychainNote,
            &[],
            "Dutchman reads your Onshape keys from the Keychain to fetch from Onshape.",
        ),
        (
            Text::OnshapeLinkLabelKeyed,
            &[],
            "Paste your Onshape document link (Part Studio or assembly)",
        ),
        (
            Text::OnshapeLinkLabel,
            &[],
            "Paste your Onshape document link",
        ),
        (
            Text::OnshapeLinkHint,
            &[],
            "cad.onshape.com/documents/… or <company>.onshape.com/documents/…",
        ),
        (
            Text::OnshapeBundleFolderTitle,
            &[],
            "Choose where to save Onshape bundles",
        ),
        (
            Text::OnshapeBearerInUse,
            &[],
            "Using an OAuth bearer token for fetching.",
        ),
        (Text::OnshapeConnected, &[], "Connected to Onshape"),
        (
            Text::OnshapeConnectedAs,
            &[("name", "Test designer")],
            "Connected to Onshape as Test designer",
        ),
        (Text::OnshapeChangeKeys, &[], "Change keys"),
        (Text::OnshapeDisconnect, &[], "Disconnect"),
        (
            Text::OnshapeKeysHost,
            &[],
            "Onshape host for saved API keys",
        ),
        (Text::OnshapeOpenLink, &[], "Open"),
        (Text::OnshapeBearerFile, &[], "Use bearer token file"),
        (
            Text::OnshapeBearerFileTitle,
            &[],
            "Choose private Onshape bearer token file",
        ),
        (Text::OnshapeClearBearerFile, &[], "Clear token file"),
        (
            Text::OnshapeKeysWhere,
            &[],
            "Create them in Onshape under My account > Developer > API keys, with two permissions: read your profile information, and read your documents.",
        ),
        (Text::OnshapeKeysPage, &[], "Open the API keys page"),
        (
            Text::OnshapeCompany,
            &[],
            "Company Onshape address (Enterprise only)",
        ),
        (Text::OnshapeAccessKey, &[], "Access key"),
        (Text::OnshapeSecretKey, &[], "Secret key"),
        (
            Text::OnshapeKeysStay,
            &[],
            "Keys stay on this computer, in its credential store. They are never sent to Dutchman.",
        ),
        (Text::OnshapeTestConnection, &[], "Test connection"),
        (Text::OnshapeSave, &[], "Save"),
        (
            Text::OnshapeKeysWork,
            &[("user", "Test designer")],
            "The keys work. Connected as Test designer.",
        ),
    ];

    #[test]
    fn the_window_text_reads_as_before_in_a_language_with_every_string_pending() {
        for locale in [i18n::Locale::En, i18n::Locale::Pending] {
            for (text, values, english) in LINES {
                assert_eq!(i18n::format(locale, *text, values), *english, "{text:?}");
            }
        }
    }

    #[test]
    fn the_window_draws_its_text_from_the_catalog() {
        use egui_kittest::kittest::Queryable;
        let mut panel = Panel::new(&egui::Context::default());
        panel.preview(Some("Test designer"));
        panel.open = true;
        panel.explained = true;
        panel.locale = i18n::Locale::De;
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1000.0, 1000.0))
            .build_state(
                |ctx, panel: &mut Panel| {
                    panel.window(ctx, 0.0, true);
                },
                panel,
            );
        h.run_steps(3);
        for english in [
            "Onshape verbinden",
            "Dutchman liest deine Onshape-Schlüssel aus dem Schlüsselbund zum Abrufen aus Onshape.",
            "Onshape-Dokumentlink einfügen (Part Studio oder Baugruppe)",
            "Mit Onshape als Test designer verbunden",
            "Onshape-Host der gespeicherten API-Schlüssel",
            "Öffnen",
            "Bearer-Token-Datei verwenden",
        ] {
            h.get_by_label(english);
        }
        assert!(h.query_by_label("Zugriffsschlüssel").is_none());
        h.get_by_label("Schlüssel ändern").click_accesskit();
        h.run_steps(3);
        for english in [
            "In Onshape unter My account > Developer > API keys erstellen. Erlaube das Lesen deines Profils und deiner Dokumente.",
            "API-Schlüsselseite öffnen",
            "Onshape-Firmenadresse (nur Enterprise)",
            "Zugriffsschlüssel",
            "Geheimer Schlüssel",
            "Schlüssel bleiben im Anmeldespeicher dieses Computers. Sie werden nie an Dutchman gesendet.",
            "Verbindung testen",
            "Speichern",
        ] {
            h.get_by_label(english);
        }
        h.state()
            .sender
            .send(Message::Tested(Ok("Test designer".into())))
            .unwrap();
        h.state_mut().poll();
        h.run_steps(3);
        h.get_by_label("Schlüssel funktionieren. Verbunden als Test designer.");
        h.state_mut().preview(None);
        h.run_steps(3);
        h.get_by_label("Onshape-Dokumentlink einfügen");
    }
}

// Copy only the selected Part Studio's opaque STEP attachment; never decode CAD data.
pub(crate) fn step_bytes(path: &std::path::Path) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    const CAP: u64 = 256 << 20;
    let read = || -> Result<Option<Vec<u8>>, Box<dyn std::error::Error>> {
        let mut zip = dutchman::choices::bounded_archive(std::fs::File::open(path)?)
            .ok_or("the ZIP directory exceeds the bundle limits or cannot be read")?;
        if zip.len() > 4096 {
            return Err("too many bundle members".into());
        }
        let manifest = {
            let entry = zip.by_name("manifest.json")?;
            let mut bytes = Vec::new();
            entry.take((32 << 20) + 1).read_to_end(&mut bytes)?;
            if bytes.len() > 32 << 20 {
                return Err("manifest exceeds the size limit".into());
            }
            serde_json::from_slice::<serde_json::Value>(&bytes)?
        };
        let id = manifest
            .get("root_element")
            .and_then(serde_json::Value::as_str)
            .ok_or("the bundle does not name its Part Studio")?;
        if id.is_empty()
            || id.len() > 256
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("the bundle's Part Studio name is not supported yet".into());
        }
        let member = if zip
            .file_names()
            .any(|name| name.is_ok_and(|name| name == "assembly.step"))
        {
            "assembly.step".to_owned()
        } else {
            format!("partstudios/{id}/export.step")
        };
        let entry = match zip.by_name(&member) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if entry.size() > CAP {
            return Err("STEP exceeds the size limit".into());
        }
        let mut bytes = Vec::new();
        entry.take(CAP + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > CAP {
            return Err("STEP exceeds the size limit".into());
        }
        Ok(Some(bytes))
    };
    read().map_err(|_| "Could not read the STEP attachment within the bundle limits. Fetch a new bundle and retry.".to_owned())
}

/// Keep an opaque captured reference alive for a local matching-STEP check.
pub(crate) fn matching_step(path: &std::path::Path) -> Option<tempfile::TempPath> {
    if !is_bundle(path) {
        return None;
    }
    let bytes = step_bytes(path).ok()??;
    let file = tempfile::Builder::new().suffix(".step").tempfile().ok()?;
    std::fs::write(file.path(), bytes).ok()?;
    Some(file.into_temp_path())
}

/// The caller must obtain overwrite confirmation before calling this for an existing path.
pub(crate) fn write_step(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    write_step_mode(path, bytes, true)
}

/// Keep a matching attachment beside a kept bundle, without replacing another file.
pub(crate) fn keep_step(bundle: &std::path::Path) -> Result<(), String> {
    let target = bundle.with_extension("step");
    if target.exists() {
        return Ok(());
    }
    if let Some(bytes) = step_bytes(bundle)? {
        write_step_mode(&target, &bytes, false)?;
    }
    Ok(())
}

fn write_step_mode(path: &std::path::Path, bytes: &[u8], replace: bool) -> Result<(), String> {
    use std::io::Write;
    let write = || -> std::io::Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(
            path.parent().unwrap_or_else(|| std::path::Path::new(".")),
        )?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        if replace {
            temp.persist(path).map_err(|e| e.error)?;
        } else {
            temp.persist_noclobber(path).map_err(|e| e.error)?;
        }
        Ok(())
    };
    write().map_err(|e| {
        format!("Could not save the STEP file: {e}. Choose a writable folder and retry.")
    })
}

#[cfg(test)]
mod step_tests {
    #[test]
    fn selected_step_is_copied_exactly_and_missing_is_optional() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        for present in [true, false] {
            let path = dir.path().join("synthetic.onshape-bundle");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(br#"{"root_element":"studio"}"#).unwrap();
            if present {
                zip.start_file("partstudios/studio/export.step", options)
                    .unwrap();
                zip.write_all(b"synthetic opaque STEP\r\n").unwrap();
            }
            zip.finish().unwrap();
            let target = path.with_extension("step");
            let _ = std::fs::remove_file(&target);
            super::keep_step(&path).unwrap();
            assert_eq!(target.exists(), present);
            if present {
                assert_eq!(
                    std::fs::read(&target).unwrap(),
                    b"synthetic opaque STEP\r\n"
                );
                std::fs::write(&target, b"existing file").unwrap();
                super::keep_step(&path).unwrap();
                assert_eq!(std::fs::read(&target).unwrap(), b"existing file");
            }
            let bytes = super::step_bytes(&path).unwrap();
            assert_eq!(
                bytes.as_deref(),
                present.then_some(b"synthetic opaque STEP\r\n".as_slice())
            );
            if let Some(bytes) = bytes {
                let out = path.with_extension("step");
                super::write_step(&out, &bytes).unwrap();
                assert_eq!(std::fs::read(out).unwrap(), bytes);
            }
        }
        assert!(super::step_bytes(&dir.path().join("missing")).is_err());
    }
}

#[cfg(test)]
mod link_feedback_tests {
    #[test]
    fn missing_element_says_which_address_to_copy() {
        let root = "https://cad.onshape.com/documents/aaaaaaaaaaaaaaaaaaaaaaaa";
        for link in [
            root.to_owned(),
            format!("{root}/w/bbbbbbbbbbbbbbbbbbbbbbbb"),
        ] {
            assert!(super::looks_like_link(&link));
            let error = dutchman::onshape::DocumentUrl::parse(&link, None).unwrap_err();
            assert_eq!(error.message, dutchman::onshape::LINK_HELP);
            assert!(error.message.contains("Part Studio’s own address"));
            assert!(error.message.contains("/e/ followed by the tab’s ID"));
        }
        for kind in ["w", "v"] {
            let link = format!("{root}/{kind}/bbbbbbbbbbbbbbbbbbbbbbbb/e/cccccccccccccccccccccccc?renderMode=0#tab");
            assert!(dutchman::onshape::DocumentUrl::parse(&link, None).is_ok());
        }
    }
}

/// Use the transport's validation and pacing for every desktop fetch.
pub(crate) fn apply_pace(
    options: &mut dutchman::onshape::FetchOptions,
    seconds: f64,
) -> Result<(), String> {
    dutchman::onshape::parse_min_interval(seconds).map_err(|why| why.message)?;
    options.min_interval = seconds;
    Ok(())
}

#[cfg(test)]
mod pace_options_tests {
    #[test]
    fn saved_panel_pace_reaches_fetch_options_without_network() {
        let panel = super::Panel::new(&eframe::egui::Context::default())
            .restore_settings(Some(&serde_json::json!({"onshape_min_interval": 1.25})));
        let mut options = super::step_fetch_options(
            "https://cad.onshape.com/documents/111111111111111111111111/v/222222222222222222222222/e/333333333333333333333333".into(),
            std::path::Path::new("."), None, None, false,
        ).unwrap();
        super::apply_pace(&mut options, panel.min_interval).unwrap();
        assert_eq!(options.min_interval, 1.25);
        assert!(super::apply_pace(&mut options, f64::NAN).is_err());
    }
}
