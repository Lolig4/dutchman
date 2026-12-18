//! Bounded, injectable HTTP transport. Redirects never forward credentials.
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use super::{auth::Auth, Error, ErrorKind, Result, MAX_RESPONSE};

pub struct Request {
    pub origin: String,
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Clone)]
pub struct Response {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

/// Implementations must bound response allocation and must not log request headers.
pub trait HttpClient {
    fn send(&mut self, request: &Request) -> Result<Response>;
    /// Wait before creating request timestamps and signatures.
    fn before_request(&mut self) {}
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
    fn nonce(&self) -> Result<String> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| {
            Error::new(
                ErrorKind::Transport,
                "Could not generate an Onshape signing nonce; retry.",
            )
        })?;
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }
    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// The longest pace a fetch accepts between calls, in seconds.
pub const MAX_MIN_INTERVAL: f64 = 31_536_000.0;

/// Checks a `--min-interval` / `min_interval` value and turns it into a [`Duration`].
pub fn parse_min_interval(seconds: f64) -> Result<Duration> {
    if !seconds.is_finite() || !(0.0..=MAX_MIN_INTERVAL).contains(&seconds) {
        return Err(Error::new(
            ErrorKind::Url,
            "The minimum interval must be a number of seconds from 0 to 31536000.",
        ));
    }
    Ok(Duration::from_secs_f64(seconds))
}

/// The previous call's finish time and next allowed send time, shared between fetches.
pub type LastCall = Arc<Mutex<Option<(SystemTime, SystemTime)>>>;

/// The process-wide record of the last Onshape call, so fetches one after another in the same
/// process (a series of links, the estimate and its fetch) keep the pace between them.
pub fn process_last_call() -> LastCall {
    static LAST: std::sync::OnceLock<LastCall> = std::sync::OnceLock::new();
    LAST.get_or_init(LastCall::default).clone()
}

/// Spaces calls at least `interval` apart, measured from the end of one call to the start of
/// the next, using the inner client's own clock and sleep so tests need no real waiting.
/// A 429 still waits `Retry-After`; this only adds the gap before the next call.
pub struct Paced<'a, C> {
    inner: &'a mut C,
    interval: Duration,
    last: LastCall,
}

impl<'a, C: HttpClient> Paced<'a, C> {
    pub fn new(inner: &'a mut C, interval: Duration, last: LastCall) -> Self {
        Self {
            inner,
            interval,
            last,
        }
    }
}

impl<C: HttpClient> HttpClient for Paced<'_, C> {
    fn before_request(&mut self) {
        let last = self.last.lock().ok().and_then(|last| *last);
        if let Some((finished, previous_deadline)) = last {
            let deadline = finished
                .checked_add(self.interval)
                .unwrap_or(previous_deadline)
                .max(previous_deadline);
            if let Ok(wait) = deadline.duration_since(self.inner.now()) {
                if !wait.is_zero() {
                    self.inner.sleep(wait);
                }
            }
        }
        self.inner.before_request();
    }
    fn send(&mut self, request: &Request) -> Result<Response> {
        let result = self.inner.send(request);
        let finished = self.inner.now();
        if let Ok(mut last) = self.last.lock() {
            *last = Some((
                finished,
                finished.checked_add(self.interval).unwrap_or(finished),
            ));
        }
        result
    }
    fn now(&self) -> SystemTime {
        self.inner.now()
    }
    fn nonce(&self) -> Result<String> {
        self.inner.nonce()
    }
    fn sleep(&mut self, duration: Duration) {
        self.inner.sleep(duration);
    }
}

/// The longest wait for Onshape to send the next part of a reply.
const STALL_TIMEOUT: Duration = Duration::from_secs(120);
/// The longest time one reply may take while its data keeps arriving.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub struct NetworkClient {
    agent: ureq::Agent,
    download_timeout: Duration,
}

impl Default for NetworkClient {
    fn default() -> Self {
        Self::with_timeouts(STALL_TIMEOUT, DOWNLOAD_TIMEOUT)
    }
}

impl HttpClient for NetworkClient {
    fn send(&mut self, request: &Request) -> Result<Response> {
        self.send_to(request, &request.origin)
    }
}

impl NetworkClient {
    fn with_timeouts(stall: Duration, download: Duration) -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout_connect(Duration::from_secs(30))
                .timeout_read(stall)
                .timeout_write(stall)
                .build(),
            download_timeout: download,
        }
    }

    pub(super) fn send_to(&self, request: &Request, origin: &str) -> Result<Response> {
        let query = if request.query.is_empty() {
            String::new()
        } else {
            format!("?{}", request.query)
        };
        let url = format!("{origin}{}{}", request.path, query);
        dutchman_core::activity::request(origin, purpose(&request.path));
        let mut call = self.agent.request(&request.method, &url);
        for (key, value) in &request.headers {
            call = call.set(key, value);
        }
        let response = match call.send_bytes(&request.body) {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(_) => return Err(Error::new(ErrorKind::Transport, "Could not reach Onshape; check the connection and retry. No response details or credentials were logged.")),
        };
        let status = response.status();
        let headers = response
            .headers_names()
            .iter()
            .filter_map(|name| {
                response
                    .header(name)
                    .map(|v| (name.to_lowercase(), v.to_owned()))
            })
            .collect();
        let body = read_body(
            response.into_reader().take(MAX_RESPONSE + 1),
            Instant::now() + self.download_timeout,
        )?;
        if body.len() as u64 > MAX_RESPONSE {
            return Err(Error::new(
                ErrorKind::Limit,
                "The Onshape response exceeds 64 MiB; fetch a smaller element.",
            ));
        }
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

fn read_body(mut reader: impl Read, deadline: Instant) -> Result<Vec<u8>> {
    use std::io::ErrorKind as Io;
    let mut body = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    let reason = loop {
        if Instant::now() >= deadline {
            break "the download took too long".to_owned();
        }
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(body),
            Ok(read) => body.extend(chunk.iter().take(read)),
            Err(error) => match error.kind() {
                Io::Interrupted => {}
                Io::TimedOut | Io::WouldBlock => break "Onshape stopped sending data".to_owned(),
                Io::UnexpectedEof | Io::ConnectionReset | Io::ConnectionAborted => {
                    break "the connection closed early".to_owned()
                }
                kind => break kind.to_string(),
            },
        }
    };
    let mut error = Error::new(
        ErrorKind::Transport,
        "Could not finish reading the Onshape response; retry.",
    );
    error.detail = Some(format!("{reason} after {} bytes", body.len()));
    Err(error)
}

/// Why the activity log says a request went to Onshape: checking the account's connection,
/// or fetching a design.
fn purpose(path: &str) -> &'static str {
    if path.ends_with("/users/sessioninfo") {
        "check the Onshape connection"
    } else {
        "fetch an Onshape design"
    }
}

pub(super) struct Session<'a, C> {
    pub assembly_step: bool,
    pub origin: String,
    pub client: &'a mut C,
    pub credentials: Auth<'a>,
    pub calls: u32,
    pub max_calls: u32,
    /// With no `--max-calls`, the limit starts at [`AUTO_BASE_CALLS`] and grows as the
    /// document's elements and body-detail requests are discovered, up to [`AUTO_CEILING_CALLS`].
    pub auto: bool,
    /// Told after each call is sent.
    pub progress: Option<&'a mut dyn FetchProgress>,
    /// The fetch's estimate of the total calls the document needs, once it is known.
    pub needed: Option<u32>,
}

/// Follows a fetch as it runs.
pub trait FetchProgress {
    /// A non-fatal optional export note.
    fn note(&mut self, _message: &str) {}
    /// After each call is sent: the calls so far, and the estimated total once it is known.
    fn calls(&mut self, sent: u32, needed: Option<u32>);
    /// Asked before each call is sent: true ends the fetch with [`ErrorKind::Stopped`].
    fn stop_requested(&mut self) -> bool {
        false
    }
    /// Once, as soon as the document name and the linked tab's name are known: the title
    /// the design goes by ([`super::bundle_title`]). Costs no call.
    fn named(&mut self, _title: &str) {}
}

/// Calls an automatic budget starts with: document name, tab list, microversion checks.
pub(super) const AUTO_BASE_CALLS: u32 = 50;
/// Calls added for each Part Studio or assembly found: features, configuration, variables,
/// sketches, and the STEP export with its polling.
pub(super) const AUTO_ELEMENT_CALLS: u32 = 30;
/// An automatic budget never grows past this, whatever the document claims to contain.
pub(super) const AUTO_CEILING_CALLS: u32 = 2000;

impl<C: HttpClient> Session<'_, C> {
    /// Grows an automatic budget by `calls` for work just discovered. A fixed `--max-calls`
    /// never changes.
    pub fn allow(&mut self, calls: u32) {
        if self.auto {
            self.max_calls = self.max_calls.saturating_add(calls).min(AUTO_CEILING_CALLS);
        }
    }

    pub fn request(
        &mut self,
        method: &str,
        path: &str,
        query: &str,
        body: &[u8],
    ) -> Result<Response> {
        // A cached identifier must not put credential material into a transport URL or log.
        for bytes in [path.as_bytes(), query.as_bytes(), body] {
            self.credentials.check_bytes(bytes).map_err(|mut error| {
                error.calls = self.calls;
                error
            })?;
        }
        let mut refreshed = false;
        let mut throttled = 0;
        let mut transport_retries = 0;
        // One initial call, three throttled retries, two transport retries, and one refresh.
        for attempt in 0..=6 {
            if self.calls >= self.max_calls {
                return Err(self.error(ErrorKind::Budget, "Onshape call budget reached; raise it with --max-calls (MCP: max_calls) to continue using cached replies."));
            }
            if let Some(progress) = self.progress.as_mut() {
                if progress.stop_requested() {
                    return Err(self.error(ErrorKind::Stopped, "Fetch stopped. What it fetched is kept; fetch the same link again to continue with only the missing calls."));
                }
            }
            if attempt == 0 {
                if let Auth::Managed(credential) = self.credentials {
                    credential.prepare().map_err(|mut error| {
                        error.calls = self.calls;
                        error
                    })?;
                }
            }
            // A refresh can introduce secrets that the initial guard did not know.
            if let Auth::Managed(_) = self.credentials {
                for bytes in [path.as_bytes(), query.as_bytes(), body] {
                    self.credentials.check_bytes(bytes).map_err(|mut error| {
                        error.calls = self.calls;
                        error
                    })?;
                }
            }
            self.client.before_request();
            let date = httpdate::fmt_http_date(self.client.now());
            let nonce = self.client.nonce()?;
            let authorization = self
                .credentials
                .authorization(method, path, query, &date, &nonce);
            let request = Request {
                origin: self.origin.clone(),
                method: method.into(),
                path: path.into(),
                query: query.into(),
                body: body.to_vec(),
                headers: BTreeMap::from([
                    ("Authorization".into(), authorization),
                    ("Date".into(), date),
                    ("On-Nonce".into(), nonce),
                    ("Content-Type".into(), "application/json".into()),
                    ("Accept".into(), "application/json".into()),
                ]),
            };
            self.calls += 1;
            if let Some(progress) = self.progress.as_mut() {
                progress.calls(self.calls, self.needed);
            }
            let response = match self.client.send(&request) {
                Ok(response) => response,
                Err(error) if error.kind == ErrorKind::Transport && method == "GET" => {
                    if transport_retries == 2 {
                        let mut last = self.error(ErrorKind::Transport, "Could not finish downloading the Onshape response after two retries; check the connection and retry using the cache.");
                        last.detail = error.detail;
                        return Err(last);
                    }
                    if self.calls >= self.max_calls {
                        return Err(self.error(ErrorKind::Budget, "Onshape call budget reached; raise it with --max-calls (MCP: max_calls) to retry the download."));
                    }
                    transport_retries += 1;
                    self.client.sleep(Duration::from_secs(1));
                    continue;
                }
                Err(mut error) => {
                    error.calls = self.calls;
                    return Err(error);
                }
            };
            if response.body.len() as u64 > MAX_RESPONSE {
                return Err(self.error(
                    ErrorKind::Limit,
                    "The Onshape response exceeds 64 MiB; fetch a smaller element.",
                ));
            }
            if response.status == 402 {
                return Err(self.error(ErrorKind::YearlyLimit, "Onshape's yearly API allowance is exhausted (HTTP 402); wait for renewal or contact Onshape about more calls."));
            }
            if response.status == 429 {
                if throttled == 3 {
                    return Err(self.error(ErrorKind::Throttle, "Onshape is still throttling requests (HTTP 429) after three retries; retry later using the cache."));
                }
                let delay = response
                    .headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
                    .and_then(|(_, value)| {
                        value
                            .parse::<u64>()
                            .ok()
                            .map(Duration::from_secs)
                            .or_else(|| {
                                httpdate::parse_http_date(value).ok().map(|date| {
                                    date.duration_since(self.client.now()).unwrap_or_default()
                                })
                            })
                    })
                    .unwrap_or(Duration::from_secs(1));
                if delay > Duration::from_secs(600) {
                    return Err(self.error(ErrorKind::Throttle, "Onshape requests a wait longer than ten minutes (HTTP 429); retry later. Retry-After was not shortened."));
                }
                // Do not sleep if the next attempt cannot fit the user's budget.
                if self.calls >= self.max_calls {
                    return Err(self.error(ErrorKind::Budget, "Onshape call budget reached; raise it with --max-calls (MCP: max_calls) to retry the throttled request."));
                }
                throttled += 1;
                self.client.sleep(delay);
                continue;
            }
            if response.status == 401 && !refreshed {
                if let Auth::Managed(credential) = self.credentials {
                    credential.refresh().map_err(|mut error| {
                        error.calls = self.calls;
                        error
                    })?;
                    refreshed = true;
                    continue;
                }
            }
            if response.status == 403 {
                let mut error = self.error(ErrorKind::Auth, "");
                error.message = format!("HTTP 403: {}; ask its owner to share it with that account, or connect an account that can open it.", super::NO_ACCESS);
                return Err(error);
            }
            if response.status == 401 {
                let mut error = self.error(ErrorKind::Auth, self.credentials.denied_message());
                error.message = format!("HTTP {}: {}", response.status, error.message);
                return Err(error);
            }
            if (300..400).contains(&response.status) {
                return Err(self.error(ErrorKind::Transport, "Onshape redirected the request; redirects are not followed with credentials. Check the document link and use its original Onshape host."));
            }
            self.credentials
                .check_bytes(&response.body)
                .map_err(|mut e| {
                    e.calls = self.calls;
                    e
                })?;
            return Ok(response);
        }
        Err(self.error(
            ErrorKind::Throttle,
            "Onshape throttled the request; retry later.",
        ))
    }

    pub fn error(&self, kind: ErrorKind, message: &'static str) -> Error {
        Error {
            kind,
            message: if kind == ErrorKind::Budget {
                format!("{message} Made {} API calls.", self.calls)
            } else {
                message.into()
            },
            detail: None,
            response: None,
            calls: self.calls,
            // A stop at the call limit carries what the whole fetch is expected to need.
            estimate: (kind == ErrorKind::Budget).then_some(self.needed).flatten(),
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]
mod bearer_tests {
    use super::*;
    use crate::onshape::{fetch_authenticated, BearerToken, DocumentUrl, FetchAuth};
    use serde_json::json;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::sync::{Mutex, Once};
    use std::thread;
    use std::time::Instant;

    const TOKEN: &str = "synthetic-oauth-token_123+/=";
    const DID: &str = "111111111111111111111111";
    const VID: &str = "222222222222222222222222";
    const MID: &str = "333333333333333333333333";
    const EID: &str = "444444444444444444444444";

    struct Logs(Mutex<Vec<String>>);
    static LOGS: Logs = Logs(Mutex::new(Vec::new()));
    static INIT_LOGS: Once = Once::new();
    impl log::Log for Logs {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.target().starts_with("ureq")
        }
        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                self.0.lock().unwrap().push(record.args().to_string());
            }
        }
        fn flush(&self) {}
    }

    struct LocalNetwork {
        client: NetworkClient,
        origin: String,
    }
    impl HttpClient for LocalNetwork {
        fn send(&mut self, request: &Request) -> Result<Response> {
            self.client.send_to(request, &self.origin)
        }
    }

    /// The peer closed first. macOS then answers shutdown, setsockopt or write with EINVAL
    /// (and others with ENOTCONN).
    fn gone(error: &std::io::Error) -> bool {
        use std::io::ErrorKind as Io;
        matches!(error.kind(), Io::InvalidInput | Io::NotConnected)
    }

    /// Close after the client has read the reply. Windows resets a socket that is dropped while
    /// the peer still has data in flight, and the client then sees the reset instead of the reply.
    fn close_after_reply(mut stream: TcpStream) -> std::io::Result<()> {
        use std::io::ErrorKind as Io;
        // The client may already have closed its side: the reply was sent, so there is nothing
        // to drain.
        match stream.shutdown(Shutdown::Write) {
            Err(error) if gone(&error) => return Ok(()),
            other => other?,
        }
        match stream.set_read_timeout(Some(Duration::from_secs(5))) {
            Err(error) if gone(&error) => return Ok(()),
            other => other?,
        }
        let mut sink = [0; 1024];
        loop {
            match stream.read(&mut sink) {
                Ok(0) => return Ok(()),
                Ok(_) => {}
                Err(error) if error.kind() == Io::Interrupted => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        Io::ConnectionReset | Io::ConnectionAborted | Io::WouldBlock | Io::TimedOut
                    ) =>
                {
                    return Ok(())
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn server(replies: Vec<(u16, String)>) -> (LocalNetwork, thread::JoinHandle<()>) {
        server_wire(
            replies
                .into_iter()
                .map(|(status, body)| format!("HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nX-Echo: {TOKEN}\r\n\r\n{body}", body.len()))
                .collect(),
        )
    }

    fn server_wire(replies: Vec<String>) -> (LocalNetwork, thread::JoinHandle<()>) {
        INIT_LOGS.call_once(|| {
            log::set_logger(&LOGS).unwrap();
            log::set_max_level(log::LevelFilter::Trace);
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            for reply in replies {
                // Generous: a loaded CI runner can take many seconds to start the client.
                let deadline = Instant::now() + Duration::from_secs(60);
                let mut stream = crate::test_support::accept_blocking(&listener, deadline).unwrap();
                // macOS answers EINVAL when the peer already closed its side. The request is
                // then still buffered and the reads below end at EOF instead of blocking, so
                // the missing timeout is harmless there.
                match stream.set_read_timeout(Some(Duration::from_secs(30))) {
                    Err(error) if gone(&error) => {}
                    other => other.unwrap(),
                }
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut authorization = None;
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("authorization") {
                            authorization = Some(value.trim().to_owned());
                        }
                    }
                }
                assert_eq!(
                    authorization.as_deref(),
                    Some(format!("Bearer {TOKEN}").as_str())
                );
                // A client that already gave up has nothing left to receive; its own assertions
                // report that.
                let sent = stream.write_all(reply.as_bytes());
                match sent {
                    Err(error)
                        if gone(&error) || error.kind() == std::io::ErrorKind::BrokenPipe =>
                    {
                        continue
                    }
                    other => other.unwrap(),
                }
                close_after_reply(stream).unwrap();
            }
        });
        (
            LocalNetwork {
                client: NetworkClient::default(),
                origin,
            },
            handle,
        )
    }

    fn socket_request(
        client: &mut LocalNetwork,
        max_calls: u32,
        interval: Duration,
    ) -> Result<Response> {
        let auth = auth();
        let mut paced = Paced::new(client, interval, LastCall::default());
        let mut session = Session {
            assembly_step: false,
            origin: source().api_base(),
            client: &mut paced,
            credentials: auth.as_auth(),
            calls: 0,
            max_calls,
            auto: false,
            progress: None,
            needed: None,
        };
        session.request("GET", "/api/synthetic", "", &[])
    }

    fn wire(status: u16, headers: &str, body: &str, length: usize) -> String {
        format!("HTTP/1.1 {status} Mock\r\nContent-Length: {length}\r\nConnection: close\r\n{headers}\r\n{body}")
    }

    #[test]
    fn socket_retry_after_waits_and_retries_within_budget() {
        let (mut client, server) = server_wire(vec![
            wire(429, "Retry-After: 1\r\n", "", 0),
            wire(200, "", "{}", 2),
        ]);
        let start = Instant::now();
        let response = socket_request(&mut client, 2, Duration::from_millis(20)).unwrap();
        server.join().unwrap();
        assert_eq!(response.status, 200);
        assert!(start.elapsed() >= Duration::from_secs(1));
    }

    #[test]
    fn socket_budget_counts_calls_and_names_option_even_after_throttle() {
        for status in [200, 429] {
            let (mut client, server) = server_wire(vec![wire(status, "", "{}", 2)]);
            let auth = auth();
            let mut session = Session {
                assembly_step: false,
                origin: source().api_base(),
                client: &mut client,
                credentials: auth.as_auth(),
                calls: 0,
                max_calls: 1,
                auto: false,
                progress: None,
                needed: None,
            };
            let result = session.request("GET", "/api/synthetic", "", &[]);
            let error = if status == 200 {
                assert!(result.is_ok());
                session
                    .request("GET", "/api/synthetic", "", &[])
                    .err()
                    .unwrap()
            } else {
                result.err().unwrap()
            };
            server.join().unwrap();
            assert_eq!(error.kind, ErrorKind::Budget);
            assert_eq!(error.calls, 1);
            assert!(error.message.contains("1 API calls"));
            assert!(error.message.contains("--max-calls"));
            assert!(!error.to_string().contains(TOKEN));
        }
    }

    #[test]
    fn socket_truncated_download_retries_then_refuses_or_recovers() {
        for recover in [false, true] {
            let mut replies = vec![wire(200, "", "{", 20)];
            if recover {
                replies.push(wire(200, "", "{}", 2));
            } else {
                replies.extend([wire(200, "", "{", 20), wire(200, "", "{", 20)]);
            }
            let (mut client, server) = server_wire(replies);
            let result = socket_request(&mut client, 3, Duration::ZERO);
            server.join().unwrap();
            if recover {
                assert_eq!(result.unwrap().body, b"{}");
            } else {
                let error = result.err().unwrap();
                assert_eq!(error.kind, ErrorKind::Transport);
                assert_eq!(error.calls, 3);
                assert!(error.message.contains("after two retries"));
                assert!(error.to_string().contains("after 1 bytes"), "{error}");
                assert!(error.message.contains("check the connection"));
                assert!(!error.to_string().contains(TOKEN));
            }
        }
    }

    /// Yields one byte per read, `pause` apart, then ends the way `end` says.
    struct Slow {
        left: usize,
        pause: Duration,
        end: Option<std::io::ErrorKind>,
    }
    impl Read for Slow {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if self.left == 0 {
                return self.end.map_or(Ok(0), |kind| Err(kind.into()));
            }
            thread::sleep(self.pause);
            self.left -= 1;
            *buffer.first_mut().unwrap() = b'x';
            Ok(1)
        }
    }

    #[test]
    fn a_body_read_names_why_and_where_it_stopped() {
        use std::io::ErrorKind as Io;
        for (end, reason) in [
            (Io::TimedOut, "Onshape stopped sending data"),
            (Io::WouldBlock, "Onshape stopped sending data"),
            (Io::UnexpectedEof, "the connection closed early"),
            (Io::ConnectionReset, "the connection closed early"),
        ] {
            let slow = Slow {
                left: 3,
                pause: Duration::ZERO,
                end: Some(end),
            };
            let error = read_body(slow, Instant::now() + Duration::from_secs(60))
                .err()
                .unwrap();
            assert_eq!(error.kind, ErrorKind::Transport);
            assert_eq!(error.detail, Some(format!("{reason} after 3 bytes")));
        }
        let endless = Slow {
            left: usize::MAX,
            pause: Duration::from_millis(5),
            end: None,
        };
        let error = read_body(endless, Instant::now() + Duration::from_millis(50))
            .err()
            .unwrap();
        assert!(error
            .detail
            .unwrap()
            .starts_with("the download took too long after "));
    }

    #[test]
    fn a_download_that_keeps_arriving_outlives_the_stall_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut stream = crate::test_support::accept_blocking(&listener, deadline).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while line != "\r\n" {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
            }
            stream
                .write_all(b"HTTP/1.1 200 Mock\r\nContent-Length: 6\r\nConnection: close\r\n\r\n")
                .unwrap();
            for byte in b"[1, 2]" {
                thread::sleep(Duration::from_millis(500));
                stream.write_all(&[*byte]).unwrap();
            }
            close_after_reply(stream).unwrap();
        });
        // The reply takes three seconds in all, with half a second between its bytes.
        let client = NetworkClient::with_timeouts(Duration::from_secs(2), Duration::from_secs(60));
        let request = Request {
            origin: origin.clone(),
            method: "GET".into(),
            path: "/api/synthetic".into(),
            query: String::new(),
            headers: Default::default(),
            body: Vec::new(),
        };
        let response = client.send_to(&request, &origin).unwrap();
        server.join().unwrap();
        assert_eq!(response.body, b"[1, 2]");
    }

    #[test]
    fn socket_truncated_download_respects_call_budget() {
        let (mut client, server) = server_wire(vec![wire(200, "", "{", 20)]);
        let error = socket_request(&mut client, 1, Duration::ZERO)
            .err()
            .unwrap();
        server.join().unwrap();
        assert_eq!(error.kind, ErrorKind::Budget);
        assert_eq!(error.calls, 1);
        assert!(error.message.contains("--max-calls"));
    }

    fn source() -> DocumentUrl {
        DocumentUrl::parse(
            &format!("https://cad.onshape.com/documents/{DID}/v/{VID}/e/{EID}"),
            None,
        )
        .unwrap()
    }

    fn auth() -> FetchAuth {
        FetchAuth::Bearer(BearerToken::new(TOKEN.into()).unwrap())
    }

    #[test]
    fn bearer_header_and_denied_errors_are_safe_in_logs_and_reports() {
        for status in [401, 403] {
            let dir = tempfile::tempdir().unwrap();
            let (mut client, server) = server(vec![(status, json!({"error": TOKEN}).to_string())]);
            let result = fetch_authenticated(
                &mut client,
                &auth(),
                &source(),
                &dir.path().join("output.onshape-bundle"),
                &dir.path().join("cache"),
                5,
            );
            server.join().unwrap();
            let error = result.as_ref().err().unwrap();
            assert_eq!(error.kind, ErrorKind::Auth);
            assert_eq!(error.calls, 1);
            if status == 403 {
                assert!(error.message.contains(crate::onshape::NO_ACCESS));
            } else {
                assert!(error.message.contains("wrong, expired, or lacks access"));
                assert!(error.message.contains("fresh token with read access"));
                assert!(error
                    .message
                    .contains("replace the token file or DUTCHMAN_ONSHAPE_BEARER_TOKEN"));
            }
            for text in [
                error.to_string(),
                format!("{error:?}"),
                crate::json::onshape_fetch(&result).to_string(),
                format!("{:?}", auth()),
            ] {
                assert!(!text.contains(TOKEN));
            }
        }
        assert!(LOGS
            .0
            .lock()
            .unwrap()
            .iter()
            .all(|line| !line.contains(TOKEN)));
    }

    #[test]
    fn an_onshape_request_is_in_the_activity_log_by_host_only() {
        use dutchman_core::activity;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join(activity::FILE_NAME);
        let (mut client, server) = server(vec![(401, json!({"error": "denied"}).to_string())]);
        let result = activity::with_log(Some(log.clone()), || {
            fetch_authenticated(
                &mut client,
                &auth(),
                &source(),
                &dir.path().join("output.onshape-bundle"),
                &dir.path().join("cache"),
                5,
            )
        });
        server.join().unwrap();
        assert_eq!(result.err().unwrap().kind, ErrorKind::Auth);
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(
            text.ends_with(" network request: 127.0.0.1 to fetch an Onshape design\n"),
            "{text}"
        );
        let details = text.split_once(' ').unwrap().1;
        for private in [TOKEN, DID, VID, EID, "/api", "http"] {
            assert!(!details.contains(private), "{private} in {text}");
        }
        assert_eq!(
            purpose("/api/v10/users/sessioninfo"),
            "check the Onshape connection"
        );
    }

    #[test]
    fn echoed_bearer_is_refused_before_writing_cache_or_bundle() {
        // Include an escaped JSON spelling, which must be caught after JSON decoding too.
        for body in [
            json!({"microversion": TOKEN}).to_string(),
            format!("{{\"microversion\":\"{}\"}}", TOKEN.replace('s', "\\u0073")),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let output = dir.path().join("output.onshape-bundle");
            let (mut client, server) = server(vec![(200, body)]);
            let result = fetch_authenticated(
                &mut client,
                &auth(),
                &source(),
                &output,
                &dir.path().join("cache"),
                5,
            );
            server.join().unwrap();
            assert_eq!(result.as_ref().err().unwrap().kind, ErrorKind::Privacy);
            assert!(!output.exists());
            assert!(!crate::json::onshape_fetch(&result)
                .to_string()
                .contains(TOKEN));
        }
    }

    #[test]
    fn bearer_in_output_path_or_cached_request_identifier_is_never_reported_or_sent() {
        let dir = tempfile::tempdir().unwrap();
        let token = "synthetic-cached-token";
        let auth = FetchAuth::Bearer(BearerToken::new(token.into()).unwrap());
        let mut client = NetworkClient::default();
        let result = fetch_authenticated(
            &mut client,
            &auth,
            &source(),
            &dir.path().join(token),
            &dir.path().join("cache"),
            0,
        );
        assert_eq!(result.as_ref().err().unwrap().kind, ErrorKind::Privacy);
        assert!(!crate::json::onshape_fetch(&result)
            .to_string()
            .contains(token));
        let mut session = Session {
            assembly_step: false,
            origin: source().api_base(),
            client: &mut client,
            credentials: auth.as_auth(),
            calls: 0,
            max_calls: 0,
            auto: false,
            progress: None,
            needed: None,
        };
        for (path, query, body) in [
            (format!("/api/{token}"), String::new(), Vec::new()),
            ("/api".into(), format!("id={token}"), Vec::new()),
            ("/api".into(), String::new(), token.as_bytes().to_vec()),
        ] {
            let result = session.request("GET", &path, &query, &body);
            let error = result.err().unwrap();
            assert_eq!(error.kind, ErrorKind::Privacy);
            assert_eq!(error.calls, 0);
            assert!(!error.to_string().contains(token));
        }
    }

    #[test]
    fn bearer_fetch_success_and_cache_never_store_token() {
        let dir = tempfile::tempdir().unwrap();
        let replies = [
            // Assembly tabs do not have Part Studio features. The initial probe
            // must fall back to resolving the microversion and listing tabs.
            (404, json!({})),
            (200, json!({"microversion": MID})),
            (200, json!({"name": "Synthetic assembly"})),
            (
                200,
                json!([{"id": EID, "elementType": "ASSEMBLY", "name": "Synthetic tab"}]),
            ),
            (
                200,
                json!({"rootAssembly": {"instances": [], "occurrences": []}}),
            ),
            (200, json!({"features": []})),
        ];
        let (mut client, server) = server(
            replies
                .into_iter()
                .map(|(status, body)| (status, body.to_string()))
                .collect(),
        );
        let output = dir.path().join("output.onshape-bundle");
        let cache = dir.path().join("cache");
        let result = fetch_authenticated(&mut client, &auth(), &source(), &output, &cache, 6);
        server.join().unwrap();
        assert_eq!(result.as_ref().unwrap().calls, 6);
        assert!(!crate::json::onshape_fetch(&result)
            .to_string()
            .contains(TOKEN));
        let mut archive = zip::ZipArchive::new(std::fs::File::open(output).unwrap()).unwrap();
        for index in 0..archive.len() {
            let mut text = String::new();
            archive
                .by_index(index)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            assert!(!text.contains(TOKEN));
            assert!(!text.contains("Authorization"));
        }
        fn check_cache(path: &std::path::Path) {
            for entry in std::fs::read_dir(path).unwrap() {
                let path = entry.unwrap().path();
                assert!(!path.to_string_lossy().contains(TOKEN));
                if path.is_dir() {
                    check_cache(&path);
                } else {
                    assert!(!String::from_utf8_lossy(&std::fs::read(path).unwrap()).contains(TOKEN));
                }
            }
        }
        check_cache(&cache);
        let cached = fetch_authenticated(
            &mut client,
            &auth(),
            &source(),
            &dir.path().join("cached.onshape-bundle"),
            &cache,
            0,
        )
        .unwrap();
        assert_eq!(cached.calls, 0);
        assert!(LOGS
            .0
            .lock()
            .unwrap()
            .iter()
            .all(|line| !line.contains(TOKEN)));
    }
}
