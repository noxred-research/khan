//! Inert rendering of schema-validated `session/update` payloads.
//!
//! Everything here is agent-reported data. Rendering produces escaped, bounded text and metadata
//! only: it never opens a file or URL, follows a location, applies a diff or runs a command, and
//! the rendered types carry no behavior that could.

use serde_json::Value;

/// Escape control, escape-sequence and bidirectional-override characters (newline and tab stay)
/// and cap the result at `max_bytes` on a character boundary.
pub fn escape_display(text: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        let escaped = match ch {
            '\n' | '\t' => None,
            c if c.is_control() => Some(c),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' => Some(ch),
            _ => None,
        };
        let piece = match escaped {
            Some(c) => format!("\\u{{{:x}}}", c as u32),
            None => ch.to_string(),
        };
        if out.len() + piece.len() > max_bytes {
            out.push_str("[truncated]");
            break;
        }
        out.push_str(&piece);
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderedToolContent {
    Text(String),
    /// Metadata only; the diff text is not retained and nothing is applied.
    Diff {
        path: String,
        old_bytes: Option<usize>,
        new_bytes: usize,
    },
    Terminal {
        terminal_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTool {
    pub call_id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    /// Agent-reported paths, shown as text. Never opened or read.
    pub locations: Vec<String>,
    pub content: Vec<RenderedToolContent>,
}

/// One agent-reported update, shown as agent-reported (not host-observed) activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedUpdate {
    /// The `sessionUpdate` discriminator, already schema-validated.
    pub kind: String,
    pub text: Option<String>,
    pub tool: Option<RenderedTool>,
    /// Arrived while no prompt was outstanding.
    pub outside_turn: bool,
    /// Arrived after the client sent `session/cancel` for the turn.
    pub after_cancel: bool,
}

impl RenderedUpdate {
    /// A claimed edit, delete or move, or a diff payload, violates the suggestions-only profile.
    pub fn reports_edit(&self) -> bool {
        self.tool.as_ref().is_some_and(|tool| {
            matches!(tool.kind.as_deref(), Some("edit" | "delete" | "move"))
                || tool
                    .content
                    .iter()
                    .any(|c| matches!(c, RenderedToolContent::Diff { .. }))
        })
    }
}

fn str_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn render_block(block: &Value, max: usize) -> String {
    match str_of(block, "type") {
        Some("text") => escape_display(str_of(block, "text").unwrap_or(""), max),
        Some("resource_link") => format!(
            "[resource link, not followed: {}]",
            escape_display(str_of(block, "uri").unwrap_or(""), max)
        ),
        Some(other) => format!("[{} content omitted]", escape_display(other, 32)),
        None => "[content omitted]".to_owned(),
    }
}

fn render_tool_content(item: &Value, max: usize) -> Option<RenderedToolContent> {
    match str_of(item, "type")? {
        "content" => Some(RenderedToolContent::Text(render_block(
            item.get("content")?,
            max,
        ))),
        "diff" => Some(RenderedToolContent::Diff {
            path: escape_display(str_of(item, "path").unwrap_or(""), max),
            old_bytes: str_of(item, "oldText").map(str::len),
            new_bytes: str_of(item, "newText").map_or(0, str::len),
        }),
        "terminal" => Some(RenderedToolContent::Terminal {
            terminal_id: escape_display(str_of(item, "terminalId").unwrap_or(""), 128),
        }),
        _ => None,
    }
}

fn render_tool(update: &Value, max: usize) -> RenderedTool {
    let escaped = |key: &str, cap: usize| str_of(update, key).map(|s| escape_display(s, cap));
    RenderedTool {
        call_id: escape_display(str_of(update, "toolCallId").unwrap_or(""), 128),
        title: escaped("title", max),
        kind: escaped("kind", 32),
        status: escaped("status", 32),
        locations: update
            .get("locations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|l| str_of(l, "path"))
            .map(|p| escape_display(p, max))
            .collect(),
        content: update
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| render_tool_content(c, max))
            .collect(),
    }
}

/// Render one validated `SessionUpdate` object.
pub fn render_update(
    update: &Value,
    max_text: usize,
    outside_turn: bool,
    after_cancel: bool,
) -> RenderedUpdate {
    let kind = str_of(update, "sessionUpdate").unwrap_or("").to_owned();
    let mut rendered = RenderedUpdate {
        kind: kind.clone(),
        text: None,
        tool: None,
        outside_turn,
        after_cancel,
    };
    match kind.as_str() {
        "user_message_chunk" | "agent_message_chunk" | "agent_thought_chunk" => {
            rendered.text = update.get("content").map(|b| render_block(b, max_text));
        }
        "tool_call" | "tool_call_update" => rendered.tool = Some(render_tool(update, max_text)),
        "plan" => {
            let entries: Vec<String> = update
                .get("entries")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|e| str_of(e, "content"))
                .map(|c| escape_display(c, max_text))
                .collect();
            rendered.text = Some(entries.join("\n"));
        }
        _ => {}
    }
    rendered
}
