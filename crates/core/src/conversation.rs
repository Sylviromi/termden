//! An agent's conversation as a list of turns, for views that are not a
//! terminal (the phone app's chat). Read from the same sources as the stats:
//! Claude Code's transcript JSONL and opencode's database, read-only and
//! best effort.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use crate::stats::{claude_sessions, claude_transcript, opencode_db, opencode_sessions};
use crate::{HarnessId, HarnessKind};

/// Only the end of a long transcript is read.
const TAIL_BYTES: u64 = 2 << 20;
const MAX_TEXT: usize = 8000;
const MAX_TOOL: usize = 240;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Turn {
    pub role: Role,
    pub text: String,
    /// Tool turns: the tool's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Tool turns: the call failed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub error: bool,
}

/// The last `limit` turns of the harness's current session (empty for shells
/// and for agents that have not written anything yet).
pub fn conversation(id: HarnessId, kind: HarnessKind, limit: usize) -> Vec<Turn> {
    let mut turns = match kind {
        HarnessKind::ClaudeCode => claude_sessions(id)
            .last()
            .and_then(|s| claude_transcript(s))
            .and_then(|path| tail(&path))
            .map(|text| claude_turns(&text))
            .unwrap_or_default(),
        HarnessKind::OpenCode => opencode_sessions(id, 0)
            .last()
            .map(|s| opencode_turns(s, limit))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let skip = turns.len().saturating_sub(limit);
    turns.drain(..skip);
    turns
}

fn tail(path: &std::path::Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // A cut-off first line would not parse anyway; drop it.
    Some(match len > TAIL_BYTES {
        true => text
            .split_once('\n')
            .map_or(String::new(), |(_, rest)| rest.to_string()),
        false => text,
    })
}

fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

/// One line saying what a tool call does: the agent's own description of it
/// when there is one (a heredoc command says little on a phone), else its
/// path, command or pattern.
fn tool_summary(input: &Value) -> String {
    const KEYS: [&str; 8] = [
        "description",
        "file_path",
        "path",
        "command",
        "pattern",
        "url",
        "query",
        "prompt",
    ];
    let text = KEYS
        .iter()
        .find_map(|key| input.get(key).and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| match input {
            Value::Object(map) if map.is_empty() => String::new(),
            other => other.to_string(),
        });
    clip(text.lines().next().unwrap_or(""), MAX_TOOL)
}

fn push_text(turns: &mut Vec<Turn>, role: Role, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    turns.push(Turn {
        role,
        text: clip(text, MAX_TEXT),
        tool: None,
        error: false,
    });
}

fn push_tool(turns: &mut Vec<Turn>, name: &str, input: &Value, error: bool) {
    turns.push(Turn {
        role: Role::Tool,
        text: tool_summary(input),
        tool: Some(name.to_string()),
        error,
    });
}

/// Claude Code writes one content block per line: prompts as plain strings,
/// replies and tool calls as assistant blocks, tool results as user blocks.
/// Subagent lines (`isSidechain`) and injected text (`isMeta`, `<...>`
/// command wrappers) are left out.
fn claude_turns(jsonl: &str) -> Vec<Turn> {
    let mut turns = Vec::new();
    for line in jsonl.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["isSidechain"] == true || entry["isMeta"] == true {
            continue;
        }
        let content = &entry["message"]["content"];
        match (entry["type"].as_str(), content) {
            (Some("user"), Value::String(text)) if !text.trim_start().starts_with('<') => {
                push_text(&mut turns, Role::User, text)
            }
            (Some("user"), Value::Array(blocks)) => {
                for block in blocks {
                    match block["type"].as_str() {
                        Some("text") => {
                            let text = block["text"].as_str().unwrap_or("");
                            if !text.trim_start().starts_with('<') {
                                push_text(&mut turns, Role::User, text);
                            }
                        }
                        // A failed call marks the tool turn it answers.
                        Some("tool_result") if block["is_error"] == true => {
                            if let Some(turn) =
                                turns.iter_mut().rev().find(|t| t.role == Role::Tool)
                            {
                                turn.error = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
            (Some("assistant"), Value::Array(blocks)) => {
                for block in blocks {
                    match block["type"].as_str() {
                        Some("text") => push_text(
                            &mut turns,
                            Role::Assistant,
                            block["text"].as_str().unwrap_or(""),
                        ),
                        Some("tool_use") => push_tool(
                            &mut turns,
                            block["name"].as_str().unwrap_or("tool"),
                            &block["input"],
                            false,
                        ),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    turns
}

/// opencode keeps each message's content in `session_message.data`: user
/// text, and assistant `text`, `reasoning` and `tool` blocks.
fn opencode_turns(session: &str, limit: usize) -> Vec<Turn> {
    use rusqlite::{Connection, OpenFlags};

    let mut turns = Vec::new();
    let Some(db) = opencode_db() else {
        return turns;
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db, flags) else {
        return turns;
    };
    let _ = conn.busy_timeout(Duration::from_millis(400));
    // Messages, not turns, are limited here: one reply holds several turns.
    let Ok(mut stmt) = conn.prepare(
        "SELECT type, data FROM (SELECT seq, type, data FROM session_message \
         WHERE session_id = ?1 AND type IN ('user', 'assistant') ORDER BY seq DESC LIMIT ?2) \
         ORDER BY seq",
    ) else {
        return turns;
    };
    let Ok(rows) = stmt.query_map((session, limit as i64), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return turns;
    };
    for (kind, data) in rows.flatten() {
        let Ok(data) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        if kind == "user" {
            push_text(&mut turns, Role::User, data["text"].as_str().unwrap_or(""));
            continue;
        }
        for block in data["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("text") => push_text(
                    &mut turns,
                    Role::Assistant,
                    block["text"].as_str().unwrap_or(""),
                ),
                Some("tool") => push_tool(
                    &mut turns,
                    block["name"].as_str().unwrap_or("tool"),
                    &block["state"]["input"],
                    block["state"]["status"] == "error",
                ),
                _ => {}
            }
        }
    }
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_transcript_becomes_turns() {
        let jsonl = [
            r#"{"type":"user","message":{"content":"<command-name>/model</command-name>"}}"#,
            r#"{"type":"user","isMeta":true,"message":{"content":"injected context"}}"#,
            r#"{"type":"user","message":{"content":"fix the build"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hm"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo build\nmore","description":"Build"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":"boom"}]}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"subagent"}]}}"#,
            r#"not json"#,
        ]
        .join("\n");
        let turns = claude_turns(&jsonl);
        let summary: Vec<_> = turns
            .iter()
            .map(|t| (t.role.clone(), t.text.as_str(), t.tool.as_deref(), t.error))
            .collect();
        assert_eq!(
            summary,
            [
                (Role::User, "fix the build", None, false),
                (Role::Assistant, "Looking.", None, false),
                (Role::Tool, "Build", Some("Bash"), true),
            ]
        );
    }

    #[test]
    fn long_text_is_clipped_on_a_char_boundary() {
        assert_eq!(clip("héllo", 2), "hé…");
        assert_eq!(clip("hi", 5), "hi");
    }
}
