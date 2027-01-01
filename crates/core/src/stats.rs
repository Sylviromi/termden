//! Per-harness usage, read from the agents' own session data.
//!
//! termden does not count tokens itself and persists nothing: Claude Code's
//! transcript JSONL and opencode's SQLite database are the source of truth, so
//! the numbers match what the agents report and survive app restarts.
//!
//! Every read here is read-only and best effort. A missing or half-written
//! file means "unknown" (`None`), never zero.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::state::runtime_dir;
use crate::{HarnessId, HarnessKind};

/// Token counts as the providers report them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    /// Prompt tokens the model processed from scratch. Claude reports these
    /// split into uncached input and cache writes; both are new input.
    pub fn fresh_input(self) -> u64 {
        self.input + self.cache_write
    }

    /// Everything that passed through the model, cache included.
    pub fn total(self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    pub fn add(&mut self, other: Usage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }

    fn sub(&mut self, other: Usage) {
        self.input -= other.input.min(self.input);
        self.output -= other.output.min(self.output);
        self.cache_read -= other.cache_read.min(self.cache_read);
        self.cache_write -= other.cache_write.min(self.cache_write);
    }
}

/// Every Claude Code session a harness has been in, oldest first: its
/// SessionStart hook (`termdenctl session-hook`) adds one line on start,
/// `/clear` and `--resume`.
///
/// A harness launched without that hook has none until it is restarted.
pub fn claude_sessions(id: HarnessId) -> Vec<String> {
    fs::read_to_string(harness_dir(id).join("session.id"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(String::from)
        .collect()
}

/// One plan limit window (a 5-hour session, a week, a month).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limit {
    pub label: &'static str,
    pub used_percent: f64,
    /// Unix seconds.
    pub resets_at: Option<u64>,
}

/// What the status line input of one Claude tile says.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeStatus {
    /// Unix seconds the status line last ran.
    pub at: u64,
    pub context_percent: Option<f64>,
    /// Plan limits; empty for API-key sessions.
    pub limits: Vec<Limit>,
}

/// The status line input `termdenctl statusline` saved for a harness.
pub fn claude_status(id: HarnessId) -> Option<ClaudeStatus> {
    let path = harness_dir(id).join("status.json");
    let at = fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_secs();
    parse_status(&fs::read_to_string(path).ok()?, at)
}

fn parse_status(text: &str, at: u64) -> Option<ClaudeStatus> {
    let value: Value = serde_json::from_str(text).ok()?;
    let limits = [("5h session", "five_hour"), ("week", "seven_day")]
        .into_iter()
        .filter_map(|(label, key)| {
            let limit = &value["rate_limits"][key];
            Some(Limit {
                label,
                used_percent: limit["used_percentage"].as_f64()?,
                resets_at: limit["resets_at"].as_u64(),
            })
        })
        .collect();
    Some(ClaudeStatus {
        at,
        context_percent: value["context_window"]["used_percentage"].as_f64(),
        limits,
    })
}

/// The usage endpoint OpenCode documents for Go, Go Plus and Go Teams
/// (opencode.ai/docs/go): `Authorization: Bearer <the key used for Go>`.
const GO_USAGE_URL: &str = "https://opencode.ai/inference/go/v1/usage";

/// opencode Go plan limits: the documented usage endpoint with the Go key from
/// opencode's saved login, which works whatever opencode version is installed.
/// Without a key there (an OAuth Console login), opencode is asked instead
/// (`opencode api GET /api/experimental/usage/limits`, which also carries
/// Console budgets). Takes a second or two. `Err` says why there are none, for
/// the user: an expired key, no Go plan, not signed in.
pub fn opencode_go_limits() -> Result<Vec<Limit>, String> {
    let keys = go_keys();
    let mut last = Err("opencode is not signed in to OpenCode Go".to_string());
    for key in &keys {
        last = go_usage(key);
        if last.is_ok() {
            return last;
        }
    }
    match go_limits_from_opencode() {
        Some(Ok(limits)) => Ok(limits),
        Some(Err(error)) if keys.is_empty() => Err(error),
        _ => last,
    }
}

/// API keys opencode saved for OpenCode, the Go provider's first, the active
/// and newest before older ones.
fn go_keys() -> Vec<String> {
    let mut entries = opencode_credentials();
    if let Some(auth) = opencode_auth() {
        entries.extend(
            ["opencode-go", "opencode"]
                .iter()
                .filter_map(|name| Some((name.to_string(), auth.get(*name)?.clone()))),
        );
    }
    let mut keys: Vec<String> = Vec::new();
    for (_, entry) in entries {
        // `key` in opencode 2's database, `api` in the older auth.json.
        if (entry["type"] == "key" || entry["type"] == "api")
            && let Some(key) = entry["key"].as_str()
            && !keys.iter().any(|k| k == key)
        {
            keys.push(key.to_string());
        }
    }
    keys
}

/// OpenCode logins opencode 2 keeps in its database (`credential`), as
/// (provider, value) in the order go_keys tries them.
fn opencode_credentials() -> Vec<(String, Value)> {
    use rusqlite::{Connection, OpenFlags};

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Some(conn) = opencode_db().and_then(|db| Connection::open_with_flags(db, flags).ok())
    else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::from_millis(400));
    let Ok(mut stmt) = conn.prepare(
        "SELECT integration_id, value FROM credential \
         WHERE integration_id IN ('opencode-go', 'opencode') \
         ORDER BY integration_id = 'opencode-go' DESC, active DESC, time_updated DESC",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })
    .map(|rows| {
        rows.flatten()
            .filter_map(|(id, value)| Some((id, serde_json::from_str(&value).ok()?)))
            .collect()
    })
    .unwrap_or_default()
}

/// One key's answer from `GO_USAGE_URL`.
fn go_usage(key: &str) -> Result<Vec<Limit>, String> {
    // The key goes in on stdin, not argv, where any local user could read it.
    let mut curl = std::process::Command::new("curl")
        .args([
            "-sS",
            "-m",
            "20",
            "-K",
            "-",
            "-w",
            "\n%{http_code}",
            GO_USAGE_URL,
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| "curl is not installed".to_string())?;
    if let Some(mut stdin) = curl.stdin.take() {
        use std::io::Write;
        let _ = writeln!(stdin, "header = \"Authorization: Bearer {key}\"");
    }
    let out = curl.wait_with_output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", text.as_ref()));
    match code.trim() {
        "200" => {
            parse_go_usage(body).ok_or_else(|| "OpenCode's usage answer was not understood".into())
        }
        "401" => Err(go_limits_error("{\"message\":\"401\"}")),
        "403" | "404" => Err("this OpenCode key has no Go plan".into()),
        "000" | "" => Err("could not reach opencode.ai".into()),
        other => Err(format!("opencode.ai answered HTTP {other}")),
    }
}

/// `None` when opencode has no `api` command (or is missing), or its answer
/// holds nothing.
fn go_limits_from_opencode() -> Option<Result<Vec<Limit>, String>> {
    let out = std::process::Command::new("timeout")
        // Well under the phone's 20 s reply timeout, which `stats` must answer in.
        .args(["10", "opencode", "api", "--standalone", "GET"])
        .arg("/api/experimental/usage/limits")
        .current_dir(std::env::temp_dir())
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    if out.status.success() {
        return parse_go_limits(&text).map(Ok);
    }
    // opencode's own JSON error is an answer; anything else is a missing command.
    text.trim_start()
        .starts_with('{')
        .then(|| Err(go_limits_error(&text)))
}

/// opencode's saved logins (`auth.json`), keyed by provider.
fn opencode_auth() -> Option<serde_json::Map<String, Value>> {
    let data = match std::env::var("XDG_DATA_HOME") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var("HOME").ok()?).join(".local/share"),
    };
    let text = fs::read_to_string(data.join("opencode/auth.json")).ok()?;
    serde_json::from_str::<Value>(&text)
        .ok()?
        .as_object()
        .cloned()
}

/// `{rolling, weekly, monthly}` (or under `usage`), each `{status, percent,
/// resetsAt}` with `resetsAt` ISO 8601 (or epoch milliseconds).
fn parse_go_usage(text: &str) -> Option<Vec<Limit>> {
    let value: Value = serde_json::from_str(text).ok()?;
    // Documented: the meters at the top level; opencode's own client reads
    // them under `usage`.
    let usage = value["usage"].as_object().or(value.as_object())?;
    let limits: Vec<Limit> = [
        ("5h session", "rolling"),
        ("week", "weekly"),
        ("month", "monthly"),
    ]
    .into_iter()
    .filter_map(|(label, key)| {
        let limit = usage.get(key)?;
        let resets_at = match &limit["resetsAt"] {
            Value::Number(ms) => ms.as_u64().map(|ms| ms / 1000),
            Value::String(iso) => iso_seconds(iso),
            _ => None,
        };
        Some(Limit {
            label,
            used_percent: limit["percent"].as_f64()?,
            resets_at,
        })
    })
    .collect();
    (!limits.is_empty()).then_some(limits)
}

/// Unix seconds of a UTC ISO 8601 time (`2026-12-31T14:00:00.000Z`).
fn iso_seconds(iso: &str) -> Option<u64> {
    let (date, time) = iso.split_once('T')?;
    let mut d = date.split('-').map(|n| n.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.trim_end_matches('Z').split(':');
    let (h, min) = (
        t.next()?.parse::<i64>().ok()?,
        t.next()?.parse::<i64>().ok()?,
    );
    let sec = t.next().map_or(Some(0.), |s| s.parse::<f64>().ok())? as i64;
    // Days from 1970-01-01 to y-m-day (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + min * 60 + sec).ok()
}

/// opencode's error body, as something the user can act on.
fn go_limits_error(text: &str) -> String {
    let message = serde_json::from_str::<Value>(text.lines().next().unwrap_or(""))
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_string))
        .unwrap_or_default();
    if message.contains("401") {
        "opencode's API key was rejected (expired?): make a new one at opencode.ai/console, then run `opencode auth login`".into()
    } else if message.is_empty() {
        "opencode could not fetch its usage".into()
    } else {
        message
    }
}

/// The user signed opencode in to a Go plan: its limits are worth asking for
/// even with no opencode tile open.
pub fn opencode_go_signed_in() -> bool {
    opencode_credentials()
        .iter()
        .any(|(id, _)| id == "opencode-go")
        || opencode_auth().is_some_and(|auth| auth.contains_key("opencode-go"))
}

fn parse_go_limits(text: &str) -> Option<Vec<Limit>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let data = &value["data"];
    let mut limits: Vec<Limit> = [
        ("5h session", "rolling"),
        ("week", "weekly"),
        ("month", "monthly"),
    ]
    .into_iter()
    .filter_map(|(label, key)| {
        let limit = data["go"].get(key)?;
        Some(Limit {
            label,
            used_percent: limit["percent"].as_f64()?,
            resets_at: limit["resetsAt"].as_u64().map(|ms| ms / 1000),
        })
    })
    .collect();
    // Console budgets: dollars spent of a limit per period.
    limits.extend(
        data["budgets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|budget| {
                let limit = budget["limit"].as_f64().filter(|l| *l > 0.)?;
                Some(Limit {
                    label: match budget["per"].as_str() {
                        Some("day") => "budget, day",
                        Some("week") => "budget, week",
                        Some("month") => "budget, month",
                        _ => "budget",
                    },
                    used_percent: (budget["spent"].as_f64()? / limit * 100.).min(100.),
                    resets_at: budget["resetsAt"].as_u64().map(|ms| ms / 1000),
                })
            }),
    );
    (!limits.is_empty()).then_some(limits)
}

pub fn harness_dir(id: HarnessId) -> PathBuf {
    runtime_dir().join("harness").join(id.raw().to_string())
}

/// A Claude Code session's transcript: `~/.claude/projects/<encoded cwd>/<id>.jsonl`.
/// The encoding is not ours to guess, so look for the id.
pub(crate) fn claude_transcript(session: &str) -> Option<PathBuf> {
    let file = format!("{session}.jsonl");
    fs::read_dir(claude_dir()?.join("projects"))
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&file))
        .find(|candidate| candidate.is_file())
}

fn claude_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    let home = std::env::var("HOME").ok()?;
    Some(Path::new(&home).join(".claude"))
}

pub(crate) fn opencode_db() -> Option<PathBuf> {
    let data = match std::env::var("XDG_DATA_HOME") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var("HOME").ok()?).join(".local/share"),
    };
    let path = data.join("opencode").join("opencode.db");
    path.is_file().then_some(path)
}

fn opencode_config_dir() -> Option<PathBuf> {
    let config = match std::env::var("XDG_CONFIG_HOME") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var("HOME").ok()?).join(".config"),
    };
    Some(config.join("opencode"))
}

/// opencode's cached model catalogue (models.dev), keyed by provider id.
fn opencode_catalogue() -> Option<Value> {
    let cache = match std::env::var("XDG_CACHE_HOME") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var("HOME").ok()?).join(".cache"),
    };
    let text = fs::read_to_string(cache.join("opencode/models.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// A model's context window (`provider/model`), from that catalogue: the
/// piece needed to turn opencode's raw context token count into the same
/// kind of percentage Claude's status line reports.
pub fn opencode_context_limit(model: &str) -> Option<u64> {
    let (provider, id) = model.split_once('/')?;
    opencode_catalogue()?[provider]["models"][id]["limit"]["context"].as_u64()
}

/// Incremental reader for one Claude Code session: its transcript plus the
/// subagent transcripts Claude Code keeps in `<session>/subagents/`.
///
/// Transcripts grow to tens of megabytes, so each file is only read from its
/// last offset and usage is kept per assistant message id: Claude Code repeats
/// the same message as it streams and for each content block (and a forked
/// subagent starts with a copy of its parent's last message), and only the
/// last copy carries the final count.
pub struct ClaudeLog {
    session: String,
    path: Option<PathBuf>,
    offsets: HashMap<PathBuf, u64>,
    seen: HashMap<String, Usage>,
    usage: Usage,
}

impl ClaudeLog {
    pub fn new(session: &str) -> Self {
        Self {
            session: session.to_string(),
            path: None,
            offsets: HashMap::new(),
            seen: HashMap::new(),
            usage: Usage::default(),
        }
    }

    pub fn usage(&self) -> Usage {
        self.usage
    }

    /// Whether the transcript was found; before the first message it is not
    /// written yet and the agent's usage is simply unknown.
    pub fn found(&self) -> bool {
        self.path.is_some()
    }

    /// The transcript, remembered once found.
    fn locate(&mut self) -> Option<PathBuf> {
        if let Some(path) = &self.path
            && path.exists()
        {
            return Some(path.clone());
        }
        self.path = claude_transcript(&self.session);
        self.path.clone()
    }

    /// Read whatever was appended since last time. Returns whether the numbers
    /// moved.
    pub fn refresh(&mut self) -> bool {
        let Some(main) = self.locate() else {
            return false;
        };
        let mut files = vec![main.clone()];
        if let Ok(entries) = fs::read_dir(main.with_extension("").join("subagents")) {
            files.extend(
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl")),
            );
        }
        // A file replaced under us (shorter than what we read) would leave its
        // old messages counted; start over rather than read junk.
        let shrunk = files.iter().any(|file| {
            let offset = self.offsets.get(file).copied().unwrap_or(0);
            fs::metadata(file).is_ok_and(|meta| meta.len() < offset)
        });
        if shrunk {
            self.offsets.clear();
            self.seen.clear();
            self.usage = Usage::default();
        }
        let mut changed = shrunk;
        for file in files {
            changed |= self.read(&file);
        }
        changed
    }

    fn read(&mut self, path: &Path) -> bool {
        let offset = self.offsets.get(path).copied().unwrap_or(0);
        if fs::metadata(path).map_or(true, |meta| meta.len() == offset) {
            return false;
        }
        let Ok(mut file) = File::open(path) else {
            return false;
        };
        if file.seek(SeekFrom::Start(offset)).is_err() {
            return false;
        }
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut changed = false;
        let mut read_to = offset;
        let mut line = String::new();
        loop {
            line.clear();
            let Ok(read) = reader.read_line(&mut line) else {
                break;
            };
            // A write may be caught mid-line; leave it for the next refresh.
            if read == 0 || !line.ends_with('\n') {
                break;
            }
            read_to += read as u64;
            changed |= self.parse(&line);
        }
        self.offsets.insert(path.to_path_buf(), read_to);
        changed
    }

    fn parse(&mut self, line: &str) -> bool {
        if !line.contains("\"usage\"") {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        let Some(message) = value.get("message") else {
            return false;
        };
        let Some(usage) = message.get("usage") else {
            return false;
        };
        // Without an id the copy cannot be deduplicated; leave it out rather
        // than inflate the total.
        let Some(id) = message.get("id").and_then(Value::as_str) else {
            return false;
        };
        let count = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
        let usage = Usage {
            input: count("input_tokens"),
            output: count("output_tokens"),
            cache_read: count("cache_read_input_tokens"),
            cache_write: count("cache_creation_input_tokens"),
        };
        if let Some(previous) = self.seen.insert(id.to_string(), usage) {
            self.usage.sub(previous);
        }
        self.usage.add(usage);
        true
    }
}

/// Tokens an opencode session (and its child sessions) used, from its database.
///
/// Newer opencode builds write `session_v2`, older ones `session`; both carry
/// the same token columns. Unknown schemas mean `None`, not zero.
pub fn opencode_usage(session: &str) -> Option<Usage> {
    use rusqlite::{Connection, OpenFlags};

    let db = opencode_db()?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(400));
    for table in ["session_v2", "session"] {
        // A missing session still returns one row of zeros, so count as well.
        let sql = format!(
            "SELECT COUNT(*), COALESCE(SUM(tokens_input),0), COALESCE(SUM(tokens_output),0), \
             COALESCE(SUM(tokens_cache_read),0), COALESCE(SUM(tokens_cache_write),0) \
             FROM {table} WHERE id = ?1 OR parent_id = ?1"
        );
        let row = conn.query_row(&sql, [session], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                Usage {
                    input: row.get::<_, i64>(1)? as u64,
                    output: row.get::<_, i64>(2)? as u64,
                    cache_read: row.get::<_, i64>(3)? as u64,
                    cache_write: row.get::<_, i64>(4)? as u64,
                },
            ))
        });
        if let Ok((count, usage)) = row
            && count > 0
        {
            return Some(usage);
        }
    }
    None
}

/// Prompt-cache lifetime assumed for a model with too little history to
/// measure: the Go gateway keeps a prefix about five minutes.
pub const OPENCODE_DEFAULT_TTL_MS: u64 = 5 * 60 * 1000;

/// A session's latest finished reply: when it finished (unix ms), the context
/// it read (input + cache), and its `provider/model`.
pub struct LastReply {
    pub completed_ms: u64,
    pub context: u64,
    pub model: String,
}

pub fn opencode_last_reply(session: &str) -> Option<LastReply> {
    use rusqlite::{Connection, OpenFlags};

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(opencode_db()?, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(400));
    conn.query_row(
        "SELECT json_extract(data,'$.time.completed'), \
                COALESCE(json_extract(data,'$.tokens.input'),0) \
                + COALESCE(json_extract(data,'$.tokens.cache.read'),0) \
                + COALESCE(json_extract(data,'$.tokens.cache.write'),0), \
                json_extract(data,'$.model.providerID') || '/' || json_extract(data,'$.model.id') \
         FROM session_message \
         WHERE session_id = ?1 AND type = 'assistant' \
           AND json_extract(data,'$.time.completed') IS NOT NULL \
         ORDER BY seq DESC LIMIT 1",
        [session],
        |row| {
            Ok(LastReply {
                completed_ms: row.get::<_, i64>(0)? as u64,
                context: row.get::<_, i64>(1)? as u64,
                model: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            })
        },
    )
    .ok()
}

/// How long a model's prompt cache really lived, measured from the user's own
/// history: every reply that followed another reply of the same model after a
/// pause of a minute or more, with whether it still read most of the previous
/// context from cache. `(pause seconds, was a hit)`.
pub fn opencode_gap_samples(model: &str) -> Vec<(u64, bool)> {
    use rusqlite::{Connection, OpenFlags};

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Some(conn) = opencode_db().and_then(|db| Connection::open_with_flags(db, flags).ok())
    else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::from_millis(2000));
    let sql = "WITH a AS (SELECT session_id, seq, \
          json_extract(data,'$.model.providerID') || '/' || json_extract(data,'$.model.id') AS m, \
          json_extract(data,'$.time.created') AS c, json_extract(data,'$.time.completed') AS d, \
          COALESCE(json_extract(data,'$.tokens.input'),0) + COALESCE(json_extract(data,'$.tokens.cache.read'),0) \
            + COALESCE(json_extract(data,'$.tokens.cache.write'),0) AS ctx, \
          COALESCE(json_extract(data,'$.tokens.cache.read'),0) AS rd \
        FROM session_message WHERE type = 'assistant' AND json_extract(data,'$.time.completed') IS NOT NULL), \
      p AS (SELECT m, (c - LAG(d) OVER w) / 1000 AS gap, LAG(ctx) OVER w AS pctx, rd, LAG(m) OVER w AS pm \
        FROM a WINDOW w AS (PARTITION BY session_id ORDER BY seq)) \
      SELECT gap, rd >= 0.5 * pctx FROM p WHERE m = ?1 AND pm = m AND pctx > 20000 AND gap >= 60";
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([model], |row| {
        Ok((row.get::<_, i64>(0)? as u64, row.get::<_, bool>(1)?))
    }) else {
        return Vec::new();
    };
    rows.flatten().collect()
}

/// Cache lifetime (ms) from pause samples: walk pause buckets upward and keep
/// extending while at least 60% of replies in a bucket (three or more of
/// them) still hit; stop at the first bucket that mostly misses.
pub fn cache_ttl_ms(samples: &[(u64, bool)]) -> u64 {
    const LADDER_MIN: [u64; 9] = [5, 10, 20, 30, 60, 120, 240, 720, 1440];
    let mut ttl = OPENCODE_DEFAULT_TTL_MS;
    let mut low = 0;
    for minutes in LADDER_MIN {
        let high = minutes * 60;
        let bucket: Vec<bool> = samples
            .iter()
            .filter(|(gap, _)| *gap > low && *gap <= high)
            .map(|(_, hit)| *hit)
            .collect();
        low = high;
        if bucket.len() < 3 {
            continue;
        }
        let hits = bucket.iter().filter(|hit| **hit).count();
        if hits * 10 < bucket.len() * 6 {
            break;
        }
        ttl = high * 1000;
    }
    ttl
}

/// The opencode sessions a termden tile has used since `since_ms`, found
/// through the per-harness instructions file opencode records with every
/// session (`/new` adds one).
///
/// `--session <unknown-id>` is not an option: the TUI ignores it and resumes
/// the previous session instead. The instructions path is unique to the
/// harness.
pub fn opencode_sessions(id: HarnessId, since_ms: u64) -> Vec<String> {
    use rusqlite::{Connection, OpenFlags};

    let mut sessions = Vec::new();
    let Some(db) = opencode_db() else {
        return sessions;
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(db, flags) else {
        return sessions;
    };
    let _ = conn.busy_timeout(Duration::from_millis(400));
    let needle = format!("termden/harness/{}/instructions.md", id.raw());
    let Ok(mut stmt) = conn.prepare(
        "SELECT s.id, i.initial_values FROM session_v2 s \
             JOIN instruction_state i ON i.session_id = s.id \
             WHERE s.parent_id IS NULL AND s.time_created >= ?1 \
             ORDER BY s.time_created",
    ) else {
        return sessions;
    };
    let Ok(mut rows) = stmt.query([since_ms as i64]) else {
        return sessions;
    };
    loop {
        let row = match rows.next() {
            Ok(Some(row)) => row,
            _ => return sessions,
        };
        let Ok(session) = row.get::<_, String>(0) else {
            continue;
        };
        let Ok(initial) = row.get::<_, String>(1) else {
            continue;
        };
        let Ok(values) = serde_json::from_str::<Value>(&initial) else {
            continue;
        };
        let Some(hash) = values.get("core/instructions").and_then(Value::as_str) else {
            continue;
        };
        let blob: Option<String> = conn
            .query_row(
                "SELECT value FROM instruction_blob WHERE hash = ?1",
                [hash],
                |row| row.get(0),
            )
            .ok();
        if blob.is_some_and(|blob| blob.contains(&needle)) {
            sessions.push(session);
        }
    }
}

/// MCP servers that will actually be on for a harness started in `cwd`.
///
/// Read from the config termden writes for the harness, the project files the
/// agent loads itself (`.mcp.json`, `opencode.json`), the user's config
/// (`~/.claude.json` user and project scope, enabled Claude plugins, opencode's
/// global config). Not listed: claude.ai connectors and servers only an
/// agent's CLI knows about.
pub fn mcp_servers(cwd: &Path, id: HarnessId, kind: HarnessKind) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    match kind {
        HarnessKind::ClaudeCode => {
            push_keys(&mut names, &harness_dir(id).join("mcp.json"), "mcpServers");
            push_keys(&mut names, &cwd.join(".mcp.json"), "mcpServers");
            for name in claude_json_servers(cwd)
                .into_iter()
                .chain(claude_plugin_servers())
            {
                push_name(&mut names, name);
            }
        }
        HarnessKind::OpenCode => {
            push_mcp_block(&mut names, &harness_dir(id).join("opencode.json"));
            for name in ["opencode.json", "opencode.jsonc"] {
                push_mcp_block(&mut names, &cwd.join(name));
                push_mcp_block(&mut names, &cwd.join(".opencode").join(name));
            }
            if let Some(dir) = opencode_config_dir() {
                for name in ["opencode.json", "opencode.jsonc"] {
                    push_mcp_block(&mut names, &dir.join(name));
                }
            }
        }
        HarnessKind::Pi | HarnessKind::Shell => {}
    }
    names.sort();
    names
}

fn push_name(names: &mut Vec<String>, name: String) {
    if !names.iter().any(|existing| existing == &name) {
        names.push(name);
    }
}

fn push_keys(names: &mut Vec<String>, path: &Path, key: &str) {
    let Some(value) = load_json(path) else {
        return;
    };
    let Some(servers) = value.get(key).and_then(Value::as_object) else {
        return;
    };
    for name in servers.keys() {
        push_name(names, name.clone());
    }
}

/// `{"mcp": {"name": {"enabled": false, ...}}}`; disabled servers are off.
/// Some opencode configs wrap the servers one level deeper
/// (`{"mcp": {"servers": {"name": ...}}}`), so unwrap that too.
fn push_mcp_block(names: &mut Vec<String>, path: &Path) {
    let Some(value) = load_json(path) else {
        return;
    };
    let Some(servers) = value.get("mcp").and_then(Value::as_object) else {
        return;
    };
    for (name, config) in servers {
        let server = config.get("type").is_some()
            || config.get("command").is_some()
            || config.get("url").is_some();
        if server {
            if enabled(config) {
                push_name(names, name.clone());
            }
        } else if let Some(inner) = config.as_object() {
            for (name, config) in inner {
                if config.is_object() && enabled(config) {
                    push_name(names, name.clone());
                }
            }
        }
    }
}

fn enabled(config: &Value) -> bool {
    !config
        .get("enabled")
        .and_then(Value::as_bool)
        .is_some_and(|enabled| !enabled)
}

/// Config files may be `.jsonc` (opencode documents that flavour): comments
/// and trailing commas are legal there, not in `serde_json`.
fn load_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text)
        .ok()
        .or_else(|| serde_json::from_str(&strip_jsonc(&text)).ok())
}

fn strip_jsonc(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut string = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if string {
            out.push(byte);
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                string = false;
            }
            i += 1;
            continue;
        }
        if byte == b'"' {
            string = true;
            out.push(byte);
            i += 1;
        } else if byte == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if byte == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            out.push(byte);
            i += 1;
        }
    }
    // Drop commas that are followed only by whitespace and a closing bracket.
    let mut cleaned: Vec<u8> = Vec::with_capacity(out.len());
    let mut string = false;
    let mut escaped = false;
    for (index, &byte) in out.iter().enumerate() {
        if string {
            cleaned.push(byte);
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                string = false;
            }
            continue;
        }
        if byte == b'"' {
            string = true;
            cleaned.push(byte);
            continue;
        }
        if byte == b',' {
            let next = out[index + 1..]
                .iter()
                .find(|b| !b.is_ascii_whitespace())
                .copied();
            if matches!(next, Some(b'}') | Some(b']')) {
                continue;
            }
        }
        cleaned.push(byte);
    }
    String::from_utf8_lossy(&cleaned).into_owned()
}

/// MCP servers from `~/.claude.json`: user scope plus the project scope of
/// `cwd`. That file is large and rewritten often, so keep the parsed names
/// until its mtime moves.
fn claude_json_servers(cwd: &Path) -> Vec<String> {
    type Parsed = (Vec<String>, HashMap<String, Vec<String>>);
    static CACHE: Mutex<Option<(SystemTime, Parsed)>> = Mutex::new(None);
    let Some(path) = std::env::var("HOME")
        .ok()
        .map(|home| Path::new(&home).join(".claude.json"))
    else {
        return Vec::new();
    };
    let Ok(modified) = fs::metadata(&path).and_then(|meta| meta.modified()) else {
        return Vec::new();
    };
    let pick = |(user, projects): &Parsed| {
        let mut names = user.clone();
        names.extend(
            projects
                .get(&*cwd.to_string_lossy())
                .into_iter()
                .flatten()
                .cloned(),
        );
        names
    };
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((stamp, parsed)) = cache.as_ref()
        && *stamp == modified
    {
        return pick(parsed);
    }
    let keys = |value: &Value| -> Vec<String> {
        value
            .get("mcpServers")
            .and_then(Value::as_object)
            .map(|servers| servers.keys().cloned().collect())
            .unwrap_or_default()
    };
    let value = load_json(&path).unwrap_or(Value::Null);
    let projects = value
        .get("projects")
        .and_then(Value::as_object)
        .map(|projects| {
            projects
                .iter()
                .map(|(dir, project)| (dir.clone(), keys(project)))
                .filter(|(_, names)| !names.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let parsed = (keys(&value), projects);
    let names = pick(&parsed);
    *cache = Some((modified, parsed));
    names
}

/// MCP servers bundled with the Claude Code plugins enabled in
/// `~/.claude/settings.json`: a plugin's `.mcp.json`, or `mcpServers` in its
/// manifest (inline or a path).
fn claude_plugin_servers() -> Vec<String> {
    let mut names = Vec::new();
    let Some(dir) = claude_dir() else {
        return names;
    };
    let Some(settings) = load_json(&dir.join("settings.json")) else {
        return names;
    };
    let Some(installed) = load_json(&dir.join("plugins").join("installed_plugins.json")) else {
        return names;
    };
    let enabled = settings
        .get("enabledPlugins")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, on)| on.as_bool() == Some(true));
    for (plugin, _) in enabled {
        let Some(root) = installed["plugins"][plugin][0]["installPath"].as_str() else {
            continue;
        };
        let root = Path::new(root);
        let manifest = load_json(&root.join(".claude-plugin").join("plugin.json"));
        let servers = match manifest.as_ref().map(|manifest| &manifest["mcpServers"]) {
            Some(Value::Object(inline)) => Some(Value::Object(inline.clone())),
            Some(Value::String(file)) => load_json(&root.join(file)),
            _ => load_json(&root.join(".mcp.json")),
        };
        // `.mcp.json` files come with and without the `mcpServers` wrapper.
        let servers = servers.map(|value| match value.get("mcpServers") {
            Some(inner) => inner.clone(),
            None => value,
        });
        for name in servers
            .as_ref()
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(name, _)| name)
        {
            push_name(&mut names, name.clone());
        }
    }
    names
}

/// Compact token count for the sidebar: `842`, `9.8k`, `98k`, `1.28M`.
/// Trailing zeros are dropped (`1M`, not `1.00M`).
pub fn short_tokens(tokens: u64) -> String {
    match tokens {
        0..=999 => tokens.to_string(),
        1_000..=9_999 => format!("{}k", trim_zeros(format!("{:.1}", tokens as f64 / 1_000.))),
        10_000..=999_999 => format!("{:.0}k", tokens as f64 / 1_000.),
        1_000_000..=9_999_999 => format!(
            "{}M",
            trim_zeros(format!("{:.2}", tokens as f64 / 1_000_000.))
        ),
        _ => format!("{:.0}M", tokens as f64 / 1_000_000.),
    }
}

fn trim_zeros(mut text: String) -> String {
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

/// How long ago something started: `<1m`, `41m`, `2h 14m`, `3d 4h`.
pub fn short_age(seconds: u64) -> String {
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    match seconds {
        0..=59 => "<1m".into(),
        60..=3599 => format!("{minutes}m"),
        3600..=86_399 => match minutes % 60 {
            0 => format!("{hours}h"),
            rest => format!("{hours}h {rest:02}m"),
        },
        _ => format!("{days}d {}h", hours % 24),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assistant(id: &str, input: u64, output: u64) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"id":"{id}","usage":{{"input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":10,"cache_creation_input_tokens":5}}}}}}"#
        )
    }

    #[test]
    fn repeated_message_ids_are_counted_once_with_their_last_numbers() {
        let mut log = ClaudeLog::new("session");
        assert!(log.parse(&assistant("a", 100, 10)));
        // The same message is written again as it streams; keep the newer one.
        assert!(log.parse(&assistant("a", 140, 12)));
        assert!(log.parse(&assistant("b", 7, 3)));
        assert_eq!(
            log.usage(),
            Usage {
                input: 147,
                output: 15,
                cache_read: 20,
                cache_write: 10,
            }
        );
    }

    #[test]
    fn subagent_transcripts_count_once_and_appends_are_picked_up() {
        let dir = std::env::temp_dir().join(format!("termden-claude-{}", std::process::id()));
        let subagents = dir.join("s").join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        let main = dir.join("s.jsonl");
        fs::write(&main, assistant("parent", 100, 10) + "\n").unwrap();
        // A forked subagent starts with a copy of the parent's message.
        let sub = [assistant("parent", 100, 10), assistant("child", 50, 5)].join("\n");
        fs::write(subagents.join("agent-a.jsonl"), sub + "\n").unwrap();
        let mut log = ClaudeLog::new("s");
        log.path = Some(main.clone());
        assert!(log.refresh());
        assert_eq!((log.usage().input, log.usage().output), (150, 15));
        assert!(!log.refresh());
        let mut file = fs::OpenOptions::new().append(true).open(&main).unwrap();
        std::io::Write::write_all(&mut file, (assistant("next", 1, 1) + "\n").as_bytes()).unwrap();
        assert!(log.refresh());
        assert_eq!(log.usage().input, 151);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lines_without_a_message_id_are_ignored() {
        let mut log = ClaudeLog::new("session");
        let line =
            r#"{"type":"assistant","message":{"usage":{"input_tokens":5,"output_tokens":5}}}"#;
        assert!(!log.parse(line));
        assert_eq!(log.usage(), Usage::default());
    }

    #[test]
    fn status_line_input_gives_limits_and_context() {
        let text = r#"{"context_window":{"used_percentage":4},"rate_limits":{"five_hour":{"used_percentage":68,"resets_at":1795013400},"seven_day":{"used_percentage":29.5}}}"#;
        let status = parse_status(text, 7).unwrap();
        assert_eq!(status.context_percent, Some(4.));
        assert_eq!(
            status.limits,
            [
                Limit {
                    label: "5h session",
                    used_percent: 68.,
                    resets_at: Some(1_795_013_400)
                },
                Limit {
                    label: "week",
                    used_percent: 29.5,
                    resets_at: None
                },
            ]
        );
        assert!(parse_status("{}", 7).unwrap().limits.is_empty());
    }

    #[test]
    fn cache_ttl_follows_where_hits_stop() {
        let mut samples = Vec::new();
        for _ in 0..5 {
            samples.push((200, true)); // 1-5 min
            samples.push((500, true)); // 5-10 min
            samples.push((2400, true)); // 30-60 min
            samples.push((5000, false)); // 1-2 h
        }
        assert_eq!(cache_ttl_ms(&samples), 60 * 60 * 1000);
        assert_eq!(cache_ttl_ms(&[(100, true)]), OPENCODE_DEFAULT_TTL_MS);
        let misses = vec![(200, false); 4];
        assert_eq!(cache_ttl_ms(&misses), OPENCODE_DEFAULT_TTL_MS);
    }

    #[test]
    fn opencode_go_limits_come_in_seconds() {
        let text = r#"{"data":{"go":{"rolling":{"percent":0,"limited":false,"resetsAt":1795024623239},"weekly":{"percent":8,"resetsAt":1795392000000},"monthly":{"percent":4,"resetsAt":1796897924000}},"budgets":[]}}"#;
        let limits = parse_go_limits(text).unwrap();
        assert_eq!(limits.len(), 3);
        assert_eq!(limits[0].resets_at, Some(1_795_024_623));
        assert_eq!((limits[2].label, limits[2].used_percent), ("month", 4.));
        assert_eq!(parse_go_limits(r#"{"data":{"go":null}}"#), None);
        assert_eq!(parse_go_limits("null"), None);
        let budgets = r#"{"data":{"workspace":{"id":"wrk_1"},"budgets":[{"limit":20,"spent":5,"per":"month","resetsAt":1796897924000}]}}"#;
        let limits = parse_go_limits(budgets).unwrap();
        assert_eq!(
            (limits[0].label, limits[0].used_percent),
            ("budget, month", 25.)
        );
        assert_eq!(limits[0].resets_at, Some(1_796_897_924));
    }

    #[test]
    fn opencode_go_usage_read_direct() {
        let text = r#"{"usage":{"rolling":{"percent":12,"status":"ok","resetsAt":"2026-12-31T14:00:00.000Z"},"weekly":{"percent":40,"resetsAt":1795392000000},"monthly":{"percent":4,"status":"ok","resetsAt":"2027-01-15T00:00:00Z"}}}"#;
        let limits = parse_go_usage(text).unwrap();
        assert_eq!(limits.len(), 3);
        assert_eq!(
            (limits[0].label, limits[0].used_percent),
            ("5h session", 12.)
        );
        assert_eq!(limits[0].resets_at, Some(1_798_725_600));
        assert_eq!(limits[1].resets_at, Some(1_795_392_000));
        assert_eq!(limits[2].resets_at, Some(1_799_971_200));
        assert_eq!(iso_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_seconds("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(parse_go_usage(r#"{"usage":{}}"#), None);
        // The documented shape (opencode.ai/docs/go): meters at the top level.
        let documented = r#"{"rolling":{"status":"ok","percent":7,"resetsAt":"2026-12-31T14:00:00Z"},"weekly":{"status":"rate-limited","percent":100,"resetsAt":"2027-01-04T00:00:00Z"},"monthly":{"status":"ok","percent":61,"resetsAt":"2027-01-15T00:00:00Z"}}"#;
        let limits = parse_go_usage(documented).unwrap();
        assert_eq!(
            limits.iter().map(|l| l.used_percent).collect::<Vec<_>>(),
            [7., 100., 61.]
        );
        assert_eq!(limits[1].resets_at, Some(1_799_020_800));
    }

    #[test]
    fn opencode_go_errors_say_what_to_do() {
        let expired = "{\"_tag\":\"ServiceUnavailableError\",\"message\":\"OpenCode Go usage is unavailable: StatusCode: non 2xx status code (401 GET https://opencode.ai/zen/go/v1/usage)\"}\nHTTP 503 Service Unavailable";
        assert!(go_limits_error(expired).contains("opencode auth login"));
        assert_eq!(go_limits_error("{\"message\":\"down\"}"), "down");
        assert_eq!(go_limits_error(""), "opencode could not fetch its usage");
    }

    #[test]
    fn token_counts_stay_readable() {
        assert_eq!(short_tokens(0), "0");
        assert_eq!(short_tokens(842), "842");
        assert_eq!(short_tokens(1_000), "1k");
        assert_eq!(short_tokens(9_800), "9.8k");
        assert_eq!(short_tokens(98_200), "98k");
        assert_eq!(short_tokens(1_000_000), "1M");
        assert_eq!(short_tokens(1_280_000), "1.28M");
        assert_eq!(short_tokens(9_800_000), "9.8M");
        assert_eq!(short_tokens(83_000_000), "83M");
    }

    #[test]
    fn ages_use_the_largest_sensible_unit() {
        assert_eq!(short_age(42), "<1m");
        assert_eq!(short_age(900), "15m");
        assert_eq!(short_age(3_600), "1h");
        assert_eq!(short_age(8_040), "2h 14m");
        assert_eq!(short_age(90_000), "1d 1h");
    }

    #[test]
    fn jsonc_comments_and_trailing_commas_are_accepted() {
        let path = std::env::temp_dir().join(format!("termden-jsonc-{}.jsonc", std::process::id()));
        std::fs::write(
            &path,
            "{\n  // enabled servers only\n  \"mcp\": {\n    \"a\": { \"type\": \"local\", \"enabled\": true, },\n    /* not this one */ \"b\": { \"enabled\": false },\n  },\n}\n",
        )
        .unwrap();
        let mut names = Vec::new();
        push_mcp_block(&mut names, &path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(names, ["a"]);
    }

    #[test]
    fn an_mcp_servers_wrapper_is_unwrapped() {
        let path =
            std::env::temp_dir().join(format!("termden-mcp-wrap-{}.json", std::process::id()));
        std::fs::write(
            &path,
            r#"{"mcp":{"servers":{"atlas":{"type":"local"},"off":{"type":"local","enabled":false}}}}"#,
        )
        .unwrap();
        let mut names = Vec::new();
        push_mcp_block(&mut names, &path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(names, ["atlas"]);
    }

    #[test]
    fn disabled_opencode_mcp_servers_are_not_listed() {
        let path = std::env::temp_dir().join(format!("termden-mcp-{}.json", std::process::id()));
        std::fs::write(
            &path,
            r#"{"mcp":{"termden":{"type":"local","enabled":true},"gone":{"type":"local","enabled":false},"plain":{"command":["x"]}}}"#,
        )
        .unwrap();
        let mut names = Vec::new();
        push_mcp_block(&mut names, &path);
        let _ = std::fs::remove_file(&path);
        names.sort();
        assert_eq!(names, ["plain", "termden"]);
    }
}
