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
/// A tool call's input and output, each, as shown when the call is opened.
const MAX_DETAIL: usize = 2000;
/// Larger images are left out (a phone reply should stay a few MiB).
const MAX_IMAGE: usize = 4 << 20;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    /// The model's reasoning, when the transcript keeps it.
    Thinking,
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
    /// Tool turns: the call's input and output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Images (data URLs): pasted into a prompt or returned by a tool.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// User turns: typed while the agent works, not handed to it yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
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
        HarnessKind::OpenCode => latest_opencode(&opencode_sessions(id, 0))
            .map(|s| opencode_turns(&s, limit))
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let skip = turns.len().saturating_sub(limit);
    turns.drain(..skip);
    turns
}

/// Why an opencode tile's conversation is empty: termden cannot find or read
/// opencode's sessions, or the tile has none yet. Shown on the phone, which
/// otherwise has nothing to tell an unreadable chat from an empty one.
pub fn opencode_empty_reason(id: HarnessId) -> String {
    use rusqlite::{Connection, OpenFlags};

    let Some(db) = opencode_db() else {
        return "termden cannot find opencode's database (opencode/opencode.db in \
                $XDG_DATA_HOME or ~/.local/share)"
            .into();
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(&db, flags) else {
        return format!("termden cannot open {}", db.display());
    };
    let _ = conn.busy_timeout(Duration::from_millis(400));
    for table in [
        "session_v2",
        "session_message",
        "instruction_state",
        "instruction_blob",
    ] {
        let found = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |_| Ok(()),
            )
            .is_ok();
        if !found {
            return format!(
                "this opencode version stores its sessions differently (no {table} table); \
                 termden reads opencode 2.4 and later"
            );
        }
    }
    if opencode_sessions(id, 0).is_empty() {
        return "no opencode session of this tile yet: it starts with the first message \
                (a tile started by an older termden needs a restart)"
            .into();
    }
    "termden found this tile's opencode session but no messages it can read".into()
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
    const KEYS: [&str; 9] = [
        "description",
        "file_path",
        "path",
        "command",
        "pattern",
        "url",
        "query",
        "prompt",
        // opencode's `execute`: a script calling the other tools.
        "code",
    ];
    let text = KEYS
        .iter()
        .find_map(|key| input.get(key).and_then(Value::as_str))
        // AskUserQuestion: the (first) question.
        .or_else(|| input["questions"][0]["question"].as_str())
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
        detail: None,
        images: Vec::new(),
        queued: false,
    });
}

fn push_tool(turns: &mut Vec<Turn>, name: &str, input: &Value, error: bool) {
    turns.push(Turn {
        role: Role::Tool,
        text: tool_summary(input),
        tool: Some(name.to_string()),
        error,
        detail: Some(clip(&tool_input(input), MAX_DETAIL)),
        images: Vec::new(),
        queued: false,
    });
}

/// A pasted image becomes a user turn of its own.
fn push_image(turns: &mut Vec<Turn>, url: Option<String>) {
    if let Some(url) = url {
        turns.push(Turn {
            role: Role::User,
            text: String::new(),
            tool: None,
            error: false,
            detail: None,
            images: vec![url],
            queued: false,
        });
    }
}

/// A tool's input as `key: value` lines, multi-line strings kept as written.
fn tool_input(input: &Value) -> String {
    match input {
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| match value {
                Value::String(text) => format!("{key}: {text}"),
                other => format!("{key}: {other}"),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

/// Adds a tool's output and images to its turn.
fn add_result(turn: &mut Turn, output: &str, images: Vec<String>) {
    let output = output.trim();
    if !output.is_empty() {
        let detail = turn.detail.get_or_insert_default();
        if !detail.is_empty() {
            detail.push_str("\n\n");
        }
        detail.push_str(&clip(output, MAX_DETAIL));
    }
    turn.images.extend(images);
}

fn data_url(mime: &str, base64: &str) -> Option<String> {
    (mime.starts_with("image/") && base64.len() <= MAX_IMAGE)
        .then(|| format!("data:{mime};base64,{base64}"))
}

/// Claude's `{"type": "image", "source": {"type": "base64", ...}}` block.
fn claude_image(block: &Value) -> Option<String> {
    let source = &block["source"];
    (block["type"] == "image" && source["type"] == "base64").then_some(())?;
    data_url(source["media_type"].as_str()?, source["data"].as_str()?)
}

/// Claude Code writes one content block per line: prompts as plain strings,
/// replies, thinking and tool calls as assistant blocks, tool results (text
/// and images) as user blocks. Redacted thinking is empty and left out.
/// Subagent lines (`isSidechain`) and injected text (`isMeta`, `<...>`
/// command wrappers) are left out. A prompt typed while Claude works is a
/// `queue-operation`: `enqueue`, then `remove` (absorbed mid-turn) or
/// `dequeue` (it becomes the next plain prompt, so its queued copy goes).
fn claude_turns(jsonl: &str) -> Vec<Turn> {
    let mut turns = Vec::new();
    // tool_use id -> its turn, for the result that answers it.
    let mut calls = std::collections::HashMap::<String, usize>::new();
    // Queued prompts by turn index, oldest first; dequeued ones are dropped.
    let mut queue = std::collections::VecDeque::new();
    let mut dropped = Vec::new();
    for line in jsonl.lines() {
        let Ok(entry) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if entry["isSidechain"] == true || entry["isMeta"] == true {
            continue;
        }
        if entry["type"] == "queue-operation" {
            let text = entry["content"].as_str().unwrap_or("");
            match entry["operation"].as_str() {
                Some("enqueue") if !text.trim().is_empty() && !text.starts_with('<') => {
                    queue.push_back(turns.len());
                    push_text(&mut turns, Role::User, text);
                    if let Some(turn) = turns.last_mut() {
                        turn.queued = true;
                    }
                }
                Some(op @ ("remove" | "dequeue")) => {
                    let text = clip(text.trim(), MAX_TEXT);
                    let Some(pos) = queue.iter().position(|&at| turns[at].text == text) else {
                        continue;
                    };
                    let at = queue.remove(pos).unwrap_or_default();
                    match op {
                        "remove" => turns[at].queued = false,
                        _ => dropped.push(at),
                    }
                }
                _ => {}
            }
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
                        Some("image") => push_image(&mut turns, claude_image(block)),
                        Some("tool_result") => {
                            let Some(&at) =
                                block["tool_use_id"].as_str().and_then(|id| calls.get(id))
                            else {
                                continue;
                            };
                            let (output, images) = match &block["content"] {
                                Value::String(text) => (text.clone(), Vec::new()),
                                Value::Array(parts) => (
                                    parts
                                        .iter()
                                        .filter_map(|p| p["text"].as_str())
                                        .collect::<Vec<_>>()
                                        .join("\n"),
                                    parts.iter().filter_map(claude_image).collect(),
                                ),
                                _ => Default::default(),
                            };
                            turns[at].error |= block["is_error"] == true;
                            add_result(&mut turns[at], &output, images);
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
                        Some("thinking") => push_text(
                            &mut turns,
                            Role::Thinking,
                            block["thinking"].as_str().unwrap_or(""),
                        ),
                        Some("tool_use") => {
                            if let Some(id) = block["id"].as_str() {
                                calls.insert(id.to_string(), turns.len());
                            }
                            push_tool(
                                &mut turns,
                                block["name"].as_str().unwrap_or("tool"),
                                &block["input"],
                                false,
                            )
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    let mut at = 0;
    turns.retain(|_| {
        at += 1;
        !dropped.contains(&(at - 1))
    });
    turns
}

/// An opencode tile's model (`provider/model`, from its last reply) and the
/// models used most recently across opencode, newest first, at most `max`.
pub fn opencode_models(id: HarnessId, max: usize) -> (Option<String>, Vec<String>) {
    use rusqlite::{Connection, OpenFlags};

    let Some(db) = opencode_db() else {
        return (None, Vec::new());
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db, flags) else {
        return (None, Vec::new());
    };
    let _ = conn.busy_timeout(Duration::from_millis(400));
    let model =
        "json_extract(data, '$.model.providerID') || '/' || json_extract(data, '$.model.id')";
    let current = latest_opencode(&opencode_sessions(id, 0)).and_then(|session| {
        conn.query_row(
            &format!(
                "SELECT {model} FROM session_message WHERE session_id = ?1 \
                 AND type = 'assistant' ORDER BY seq DESC LIMIT 1"
            ),
            [session],
            |row| row.get::<_, String>(0),
        )
        .ok()
    });
    let mut recent: Vec<String> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT {model} FROM session_message WHERE type = 'assistant' \
         ORDER BY time_created DESC LIMIT 400"
    )) && let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0))
    {
        for model in rows.flatten() {
            if recent.len() < max && !recent.contains(&model) {
                recent.push(model);
            }
        }
    }
    (current, recent)
}

/// The session used last. Not the newest: an opencode tile often resumes an
/// older session, and harness ids repeat across termden instances.
fn latest_opencode(sessions: &[String]) -> Option<String> {
    use rusqlite::{Connection, OpenFlags};

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(opencode_db()?, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(400));
    sessions
        .iter()
        .filter_map(|id| {
            let updated: i64 = conn
                .query_row(
                    "SELECT time_updated FROM session_v2 WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .ok()?;
            Some((updated, id))
        })
        .max()
        .map(|(_, id)| id.clone())
}

/// opencode keeps each message's content in `session_message.data`: user
/// text and files, and assistant `text`, `reasoning` and `tool` blocks.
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
        "SELECT id, type, data FROM (SELECT id, seq, type, data FROM session_message \
         WHERE session_id = ?1 AND type IN ('user', 'assistant') ORDER BY seq DESC LIMIT ?2) \
         ORDER BY seq",
    ) else {
        return turns;
    };
    let Ok(rows) = stmt.query_map((session, limit as i64), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    }) else {
        return turns;
    };
    let rows: Vec<_> = rows.flatten().collect();
    // opencode 2.4 keeps an assistant message's blocks in `session_part`
    // (one row each, same shape) and leaves `content` empty.
    let mut parts = conn
        .prepare("SELECT data FROM session_part WHERE message_id = ?1 ORDER BY ordinal")
        .ok();
    for (id, kind, data) in rows {
        let Ok(data) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        if kind == "user" {
            push_text(&mut turns, Role::User, data["text"].as_str().unwrap_or(""));
            for file in data["files"].as_array().into_iter().flatten() {
                let inline = file["source"]["type"] == "inline";
                push_image(
                    &mut turns,
                    file["mime"]
                        .as_str()
                        .zip(file["data"].as_str())
                        .filter(|_| inline)
                        .and_then(|(mime, data)| data_url(mime, data)),
                );
            }
            continue;
        }
        let blocks = match data["content"].as_array() {
            Some(blocks) if !blocks.is_empty() => blocks.clone(),
            _ => parts
                .as_mut()
                .and_then(|stmt| {
                    stmt.query_map([&id], |row| row.get::<_, String>(0))
                        .ok()
                        .map(|rows| rows.flatten().collect::<Vec<_>>())
                })
                .unwrap_or_default()
                .iter()
                .filter_map(|part| serde_json::from_str(part).ok())
                .collect(),
        };
        for block in &blocks {
            match block["type"].as_str() {
                Some("text") => push_text(
                    &mut turns,
                    Role::Assistant,
                    block["text"].as_str().unwrap_or(""),
                ),
                Some("reasoning") => push_text(
                    &mut turns,
                    Role::Thinking,
                    block["text"].as_str().unwrap_or(""),
                ),
                Some("tool") => {
                    let state = &block["state"];
                    push_tool(
                        &mut turns,
                        block["name"].as_str().unwrap_or("tool"),
                        &state["input"],
                        state["status"] == "error",
                    );
                    let parts = state["content"].as_array().into_iter().flatten();
                    let output = parts
                        .clone()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    // Images come back as `file` parts holding a data URL.
                    let images = parts
                        .filter(|p| p["type"] == "file")
                        .filter_map(|p| p["uri"].as_str())
                        .filter(|uri| uri.starts_with("data:image/") && uri.len() <= MAX_IMAGE)
                        .map(str::to_string)
                        .collect();
                    if let Some(turn) = turns.last_mut() {
                        add_result(turn, &output, images);
                    }
                }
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
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Bash","input":{"command":"cargo build\nmore","description":"Build"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"b","name":"Read","input":{"file_path":"x.png"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"b","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBO"}}]}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","is_error":true,"content":"boom"}]}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"subagent"}]}}"#,
            r#"{"type":"queue-operation","operation":"enqueue","content":"also lint"}"#,
            r#"{"type":"queue-operation","operation":"remove","content":"also lint","reason":"absorbed_mid_turn"}"#,
            r#"{"type":"queue-operation","operation":"enqueue","content":"then push"}"#,
            r#"{"type":"queue-operation","operation":"dequeue","content":"then push"}"#,
            r#"{"type":"user","message":{"content":"then push"}}"#,
            r#"{"type":"queue-operation","operation":"enqueue","content":"and tag"}"#,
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
                (Role::Thinking, "hm", None, false),
                (Role::Assistant, "Looking.", None, false),
                (Role::Tool, "Build", Some("Bash"), true),
                (Role::Tool, "x.png", Some("Read"), false),
                (Role::User, "also lint", None, false),
                (Role::User, "then push", None, false),
                (Role::User, "and tag", None, false),
            ]
        );
        let queued: Vec<_> = turns.iter().map(|t| t.queued).collect();
        assert_eq!(queued[5..], [false, false, true]);
        assert_eq!(
            turns[3].detail.as_deref(),
            Some("command: cargo build\nmore\ndescription: Build\n\nboom")
        );
        assert_eq!(turns[4].images, ["data:image/png;base64,iVBO"]);
    }

    #[test]
    fn long_text_is_clipped_on_a_char_boundary() {
        assert_eq!(clip("héllo", 2), "hé…");
        assert_eq!(clip("hi", 5), "hi");
    }
}
