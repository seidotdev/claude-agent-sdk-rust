//! A scripted in-memory [`Transport`] for control-protocol tests.
//!
//! `read()` answers `initialize` once its request is written, then returns
//! scripted frames; when none is queued it waits (like a live CLI) until a
//! frame is pushed, the transport is closed, or `eof_when_drained` is set.
//! Every step is cancel-safe, as the SDK's background reader requires.
#![allow(dead_code)]

use async_trait::async_trait;
use sei_claude_agent_sdk::{ClaudeSDKError, ProcessError, Result, Transport};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::Notify;

pub enum ReadItem {
    Line(Value),
    /// The `ProcessError` TS `getProcessExitError` gives a CLI that exits
    /// with code N and wrote nothing to stderr.
    ProcessExit(i32),
    Eof,
}

pub struct MockState {
    pub connected: usize,
    pub writes: Vec<Value>,
    pub reads: VecDeque<ReadItem>,
    /// The initialize response body; `None` leaves initialize unanswered.
    pub init_response: Option<Value>,
    answered_init: Option<String>,
    /// Answer every non-initialize control request with `{}`, or with
    /// the `canned` answer for its subtype.
    pub auto_control_responses: bool,
    /// Subtype -> the `response` object to answer with, without
    /// `request_id` (e.g. `{"subtype": "success", "response": {...}}`).
    pub canned: std::collections::HashMap<String, Value>,
    auto_cursor: usize,
    pub eof_when_drained: bool,
    pub input_closed: bool,
    pub closed: bool,
    /// `write:<type>`, `read:<type>`, `close_input`, `close`, in order.
    pub log: Vec<String>,
    pub connect_error: Option<String>,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            connected: 0,
            writes: Vec::new(),
            reads: VecDeque::new(),
            init_response: Some(serde_json::json!({"commands": []})),
            answered_init: None,
            auto_control_responses: false,
            canned: std::collections::HashMap::new(),
            auto_cursor: 0,
            eof_when_drained: false,
            input_closed: false,
            closed: false,
            log: Vec::new(),
            connect_error: None,
        }
    }
}

impl MockState {
    /// Written frames of `type`.
    pub fn writes_of(&self, frame_type: &str) -> Vec<Value> {
        self.writes
            .iter()
            .filter(|write| write["type"] == frame_type)
            .cloned()
            .collect()
    }

    /// The control response written for `request_id`.
    pub fn response_for(&self, request_id: &str) -> Option<Value> {
        self.writes
            .iter()
            .find(|write| {
                write["type"] == "control_response" && write["response"]["request_id"] == request_id
            })
            .cloned()
    }

    pub fn position(&self, entry: &str) -> Option<usize> {
        self.log.iter().position(|logged| logged == entry)
    }
}

#[derive(Clone, Default)]
pub struct MockTransport {
    pub state: Arc<Mutex<MockState>>,
    notify: Arc<Notify>,
}

impl MockTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn lock(&self) -> MutexGuard<'_, MockState> {
        self.state.lock().unwrap()
    }

    pub fn push(&self, value: Value) {
        self.lock().reads.push_back(ReadItem::Line(value));
        self.notify.notify_one();
    }

    pub fn push_item(&self, item: ReadItem) {
        self.lock().reads.push_back(item);
        self.notify.notify_one();
    }

    pub fn boxed(&self) -> Box<dyn Transport> {
        Box::new(self.clone())
    }

    /// Wait (up to 5s) until `predicate` holds.
    pub async fn wait_until(&self, what: &str, predicate: impl Fn(&MockState) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if predicate(&self.lock()) {
                return;
            }
            if tokio::time::Instant::now() > deadline {
                panic!("timed out waiting for {what}; log: {:?}", self.lock().log);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

fn control_success(request_id: &str, response: Value) -> Value {
    serde_json::json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response}
    })
}

#[async_trait]
impl Transport for MockTransport {
    async fn connect(&mut self) -> Result<()> {
        let mut state = self.lock();
        state.connected += 1;
        if let Some(error) = state.connect_error.clone() {
            return Err(sei_claude_agent_sdk::CLIConnectionError::new(error).into());
        }
        Ok(())
    }

    async fn write(&mut self, data: &[u8]) -> Result<()> {
        {
            let mut state = self.lock();
            for line in data.split(|byte| *byte == b'\n') {
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                let value: Value = serde_json::from_slice(line)?;
                let kind = value["type"].as_str().unwrap_or("?").to_string();
                state.log.push(format!("write:{kind}"));
                state.writes.push(value);
            }
        }
        self.notify.notify_one();
        Ok(())
    }

    async fn close_input(&mut self) -> Result<()> {
        {
            let mut state = self.lock();
            if !state.input_closed {
                state.log.push("close_input".to_string());
            }
            state.input_closed = true;
        }
        self.notify.notify_one();
        Ok(())
    }

    async fn read(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            let notified = self.notify.notified();
            {
                let mut state = self.lock();
                // Answer the latest initialize request once.
                let init_id = state
                    .writes
                    .iter()
                    .rev()
                    .find(|write| write["request"]["subtype"] == "initialize")
                    .and_then(|write| write["request_id"].as_str().map(String::from));
                if let (Some(id), Some(response)) = (init_id, state.init_response.clone()) {
                    if state.answered_init.as_deref() != Some(id.as_str()) {
                        state.answered_init = Some(id.clone());
                        return Ok(Some(serde_json::to_vec(&control_success(&id, response))?));
                    }
                }
                if state.auto_control_responses {
                    while state.auto_cursor < state.writes.len() {
                        let write = state.writes[state.auto_cursor].clone();
                        state.auto_cursor += 1;
                        if write["type"] != "control_request"
                            || write["request"]["subtype"] == "initialize"
                        {
                            continue;
                        }
                        let id = write["request_id"].as_str().unwrap_or_default();
                        let subtype = write["request"]["subtype"].as_str().unwrap_or_default();
                        let frame = match state.canned.get(subtype) {
                            Some(canned) => {
                                let mut response = canned.clone();
                                response["request_id"] = Value::from(id);
                                serde_json::json!({"type": "control_response", "response": response})
                            }
                            None => control_success(id, serde_json::json!({})),
                        };
                        return Ok(Some(serde_json::to_vec(&frame)?));
                    }
                }
                match state.reads.pop_front() {
                    Some(ReadItem::Line(value)) => {
                        let kind = value["type"].as_str().unwrap_or("?").to_string();
                        state.log.push(format!("read:{kind}"));
                        return Ok(Some(serde_json::to_vec(&value)?));
                    }
                    Some(ReadItem::ProcessExit(code)) => {
                        state.log.push("read:exit".to_string());
                        return Err(ClaudeSDKError::Process(ProcessError::new(
                            format!("Claude Code process exited with code {code}"),
                            Some(code),
                            "",
                        )));
                    }
                    Some(ReadItem::Eof) => return Ok(None),
                    None => {}
                }
                if state.closed || state.eof_when_drained {
                    return Ok(None);
                }
            }
            notified.await;
        }
    }

    async fn close(&mut self) -> Result<()> {
        {
            let mut state = self.lock();
            state.log.push("close".to_string());
            state.closed = true;
        }
        self.notify.notify_one();
        Ok(())
    }

    async fn abort(&mut self) -> Result<()> {
        self.lock().log.push("abort".to_string());
        self.close().await
    }
}

pub fn assistant(text: &str) -> Value {
    serde_json::json!({
        "type": "assistant",
        "message": {
            "id": "msg_1",
            "role": "assistant",
            "model": "claude-sonnet-4-5",
            "content": [{"type": "text", "text": text}]
        },
        "session_id": "default"
    })
}

pub fn result_frame() -> Value {
    serde_json::json!({
        "type": "result",
        "subtype": "success",
        "duration_ms": 1,
        "duration_api_ms": 1,
        "is_error": false,
        "num_turns": 1,
        "total_cost_usd": 0.0,
        "session_id": "default",
        "stop_reason": "end_turn"
    })
}

pub fn error_result_frame() -> Value {
    serde_json::json!({
        "type": "result",
        "subtype": "error_max_turns",
        "duration_ms": 1,
        "duration_api_ms": 1,
        "is_error": true,
        "num_turns": 3,
        "total_cost_usd": 0.0,
        "session_id": "sess-err",
        "errors": ["Reached maximum number of turns (3)"],
        "terminal_reason": "max_turns"
    })
}

pub fn session_state(state: &str, host_only: bool) -> Value {
    let mut frame = serde_json::json!({
        "type": "system",
        "subtype": "session_state_changed",
        "state": state,
        "uuid": "u",
        "session_id": "default"
    });
    if host_only {
        frame["sdk_host_only"] = Value::Bool(true);
    }
    frame
}

/// The `error` text of an SDK `mirror_error` system message, else `None`.
pub fn mirror_error_text(message: &sei_claude_agent_sdk::Message) -> Option<String> {
    use sei_claude_agent_sdk::claude_codes::{ClaudeOutput, KnownSystemEvent};
    match message {
        sei_claude_agent_sdk::Message::Output(ClaudeOutput::System(system)) => {
            match system.as_known_system_event()? {
                KnownSystemEvent::MirrorError(mirror) => Some(mirror.error),
                _ => None,
            }
        }
        _ => None,
    }
}

// Fake `claude` scripts for the subprocess transport (`cli_path`).

/// Write an executable `/bin/sh` script. The file handle is closed before
/// the script can be executed (avoids ETXTBSY).
#[cfg(unix)]
pub fn fake_cli(body: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let dir =
        std::env::temp_dir().join(format!("claude-rust-runtime-cli-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("claude");
    {
        let mut file = std::fs::File::create(&script).unwrap();
        write!(file, "#!/bin/sh\n{PRELUDE}{body}").unwrap();
        file.sync_all().unwrap();
    }
    let mut permissions = std::fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script, permissions).unwrap();
    (dir, script)
}

/// Shell helpers: `answer_init` reads the initialize request and answers it.
pub const PRELUDE: &str = r#"
request_id() { printf '%s' "$1" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p'; }
answer_init() {
  read -r line
  id=$(request_id "$line")
  printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"commands":[]}}}\n' "$id"
}
assistant() {
  printf '{"type":"assistant","message":{"id":"msg_1","role":"assistant","model":"m","content":[{"type":"text","text":"%s"}]},"session_id":"s"}\n' "$1"
}
result() {
  printf '{"type":"result","subtype":"success","duration_ms":1,"duration_api_ms":1,"is_error":false,"total_cost_usd":0,"num_turns":1,"session_id":"s"}\n'
}
drain_stdin() { while read -r line; do :; done; }
"#;

#[cfg(unix)]
pub fn pid_alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}
