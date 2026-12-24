//! Alpha: TS `loadRemoteControlHost` (0.3.358), for a program that serves a
//! computer's folders over Remote Control itself.

use futures::future::BoxFuture;
use futures::stream::{BoxStream, StreamExt};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex, OnceLock};

/// TS `RemoteControlHost`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RemoteControlHost {
    /// TS `environmentCalls`.
    pub environment_calls: EnvironmentCalls,
}

/// TS `loadRemoteControlHost`.
pub async fn load_remote_control_host() -> RemoteControlHost {
    RemoteControlHost::default()
}

/// TS `EnvironmentCall`.
#[derive(Debug, Clone, PartialEq)]
pub struct EnvironmentCall {
    /// `GET`, `POST` or `DELETE`.
    pub method: &'static str,
    pub path: String,
    pub body: Option<Value>,
}

/// TS `$u`'s error: an id with a character a path cannot hold.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Invalid {0}: contains unsafe characters")]
pub struct UnsafeIdError(pub &'static str);

/// TS `HR`.
fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// TS `$u`.
fn safe<'a>(id: &'a str, what: &'static str) -> Result<&'a str, UnsafeIdError> {
    is_safe_id(id).then_some(id).ok_or(UnsafeIdError(what))
}

fn call(method: &'static str, path: String, body: Option<Value>) -> EnvironmentCall {
    EnvironmentCall { method, path, body }
}

/// TS `EnvironmentCalls` (`F_t`): the Environments API request each call
/// makes. An id with a character outside `[A-Za-z0-9_-]` is refused.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnvironmentCalls;

type CallResult = Result<EnvironmentCall, UnsafeIdError>;

impl EnvironmentCalls {
    fn environment(id: &str) -> Result<&str, UnsafeIdError> {
        safe(id, "environmentId")
    }
    fn work(environment_id: &str, work_id: &str) -> Result<String, UnsafeIdError> {
        Ok(format!(
            "/v1/environments/{}/work/{}",
            Self::environment(environment_id)?,
            safe(work_id, "workId")?
        ))
    }
    fn host_requests(environment_id: &str) -> Result<String, UnsafeIdError> {
        Ok(format!(
            "/v1/code/environments/{}/host_requests",
            Self::environment(environment_id)?
        ))
    }
    pub fn register(&self, body: Value) -> EnvironmentCall {
        call("POST", "/v1/environments/bridge".into(), Some(body))
    }
    pub fn deregister(&self, environment_id: &str) -> CallResult {
        Ok(call(
            "DELETE",
            format!(
                "/v1/environments/bridge/{}",
                Self::environment(environment_id)?
            ),
            None,
        ))
    }
    pub fn mark_offline(&self, environment_id: &str) -> CallResult {
        Ok(call(
            "POST",
            format!(
                "/v1/environments/bridge/{}/offline",
                Self::environment(environment_id)?
            ),
            None,
        ))
    }
    pub fn poll_for_work(&self, environment_id: &str) -> CallResult {
        Ok(call(
            "GET",
            format!(
                "/v1/environments/{}/work/poll",
                Self::environment(environment_id)?
            ),
            None,
        ))
    }
    pub fn acknowledge_work(&self, environment_id: &str, work_id: &str) -> CallResult {
        Ok(call(
            "POST",
            format!("{}/ack", Self::work(environment_id, work_id)?),
            Some(json!({})),
        ))
    }
    pub fn stop_work(&self, environment_id: &str, work_id: &str, force: bool) -> CallResult {
        Ok(call(
            "POST",
            format!("{}/stop", Self::work(environment_id, work_id)?),
            Some(json!({"force": force})),
        ))
    }
    pub fn reconnect_session(&self, environment_id: &str, session_id: &str) -> CallResult {
        let path = format!(
            "/v1/environments/{}/bridge/reconnect",
            Self::environment(environment_id)?
        );
        Ok(call(
            "POST",
            path,
            Some(json!({"session_id": safe(session_id, "sessionId")?})),
        ))
    }
    pub fn refuse_tool_host(&self, session_id: &str, work_id: &str, code: &str) -> CallResult {
        let session = safe(session_id, "sessionId")?;
        // TS `xse`: a `session_` id is spelled `cse_` here.
        let session = match session.strip_prefix("session_") {
            Some(rest) => format!("cse_{rest}"),
            None => session.to_string(),
        };
        let body = json!({"work_id": safe(work_id, "workId")?, "code": code});
        Ok(call(
            "POST",
            format!("/v1/code/sessions/{session}/tool_hosts/refuse"),
            Some(body),
        ))
    }
    pub fn poll_host_requests(&self, environment_id: &str) -> CallResult {
        Ok(call("GET", Self::host_requests(environment_id)?, None))
    }
    pub fn answer_host_request(
        &self,
        environment_id: &str,
        request_id: &str,
        answer: Value,
    ) -> CallResult {
        let path = format!(
            "{}/{}/result",
            Self::host_requests(environment_id)?,
            safe(request_id, "requestId")?
        );
        Ok(call("POST", path, Some(answer)))
    }
}

/// TS `FolderOffer.toolHost`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderToolHost {
    Advertise {
        cli_version: String,
        platform: String,
    },
    /// `blocker` says why the folder is not offered.
    Withdraw {
        blocker: Option<String>,
    },
    Unknown,
}

/// TS `FolderOffer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderOffer {
    /// The registration names an environment of an earlier one.
    pub is_reused: bool,
    pub tool_host: FolderToolHost,
    /// The folder takes tool calls, but no session starts in it.
    pub is_tool_host_only: bool,
    pub directory_browse: Option<bool>,
}

impl RemoteControlHost {
    /// TS `folderOfferMetadata` (`B_t`): the registration metadata for a
    /// folder. A reused registration also clears what it does not set.
    pub fn folder_offer_metadata(&self, offer: &FolderOffer) -> indexmap::IndexMap<String, String> {
        let mut fields: Vec<(&str, Option<String>)> = Vec::new();
        let advert = match &offer.tool_host {
            FolderToolHost::Advertise {
                cli_version,
                platform,
            } => Some((cli_version, platform)),
            _ => None,
        };
        if offer.tool_host != FolderToolHost::Unknown {
            fields.push(("tool_host", advert.map(|_| "2".to_string())));
            fields.push(("tool_host_cc_version", advert.map(|(v, _)| v.clone())));
            fields.push(("tool_host_platform", advert.map(|(_, p)| p.clone())));
            fields.push((
                "tool_host_only",
                advert
                    .filter(|_| offer.is_tool_host_only)
                    .map(|_| "1".to_string()),
            ));
            let blocker = match &offer.tool_host {
                FolderToolHost::Withdraw { blocker } => blocker.clone(),
                _ => None,
            };
            fields.push(("tool_host_blocker", blocker));
        }
        if let Some(browse) = offer.directory_browse {
            fields.push(("dir_browse", browse.then(|| "1".to_string())));
        }
        fields
            .into_iter()
            .filter(|(_, v)| v.is_some() || offer.is_reused)
            .map(|(k, v)| (k.to_string(), v.unwrap_or_default()))
            .collect()
    }

    /// TS `isWorkItem` (`H_t`): whether a non-empty answer to a work poll
    /// came from the server, and not from a proxy in its place.
    pub fn is_work_item(&self, data: &Value) -> bool {
        data.get("id").is_some_and(Value::is_string)
            && data.get("data").is_some_and(Value::is_object)
    }

    /// TS `hostRequestsOf` (`$_t`).
    pub fn host_requests_of(&self, data: &Value) -> Vec<Map<String, Value>> {
        match data.get("requests") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|i| i.as_object().cloned())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// TS `decodeWorkSecret` (`W_t`). The error's message holds nothing of
    /// the secret.
    pub fn decode_work_secret(&self, secret: &str) -> Result<WorkSecret, WorkSecretShapeError> {
        let text = String::from_utf8_lossy(&base64url_decode(secret)).into_owned();
        let Some(value) = crate::sessions::js::json_parse(&text) else {
            return Err(WorkSecretShapeError::SecretDidNotDecode);
        };
        let Some(doc) = value.as_object() else {
            return Err(WorkSecretShapeError::UnsupportedVersion);
        };
        if doc.get("version") != Some(&json!(1)) {
            return Err(WorkSecretShapeError::UnsupportedVersion);
        }
        let Some(token) = doc
            .get("session_ingress_token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
        else {
            return Err(WorkSecretShapeError::MissingSessionIngressToken);
        };
        if !doc.get("api_base_url").is_some_and(Value::is_string) {
            return Err(WorkSecretShapeError::MissingApiBaseUrl);
        }
        Ok(WorkSecret {
            session_ingress_token: token.to_string(),
            worktree: doc.get("worktree").and_then(Value::as_bool),
            subdirectory: doc.get("subdirectory").cloned(),
        })
    }

    /// TS `createSessionsWatch` (`U_t`).
    pub fn create_sessions_watch(&self, deps: SessionsWatchDeps) -> SessionsWatch {
        SessionsWatch::new(deps)
    }
}

/// Node's lenient `Buffer.from(text, "base64url")`: both alphabets, other
/// characters skipped, stopping at `=`.
fn base64url_decode(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}

/// TS `decodeWorkSecret`'s answer.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkSecret {
    pub session_ingress_token: String,
    pub worktree: Option<bool>,
    /// As sent: untrusted.
    pub subdirectory: Option<Value>,
}

/// TS `WorkSecretShapeError`; `verdict` is the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WorkSecretShapeError {
    #[error("Work secret is not valid JSON")]
    SecretDidNotDecode,
    #[error("Unsupported work secret version")]
    UnsupportedVersion,
    #[error("Invalid work secret: missing or empty session_ingress_token")]
    MissingSessionIngressToken,
    #[error("Invalid work secret: missing api_base_url")]
    MissingApiBaseUrl,
}

// ---------------------------------------------------------------------------
// The sessions watch (TS `U_t`)
// ---------------------------------------------------------------------------

/// TS `SessionsWatchState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionsWatchState {
    Off,
    Connecting,
    Connected,
    Backoff,
    Parked,
}

impl SessionsWatchState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Backoff => "backoff",
            Self::Parked => "parked",
        }
    }
}

/// TS `SessionsWatchEnd`: what ended an attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionsWatchEnd {
    Closed,
    ClosedBeforeSync,
    ConnectTimeout,
    Silent,
    Slept,
    NoSync,
    NotOffered,
    Auth,
    TokenExpired,
    RateLimited,
    HttpRetryable,
    Network,
    HttpUnexpected,
    ResumeTokenUnusable,
    NotEventStream,
    OversizedFrame,
}

impl SessionsWatchEnd {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::ClosedBeforeSync => "closed_before_sync",
            Self::ConnectTimeout => "connect_timeout",
            Self::Silent => "silent",
            Self::Slept => "slept",
            Self::NoSync => "no_sync",
            Self::NotOffered => "not_offered",
            Self::Auth => "auth",
            Self::TokenExpired => "token_expired",
            Self::RateLimited => "rate_limited",
            Self::HttpRetryable => "http_retryable",
            Self::Network => "network",
            Self::HttpUnexpected => "http_unexpected",
            Self::ResumeTokenUnusable => "resume_token_unusable",
            Self::NotEventStream => "not_event_stream",
            Self::OversizedFrame => "oversized_frame",
        }
    }
}

/// TS `SessionsWatchFrame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionsWatchFrame {
    pub session_id: String,
    pub environment_id: Option<String>,
    pub archived: bool,
    pub active: bool,
    pub last_event_at: Option<String>,
    /// Changes when something happened in the session; the same on a frame
    /// that only repeats or renames it.
    pub fingerprint: String,
    /// The session's standing request to use a folder: its environment and
    /// when it asked.
    pub tool_host_request: Option<(String, String)>,
    /// When the session last found only computers that wait for their
    /// owner's answer, and those folders' environments.
    pub tool_host_wanted: Option<(String, Vec<String>)>,
}

/// TS `SessionsWatchTiming`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SessionsWatchTiming {
    pub backoff_min_ms: f64,
    pub reconnect_spread_ms: f64,
    pub auth_retry_ms: f64,
    /// How soon the resume token may be read again after a read that
    /// brought none.
    pub failed_mint_ms: f64,
    /// After this many endings that a retry cannot cure, with no connection
    /// in between, the watch parks.
    pub unexpected_endings: u32,
}

impl Default for SessionsWatchTiming {
    fn default() -> Self {
        Self {
            backoff_min_ms: 15_000.0,
            reconnect_spread_ms: 20_000.0,
            auth_retry_ms: 900_000.0,
            failed_mint_ms: f64::INFINITY,
            unexpected_endings: 3,
        }
    }
}

/// TS `AbortSignal` for the watch's API calls.
#[derive(Debug, Clone)]
pub struct AbortSignal(tokio::sync::watch::Receiver<bool>);

impl AbortSignal {
    pub fn is_aborted(&self) -> bool {
        *self.0.borrow()
    }
    /// Resolves once aborted.
    pub async fn aborted(&mut self) {
        let _ = self.0.wait_for(|aborted| *aborted).await;
    }
}

/// TS `mintResumeToken`'s answer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MintAnswer {
    pub status: u16,
    pub resume_token: Option<String>,
    pub retry_after_ms: Option<f64>,
}

/// TS `open`'s answer. `body` is set on a 200 event stream only; dropping
/// it closes it.
#[derive(Default)]
pub struct OpenAnswer {
    pub status: u16,
    pub retry_after_ms: Option<f64>,
    pub body: Option<BoxStream<'static, std::io::Result<Vec<u8>>>>,
    /// The server answered that it sends `host_requests` notices on this
    /// connection (`X-Ccr-Notices` lists `host_requests`).
    pub host_requests_notices: bool,
}

pub type ApiError = Box<dyn std::error::Error + Send + Sync>;

/// TS `SessionsWatchApi`.
pub trait SessionsWatchApi: Send + Sync {
    /// `GET /v1/code/sessions?limit=1`, for the resume token a connect must
    /// present; the list is discarded.
    fn mint_resume_token(
        &self,
        access_token: String,
        signal: AbortSignal,
    ) -> BoxFuture<'static, Result<MintAnswer, ApiError>>;
    /// `GET /v1/code/sessions/watch`: for `only_session_id` alone, or else
    /// for every session and `host_requests` notices too.
    fn open(
        &self,
        access_token: String,
        resume_token: String,
        signal: AbortSignal,
        only_session_id: Option<String>,
    ) -> BoxFuture<'static, Result<OpenAnswer, ApiError>>;
}

/// Cancels a [`SessionsWatchClock::set_timeout`] timer.
pub type CancelTimer = Box<dyn FnOnce() + Send>;

/// TS `SessionsWatchDeps.clock`.
pub trait SessionsWatchClock: Send + Sync {
    fn now(&self) -> f64;
    fn monotonic_now(&self) -> f64;
    /// Runs `f` after `ms` (TS passes `{unref: true}`), never before
    /// returning: the watch holds its lock while it sets a timer.
    fn set_timeout(&self, f: Box<dyn FnOnce() + Send>, ms: f64) -> CancelTimer;
}

/// TS `SessionsWatchDeps`' callbacks.
pub trait SessionsWatchListener: Send + Sync {
    /// The account's login, refreshed by its owner when it has expired.
    fn get_access_token(&self) -> BoxFuture<'static, Option<String>>;
    fn log(&self, line: &str, error: bool);
    /// A listener or the watch itself failed (panicked).
    fn on_listener_error(&self, error: String);
    fn on_frame(&self, frame: SessionsWatchFrame);
    /// Someone is browsing the folders of the host that serves
    /// `environment_id`. Repeats while they wait.
    fn on_host_requests_notice(&self, environment_id: String);
    /// At each connection the server accepts: whether its answer said it
    /// sends browse notices.
    fn on_notice_offer(&self, offered: bool);
    /// A frame that should have been usable failed validation.
    fn on_dropped_frame(&self);
    /// `end` is what ended the previous attempt, when one did.
    fn on_state_change(&self, to: SessionsWatchState, end: Option<SessionsWatchEnd>);
}

/// TS `SessionsWatchDeps`.
pub struct SessionsWatchDeps {
    pub api: Arc<dyn SessionsWatchApi>,
    pub clock: Arc<dyn SessionsWatchClock>,
    /// In [0, 1).
    pub random: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub timing: Option<SessionsWatchTiming>,
    pub listener: Arc<dyn SessionsWatchListener>,
}

// TS constants.
const RECONNECT_CAP_MS: f64 = 60_000.0;
const SILENCE_MS: f64 = 45_000.0;
const WATCHDOG_MS: f64 = 15_000.0;
const NO_SYNC_MIN_MS: f64 = 360_000.0;
const NO_SYNC_MAX_MS: f64 = 540_000.0;
const RESUME_TOKEN_TTL_MS: f64 = 210_000.0;
const MINT_GAP_MS: f64 = 30_000.0;
const STABLE_MS: f64 = 30_000.0;
const PARKED_MS: f64 = 3_600_000.0;
const RATE_LIMITED_MS: f64 = 30_000.0;
const RETRY_AFTER_CAP_MS: f64 = 600_000.0;
const FRAME_LIMIT: usize = 3 * 1024 * 1024;

/// TS `Kle`.
fn usable_token(token: &str) -> bool {
    (1..=4096).contains(&token.len()) && token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

#[derive(Clone, Copy)]
struct Stamp {
    wall: f64,
    monotonic: f64,
}

/// A listener call, made once the state lock is released.
enum Event {
    Log(String, bool),
    State(SessionsWatchState, Option<SessionsWatchEnd>),
    Frame(SessionsWatchFrame),
    Notice(String),
    NoticeOffer(bool),
    Dropped,
}

struct Inner {
    state: SessionsWatchState,
    generation: u64,
    abort: Option<tokio::sync::watch::Sender<bool>>,
    watchdog: Option<CancelTimer>,
    next: Option<CancelTimer>,
    resume: Option<(String, f64)>,
    last_byte: Stamp,
    last_sync: Stamp,
    next_mint: f64,
    connected_at: Option<f64>,
    no_sync_ms: f64,
    attempts: i32,
    unexpected: u32,
    events: Vec<Event>,
}

struct Shared {
    deps: SessionsWatchDeps,
    timing: SessionsWatchTiming,
    inner: Mutex<Inner>,
}

/// TS `SessionsWatch`.
#[derive(Clone)]
pub struct SessionsWatch(Arc<Shared>);

impl SessionsWatch {
    fn new(deps: SessionsWatchDeps) -> Self {
        let zero = Stamp {
            wall: 0.0,
            monotonic: 0.0,
        };
        Self(Arc::new(Shared {
            timing: deps.timing.unwrap_or_default(),
            deps,
            inner: Mutex::new(Inner {
                state: SessionsWatchState::Off,
                generation: 0,
                abort: None,
                watchdog: None,
                next: None,
                resume: None,
                last_byte: zero,
                last_sync: zero,
                next_mint: f64::NEG_INFINITY,
                connected_at: None,
                no_sync_ms: NO_SYNC_MIN_MS,
                attempts: 0,
                unexpected: 0,
                events: Vec::new(),
            }),
        }))
    }

    pub fn start(&self) {
        let shared = &self.0;
        let off = shared.lock().state == SessionsWatchState::Off;
        if off {
            Shared::attempt(shared, false);
        }
    }

    pub fn stop(&self) {
        let mut inner = self.0.lock();
        inner.cancel();
        self.0.change(&mut inner, SessionsWatchState::Off, None);
        drop(inner);
        self.0.flush();
    }

    pub fn state(&self) -> SessionsWatchState {
        self.0.lock().state
    }

    /// Whether a connection made now would be told what it missed.
    pub fn can_resume(&self) -> bool {
        let inner = self.0.lock();
        self.0.can_resume(&inner)
    }

    /// By the wall clock.
    pub fn last_byte_at(&self) -> f64 {
        self.0.lock().last_byte.wall
    }
}

impl Inner {
    /// TS `A`.
    fn cancel(&mut self) {
        self.generation += 1;
        if let Some(abort) = self.abort.take() {
            let _ = abort.send(true);
        }
        for timer in [self.watchdog.take(), self.next.take()]
            .into_iter()
            .flatten()
        {
            timer();
        }
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stamp(&self) -> Stamp {
        Stamp {
            wall: self.deps.clock.now(),
            monotonic: self.deps.clock.monotonic_now(),
        }
    }

    /// TS `S`.
    fn since(&self, stamp: Stamp) -> f64 {
        (self.deps.clock.now() - stamp.wall).max(self.deps.clock.monotonic_now() - stamp.monotonic)
    }

    fn random(&self) -> f64 {
        (self.deps.random)()
    }

    fn log(&self, inner: &mut Inner, line: String) {
        inner.events.push(Event::Log(line, false));
    }

    /// TS `C`.
    fn change(&self, inner: &mut Inner, to: SessionsWatchState, end: Option<SessionsWatchEnd>) {
        if to != inner.state {
            let after = end
                .map(|e| format!(" after {}", e.as_str()))
                .unwrap_or_default();
            self.log(
                inner,
                format!(
                    "[bridge:watch] {} -> {}{after}",
                    inner.state.as_str(),
                    to.as_str()
                ),
            );
            inner.state = to;
            inner.events.push(Event::State(to, end));
        }
    }

    /// TS `R`: the queued listener calls, each guarded.
    fn flush(&self) {
        let events = std::mem::take(&mut self.lock().events);
        let listener = &self.deps.listener;
        for event in events {
            let call = std::panic::AssertUnwindSafe(|| match event {
                Event::Log(line, error) => listener.log(&line, error),
                Event::State(to, end) => listener.on_state_change(to, end),
                Event::Frame(frame) => listener.on_frame(frame),
                Event::Notice(id) => listener.on_host_requests_notice(id),
                Event::NoticeOffer(offered) => listener.on_notice_offer(offered),
                Event::Dropped => listener.on_dropped_frame(),
            });
            if let Err(panic) = std::panic::catch_unwind(call) {
                let text = panic
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                listener.on_listener_error(text);
            }
        }
    }

    /// TS `M`.
    fn can_resume(&self, inner: &Inner) -> bool {
        let age = inner
            .resume
            .as_ref()
            .map_or(f64::INFINITY, |(_, at)| self.deps.clock.now() - at);
        (0.0..RESUME_TOKEN_TTL_MS).contains(&age)
    }

    /// TS `x`: the next attempt in `ms`.
    fn schedule(self: &Arc<Self>, inner: &mut Inner, ms: f64) {
        let ms = if ms.is_finite() { ms } else { RECONNECT_CAP_MS };
        self.log(
            inner,
            format!("[bridge:watch] next attempt in {}s", js_round(ms / 1000.0)),
        );
        let due = self.deps.clock.now() + ms;
        let me = Arc::downgrade(self);
        inner.next = Some(self.deps.clock.set_timeout(
            Box::new(move || {
                if let Some(me) = me.upgrade() {
                    let slept = me.deps.clock.now() - due > 2.0 * SILENCE_MS;
                    Shared::attempt(&me, slept);
                }
            }),
            ms,
        ));
    }

    /// TS `w`: a new attempt.
    fn attempt(self: &Arc<Self>, slept: bool) {
        let mut inner = self.lock();
        inner.cancel();
        let generation = inner.generation;
        let (abort, signal) = tokio::sync::watch::channel(false);
        inner.abort = Some(abort);
        let now = self.stamp();
        inner.last_byte = now;
        inner.last_sync = now;
        inner.no_sync_ms = NO_SYNC_MIN_MS + self.random() * (NO_SYNC_MAX_MS - NO_SYNC_MIN_MS);
        self.watchdog(&mut inner, generation);
        self.change(
            &mut inner,
            SessionsWatchState::Connecting,
            slept.then_some(SessionsWatchEnd::Slept),
        );
        drop(inner);
        self.flush();
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let end = match me.connect(generation, AbortSignal(signal)).await {
                Ok(end) => end,
                Err(error) => {
                    let mut inner = me.lock();
                    if inner.generation == generation {
                        let _ = error;
                        inner.events.push(Event::Log(
                            "[bridge:watch] attempt threw Error ".into(),
                            true,
                        ));
                    }
                    drop(inner);
                    me.flush();
                    (SessionsWatchEnd::Network, None)
                }
            };
            let mut inner = me.lock();
            if inner.generation == generation {
                me.ended(&mut inner, end.0, end.1);
            }
            drop(inner);
            me.flush();
        });
    }

    /// TS `D`: every 15 s, end an attempt that went silent, slept or never synced.
    fn watchdog(self: &Arc<Self>, inner: &mut Inner, generation: u64) {
        let me = Arc::downgrade(self);
        inner.watchdog = Some(self.deps.clock.set_timeout(
            Box::new(move || {
                let Some(me) = me.upgrade() else { return };
                let mut inner = me.lock();
                if inner.generation != generation {
                    return;
                }
                let silence = me.since(inner.last_byte);
                if silence > 2.0 * SILENCE_MS {
                    me.ended(&mut inner, SessionsWatchEnd::Slept, None);
                } else if silence > SILENCE_MS {
                    let end = if inner.state == SessionsWatchState::Connected {
                        SessionsWatchEnd::Silent
                    } else {
                        SessionsWatchEnd::ConnectTimeout
                    };
                    me.ended(&mut inner, end, None);
                } else if me.since(inner.last_sync) > inner.no_sync_ms {
                    me.ended(&mut inner, SessionsWatchEnd::NoSync, None);
                } else {
                    me.watchdog(&mut inner, generation);
                }
                drop(inner);
                me.flush();
            }),
            WATCHDOG_MS,
        ));
    }

    /// TS `O`: one connection; what ended it, with a `Retry-After`.
    async fn connect(
        self: &Arc<Self>,
        generation: u64,
        mut signal: AbortSignal,
    ) -> Result<(SessionsWatchEnd, Option<f64>), ApiError> {
        use SessionsWatchEnd::*;
        let current = |me: &Self| me.lock().generation == generation;
        let token = self.deps.listener.get_access_token().await;
        if !current(self) {
            return Ok((Network, None));
        }
        let Some(token) = token.filter(|t| !t.is_empty()) else {
            return Ok((Auth, None));
        };
        let resumable = {
            let inner = self.lock();
            self.can_resume(&inner)
        };
        if !resumable {
            let wait = self.lock().next_mint - self.deps.clock.monotonic_now();
            if wait > 0.0 {
                let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                let cancel = self.deps.clock.set_timeout(
                    Box::new(move || {
                        let _ = tx.send(());
                    }),
                    wait,
                );
                let mut aborted = signal.clone();
                tokio::select! {
                    _ = rx => {}
                    _ = aborted.aborted() => cancel(),
                }
            }
            {
                let mut inner = self.lock();
                if inner.generation != generation {
                    return Ok((Network, None));
                }
                inner.last_byte = self.stamp();
                inner.resume = None;
                inner.next_mint =
                    self.deps.clock.monotonic_now() + MINT_GAP_MS * (1.0 + 0.5 * self.random());
            }
            let minted = self
                .deps
                .api
                .mint_resume_token(token.clone(), signal.clone())
                .await;
            if !matches!(&minted, Ok(m) if m.status == 200) {
                let mut inner = self.lock();
                let failed = self.deps.clock.monotonic_now() + self.timing.failed_mint_ms;
                inner.next_mint = inner.next_mint.min(failed);
            }
            let minted = minted?;
            if !current(self) {
                return Ok((Network, None));
            }
            if minted.status != 200 {
                return Ok(match minted.status {
                    404 | 410 => (HttpUnexpected, None),
                    status => by_status(status, minted.retry_after_ms),
                });
            }
            let Some(resume) = minted.resume_token.filter(|t| usable_token(t)) else {
                return Ok((ResumeTokenUnusable, None));
            };
            self.lock().resume = Some((resume, self.deps.clock.now()));
        }
        let Some((resume, minted_at)) = self.lock().resume.clone() else {
            return Ok((Network, None));
        };
        let opened = self
            .deps
            .api
            .open(token, resume, signal.clone(), None)
            .await?;
        if !current(self) {
            return Ok((Network, None));
        }
        if opened.status != 200 {
            return Ok(
                if opened.status == 410 && self.deps.clock.now() - minted_at < 30_000.0 {
                    (HttpUnexpected, None)
                } else {
                    by_status(opened.status, opened.retry_after_ms)
                },
            );
        }
        let Some(mut body) = opened.body else {
            return Ok((NotEventStream, None));
        };
        self.lock()
            .events
            .push(Event::NoticeOffer(opened.host_requests_notices));
        self.flush();
        // TS `T`: read the event stream until it ends.
        let mut parser = SseParser::default();
        loop {
            let chunk = tokio::select! {
                chunk = body.next() => chunk,
                _ = signal.aborted() => return Ok((Closed, None)),
            };
            let chunk = match chunk {
                Some(Ok(chunk)) => chunk,
                Some(Err(_)) => return Ok((Network, None)),
                None => return Ok((Closed, None)),
            };
            let mut inner = self.lock();
            if inner.generation != generation {
                continue;
            }
            inner.last_byte = self.stamp();
            let mut oversized = false;
            for event in parser.push(&chunk, FRAME_LIMIT) {
                match event {
                    SseEvent::TooLarge => {
                        oversized = true;
                        break;
                    }
                    SseEvent::Comment(_) => {}
                    SseEvent::Event { data, event, id } => {
                        let Some(data) = data.filter(|d| !d.is_empty()) else {
                            continue;
                        };
                        match event.as_deref() {
                            Some("sync") => self.synced(&mut inner, id),
                            Some("added" | "changed") => inner.events.push(frame(&data)),
                            Some("notice") => {
                                if let Some(event) = notice(&data) {
                                    inner.events.push(event);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            drop(inner);
            self.flush();
            if oversized {
                return Ok((OversizedFrame, None));
            }
        }
    }

    /// TS `I`.
    fn synced(&self, inner: &mut Inner, id: Option<String>) {
        let Some(id) = id.filter(|id| usable_token(id)) else {
            inner.events.push(Event::Dropped);
            return;
        };
        inner.last_sync = self.stamp();
        inner.resume = Some((id, inner.last_sync.wall));
        if inner.state != SessionsWatchState::Connected {
            inner.connected_at = Some(self.deps.clock.monotonic_now());
            inner.unexpected = 0;
            self.change(inner, SessionsWatchState::Connected, None);
        }
    }

    /// TS `Y`: an attempt ended.
    fn ended(
        self: &Arc<Self>,
        inner: &mut Inner,
        end: SessionsWatchEnd,
        retry_after_ms: Option<f64>,
    ) {
        use SessionsWatchEnd::*;
        let up_for = inner
            .connected_at
            .filter(|_| inner.state == SessionsWatchState::Connected)
            .map(|at| self.deps.clock.monotonic_now() - at);
        let end =
            if matches!(end, Closed | Network) && self.since(inner.last_byte) > 2.0 * SILENCE_MS {
                Slept
            } else if end == Closed && up_for.is_none() {
                ClosedBeforeSync
            } else {
                end
            };
        let stable = up_for.is_some_and(|ms| ms >= STABLE_MS);
        inner.cancel();
        if stable {
            inner.attempts = 0;
        }
        let delay = match end {
            NotOffered => return self.park(inner, end, PARKED_MS),
            Auth => return self.park(inner, end, self.timing.auth_retry_ms),
            HttpUnexpected | ResumeTokenUnusable | NotEventStream | OversizedFrame => {
                inner.resume = None;
                inner.unexpected += 1;
                if inner.unexpected >= self.timing.unexpected_endings {
                    return self.park(inner, end, PARKED_MS);
                }
                self.backoff(inner, true)
            }
            Slept => 0.0,
            Closed | Network | Silent | NoSync => {
                if stable {
                    self.random() * self.timing.reconnect_spread_ms
                } else {
                    self.backoff(inner, false)
                }
            }
            TokenExpired => {
                inner.resume = None;
                self.backoff(inner, false)
            }
            RateLimited | ClosedBeforeSync | ConnectTimeout | HttpRetryable => {
                self.backoff(inner, false)
            }
        };
        let after = retry_after_ms
            .filter(|ms| *ms != 0.0 && !ms.is_nan())
            .unwrap_or(if end == RateLimited {
                RATE_LIMITED_MS
            } else {
                0.0
            });
        let wait = delay.max(after.min(RETRY_AFTER_CAP_MS) * (1.0 + 0.5 * self.random()));
        self.schedule(inner, wait);
        self.change(inner, SessionsWatchState::Backoff, Some(end));
    }

    /// TS `te`.
    fn park(self: &Arc<Self>, inner: &mut Inner, end: SessionsWatchEnd, ms: f64) {
        let wait = ms * (0.5 + self.random());
        self.schedule(inner, wait);
        self.change(inner, SessionsWatchState::Parked, Some(end));
    }

    /// TS `j` with `sA`: exponential backoff with ±50% jitter, capped at 60 s.
    fn backoff(&self, inner: &mut Inner, unexpected: bool) -> f64 {
        if !unexpected {
            inner.attempts += 1;
        }
        let attempt = if unexpected {
            f64::INFINITY
        } else {
            f64::from(inner.attempts)
        };
        let base = RECONNECT_CAP_MS.min(self.timing.backoff_min_ms * 2f64.powf(attempt - 1.0));
        (base + base * 0.5 * (2.0 * self.random() - 1.0)).max(0.0)
    }
}

/// JS `Math.round`.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// TS `Wle`.
fn by_status(status: u16, retry_after_ms: Option<f64>) -> (SessionsWatchEnd, Option<f64>) {
    use SessionsWatchEnd::*;
    match status {
        401 | 403 => (Auth, None),
        404 => (NotOffered, None),
        410 => (TokenExpired, None),
        429 => (RateLimited, retry_after_ms),
        s if s >= 500 || s == 408 => (HttpRetryable, retry_after_ms),
        _ => (HttpUnexpected, retry_after_ms),
    }
}

/// TS `Ap`: a string of at most 256 UTF-16 units.
fn short(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| s.encode_utf16().count() <= 256)
}

/// TS `bO`: a short string, or `None` for none or `null`; `Err` otherwise.
fn optional_short(doc: &Map<String, Value>, key: &str) -> Result<Option<String>, ()> {
    match doc.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => short(value).map(|s| Some(s.to_string())).ok_or(()),
    }
}

/// TS `G` with `N_t`: an `added` / `changed` frame, or a dropped one.
fn frame(data: &str) -> Event {
    let parse = || -> Option<SessionsWatchFrame> {
        let doc = crate::sessions::js::json_parse(data)?;
        let doc = doc.as_object()?;
        let id = doc
            .get("id")
            .and_then(short)
            .filter(|id| is_safe_id(id))?
            .to_string();
        let environment_id = optional_short(doc, "environment_id").ok()?;
        let status = optional_short(doc, "status").ok()?;
        let worker_status = optional_short(doc, "worker_status").ok()?;
        let last_event_at = optional_short(doc, "last_event_at").ok()?;
        let meta = doc.get("external_metadata").and_then(Value::as_object);
        let filled = |v: &Value| short(v).filter(|s| !s.is_empty()).map(String::from);
        let request = meta.and_then(|m| m.get("tool_host_status")).and_then(|s| {
            (s.get("state")? == "requested").then(|| {
                Some((
                    filled(s.get("environment_id")?)?,
                    filled(s.get("requested_at")?)?,
                ))
            })?
        });
        let wanted = meta.and_then(|m| m.get("tool_host_wanted")).and_then(|w| {
            let ids = w.get("environment_ids")?.as_array()?;
            let ids: Option<Vec<String>> = ids.iter().map(|i| short(i).map(String::from)).collect();
            Some((filled(w.get("at")?)?, ids?))
        });
        static ARCHIVED: OnceLock<regex::Regex> = OnceLock::new();
        static ACTIVE: OnceLock<regex::Regex> = OnceLock::new();
        let status_text = status.clone().unwrap_or_default();
        let is = |cell: &'static OnceLock<regex::Regex>, pattern: &str| {
            cell.get_or_init(|| regex::Regex::new(pattern).expect("regex"))
                .is_match(&status_text)
        };
        let text = |v: &Option<String>| v.clone().unwrap_or_else(|| "undefined".into());
        Some(SessionsWatchFrame {
            session_id: id,
            archived: is(&ARCHIVED, r"(?i)(^|_)archived$"),
            active: is(&ACTIVE, r"(?i)(^|_)active$"),
            fingerprint: format!(
                "{} {} {}",
                text(&status),
                text(&worker_status),
                text(&last_event_at)
            ),
            environment_id,
            last_event_at,
            tool_host_request: request,
            tool_host_wanted: wanted,
        })
    };
    parse().map_or(Event::Dropped, Event::Frame)
}

/// TS `U` with `M_t`: a `host_requests` notice, nothing for another kind,
/// or a dropped one.
fn notice(data: &str) -> Option<Event> {
    let Some(doc) = crate::sessions::js::json_parse(data).and_then(|d| d.as_object().cloned())
    else {
        return Some(Event::Dropped);
    };
    let Some(kind) = doc.get("kind").and_then(Value::as_str) else {
        return Some(Event::Dropped);
    };
    if kind != "host_requests" {
        return None;
    }
    match doc.get("id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() && id.encode_utf16().count() <= 256 => {
            Some(Event::Notice(id.to_string()))
        }
        _ => Some(Event::Dropped),
    }
}

// ---------------------------------------------------------------------------
// The event stream parser (TS `$le`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum SseEvent {
    Comment(String),
    Event {
        data: Option<String>,
        event: Option<String>,
        id: Option<String>,
    },
    TooLarge,
}

/// TS `$le`'s state: an event stream read chunk by chunk, an event over
/// the limit skipped to its end.
#[derive(Default)]
struct SseParser {
    pending: usize,
    fields: Option<(Option<String>, Option<String>, Option<String>)>,
    comment: Option<String>,
    line: Vec<u8>,
    /// The current partial line's bytes, also counted while skipping it.
    line_bytes: usize,
    skipping: bool,
    after_cr: bool,
    past_first_line: bool,
}

impl SseParser {
    fn push(&mut self, chunk: &[u8], limit: usize) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if chunk.is_empty() {
            return events;
        }
        let mut line_bytes = self.line_bytes;
        let mut pending = self.pending - line_bytes;
        let start = usize::from(self.after_cr && chunk[0] == b'\n');
        let last_lf = chunk.iter().rposition(|b| *b == b'\n');
        let after_lf = last_lf.map_or(0, |i| i + 1);
        let end = match chunk[after_lf..].iter().rposition(|b| *b == b'\r') {
            Some(cr) => after_lf + cr + 1,
            None => after_lf,
        };
        if end > start {
            let mut continuing_skip = self.skipping && line_bytes > 0;
            let mut bytes: Vec<u8> = Vec::new();
            if line_bytes > 0 && !self.skipping {
                bytes.extend_from_slice(&self.line);
            }
            bytes.extend_from_slice(&chunk[start..end]);
            self.line.clear();
            line_bytes = 0;
            let mut at = 0;
            while at < bytes.len() {
                let rest = &bytes[at..];
                let stop = rest
                    .iter()
                    .position(|b| *b == b'\n' || *b == b'\r')
                    .unwrap_or(rest.len());
                let terminator =
                    if rest.get(stop) == Some(&b'\r') && rest.get(stop + 1) == Some(&b'\n') {
                        2
                    } else {
                        1
                    };
                let size = stop + 1;
                let mut text = String::from_utf8_lossy(&rest[..stop]).into_owned();
                if !self.past_first_line {
                    if let Some(stripped) = text.strip_prefix('\u{feff}') {
                        text = stripped.to_string();
                    }
                }
                self.past_first_line = true;
                if text.is_empty() && !continuing_skip {
                    if let Some(comment) = self.comment.take() {
                        events.push(SseEvent::Comment(comment));
                    }
                    if let Some((data, event, id)) = self.fields.take() {
                        events.push(SseEvent::Event { data, event, id });
                    }
                    pending = 0;
                    self.skipping = false;
                } else if !self.skipping {
                    if pending + size > limit {
                        events.push(SseEvent::TooLarge);
                        self.fields = None;
                        self.skipping = true;
                    } else if let Some(comment) = text.strip_prefix(':') {
                        self.comment = Some(comment.to_string());
                    } else {
                        pending += size;
                        let fields = self.fields.get_or_insert((None, None, None));
                        if let Some(colon) = text.find(':') {
                            let value = &text[colon + 1..];
                            let value = value.strip_prefix(' ').unwrap_or(value).to_string();
                            match &text[..colon] {
                                "data" => {
                                    fields.0 = Some(match fields.0.take() {
                                        Some(old) => format!("{old}\n{value}"),
                                        None => value,
                                    })
                                }
                                "event" => fields.1 = Some(value),
                                "id" if !value.contains('\0') => fields.2 = Some(value),
                                _ => {}
                            }
                        }
                    }
                }
                continuing_skip = false;
                at += stop + terminator;
            }
        }
        let tail_start = start.max(end);
        let tail = chunk.len() - tail_start;
        if !self.skipping && pending + line_bytes + tail > limit {
            events.push(SseEvent::TooLarge);
            self.fields = None;
            self.skipping = true;
        }
        if self.skipping {
            self.line.clear();
        } else {
            self.line.extend_from_slice(&chunk[tail_start..]);
        }
        line_bytes += tail;
        self.line_bytes = line_bytes;
        self.pending = pending + line_bytes;
        self.after_cr = chunk.last() == Some(&b'\r');
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_stream_parser_joins_split_lines_and_skips_oversized_events() {
        let mut parser = SseParser::default();
        let event = |data: &str, event: Option<&str>, id: Option<&str>| SseEvent::Event {
            data: Some(data.into()),
            event: event.map(String::from),
            id: id.map(String::from),
        };
        assert_eq!(parser.push("\u{feff}: hi\nevent: sy".as_bytes(), 100), []);
        assert_eq!(
            parser.push(b"nc\r", 100),
            [],
            "the CR ends the line; its LF comes in the next chunk"
        );
        assert_eq!(
            parser.push(b"\nid: r1\ndata: a\ndata:b\r\n\r\n", 100),
            [
                SseEvent::Comment(" hi".into()),
                event("a\nb", Some("sync"), Some("r1"))
            ]
        );
        // Over the limit: reported once, then skipped to the blank line.
        assert_eq!(parser.push(b"data: 0123456789\n", 10), [SseEvent::TooLarge]);
        assert_eq!(
            parser.push(b"data: more\n\ndata: ok\n\n", 10),
            [event("ok", None, None)]
        );
    }

    #[test]
    fn environment_calls_refuse_unsafe_ids() {
        let calls = EnvironmentCalls;
        assert_eq!(
            calls.stop_work("env_1", "w-2", true).unwrap(),
            call(
                "POST",
                "/v1/environments/env_1/work/w-2/stop".into(),
                Some(json!({"force": true}))
            )
        );
        assert_eq!(
            calls
                .refuse_tool_host("session_abc", "w", "busy")
                .unwrap()
                .path,
            "/v1/code/sessions/cse_abc/tool_hosts/refuse"
        );
        assert_eq!(
            calls.poll_for_work("../x").unwrap_err().to_string(),
            "Invalid environmentId: contains unsafe characters"
        );
    }

    #[test]
    fn folder_offer_metadata_clears_unset_fields_only_when_reused() {
        let host = RemoteControlHost::default();
        let mut offer = FolderOffer {
            is_reused: false,
            tool_host: FolderToolHost::Advertise {
                cli_version: "2.1.358".into(),
                platform: "darwin".into(),
            },
            is_tool_host_only: false,
            directory_browse: Some(false),
        };
        let pairs = |m: indexmap::IndexMap<String, String>| m.into_iter().collect::<Vec<_>>();
        let pair = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(
            pairs(host.folder_offer_metadata(&offer)),
            [
                pair("tool_host", "2"),
                pair("tool_host_cc_version", "2.1.358"),
                pair("tool_host_platform", "darwin")
            ]
        );
        offer.is_reused = true;
        offer.tool_host = FolderToolHost::Withdraw {
            blocker: Some("old".into()),
        };
        assert_eq!(
            pairs(host.folder_offer_metadata(&offer)),
            [
                pair("tool_host", ""),
                pair("tool_host_cc_version", ""),
                pair("tool_host_platform", ""),
                pair("tool_host_only", ""),
                pair("tool_host_blocker", "old"),
                pair("dir_browse", ""),
            ]
        );
    }

    #[test]
    fn work_secrets_decode_or_say_what_is_wrong() {
        let host = RemoteControlHost::default();
        // base64url of {"version":1,"session_ingress_token":"t","api_base_url":"u","worktree":"x"}
        let secret = "eyJ2ZXJzaW9uIjoxLCJzZXNzaW9uX2luZ3Jlc3NfdG9rZW4iOiJ0IiwiYXBpX2Jhc2VfdXJsIjoidSIsIndvcmt0cmVlIjoieCJ9";
        assert_eq!(
            host.decode_work_secret(secret).unwrap(),
            WorkSecret {
                session_ingress_token: "t".into(),
                worktree: None,
                subdirectory: None
            }
        );
        assert_eq!(
            host.decode_work_secret("e30"),
            Err(WorkSecretShapeError::UnsupportedVersion)
        );
        assert_eq!(
            host.decode_work_secret("!!"),
            Err(WorkSecretShapeError::SecretDidNotDecode)
        );
    }

    struct FakeClock;
    impl SessionsWatchClock for FakeClock {
        fn now(&self) -> f64 {
            1000.0
        }
        fn monotonic_now(&self) -> f64 {
            1000.0
        }
        fn set_timeout(&self, _f: Box<dyn FnOnce() + Send>, _ms: f64) -> CancelTimer {
            Box::new(|| {})
        }
    }

    struct FakeApi;
    impl SessionsWatchApi for FakeApi {
        fn mint_resume_token(
            &self,
            _: String,
            _: AbortSignal,
        ) -> BoxFuture<'static, Result<MintAnswer, ApiError>> {
            Box::pin(async {
                Ok(MintAnswer {
                    status: 200,
                    resume_token: Some("t1".into()),
                    retry_after_ms: None,
                })
            })
        }
        fn open(
            &self,
            _: String,
            resume: String,
            _: AbortSignal,
            _: Option<String>,
        ) -> BoxFuture<'static, Result<OpenAnswer, ApiError>> {
            assert_eq!(resume, "t1");
            let chunks: Vec<std::io::Result<Vec<u8>>> = vec![
                Ok(b"event: sync\nid: r2\ndata: x\n\n".to_vec()),
                Ok(br#"event: added
data: {"id":"s_1","status":"session_archived","external_metadata":{"tool_host_status":{"state":"requested","environment_id":"e","requested_at":"t"}}}

"#
                .to_vec()),
            ];
            Box::pin(async move {
                Ok(OpenAnswer {
                    status: 200,
                    body: Some(futures::stream::iter(chunks).boxed()),
                    host_requests_notices: true,
                    ..Default::default()
                })
            })
        }
    }

    #[derive(Default)]
    struct Seen(Mutex<Vec<String>>);
    impl SessionsWatchListener for Seen {
        fn get_access_token(&self) -> BoxFuture<'static, Option<String>> {
            Box::pin(async { Some("token".into()) })
        }
        fn log(&self, line: &str, _: bool) {
            self.0.lock().unwrap().push(line.into());
        }
        fn on_listener_error(&self, error: String) {
            self.0.lock().unwrap().push(format!("error {error}"));
        }
        fn on_frame(&self, frame: SessionsWatchFrame) {
            self.0.lock().unwrap().push(format!("{frame:?}"));
        }
        fn on_host_requests_notice(&self, id: String) {
            self.0.lock().unwrap().push(format!("notice {id}"));
        }
        fn on_notice_offer(&self, offered: bool) {
            self.0.lock().unwrap().push(format!("offer {offered}"));
        }
        fn on_dropped_frame(&self) {
            self.0.lock().unwrap().push("dropped".into());
        }
        fn on_state_change(&self, to: SessionsWatchState, end: Option<SessionsWatchEnd>) {
            self.0.lock().unwrap().push(format!("state {to:?} {end:?}"));
        }
    }

    #[tokio::test]
    async fn sessions_watch_connects_reports_frames_and_backs_off_when_closed() {
        let seen = Arc::new(Seen::default());
        let watch = RemoteControlHost::default().create_sessions_watch(SessionsWatchDeps {
            api: Arc::new(FakeApi),
            clock: Arc::new(FakeClock),
            random: Arc::new(|| 0.5),
            timing: None,
            listener: seen.clone(),
        });
        watch.start();
        for _ in 0..200 {
            if watch.state() == SessionsWatchState::Backoff {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let frame = SessionsWatchFrame {
            session_id: "s_1".into(),
            environment_id: None,
            archived: true,
            active: false,
            last_event_at: None,
            fingerprint: "session_archived undefined undefined".into(),
            tool_host_request: Some(("e".into(), "t".into())),
            tool_host_wanted: None,
        };
        assert_eq!(
            *seen.0.lock().unwrap(),
            [
                "[bridge:watch] off -> connecting".to_string(),
                "state Connecting None".into(),
                "offer true".into(),
                "[bridge:watch] connecting -> connected".into(),
                "state Connected None".into(),
                format!("{frame:?}"),
                // Closed after 0 s connected: the first backoff, 15 s (random 0.5: no jitter).
                "[bridge:watch] next attempt in 15s".into(),
                "[bridge:watch] connected -> backoff after closed".into(),
                "state Backoff Some(Closed)".into(),
            ]
        );
        assert!(watch.can_resume());
        watch.stop();
        assert_eq!(watch.state(), SessionsWatchState::Off);
    }
}
