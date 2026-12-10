//! Sanitized per-connection frame transcript. Disclosed source text is never retained: prompt text
//! is replaced by its byte length and SHA-256. Oversize strings are digested. Frames that failed
//! to parse are recorded as a failure class and length only.

use serde_json::{Map, Value, json};

use crate::digest::sha256_hex;

/// TEST-PROFILE DEFAULT, pending owner approval: entries retained per connection.
pub const MAX_TRANSCRIPT_ENTRIES: usize = 8192;
const MAX_RETAINED_STRING_BYTES: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    ClientToAgent,
    AgentToClient,
}

impl Dir {
    pub fn label(self) -> &'static str {
        match self {
            Self::ClientToAgent => "client_to_agent",
            Self::AgentToClient => "agent_to_client",
        }
    }
}

fn digest_string(text: &str) -> String {
    format!(
        "<{} bytes sha256:{}>",
        text.len(),
        sha256_hex(text.as_bytes())
    )
}

fn shrink(value: &Value) -> Value {
    match value {
        Value::String(s) if s.len() > MAX_RETAINED_STRING_BYTES => Value::String(digest_string(s)),
        Value::Array(items) => Value::Array(items.iter().map(shrink).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), shrink(v)))
                .collect::<Map<_, _>>(),
        ),
        other => other.clone(),
    }
}

/// Sanitize one frame for retention. `session/prompt` text blocks sent by the client carry
/// approved source; they are replaced by length and digest.
pub fn sanitize_frame(dir: Dir, frame: &Value) -> Value {
    let mut out = shrink(frame);
    if dir == Dir::ClientToAgent
        && out.get("method").and_then(Value::as_str) == Some("session/prompt")
        && let Some(blocks) = out
            .get_mut("params")
            .and_then(|p| p.get_mut("prompt"))
            .and_then(Value::as_array_mut)
    {
        for block in blocks {
            if let Some(text) = block.get("text").and_then(Value::as_str).map(digest_string) {
                block["text"] = Value::String(text);
            }
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptEntry {
    pub seq: u64,
    pub dir: Dir,
    pub body: Value,
}

#[derive(Debug, Default)]
pub struct Transcript {
    entries: Vec<TranscriptEntry>,
    next_seq: u64,
    dropped: u64,
}

impl Transcript {
    fn push(&mut self, dir: Dir, body: Value) {
        self.next_seq += 1;
        if self.entries.len() >= MAX_TRANSCRIPT_ENTRIES {
            self.dropped += 1;
            return;
        }
        self.entries.push(TranscriptEntry {
            seq: self.next_seq,
            dir,
            body,
        });
    }

    pub fn record_frame(&mut self, dir: Dir, frame: &Value) {
        self.push(dir, json!({ "frame": sanitize_frame(dir, frame) }));
    }

    /// A line that did not become a frame: failure class and length only.
    pub fn record_failure(&mut self, dir: Dir, code: &str) {
        self.push(dir, json!({ "failure": code }));
    }

    pub fn entries(&self) -> &[TranscriptEntry] {
        &self.entries
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// One JSON object per line: `{"seq":N,"dir":"...", "frame":{...}|"failure":"..."}`.
    pub fn to_jsonl(&self) -> String {
        let mut out = String::new();
        for entry in &self.entries {
            let mut line = Map::new();
            line.insert("seq".into(), json!(entry.seq));
            line.insert("dir".into(), json!(entry.dir.label()));
            if let Some(body) = entry.body.as_object() {
                for (k, v) in body {
                    line.insert(k.clone(), v.clone());
                }
            }
            out.push_str(&Value::Object(line).to_string());
            out.push('\n');
        }
        out
    }
}
