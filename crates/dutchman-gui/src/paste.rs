//! Clipboard classification and bounded, anonymous HTTPS downloads.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use url::Url;

use crate::i18n::{self, Locale, Text};

/// The English of [`Text::DownloadCannotOpen`], for the window's notice until that moves to
/// the catalogs too.
pub(crate) const CANNOT_OPEN: &str =
    "Dutchman can't open this link. Download the file and drop it here.";
pub(crate) const MAX_DOWNLOAD: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Input {
    Files(Vec<PathBuf>),
    Onshape(String),
    Download(Link),
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) url: String,
    pub(crate) name: String,
    pub(crate) host: String,
}

fn safe_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

/// Native file lists take precedence over clipboard text on every platform.
pub(crate) fn classify(files: Vec<PathBuf>, text: &str) -> Input {
    if !files.is_empty() {
        return Input::Files(files);
    }
    let text = text.trim();
    if text.is_empty() {
        return Input::Other;
    }
    let paths: Option<Vec<PathBuf>> = text
        .lines()
        .map(|line| {
            let line = line.trim().trim_matches('"');
            let path = if let Ok(url) = Url::parse(line) {
                if url.scheme() == "file" {
                    url.to_file_path().ok()?
                } else {
                    PathBuf::from(line)
                }
            } else {
                PathBuf::from(line)
            };
            // A paste is a path only when it names an existing local file or folder.
            path.exists().then_some(path)
        })
        .collect();
    if let Some(paths) = paths {
        return Input::Files(paths);
    }
    if crate::onshape::looks_like_link(text) {
        return Input::Onshape(text.to_owned());
    }
    let Ok(mut url) = Url::parse(text) else {
        return Input::Other;
    };
    if !safe_https(&url) {
        return Input::Other;
    }
    if url.host_str() == Some("github.com") {
        let parts: Vec<_> = url.path_segments().into_iter().flatten().collect();
        let [owner, repo, "blob", rest @ ..] = parts.as_slice() else {
            return Input::Other;
        };
        if rest.len() < 2 {
            return Input::Other;
        }
        let path = format!("/{owner}/{repo}/{}", rest.join("/"));
        if url.set_host(Some("raw.githubusercontent.com")).is_err() {
            return Input::Other;
        }
        url.set_path(&path);
        url.set_query(None);
    }
    url.set_fragment(None);
    let Some(name) = url.path_segments().and_then(|mut parts| parts.next_back()) else {
        return Input::Other;
    };
    let Ok(name) = percent_encoding::percent_decode_str(name).decode_utf8() else {
        return Input::Other;
    };
    let name = name.into_owned();
    if name.contains(['/', '\\', ':']) || name.chars().any(char::is_control) {
        return Input::Other;
    }
    // Consult the same format metadata as file detection, including numbered .prt saves.
    let path = Path::new(&name);
    let suffix = dutchman_core::Format::part_revision(path)
        .map(|_| "prt")
        .or_else(|| path.extension().and_then(|s| s.to_str()));
    let supported = dutchman::batch::extension_of(path) == "zip"
        || suffix.is_some_and(|suffix| {
            dutchman_core::Format::ALL.into_iter().any(|format| {
                format.can_convert()
                    && format
                        .extensions()
                        .iter()
                        .any(|ext| suffix.eq_ignore_ascii_case(ext))
            })
        });
    if !supported {
        return Input::Other;
    }
    Input::Download(Link {
        url: url.to_string(),
        name,
        host: url.host_str().unwrap_or_default().to_owned(),
    })
}

pub(crate) fn clipboard() -> (Vec<PathBuf>, String) {
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return (Vec::new(), String::new());
    };
    let files = clipboard.get().file_list().unwrap_or_default();
    let text = if files.is_empty() {
        clipboard.get_text().unwrap_or_default()
    } else {
        String::new()
    };
    (files, text)
}

pub(crate) fn prefill_onshape(link: &mut String, clipboard: &str) {
    if link.is_empty() && crate::onshape::looks_like_link(clipboard) {
        *link = clipboard.trim().to_owned();
    }
}

/// Injectable transport; tests return response readers without making network requests.
pub struct Response {
    pub status: u16,
    pub length: Option<u64>,
    pub location: Option<String>,
    pub body: Box<dyn Read + Send>,
}

pub trait Transport: Send + Sync {
    fn request(&self, method: &str, url: &str) -> Result<Response, String>;
}

/// The real network, saying its one error in `locale`.
pub(crate) struct Network {
    pub(crate) locale: Locale,
}
impl Transport for Network {
    fn request(&self, method: &str, url: &str) -> Result<Response, String> {
        // No cookie jar, authentication, or ambient proxy credentials. Redirects are checked below.
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .try_proxy_from_env(false)
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(60))
            .build();
        dutchman_core::activity::request(url, "download a pasted file link");
        let response = match agent.request(method, url).call() {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(_) => return Err(error(self.locale, Text::DownloadUnreachable)),
        };
        Ok(Response {
            status: response.status(),
            length: response
                .header("Content-Length")
                .and_then(|s| s.parse().ok()),
            location: response.header("Location").map(str::to_owned),
            body: response.into_reader(),
        })
    }
}

/// The catalog's `text` in `locale`, as an error message.
fn error(locale: Locale, text: Text) -> String {
    i18n::text(locale, text).to_owned()
}

fn request(
    locale: Locale,
    transport: &dyn Transport,
    method: &str,
    url: &str,
) -> Result<Response, String> {
    let mut url = Url::parse(url).map_err(|_| error(locale, Text::DownloadCannotOpen))?;
    for redirect in 0..=5 {
        if !safe_https(&url) {
            return Err(error(locale, Text::DownloadHttpsOnly));
        }
        let response = transport.request(method, url.as_str())?;
        if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            if redirect == 5 {
                return Err(error(locale, Text::DownloadTooManyRedirects));
            }
            url = response
                .location
                .as_ref()
                .and_then(|location| url.join(location).ok())
                .ok_or_else(|| error(locale, Text::DownloadBadRedirect))?;
        } else if (200..300).contains(&response.status) {
            return Ok(response);
        } else {
            return Err(i18n::format(
                locale,
                Text::DownloadHttpStatus,
                &[("status", &response.status.to_string())],
            ));
        }
    }
    Err(error(locale, Text::DownloadNotFollowed))
}

pub(crate) fn probe(
    locale: Locale,
    transport: &dyn Transport,
    link: &Link,
) -> Result<Option<u64>, String> {
    // HEAD is advisory: hosts that refuse it can still supply a downloadable file.
    let length = request(locale, transport, "HEAD", &link.url)
        .ok()
        .and_then(|response| response.length);
    if length.is_some_and(|length| length > MAX_DOWNLOAD) {
        return Err(error(locale, Text::DownloadTooLarge));
    }
    Ok(length)
}

pub(crate) fn download(
    locale: Locale,
    transport: &dyn Transport,
    link: &Link,
    folder: &Path,
    progress: impl Fn(u64, Option<u64>),
) -> Result<PathBuf, String> {
    let response = request(locale, transport, "GET", &link.url)?;
    copy_download(
        locale,
        response,
        &folder.join(&link.name),
        MAX_DOWNLOAD,
        progress,
    )
}

fn copy_download(
    locale: Locale,
    mut response: Response,
    path: &Path,
    cap: u64,
    progress: impl Fn(u64, Option<u64>),
) -> Result<PathBuf, String> {
    if response.length.is_some_and(|size| size > cap) {
        return Err(error(locale, Text::DownloadTooLarge));
    }
    let mut file =
        std::fs::File::create(path).map_err(|_| error(locale, Text::DownloadCannotSave))?;
    let result = (|| {
        let mut total = 0_u64;
        let mut last_report = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let count = response
                .body
                .read(&mut buffer)
                .map_err(|_| error(locale, Text::DownloadStopped))?;
            if count == 0 {
                break;
            }
            total = total.saturating_add(count as u64);
            if total > cap {
                return Err(error(locale, Text::DownloadTooLarge));
            }
            file.write_all(buffer.get(..count).unwrap_or_default())
                .map_err(|_| error(locale, Text::DownloadCannotSave))?;
            if total.saturating_sub(last_report) >= 1024 * 1024 {
                progress(total, response.length);
                last_report = total;
            }
        }
        if response.length.is_some_and(|size| total != size) {
            return Err(error(locale, Text::DownloadStopped));
        }
        progress(total, response.length);
        Ok(path.to_path_buf())
    })();
    drop(file);
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Onshape(String),
    Download(Link),
}

pub(crate) enum Message {
    Probed(Link, Result<Option<u64>, String>),
    Progress(u64, Option<u64>),
    /// Onshape calls sent so far, and the estimated total once it is known.
    Calls(u32, Option<u32>),
    /// The design's title, once the fetch has the document and tab names.
    Named(String),
    Note(String),
    Finished(Result<(PathBuf, Option<tempfile::TempDir>), String>),
    /// The estimate for a fetch about to start: shown before any call is spent.
    Estimated(u32),
    /// The Onshape link needs about this many calls, more than the app spends unasked.
    NeedsApproval(String, u32),
}

/// A question about Onshape API calls waiting for Continue or Cancel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Approval {
    pub(crate) link: String,
    /// The calls needed; `None` for a continued fetch whose remaining calls are unknown.
    pub(crate) estimate: Option<u32>,
    /// Asking to continue a fetch that stopped at its request limit.
    pub(crate) resume: bool,
}

/// Fetches an Onshape link into a bundle in the folder, telling the progress after each call.
pub type Fetch =
    fn(String, &Path, &mut dyn dutchman::onshape::FetchProgress) -> Result<PathBuf, String>;

/// Sends a fetch's call count to the window.
struct Calls {
    sender: std::sync::mpsc::Sender<Message>,
    ctx: eframe::egui::Context,
    /// Set by the Stop button; read before each call.
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl dutchman::onshape::FetchProgress for Calls {
    fn stop_requested(&mut self) -> bool {
        self.stop.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn calls(&mut self, sent: u32, needed: Option<u32>) {
        let _ = self.sender.send(Message::Calls(sent, needed));
        self.ctx.request_repaint();
    }
    fn note(&mut self, message: &str) {
        let _ = self.sender.send(Message::Note(message.to_owned()));
        self.ctx.request_repaint();
    }
    fn named(&mut self, title: &str) {
        let _ = self.sender.send(Message::Named(title.to_owned()));
        self.ctx.request_repaint();
    }
}

pub(crate) struct Inbox {
    /// The language of the download errors.
    pub(crate) locale: Locale,
    pub(crate) assembly_step: bool,
    pub(crate) min_interval: f64,
    /// The connected Onshape account's name, to name it when a fetch is refused.
    pub(crate) onshape_user: Option<String>,
    pub(crate) sender: std::sync::mpsc::Sender<Message>,
    pub(crate) receiver: std::sync::mpsc::Receiver<Message>,
    pub(crate) transport: std::sync::Arc<dyn Transport>,
    pub(crate) fetch: Fetch,
    /// Used instead of `fetch` when carrying on after a stop at the request limit.
    pub(crate) continue_fetch: Fetch,
    /// Set for the next `start`; it clears itself.
    pub(crate) continuing: bool,
    /// Set for the next `start` once the user allowed the estimated calls; it clears itself.
    pub(crate) approved: bool,
    /// Remaining Onshape links covered by the accepted batch estimate.
    approved_links: std::collections::VecDeque<String>,
    /// Estimates the calls a link needs before any are spent.
    pub(crate) estimate: fn(String, Option<PathBuf>, f64) -> Result<u32, String>,
    pub(crate) approval: Option<Approval>,
    /// The Onshape link whose fetch stopped at the request limit, while it can be continued.
    pub(crate) resumable: Option<String>,
    /// About how many more calls that stopped fetch needs, when known.
    pub(crate) stop_remaining: Option<u32>,
    pub(crate) last_onshape: Option<String>,
    pub(crate) bearer_token_file: Option<PathBuf>,
    pub(crate) active: bool,
    /// Asks the running Onshape fetch to stop before its next call.
    pub(crate) stop_onshape: bool,
    pub(crate) stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(crate) row: Option<usize>,
    pub(crate) caption: String,
    pub(crate) progress: Option<(u64, Option<u64>)>,
    pub(crate) queue: std::collections::VecDeque<Source>,
    pub(crate) choosing_output: Option<Source>,
    pub(crate) prompt: Option<(Link, Option<u64>)>,
    // Keep downloads alive for conversion, inspection and retry, then remove them on exit.
    pub(crate) folders: Vec<tempfile::TempDir>,
}

impl Inbox {
    pub(crate) fn new() -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        let locale = Locale::default();
        Self {
            locale,
            sender,
            receiver,
            transport: std::sync::Arc::new(Network { locale }),
            fetch: crate::onshape::fetch,
            continue_fetch: crate::onshape::fetch_continuing,
            continuing: false,
            approved: false,
            approved_links: Default::default(),
            estimate: crate::onshape::estimate_calls_paced,
            approval: None,
            assembly_step: false,
            min_interval: 0.0,
            onshape_user: None,
            resumable: None,
            stop_remaining: None,
            last_onshape: None,
            bearer_token_file: None,
            active: false,
            stop_onshape: false,
            stop: Default::default(),
            row: None,
            caption: String::new(),
            progress: None,
            queue: Default::default(),
            choosing_output: None,
            prompt: None,
            folders: Vec::new(),
        }
    }

    pub(crate) fn probe(&mut self, link: Link, ctx: &eframe::egui::Context) {
        self.active = true;
        let locale = self.locale;
        let sender = self.sender.clone();
        let transport = self.transport.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = probe(locale, transport.as_ref(), &link);
            let _ = sender.send(Message::Probed(link, result));
            ctx.request_repaint();
        });
    }

    pub(crate) fn start(
        &mut self,
        source: Source,
        output: PathBuf,
        row: usize,
        ctx: &eframe::egui::Context,
    ) {
        self.active = true;
        if self.stop.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.approved_links.clear();
        }
        let stop = self.stop.clone();
        self.stop_onshape = matches!(source, Source::Onshape(_));
        self.row = Some(row);
        let sender = self.sender.clone();
        let transport = self.transport.clone();
        let continuing = std::mem::take(&mut self.continuing);
        let explicitly_approved = std::mem::take(&mut self.approved);
        if explicitly_approved {
            self.approved_links = self
                .queue
                .iter()
                .filter_map(|source| match source {
                    Source::Onshape(link) => Some(link.clone()),
                    _ => None,
                })
                .collect();
        }
        let batch_approved = matches!(&source, Source::Onshape(link)
            if self.approved_links.front() == Some(link));
        if batch_approved {
            self.approved_links.pop_front();
        }
        let approved = explicitly_approved || batch_approved || continuing;
        let estimate = self.estimate;
        let fetch = if continuing {
            self.continue_fetch
        } else {
            self.fetch
        };
        self.resumable = None;
        if let Source::Onshape(link) = &source {
            self.last_onshape = Some(link.clone());
        }
        let assembly_step = self.assembly_step;
        let min_interval = self.min_interval;
        let queued: Vec<String> = self
            .queue
            .iter()
            .filter_map(|source| match source {
                Source::Onshape(link) => Some(link.clone()),
                _ => None,
            })
            .collect();
        let locale = self.locale;
        let bearer_token_file = self.bearer_token_file.clone();
        let onshape_user = self.onshape_user.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // A panic must still end the job: without a message the card would show its
            // fetching caption forever.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let link = match source {
                    Source::Onshape(link) => {
                        if !approved {
                            let estimate_one =
                                |link| estimate(link, bearer_token_file.clone(), min_interval);
                            let mut calls = estimate_one(link.clone())?;
                            for queued_link in &queued {
                                calls = calls.saturating_add(estimate_one(queued_link.clone())?);
                            }
                            if assembly_step {
                                calls = calls.saturating_add(
                                    22_u32.saturating_mul(
                                        u32::try_from(queued.len().saturating_add(1))
                                            .unwrap_or(u32::MAX),
                                    ),
                                );
                            }
                            if !queued.is_empty() || calls > dutchman::onshape::ASK_ABOVE_CALLS {
                                let _ = sender.send(Message::NeedsApproval(link, calls));
                                ctx.request_repaint();
                                return Ok(None);
                            }
                            // Under the threshold it starts without asking, but says first
                            // how many calls it will use.
                            let _ = sender.send(Message::Estimated(calls));
                            ctx.request_repaint();
                        }
                        let (again, token) = (link.clone(), bearer_token_file.clone());
                        let mut calls = Calls {
                            sender: sender.clone(),
                            ctx: ctx.clone(),
                            stop,
                        };
                        let result = if assembly_step || min_interval > 0.0 {
                            crate::onshape::fetch_paced(
                                link,
                                &output,
                                bearer_token_file,
                                continuing.then_some(crate::onshape::CONTINUE_CALLS),
                                &mut calls,
                                assembly_step,
                                min_interval,
                            )
                        } else if bearer_token_file.is_some() {
                            crate::onshape::fetch_with_budget(
                                link,
                                &output,
                                bearer_token_file,
                                continuing.then_some(crate::onshape::CONTINUE_CALLS),
                                &mut calls,
                            )
                        } else {
                            fetch(link, &output, &mut calls)
                        };
                        return match result {
                            // The replies fetched so far are cached, so estimating again
                            // costs no call and gives what is left.
                            Err(why) => match crate::onshape::parse_budget_stop(&why) {
                                Some((made, None)) => {
                                    Err(match estimate(again, token, min_interval) {
                                        Ok(more) if more > 0 => {
                                            crate::onshape::budget_stop_text(made, Some(more))
                                        }
                                        _ => why,
                                    })
                                }
                                _ => Err(crate::onshape::name_account(
                                    why,
                                    onshape_user.as_deref(),
                                    locale,
                                )),
                            },
                            Ok(path) => Ok(Some((path, None))),
                        };
                    }
                    Source::Download(link) => link,
                };
                let folder = tempfile::Builder::new()
                    .prefix("dutchman-download-")
                    .tempdir()
                    .map_err(|_| error(locale, Text::DownloadNoFolder))?;
                let path = download(
                    locale,
                    transport.as_ref(),
                    &link,
                    folder.path(),
                    |bytes, size| {
                        let _ = sender.send(Message::Progress(bytes, size));
                        ctx.request_repaint();
                    },
                )?;
                Ok(Some((path, Some(folder))))
            }))
            .unwrap_or_else(|_| Err(error(locale, Text::DownloadFetchStopped)));
            match result {
                Ok(None) => {}
                Ok(Some(done)) => {
                    let _ = sender.send(Message::Finished(Ok(done)));
                }
                Err(why) => {
                    let _ = sender.send(Message::Finished(Err(why)));
                }
            }
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::Mutex;

    const ONSHAPE: &str = "https://cad.onshape.com/documents/aaaaaaaaaaaaaaaaaaaaaaaa/w/bbbbbbbbbbbbbbbbbbbbbbbb/e/cccccccccccccccccccccccc";

    static ESTIMATED_LINKS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn counting_estimate(link: String, _: Option<PathBuf>, pace: f64) -> Result<u32, String> {
        assert_eq!(pace, 0.0);
        ESTIMATED_LINKS.lock().unwrap().push(link);
        Ok(30)
    }

    fn fake_fetch(
        _: String,
        folder: &std::path::Path,
        progress: &mut dyn dutchman::onshape::FetchProgress,
    ) -> Result<PathBuf, String> {
        if progress.stop_requested() {
            return Err("Stopped".into());
        }
        Ok(folder.join("synthetic.onshape-bundle"))
    }

    fn next_message(inbox: &Inbox) -> Message {
        inbox
            .receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
    }

    #[test]
    fn three_link_batch_estimates_each_once_and_asks_once_then_resets() {
        ESTIMATED_LINKS.lock().unwrap().clear();
        let mut inbox = Inbox::new();
        inbox.estimate = counting_estimate;
        inbox.fetch = fake_fetch;
        let ctx = eframe::egui::Context::default();
        let links = ["first", "second", "third"];
        inbox.queue = links
            .iter()
            .skip(1)
            .map(|s| Source::Onshape((*s).into()))
            .collect();
        inbox.start(
            Source::Onshape(links[0].into()),
            PathBuf::from("."),
            0,
            &ctx,
        );
        assert!(matches!(
            next_message(&inbox),
            Message::NeedsApproval(_, 90)
        ));
        inbox.approved = true;
        inbox.start(
            Source::Onshape(links[0].into()),
            PathBuf::from("."),
            0,
            &ctx,
        );
        assert!(matches!(next_message(&inbox), Message::Finished(Ok(_))));
        while let Some(source) = inbox.queue.pop_front() {
            inbox.start(source, PathBuf::from("."), 0, &ctx);
            assert!(matches!(next_message(&inbox), Message::Finished(Ok(_))));
        }
        assert_eq!(*ESTIMATED_LINKS.lock().unwrap(), links);
        // A new batch needs approval again.
        inbox.queue.push_back(Source::Onshape("new second".into()));
        inbox.start(
            Source::Onshape("new first".into()),
            PathBuf::from("."),
            0,
            &ctx,
        );
        assert!(matches!(
            next_message(&inbox),
            Message::NeedsApproval(_, 60)
        ));
        inbox.approved = true;
        inbox.start(
            Source::Onshape("new first".into()),
            PathBuf::from("."),
            0,
            &ctx,
        );
        assert!(matches!(next_message(&inbox), Message::Finished(Ok(_))));
        // A stop discards approval for the remaining link.
        inbox.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let source = inbox.queue.pop_front().unwrap();
        inbox.queue.push_back(Source::Onshape("after stop".into()));
        inbox.start(source, PathBuf::from("."), 0, &ctx);
        assert!(matches!(
            next_message(&inbox),
            Message::NeedsApproval(_, 60)
        ));
    }

    #[test]
    fn paced_estimate_uses_injected_function_without_network() {
        let mut inbox = Inbox::new();
        inbox.min_interval = 1.25;
        inbox.bearer_token_file = Some(PathBuf::from("synthetic-token"));
        inbox.estimate = |link, token, pace| {
            assert_eq!(link, "synthetic");
            assert_eq!(token, Some(PathBuf::from("synthetic-token")));
            assert_eq!(pace, 1.25);
            Ok(120)
        };
        inbox.start(
            Source::Onshape("synthetic".into()),
            PathBuf::from("."),
            0,
            &eframe::egui::Context::default(),
        );
        assert!(matches!(
            next_message(&inbox),
            Message::NeedsApproval(_, 120)
        ));
    }

    #[test]
    fn classifies_native_files_paths_onshape_and_supported_https_links_in_order() {
        let folder = tempfile::tempdir().unwrap();
        let first = folder.path().join("Part with spaces.f3d");
        let second = folder.path().join("second.ipt");
        std::fs::write(&first, []).unwrap();
        std::fs::write(&second, []).unwrap();
        assert_eq!(
            classify(vec![first.clone()], ONSHAPE),
            Input::Files(vec![first.clone()])
        );
        assert_eq!(
            classify(
                vec![],
                &format!("\"{}\"\n{}", first.display(), second.display())
            ),
            Input::Files(vec![first.clone(), second])
        );
        assert_eq!(
            classify(vec![], Url::from_file_path(&first).unwrap().as_str()),
            Input::Files(vec![first])
        );
        assert_eq!(classify(vec![], ONSHAPE), Input::Onshape(ONSHAPE.into()));
        assert_eq!(
            classify(vec![], folder.path().to_str().unwrap()),
            Input::Files(vec![folder.path().into()])
        );
        for format in dutchman_core::Format::ALL
            .into_iter()
            .filter(|f| f.can_convert())
        {
            for extension in format.extensions() {
                // `prt.N` stands for a numbered save such as `part.prt.3`.
                let extension = if *extension == "prt.N" {
                    "prt.3"
                } else {
                    *extension
                };
                assert!(
                    matches!(
                        classify(vec![], &format!("https://example.test/part.{extension}")),
                        Input::Download(_)
                    ),
                    "{extension}"
                );
            }
        }
        for link in [
            "https://example.test/page",
            "http://example.test/a.f3d",
            "https://user:secret@example.test/a.f3d",
            "some words",
            "https://drive.google.com/file/d/123/view",
            "https://example.test/a.exe",
        ] {
            assert_eq!(classify(vec![], link), Input::Other, "{link}");
        }
    }

    #[test]
    fn onshape_browser_link_variants_stay_onshape() {
        let root = "https://cad.onshape.com/documents/aaaaaaaaaaaaaaaaaaaaaaaa";
        for link in [
            root.to_owned(),
            format!("{root}/w/bbbbbbbbbbbbbbbbbbbbbbbb"),
            ONSHAPE.into(),
            ONSHAPE.replace("/w/", "/v/"),
            format!("{ONSHAPE}?renderMode=0&uiState=test#tab"),
            ONSHAPE.replace("cad.onshape", "company.onshape"),
        ] {
            assert_eq!(classify(vec![], &link), Input::Onshape(link));
        }
    }

    #[test]
    fn rewrites_github_blob_links_and_decodes_the_filename() {
        let Input::Download(link) = classify(
            vec![],
            "https://github.com/owner/repo/blob/main/folder/Part%20one.f3d?raw=true",
        ) else {
            panic!("download link")
        };
        assert_eq!(
            link.url,
            "https://raw.githubusercontent.com/owner/repo/main/folder/Part%20one.f3d"
        );
        assert_eq!(link.name, "Part one.f3d");
        assert_eq!(link.host, "raw.githubusercontent.com");
    }

    struct Mock {
        calls: Mutex<Vec<String>>,
        location: Option<&'static str>,
        length: Option<u64>,
    }
    impl Transport for Mock {
        fn request(&self, method: &str, url: &str) -> Result<Response, String> {
            self.calls
                .lock()
                .map_err(|_| "Mock call recorder is unavailable.".to_owned())?
                .push(format!("{method} {url}"));
            Ok(Response {
                status: if self.location.is_some() { 302 } else { 200 },
                length: self.length,
                location: self.location.map(str::to_owned),
                body: Box::new(Cursor::new(b"synthetic")),
            })
        }
    }
    fn link() -> Link {
        Link {
            url: "https://example.test/part.f3d".into(),
            name: "part.f3d".into(),
            host: "example.test".into(),
        }
    }

    #[test]
    fn head_reports_known_and_unknown_sizes_and_refuses_oversized_files() {
        for length in [None, Some(9)] {
            let mock = Mock {
                calls: Mutex::default(),
                location: None,
                length,
            };
            assert_eq!(probe(Locale::En, &mock, &link()).unwrap(), length);
            assert_eq!(
                *mock.calls.lock().unwrap(),
                vec!["HEAD https://example.test/part.f3d"]
            );
        }
        let mock = Mock {
            calls: Mutex::default(),
            location: None,
            length: Some(MAX_DOWNLOAD + 1),
        };
        assert!(probe(Locale::En, &mock, &link())
            .unwrap_err()
            .contains("2 GB"));
    }

    #[test]
    fn follows_at_most_five_https_redirects_and_never_sends_credentials() {
        for location in [
            "http://other.test/file.f3d",
            "https://user:secret@other.test/file.f3d",
        ] {
            let mock = Mock {
                calls: Mutex::default(),
                location: Some(location),
                length: None,
            };
            assert!(request(Locale::En, &mock, "GET", &link().url).is_err());
            assert_eq!(mock.calls.lock().unwrap().len(), 1);
        }
        let mock = Mock {
            calls: Mutex::default(),
            location: Some("/again.f3d"),
            length: None,
        };
        assert!(request(Locale::En, &mock, "GET", &link().url)
            .err()
            .unwrap()
            .contains("five"));
        assert_eq!(mock.calls.lock().unwrap().len(), 6);
    }

    #[test]
    fn streams_to_disk_reports_progress_and_removes_capped_or_short_downloads() {
        let folder = tempfile::tempdir().unwrap();
        let mock = Mock {
            calls: Mutex::default(),
            location: None,
            length: Some(9),
        };
        let events = Mutex::new(Vec::new());
        let path = download(Locale::En, &mock, &link(), folder.path(), |n, size| {
            events.lock().unwrap().push((n, size))
        })
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"synthetic");
        assert_eq!(*events.lock().unwrap(), vec![(9, Some(9))]);
        for (length, cap) in [(None, 4), (Some(10), 20)] {
            let path = folder.path().join("failed.f3d");
            let response = Response {
                status: 200,
                length,
                location: None,
                body: Box::new(Cursor::new(b"synthetic")),
            };
            assert!(copy_download(Locale::En, response, &path, cap, |_, _| {}).is_err());
            assert!(!path.exists());
        }
    }

    /// The English every download error said before it moved to the catalogs.
    const ENGLISH: [(Text, &str); 11] = [
        (Text::DownloadCannotOpen, "Dutchman can't open this link. Download the file and drop it here."),
        (Text::DownloadUnreachable, "Could not reach the download host. Check your connection and retry."),
        (Text::DownloadHttpsOnly, "Downloads need an HTTPS link without credentials."),
        (Text::DownloadTooManyRedirects, "The download redirected more than five times. Download the file and drop it here."),
        (Text::DownloadBadRedirect, "The download host did not supply a usable redirect. Download the file and drop it here."),
        (Text::DownloadNotFollowed, "The download could not be followed. Download the file and drop it here."),
        (Text::DownloadTooLarge, "The download exceeds the 2 GB limit. Use a smaller file."),
        (Text::DownloadCannotSave, "Could not save the download. Check free disk space and retry."),
        (Text::DownloadStopped, "The download stopped before it finished. Check your connection and retry."),
        (Text::DownloadNoFolder, "Could not make a download folder. Check free disk space and retry."),
        (Text::DownloadFetchStopped, "Dutchman stopped unexpectedly while fetching. Retry; if it happens again, report it with the link's type (Part Studio or assembly)."),
    ];

    #[test]
    fn download_errors_keep_their_english_for_a_pending_locale() {
        // A synthetic untranslated language must fall back to English.
        for locale in [Locale::En, Locale::Pending] {
            for (text, english) in ENGLISH {
                assert_eq!(error(locale, text), english, "{text:?} in {locale:?}");
            }
        }
        assert_eq!(
            CANNOT_OPEN,
            i18n::text(Locale::En, Text::DownloadCannotOpen)
        );
    }

    struct Status(u16, Option<&'static str>);
    impl Transport for Status {
        fn request(&self, _method: &str, _url: &str) -> Result<Response, String> {
            Ok(Response {
                status: self.0,
                length: None,
                location: self.1.map(str::to_owned),
                body: Box::new(Cursor::new(b"")),
            })
        }
    }

    #[test]
    fn request_errors_read_as_before() {
        for locale in [Locale::En, Locale::Pending] {
            let message = |transport: &Status| request(locale, transport, "GET", &link().url).err();
            assert_eq!(
                message(&Status(404, None)).as_deref(),
                Some("The download host returned HTTP 404. Download the file and drop it here.")
            );
            assert_eq!(
                message(&Status(302, None)).as_deref(),
                Some("The download host did not supply a usable redirect. Download the file and drop it here.")
            );
            assert_eq!(
                message(&Status(302, Some("http://other.test/file.f3d"))).as_deref(),
                Some("Downloads need an HTTPS link without credentials.")
            );
            assert_eq!(
                request(locale, &Status(200, None), "GET", "not a link")
                    .err()
                    .as_deref(),
                Some(CANNOT_OPEN)
            );
        }
    }
}
