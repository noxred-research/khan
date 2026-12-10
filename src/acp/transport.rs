//! Newline-delimited UTF-8 JSON-RPC 2.0 over a byte stream (ACP stdio transport).
//!
//! This is not `Content-Length` framing and the parser never guesses another framing after a
//! failure. Buffering before a newline is bounded; a malformed frame, stdout noise, an oversize
//! line, output exhaustion or EOF each become a typed error and the owning connection closes.

use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use super::error::{AcpError, AcpResult, ErrorKind};
use super::process::{CleanupReport, OwnedProcess, StderrCapture};

/// Numeric budgets for one connection.
///
/// Every value below is a TEST-PROFILE DEFAULT chosen conservatively by the implementer so the
/// fixture suite is bounded. None of them is owner-approved; the proposal requires documented
/// owner-approved values before qualification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budgets {
    /// Longest accepted line (excluding the newline) in either direction.
    pub max_frame_bytes: usize,
    /// Total inbound bytes accepted per connection.
    pub max_total_inbound_bytes: u64,
    /// Total inbound frames accepted per connection.
    pub max_inbound_frames: u64,
    /// Inbound frames buffered between the reader thread and the client.
    pub inbound_queue_frames: usize,
    /// Outbound frames queued for the writer thread.
    pub outbound_queue_frames: usize,
    /// Retained stderr bytes; the remainder is drained and counted, never retained.
    pub max_stderr_bytes: usize,
    /// Agent-to-client requests answered per connection.
    pub max_agent_requests: usize,
    /// Rendered `session/update` items retained per connection.
    pub max_rendered_updates: usize,
    /// Escaped display bytes retained per rendered text field.
    pub max_rendered_text_bytes: usize,
    /// Bytes of text (instruction + selection + framing) in one `session/prompt`.
    pub max_prompt_text_bytes: usize,
    /// Audit events retained per connection.
    pub max_events: usize,
    pub initialize_timeout: Duration,
    pub session_new_timeout: Duration,
    /// Time allowed for a prompt response after `session/cancel`.
    pub cancel_deadline: Duration,
    /// Time allowed for a `session/close` response.
    pub close_timeout: Duration,
    /// Time the launched leader gets to exit after stdin closes before the group is killed.
    pub process_grace: Duration,
}

impl Budgets {
    /// TEST-PROFILE DEFAULTS. Pending owner approval; never claim these as approved.
    pub const TEST_PROFILE: Budgets = Budgets {
        max_frame_bytes: 1024 * 1024,
        max_total_inbound_bytes: 16 * 1024 * 1024,
        max_inbound_frames: 20_000,
        inbound_queue_frames: 64,
        outbound_queue_frames: 16,
        max_stderr_bytes: 64 * 1024,
        max_agent_requests: 1024,
        max_rendered_updates: 2048,
        max_rendered_text_bytes: 8 * 1024,
        max_prompt_text_bytes: 128 * 1024,
        max_events: 1024,
        initialize_timeout: Duration::from_secs(10),
        session_new_timeout: Duration::from_secs(10),
        cancel_deadline: Duration::from_secs(5),
        close_timeout: Duration::from_secs(2),
        process_grace: Duration::from_secs(1),
    };
}

impl Default for Budgets {
    fn default() -> Self {
        Self::TEST_PROFILE
    }
}

/// A classified JSON-RPC 2.0 message.
#[derive(Debug, Clone, PartialEq)]
pub enum Envelope {
    Request {
        id: Value,
        method: String,
        params: Option<Value>,
    },
    Notification {
        method: String,
        params: Option<Value>,
    },
    Response {
        id: Value,
        outcome: ResponseOutcome,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResponseOutcome {
    Result(Value),
    Error(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub bytes: usize,
    pub value: Value,
    pub envelope: Envelope,
}

fn usable_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

/// TEST-PROFILE DEFAULTS, pending owner approval: nesting depth and token budget of one frame's
/// JSON value (the parser additionally caps input at 1 MiB and depth at 64).
pub const JSON_MAX_DEPTH: usize = 64;
pub const JSON_MAX_TOKENS: usize = 100_000;

/// Parse one JSON value with the bounded, duplicate-key-rejecting parser of `crate::protocol`.
/// A duplicate key in ANY object (nested objects and array elements included) is
/// `duplicate_json_key`; a depth/token/size overrun is `json_budget_exceeded`.
pub fn parse_strict_json(bytes: &[u8]) -> AcpResult<Value> {
    crate::protocol::parse_json(bytes, JSON_MAX_DEPTH, JSON_MAX_TOKENS).map_err(|error| {
        // protocol::parse_json reports typed conditions only as messages; the tests pin them.
        let message = error.0;
        if message.contains("duplicate JSON object key") {
            AcpError::new(
                ErrorKind::DuplicateJsonKey,
                "an object repeats a key (anywhere in the value)",
            )
        } else if message.contains("budget") {
            AcpError::new(
                ErrorKind::JsonBudgetExceeded,
                "JSON size, depth or token budget exceeded",
            )
        } else {
            AcpError::new(ErrorKind::InvalidJson, "malformed JSON")
        }
    })
}

/// Decode one newline-stripped line into a classified frame.
pub fn parse_frame(line: &[u8]) -> AcpResult<Frame> {
    if line.is_empty() {
        return Err(AcpError::new(ErrorKind::EmptyFrame, "empty line"));
    }
    let text = std::str::from_utf8(line).map_err(|e| {
        AcpError::new(
            ErrorKind::InvalidUtf8,
            format!("valid up to byte {}", e.valid_up_to()),
        )
    })?;
    match text.bytes().find(|b| !b.is_ascii_whitespace()) {
        None => return Err(AcpError::new(ErrorKind::EmptyFrame, "blank line")),
        Some(b'{') | Some(b'[') => {}
        Some(_) => {
            return Err(AcpError::new(
                ErrorKind::StdoutNoise,
                format!("{} byte line does not start a JSON value", line.len()),
            ));
        }
    }
    let value = parse_strict_json(text.as_bytes())?;
    let envelope = classify(&value)?;
    Ok(Frame {
        bytes: line.len(),
        value,
        envelope,
    })
}

fn bad(detail: &str) -> AcpError {
    AcpError::new(ErrorKind::InvalidEnvelope, detail.to_owned())
}

/// JSON-RPC 2.0 envelope classification. Batches and non-object values are rejected.
pub fn classify(value: &Value) -> AcpResult<Envelope> {
    let Some(object) = value.as_object() else {
        return Err(bad(
            "JSON-RPC batches and non-object frames are not supported",
        ));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(bad("jsonrpc member is not \"2.0\""));
    }
    let has = |k: &str| object.contains_key(k);
    if let Some(method) = object.get("method") {
        let Some(method) = method.as_str() else {
            return Err(bad("method is not a string"));
        };
        if has("result") || has("error") {
            return Err(bad("request/notification carries result or error"));
        }
        let params = object.get("params").cloned();
        return match object.get("id") {
            Some(id) if usable_id(id) => Ok(Envelope::Request {
                id: id.clone(),
                method: method.to_owned(),
                params,
            }),
            Some(_) => Err(bad("request id is not a string or integer")),
            None => Ok(Envelope::Notification {
                method: method.to_owned(),
                params,
            }),
        };
    }
    let Some(id) = object.get("id") else {
        return Err(bad("message has neither method nor id"));
    };
    if !(usable_id(id) || id.is_null()) {
        return Err(bad("response id is not a string, integer or null"));
    }
    match (object.get("result"), object.get("error")) {
        (Some(result), None) => Ok(Envelope::Response {
            id: id.clone(),
            outcome: ResponseOutcome::Result(result.clone()),
        }),
        (None, Some(error)) => Ok(Envelope::Response {
            id: id.clone(),
            outcome: ResponseOutcome::Error(error.clone()),
        }),
        _ => Err(bad("response needs exactly one of result and error")),
    }
}

/// Splits a byte stream into newline-terminated lines with bounded pre-newline buffering.
#[derive(Debug)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
    max_frame_bytes: usize,
    max_total_bytes: u64,
    max_frames: u64,
    total_bytes: u64,
    frames: u64,
}

impl FrameDecoder {
    pub fn new(budgets: &Budgets) -> Self {
        Self {
            buffer: Vec::new(),
            max_frame_bytes: budgets.max_frame_bytes,
            max_total_bytes: budgets.max_total_inbound_bytes,
            max_frames: budgets.max_inbound_frames,
            total_bytes: 0,
            frames: 0,
        }
    }

    /// Feed bytes; every completed line (newline removed) is appended to `lines`.
    pub fn feed(&mut self, mut bytes: &[u8], lines: &mut Vec<Vec<u8>>) -> AcpResult<()> {
        self.total_bytes += bytes.len() as u64;
        if self.total_bytes > self.max_total_bytes {
            return Err(AcpError::new(
                ErrorKind::OutputExhausted,
                format!("inbound byte budget {} exceeded", self.max_total_bytes),
            ));
        }
        while !bytes.is_empty() {
            let newline = bytes.iter().position(|b| *b == b'\n');
            let segment = &bytes[..newline.unwrap_or(bytes.len())];
            if self.buffer.len() + segment.len() > self.max_frame_bytes {
                return Err(AcpError::new(
                    ErrorKind::FrameTooLarge,
                    format!(
                        "line exceeds {} bytes before a newline",
                        self.max_frame_bytes
                    ),
                ));
            }
            self.buffer.extend_from_slice(segment);
            let Some(at) = newline else { break };
            self.frames += 1;
            if self.frames > self.max_frames {
                return Err(AcpError::new(
                    ErrorKind::OutputExhausted,
                    format!("inbound frame budget {} exceeded", self.max_frames),
                ));
            }
            lines.push(std::mem::take(&mut self.buffer));
            bytes = &bytes[at + 1..];
        }
        Ok(())
    }

    /// EOF: a partially received line is a protocol failure.
    pub fn finish(&self) -> AcpResult<()> {
        if self.buffer.is_empty() {
            Ok(())
        } else {
            Err(AcpError::new(
                ErrorKind::TruncatedFrame,
                format!("EOF after {} bytes without a newline", self.buffer.len()),
            ))
        }
    }
}

/// What the reader thread reports. Every item is tagged with its connection epoch.
#[derive(Debug)]
pub enum InboundEvent {
    Frame(Frame),
    Failed(AcpError),
    Eof,
}

#[derive(Debug)]
pub struct Inbound {
    pub epoch: u64,
    pub event: InboundEvent,
}

fn spawn_reader(
    epoch: u64,
    mut reader: Box<dyn Read + Send>,
    budgets: &Budgets,
    tx: SyncSender<Inbound>,
) {
    let mut decoder = FrameDecoder::new(budgets);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            let read = match reader.read(&mut chunk) {
                Ok(0) => {
                    let event = match decoder.finish() {
                        Ok(()) => InboundEvent::Eof,
                        Err(error) => InboundEvent::Failed(error),
                    };
                    let _ = tx.send(Inbound { epoch, event });
                    return;
                }
                Ok(n) => n,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    let failure =
                        AcpError::new(ErrorKind::UnexpectedEof, format!("read failed: {error}"));
                    let _ = tx.send(Inbound {
                        epoch,
                        event: InboundEvent::Failed(failure),
                    });
                    return;
                }
            };
            let mut lines = Vec::new();
            let fed = decoder.feed(&chunk[..read], &mut lines);
            for line in lines {
                let event = match parse_frame(&line) {
                    Ok(frame) => InboundEvent::Frame(frame),
                    Err(error) => InboundEvent::Failed(error),
                };
                let failed = matches!(event, InboundEvent::Failed(_));
                if tx.send(Inbound { epoch, event }).is_err() || failed {
                    return;
                }
            }
            if let Err(error) = fed {
                let _ = tx.send(Inbound {
                    epoch,
                    event: InboundEvent::Failed(error),
                });
                return;
            }
        }
    });
}

fn spawn_writer(
    mut writer: Box<dyn Write + Send>,
    rx: Receiver<Vec<u8>>,
    failure: Arc<Mutex<Option<String>>>,
) {
    std::thread::spawn(move || {
        while let Ok(frame) = rx.recv() {
            let outcome = writer.write_all(&frame).and_then(|()| writer.flush());
            if let Err(error) = outcome {
                *failure.lock().unwrap_or_else(|p| p.into_inner()) = Some(error.to_string());
                return;
            }
        }
    });
}

/// One connection epoch: reader thread, writer thread and (optionally) the owned child.
pub struct Connection {
    epoch: u64,
    budgets: Budgets,
    inbound: Receiver<Inbound>,
    outbound: Option<SyncSender<Vec<u8>>>,
    write_failure: Arc<Mutex<Option<String>>>,
    process: Option<OwnedProcess>,
    stderr: Option<Arc<StderrCapture>>,
}

impl Connection {
    pub fn from_streams(
        epoch: u64,
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
        budgets: Budgets,
    ) -> Self {
        let (inbound_tx, inbound) = mpsc::sync_channel(budgets.inbound_queue_frames.max(1));
        let (outbound_tx, outbound_rx) = mpsc::sync_channel(budgets.outbound_queue_frames.max(1));
        let write_failure = Arc::new(Mutex::new(None));
        spawn_reader(epoch, reader, &budgets, inbound_tx);
        spawn_writer(writer, outbound_rx, Arc::clone(&write_failure));
        Self {
            epoch,
            budgets,
            inbound,
            outbound: Some(outbound_tx),
            write_failure,
            process: None,
            stderr: None,
        }
    }

    pub fn with_process(mut self, process: OwnedProcess, stderr: Arc<StderrCapture>) -> Self {
        self.process = Some(process);
        self.stderr = Some(stderr);
        self
    }

    /// Replace the inbound queue so a unit test can inject frames with a chosen epoch tag.
    #[cfg(test)]
    pub(crate) fn set_inbound_for_test(&mut self, inbound: Receiver<Inbound>) {
        self.inbound = inbound;
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn budgets(&self) -> &Budgets {
        &self.budgets
    }

    /// Serialize and queue one frame. Returns the frame length in bytes (without the newline).
    pub fn send(&self, value: &Value) -> AcpResult<usize> {
        if let Some(why) = self
            .write_failure
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
        {
            return Err(AcpError::new(ErrorKind::WriteFailed, why));
        }
        let mut bytes = serde_json::to_vec(value)
            .map_err(|e| AcpError::new(ErrorKind::InvalidJson, format!("serialize: {e}")))?;
        if bytes.len() > self.budgets.max_frame_bytes {
            return Err(AcpError::new(
                ErrorKind::OutboundTooLarge,
                format!(
                    "{} byte frame exceeds {}",
                    bytes.len(),
                    self.budgets.max_frame_bytes
                ),
            ));
        }
        let length = bytes.len();
        bytes.push(b'\n');
        let Some(outbound) = self.outbound.as_ref() else {
            return Err(AcpError::new(ErrorKind::WriteFailed, "connection closed"));
        };
        match outbound.try_send(bytes) {
            Ok(()) => Ok(length),
            Err(TrySendError::Full(_)) => Err(AcpError::new(
                ErrorKind::OutputExhausted,
                "outbound queue full",
            )),
            Err(TrySendError::Disconnected(_)) => {
                Err(AcpError::new(ErrorKind::WriteFailed, "writer stopped"))
            }
        }
    }

    /// Wait up to `timeout` for one inbound item; `Ok(None)` is a timeout.
    pub fn recv(&self, timeout: Duration) -> AcpResult<Option<Inbound>> {
        match self.inbound.recv_timeout(timeout) {
            Ok(item) => Ok(Some(item)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(AcpError::new(
                ErrorKind::UnexpectedEof,
                "reader stopped without reporting",
            )),
        }
    }

    /// Retained stderr and the dropped byte count. Call after `close` so the drain thread has
    /// seen EOF; the wait for that is bounded by `STDERR_DRAIN_WAIT`.
    pub fn stderr_snapshot(&self) -> Option<(Vec<u8>, u64)> {
        self.stderr
            .as_ref()
            .map(|s| s.snapshot_after_exit(super::process::STDERR_DRAIN_WAIT))
    }

    /// Close stdin, then terminate and reap the owned child (if any).
    pub fn close(&mut self) -> Option<CleanupReport> {
        self.outbound = None;
        let grace = self.budgets.process_grace;
        self.process.as_mut().map(|p| p.terminate(grace))
    }
}
