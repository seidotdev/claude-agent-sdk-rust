//! Batching layer between `transcript_mirror` stdout frames and a
//! `SessionStore`: TS `dT` (the `TranscriptMirrorBatcher`) with the send and
//! `onError` callbacks `vU` gives it.
//!
//! [`TranscriptMirrorBatcher::enqueue_value`] never waits on the store: it
//! buffers the frame and, once a threshold is crossed (or on every frame in
//! eager mode), hands the buffer to a background drain task, so a slow
//! `SessionStore::append` never stalls the caller (the router task, which
//! must keep routing control responses and requests). The drain task works
//! through batches one at a time, in order, so appends keep their order.
//! [`TranscriptMirrorBatcher::flush`] hands over what is left and waits for
//! every batch handed over so far. Store failures (and panics) become
//! `mirror_error` messages delivered through the error sink.

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use tokio::sync::{mpsc, oneshot};

use crate::error::Result;
use crate::session_store::{
    file_path_to_session_key, SessionKey, SessionStoreEntry, SessionStoreHandle,
};
use crate::types::{ClaudeAgentOptions, Message, SessionStoreFlushMode};
use claude_codes::{
    ClaudeOutput, MirrorErrorKey, MirrorErrorMessage, SystemMessage, SystemSubtype,
};

/// TS `Zp`.
const MAX_PENDING_ENTRIES: usize = 500;
/// TS `bl`, counted in UTF-16 code units of `JSON.stringify(entries)`.
const MAX_PENDING_BYTES: usize = 1 << 20;
/// Per-attempt timeout for `SessionStore::append` (`dT`'s `sendTimeoutMs`).
const SEND_TIMEOUT: Duration = Duration::from_secs(60);
/// Delay before each retry (TS `kpe`); one more attempt than delays.
const MIRROR_APPEND_BACKOFF: [Duration; 2] =
    [Duration::from_millis(200), Duration::from_millis(800)];

/// Receives each `mirror_error` message. Called from the
/// drain task; it must not block.
pub type MirrorErrorSink = Arc<dyn Fn(Message) + Send + Sync>;

#[derive(Debug, Clone)]
struct PendingMirrorFrame {
    /// Kept as the CLI wrote it: TS groups frames by the string.
    file_path: String,
    entries: Vec<SessionStoreEntry>,
}

/// One batch for the drain task; `done` is answered once the batch, and
/// every batch before it, has been sent and its errors reported.
struct DrainJob {
    frames: Vec<PendingMirrorFrame>,
    done: Option<oneshot::Sender<()>>,
}

/// What the drain task needs to send a batch.
struct Drainer {
    store: SessionStoreHandle,
    projects_dir: PathBuf,
    send_timeout: Duration,
    backoff: [Duration; 2],
    on_error: Option<MirrorErrorSink>,
}

#[non_exhaustive]
pub struct TranscriptMirrorBatcher {
    store: SessionStoreHandle,
    projects_dir: PathBuf,
    send_timeout: Duration,
    backoff: [Duration; 2],
    pending: Vec<PendingMirrorFrame>,
    pending_entries: usize,
    pending_bytes: usize,
    flush_mode: SessionStoreFlushMode,
    on_error: Option<MirrorErrorSink>,
    /// The drain task's queue, started on first use. Dropping the batcher
    /// closes it; the task finishes the batches already queued, then exits.
    drain: Option<mpsc::UnboundedSender<DrainJob>>,
}

impl std::fmt::Debug for TranscriptMirrorBatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TranscriptMirrorBatcher")
            .field("projects_dir", &self.projects_dir)
            .field("pending_entries", &self.pending_entries)
            .field("pending_bytes", &self.pending_bytes)
            .field("flush_mode", &self.flush_mode)
            .finish_non_exhaustive()
    }
}

impl TranscriptMirrorBatcher {
    pub fn from_options(options: &ClaudeAgentOptions) -> Option<Self> {
        let store = options.session_store.clone()?;
        Some(Self {
            store,
            projects_dir: projects_dir_for_options(options),
            send_timeout: SEND_TIMEOUT,
            backoff: MIRROR_APPEND_BACKOFF,
            pending: Vec::new(),
            pending_entries: 0,
            pending_bytes: 0,
            flush_mode: options.session_store_flush,
            on_error: None,
            drain: None,
        })
    }

    /// Where `mirror_error` messages go (set before the first enqueue).
    /// Without a sink failures are only logged.
    pub fn set_error_sink(&mut self, sink: MirrorErrorSink) {
        self.on_error = Some(sink);
    }

    /// Buffer one `transcript_mirror` frame (TS `dT.enqueue`). Never waits
    /// on the store: an eager or over-threshold flush runs in the background
    /// drain task. Must be called within a Tokio runtime.
    pub fn enqueue_value(&mut self, value: &serde_json::Value) -> Result<()> {
        // TS fails on a frame without a string `filePath` or an `entries`
        // array (its send throws, or enqueue does); here it is dropped.
        let (Some(file_path), Some(raw_entries)) = (
            value.get("filePath").and_then(|v| v.as_str()),
            value.get("entries").filter(|v| v.is_array()),
        ) else {
            return Ok(());
        };
        // `JSON.stringify(entries).length`, before the type filter below.
        let bytes = crate::sessions::js::json_stringify(raw_entries)
            .encode_utf16()
            .count();
        // A `SessionStoreEntry` is an object; TS passes other values through.
        let entries = raw_entries
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.as_object().cloned())
            .collect::<Vec<_>>();

        // An empty frame is kept too: TS appends its (empty) entries.
        self.pending_entries += entries.len();
        self.pending_bytes += bytes;
        self.pending.push(PendingMirrorFrame {
            file_path: file_path.to_string(),
            entries,
        });

        // Eager mode is TS's thresholds of 0.
        if self.flush_mode == SessionStoreFlushMode::Eager
            || self.pending_entries > MAX_PENDING_ENTRIES
            || self.pending_bytes > MAX_PENDING_BYTES
        {
            self.hand_off(None);
        }
        Ok(())
    }

    /// Send everything pending, after any batch already handed to the drain
    /// task, and wait until all of it has reached the store (or failed and
    /// been reported through the error sink). Never fails.
    pub async fn flush(&mut self) {
        if self.pending.is_empty() && self.drain.is_none() {
            return;
        }
        let (done, finished) = oneshot::channel();
        self.hand_off(Some(done));
        // An error means the drain task is gone; nothing is left to wait for.
        let _ = finished.await;
    }

    /// Detach the pending buffer and queue it for the drain task.
    fn hand_off(&mut self, done: Option<oneshot::Sender<()>>) {
        let frames = std::mem::take(&mut self.pending);
        self.pending_entries = 0;
        self.pending_bytes = 0;
        if frames.is_empty() && done.is_none() {
            return;
        }
        let job = DrainJob { frames, done };
        let job = match &self.drain {
            None => job,
            Some(drain) => match drain.send(job) {
                Ok(()) => return,
                // The drain task is gone (it only exits once its queue
                // closes, so the runtime dropped it): start a fresh one.
                Err(mpsc::error::SendError(job)) => job,
            },
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let drainer = Drainer {
            store: self.store.clone(),
            projects_dir: self.projects_dir.clone(),
            send_timeout: self.send_timeout,
            backoff: self.backoff,
            on_error: self.on_error.clone(),
        };
        tokio::spawn(drainer.run(rx));
        let _ = tx.send(job);
        self.drain = Some(tx);
    }

    pub fn pending_bytes(&self) -> usize {
        self.pending_bytes
    }

    pub fn pending_entries(&self) -> usize {
        self.pending_entries
    }
}

impl Drainer {
    /// Work through the batches in order until the batcher is dropped.
    async fn run(self, mut jobs: mpsc::UnboundedReceiver<DrainJob>) {
        while let Some(DrainJob { frames, done }) = jobs.recv().await {
            if !frames.is_empty() {
                // `append_with_retry` contains store failures and panics;
                // this guards the rest so later batches still go out.
                let errors = AssertUnwindSafe(self.send_batch(frames))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|panic| {
                        tracing::error!(
                            "[TranscriptMirrorBatcher] flush panicked: {}",
                            panic_message(panic.as_ref())
                        );
                        Vec::new()
                    });
                // Report before answering `done`, so a flush's caller has
                // seen the errors by the time it resumes.
                for error in errors {
                    self.report(error);
                }
            }
            if let Some(done) = done {
                let _ = done.send(());
            }
        }
    }

    fn report(&self, message: Message) {
        if let Some(sink) = &self.on_error {
            if std::panic::catch_unwind(AssertUnwindSafe(|| sink(message))).is_err() {
                tracing::error!("[TranscriptMirrorBatcher] on_error callback panicked");
            }
        }
    }

    /// Coalesce by file path in first-seen order (entries keep enqueue
    /// order) and append each (TS `doFlush`); returns the `mirror_error`
    /// messages.
    async fn send_batch(&self, frames: Vec<PendingMirrorFrame>) -> Vec<Message> {
        let mut by_path: Vec<(String, Vec<SessionStoreEntry>)> = Vec::new();
        for frame in frames {
            match by_path
                .iter_mut()
                .find(|(path, _)| *path == frame.file_path)
            {
                Some((_, bucket)) => bucket.extend(frame.entries),
                None => by_path.push((frame.file_path, frame.entries)),
            }
        }

        let mut errors = Vec::new();
        for (file_path, entries) in by_path {
            // TS `vU`'s send callback: `AU` against the projects dir.
            let Some(key) = file_path_to_session_key(Path::new(&file_path), &self.projects_dir)
            else {
                tracing::warn!(
                    "[SessionStore] dropping mirror frame: filePath {file_path} is not under {} \
                     -- subprocess CLAUDE_CONFIG_DIR likely differs from parent (custom \
                     spawnClaudeCodeProcess / container?)",
                    self.projects_dir.display()
                );
                continue;
            };
            if let Err((attempts, error)) = self.append_with_retry(&key, &file_path, entries).await
            {
                tracing::error!(
                    "[TranscriptMirrorBatcher] flush failed for {file_path} after {attempts} \
                     attempt(s): {error}"
                );
                errors.push(mirror_error_message(key, error));
            }
        }
        errors
    }

    /// TS `sendWithRetry`: one attempt more than backoff delays, each bounded
    /// by the send timeout. A timeout is not retried (the in-flight call may
    /// still land); a panicking store counts as a failed attempt. Returns the
    /// attempts made and the last error's message.
    async fn append_with_retry(
        &self,
        key: &SessionKey,
        file_path: &str,
        entries: Vec<SessionStoreEntry>,
    ) -> std::result::Result<(), (usize, String)> {
        let timed_out = format!(
            "SessionStore.append() timed out after {}ms for {file_path}",
            self.send_timeout.as_millis()
        );
        let mut attempt = 1;
        loop {
            let append =
                AssertUnwindSafe(self.store.append(key.clone(), entries.clone())).catch_unwind();
            let error = match tokio::time::timeout(self.send_timeout, append).await {
                Ok(Ok(Ok(()))) => return Ok(()),
                Ok(Ok(Err(error))) => error.to_string(),
                Ok(Err(panic)) => format!(
                    "SessionStore.append panicked: {}",
                    panic_message(panic.as_ref())
                ),
                Err(_) => timed_out.clone(),
            };
            // TS compares messages, so a store error with the timeout's text
            // is not retried either.
            let Some(delay) = self.backoff.get(attempt - 1).filter(|_| error != timed_out) else {
                return Err((attempt, error));
            };
            tokio::time::sleep(*delay).await;
            attempt += 1;
        }
    }
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = panic.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message.clone()
    } else {
        "panic".to_string()
    }
}

/// TS `vU`'s `It`: `join(env.CLAUDE_CONFIG_DIR || join(homedir(), ".claude"),
/// "projects")` over the subprocess environment (`options.env`, which
/// replaces the process environment, else the process environment), not
/// NFC-normalized.
fn projects_dir_for_options(options: &ClaudeAgentOptions) -> PathBuf {
    let config_dir = match &options.env {
        Some(env) => env.get("CLAUDE_CONFIG_DIR").cloned(),
        None => std::env::var("CLAUDE_CONFIG_DIR").ok(),
    };
    match config_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".claude"),
    }
    .join("projects")
}

/// The SDK-synthesized `mirror_error` system message (TS
/// `SDKMirrorErrorMessage`): `{type: "system", subtype: "mirror_error",
/// error, key: {projectKey, sessionId, subpath?}, uuid, session_id}`.
pub fn mirror_error_message(key: SessionKey, error: impl Into<String>) -> Message {
    let session_id = key.session_id.clone();
    let mirror = MirrorErrorMessage {
        error: error.into(),
        key: MirrorErrorKey {
            project_key: key.project_key,
            session_id: key.session_id,
            subpath: key.subpath,
        },
        uuid: Some(uuid::Uuid::new_v4().to_string()),
        session_id: Some(session_id),
    };
    Message::Output(ClaudeOutput::System(SystemMessage {
        subtype: SystemSubtype::MirrorError,
        written_at: None,
        data: serde_json::to_value(mirror).expect("mirror_error serializes"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_store::{InMemorySessionStore, SessionStore};
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Fails the first `failures` appends, then records successes.
    struct FlakyStore {
        failures: usize,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl SessionStore for FlakyStore {
        async fn append(&self, _key: SessionKey, _entries: Vec<SessionStoreEntry>) -> Result<()> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if call < self.failures {
                Err(crate::error::ClaudeSDKError::Session(
                    "store failed".to_string(),
                ))
            } else {
                Ok(())
            }
        }

        async fn load(&self, _key: SessionKey) -> Result<Option<Vec<SessionStoreEntry>>> {
            Ok(None)
        }
    }

    struct HangingStore {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl SessionStore for HangingStore {
        async fn append(&self, _key: SessionKey, _entries: Vec<SessionStoreEntry>) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            futures::future::pending::<()>().await;
            Ok(())
        }

        async fn load(&self, _key: SessionKey) -> Result<Option<Vec<SessionStoreEntry>>> {
            Ok(None)
        }
    }

    fn mirror_frame(
        projects_dir: &std::path::Path,
        session: &str,
        uuid: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "type": "transcript_mirror",
            "filePath": projects_dir.join(format!("proj/{session}.jsonl")),
            "entries": [{
                "type": "user",
                "uuid": uuid,
                "message": {"content": format!("prompt {uuid}")}
            }]
        })
    }

    fn options_with_store<S: SessionStore + 'static>(
        store: S,
    ) -> (ClaudeAgentOptions, std::path::PathBuf) {
        let temp =
            std::env::temp_dir().join(format!("claude-rust-mirror-test-{}", uuid::Uuid::new_v4()));
        let mut env = std::collections::HashMap::new();
        env.insert(
            "CLAUDE_CONFIG_DIR".to_string(),
            temp.to_string_lossy().to_string(),
        );
        let options = ClaudeAgentOptions::builder()
            .env(env)
            .session_store(store)
            .build();
        (options, temp.join("projects"))
    }

    type Collected = Arc<std::sync::Mutex<Vec<Message>>>;

    fn collecting(mut batcher: TranscriptMirrorBatcher) -> (TranscriptMirrorBatcher, Collected) {
        let errors: Collected = Arc::default();
        let sink = errors.clone();
        batcher.set_error_sink(Arc::new(move |message| sink.lock().unwrap().push(message)));
        (batcher, errors)
    }

    fn take(errors: &Collected) -> Vec<Message> {
        std::mem::take(&mut *errors.lock().unwrap())
    }

    fn fast(mut batcher: TranscriptMirrorBatcher) -> TranscriptMirrorBatcher {
        batcher.backoff = [Duration::from_millis(1), Duration::from_millis(1)];
        batcher.send_timeout = Duration::from_millis(50);
        batcher
    }

    #[tokio::test]
    async fn batcher_coalesces_and_flushes_by_session_key() {
        let store = InMemorySessionStore::new();
        let (options, projects_dir) = options_with_store(store.clone());
        let (mut batcher, errors) =
            collecting(TranscriptMirrorBatcher::from_options(&options).expect("batcher"));

        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "session-1", "1"))
            .unwrap();
        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "session-1", "2"))
            .unwrap();
        assert_eq!(batcher.pending_entries(), 2);

        batcher.flush().await;
        let errors = take(&errors);
        assert!(errors.is_empty());

        let entries = store
            .load(SessionKey {
                project_key: "proj".to_string(),
                session_id: "session-1".to_string(),
                subpath: None,
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["uuid"], "1");
        assert_eq!(entries[1]["uuid"], "2");
    }

    #[tokio::test]
    async fn batcher_flushes_paths_in_first_seen_order() {
        let store = InMemorySessionStore::new();
        let (options, projects_dir) = options_with_store(store.clone());
        let (mut batcher, _errors) =
            collecting(TranscriptMirrorBatcher::from_options(&options).expect("batcher"));
        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "zzz", "1"))
            .unwrap();
        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "aaa", "2"))
            .unwrap();
        batcher.flush().await;
        let sessions = store.list_sessions("proj").await.unwrap();
        let zzz = sessions.iter().find(|s| s.session_id == "zzz").unwrap();
        let aaa = sessions.iter().find(|s| s.session_id == "aaa").unwrap();
        assert!(zzz.mtime < aaa.mtime, "zzz must be appended before aaa");
    }

    #[tokio::test]
    async fn batcher_retries_transient_failures() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (options, projects_dir) = options_with_store(FlakyStore {
            failures: 2,
            calls: calls.clone(),
        });
        let (mut batcher, errors) = collecting(fast(
            TranscriptMirrorBatcher::from_options(&options).expect("batcher"),
        ));
        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "session-1", "1"))
            .unwrap();
        batcher.flush().await;
        let errors = take(&errors);
        assert!(errors.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn batcher_reports_store_failures_as_nonfatal_mirror_errors() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (options, projects_dir) = options_with_store(FlakyStore {
            failures: usize::MAX,
            calls: calls.clone(),
        });
        let (mut batcher, errors) = collecting(fast(
            TranscriptMirrorBatcher::from_options(&options).expect("batcher"),
        ));

        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "session-1", "1"))
            .unwrap();
        batcher.flush().await;
        let errors = take(&errors);

        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(errors.len(), 1);
        let json = serde_json::to_value(&errors[0]).unwrap();
        assert!(json["error"].as_str().unwrap().contains("store failed"));
        assert_eq!(json["type"], "system");
        assert_eq!(json["subtype"], "mirror_error");
        assert_eq!(json["session_id"], "session-1");
        assert_eq!(json["key"]["projectKey"], "proj");
        assert_eq!(json["key"]["sessionId"], "session-1");
        assert!(json["uuid"].as_str().is_some());
        assert!(json.get("filePath").is_none());
    }

    #[tokio::test]
    async fn batcher_does_not_retry_timeouts() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (options, projects_dir) = options_with_store(HangingStore {
            calls: calls.clone(),
        });
        let (mut batcher, errors) = collecting(fast(
            TranscriptMirrorBatcher::from_options(&options).expect("batcher"),
        ));
        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "session-1", "1"))
            .unwrap();
        batcher.flush().await;
        let errors = take(&errors);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(errors.len(), 1);
        // TS reports the timeout's own message.
        let file_path = projects_dir.join("proj/session-1.jsonl");
        assert_eq!(
            serde_json::to_value(&errors[0]).unwrap()["error"],
            format!(
                "SessionStore.append() timed out after 50ms for {}",
                file_path.display()
            )
        );
    }

    #[tokio::test]
    async fn byte_threshold_counts_utf16_units_and_empty_frames_are_appended() {
        let store = InMemorySessionStore::new();
        let (options, projects_dir) = options_with_store(store.clone());
        let (mut batcher, _errors) =
            collecting(TranscriptMirrorBatcher::from_options(&options).expect("batcher"));
        // 1.2 MB of UTF-8 but 600,000 UTF-16 units: under TS's 1 MiB.
        let text = "\u{e9}".repeat(600_000);
        let mut frame = mirror_frame(&projects_dir, "session-1", "1");
        frame["entries"][0]["message"]["content"] = serde_json::json!(text);
        batcher.enqueue_value(&frame).unwrap();
        assert_eq!(batcher.pending_entries(), 1, "not over the threshold");

        // A frame with no entries still reaches the store, as TS appends [].
        let mut empty = mirror_frame(&projects_dir, "session-2", "2");
        empty["entries"] = serde_json::json!([]);
        batcher.enqueue_value(&empty).unwrap();
        batcher.flush().await;
        let key = SessionKey {
            project_key: "proj".to_string(),
            session_id: "session-2".to_string(),
            subpath: None,
        };
        assert_eq!(store.load(key).await.unwrap(), Some(Vec::new()));
    }

    /// Sleeps on every append, then records the entry uuids in order.
    struct SlowStore {
        delay: Duration,
        seen: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl SessionStore for SlowStore {
        async fn append(&self, _key: SessionKey, entries: Vec<SessionStoreEntry>) -> Result<()> {
            tokio::time::sleep(self.delay).await;
            let mut seen = self.seen.lock().unwrap();
            for entry in entries {
                seen.push(entry["uuid"].as_str().unwrap_or_default().to_string());
            }
            Ok(())
        }

        async fn load(&self, _key: SessionKey) -> Result<Option<Vec<SessionStoreEntry>>> {
            Ok(None)
        }
    }

    #[tokio::test]
    async fn eager_enqueue_hands_off_without_waiting_and_keeps_append_order() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (options, projects_dir) = options_with_store(SlowStore {
            delay: Duration::from_millis(200),
            seen: seen.clone(),
        });
        let options = ClaudeAgentOptions {
            session_store_flush: SessionStoreFlushMode::Eager,
            ..options
        };
        let (mut batcher, errors) =
            collecting(TranscriptMirrorBatcher::from_options(&options).expect("batcher"));

        let started = std::time::Instant::now();
        for uuid in ["1", "2", "3"] {
            batcher
                .enqueue_value(&mirror_frame(&projects_dir, "session-1", uuid))
                .unwrap();
            assert_eq!(batcher.pending_entries(), 0, "eager mode hands off at once");
        }
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "enqueue waited on the store: {:?}",
            started.elapsed()
        );
        assert!(seen.lock().unwrap().is_empty());

        // flush waits for every batch already handed off, in order.
        batcher.flush().await;
        assert_eq!(*seen.lock().unwrap(), ["1", "2", "3"]);
        assert!(take(&errors).is_empty());
    }

    #[tokio::test]
    async fn over_threshold_enqueue_drains_in_the_background() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (options, projects_dir) = options_with_store(SlowStore {
            delay: Duration::from_millis(200),
            seen: seen.clone(),
        });
        let (mut batcher, _errors) =
            collecting(TranscriptMirrorBatcher::from_options(&options).expect("batcher"));
        let started = std::time::Instant::now();
        for index in 0..=MAX_PENDING_ENTRIES {
            batcher
                .enqueue_value(&mirror_frame(
                    &projects_dir,
                    "session-1",
                    &index.to_string(),
                ))
                .unwrap();
        }
        assert_eq!(batcher.pending_entries(), 0);
        assert!(started.elapsed() < Duration::from_millis(150));
        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "session-1", "last"))
            .unwrap();
        batcher.flush().await;
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), MAX_PENDING_ENTRIES + 2);
        assert_eq!(seen.last().map(String::as_str), Some("last"));
    }

    struct PanickingStore {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl SessionStore for PanickingStore {
        async fn append(&self, _key: SessionKey, _entries: Vec<SessionStoreEntry>) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            panic!("store exploded");
        }

        async fn load(&self, _key: SessionKey) -> Result<Option<Vec<SessionStoreEntry>>> {
            Ok(None)
        }
    }

    #[tokio::test]
    async fn panicking_store_is_reported_as_a_mirror_error() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (options, projects_dir) = options_with_store(PanickingStore {
            calls: calls.clone(),
        });
        let (mut batcher, errors) = collecting(fast(
            TranscriptMirrorBatcher::from_options(&options).expect("batcher"),
        ));
        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "session-1", "1"))
            .unwrap();
        batcher.flush().await;
        // A panic is a failed attempt: retried, then reported.
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let reported = take(&errors);
        assert_eq!(reported.len(), 1);
        let error = serde_json::to_value(&reported[0]).unwrap()["error"].clone();
        assert!(
            error.as_str().unwrap().contains("store exploded"),
            "{error}"
        );

        // The drain task survives for later batches.
        batcher
            .enqueue_value(&mirror_frame(&projects_dir, "session-1", "2"))
            .unwrap();
        batcher.flush().await;
        assert_eq!(calls.load(Ordering::SeqCst), 6);
        assert_eq!(take(&errors).len(), 1);
    }

    #[test]
    fn mirror_error_matches_ts_sdk_mirror_error_message_shape() {
        let key = SessionKey {
            project_key: "proj".to_string(),
            session_id: "sess".to_string(),
            subpath: Some("subagents/agent-1".to_string()),
        };
        let message = mirror_error_message(key, "boom");
        let Message::Output(ClaudeOutput::System(system)) = &message else {
            panic!("expected a system message, got {message:?}");
        };
        assert_eq!(system.subtype, SystemSubtype::MirrorError);
        let json = serde_json::to_value(&message).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["error", "key", "session_id", "subtype", "type", "uuid"]
        );
        assert_eq!(json["error"], "boom");
        assert_eq!(
            json["key"],
            serde_json::json!({"projectKey": "proj", "sessionId": "sess", "subpath": "subagents/agent-1"})
        );
        assert_eq!(json["session_id"], "sess");
    }
}
