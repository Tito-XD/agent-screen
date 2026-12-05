use super::{basename, clean, title};
#[path = "details.rs"]
mod details;
use crate::common::{number, string};
use anyhow::{bail, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use walkdir::WalkDir;
const TAIL: usize = 512 * 1024;
const SCAN: usize = 8 * 1024 * 1024;
const SOURCES: &[(&str, &str, &str)] = &[
    ("codex", "Codex", ".codex/sessions"),
    ("claude", "Claude Code", ".claude/projects"),
    ("kimi", "Kimi Code", ".kimi-code/sessions"),
    ("workbuddy", "WorkBuddy", ".workbuddy/workbuddy.db"),
    ("zcode", "ZCode", ".zcode/v2/tasks-index.sqlite"),
    ("opencode", "OpenCode", ".local/share/opencode/opencode.db"),
    (
        "cursor",
        "Cursor",
        "Library/Application Support/Cursor/User/globalStorage/state.vscdb",
    ),
    (
        "mimo",
        "小米 MiMo",
        "Library/Application Support/Xiaomi MiMo/db/rolechat.db",
    ),
    (
        "zed",
        "Zed",
        "Library/Application Support/Zed/threads/threads.db",
    ),
    ("gemini", "Gemini CLI", ".gemini/tmp"),
    ("copilot", "GitHub Copilot CLI", ".copilot/session-state"),
    (
        "antigravity",
        "Antigravity",
        "Library/Application Support/Antigravity/User/globalStorage/state.vscdb",
    ),
    (
        "grok",
        "Grok Bot",
        "Library/Application Support/Grok Bot/sand-client-persistence",
    ),
    (
        "nowledge",
        "Nowledge Mem",
        "Library/Application Support/co.nowledge.mem.desktop/builtin_agents/events",
    ),
];
fn metadata_source(s: &str) -> bool {
    matches!(
        s,
        "mimo" | "zed" | "gemini" | "copilot" | "antigravity" | "grok" | "nowledge"
    )
}
pub(super) fn stamp(v: &Value) -> f64 {
    let n = v
        .as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()));
    if let Some(n) = n.filter(|n| n.is_finite()) {
        return if n > 1e12 { n / 1000. } else { n };
    }
    let Some(s) = v.as_str() else {
        return 0.;
    };
    if let Ok(d) = chrono::DateTime::parse_from_rfc3339(s) {
        return d.timestamp() as f64 + d.timestamp_subsec_nanos() as f64 / 1e9;
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f%#z", "%Y-%m-%dT%H:%M%#z"] {
        if let Ok(d) = chrono::DateTime::parse_from_str(s, format) {
            return d.timestamp() as f64 + d.timestamp_subsec_nanos() as f64 / 1e9;
        }
    }
    // Python's legacy adapters also accept local ISO timestamps without offsets.
    use chrono::TimeZone;
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(d) = chrono::NaiveDateTime::parse_from_str(s, format) {
            if let Some(d) = chrono::Local.from_local_datetime(&d).earliest() {
                return d.timestamp() as f64 + d.timestamp_subsec_nanos() as f64 / 1e9;
            }
        }
    }
    0.
}
fn identity(path: &Path) -> String {
    static UUID: OnceLock<regex::Regex> = OnceLock::new();
    let re = UUID.get_or_init(|| {
        regex::Regex::new(r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}").unwrap()
    });
    let p = path.to_string_lossy();
    re.find_iter(&p)
        .last()
        .map(|s| s.as_str().to_lowercase())
        .unwrap_or_else(|| {
            path.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .chars()
                .take(128)
                .collect()
        })
}
fn modified(path: &Path) -> f64 {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.)
}
fn files(root: &Path, source: &str, metadata: bool) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let depth = if metadata { 6 } else { 8 };
    let limit = if metadata { 2000 } else { 20000 };
    for entry in WalkDir::new(root)
        .follow_links(false)
        .max_depth(depth)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || (!e.path_is_symlink()
                    && !matches!(
                        e.file_name().to_str().unwrap_or(""),
                        "node_modules" | ".git" | "archived"
                    )
                    && (source == "codex" || e.file_name() != "subagents"))
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .take(limit)
    {
        let path = entry.path();
        if path.is_symlink() {
            continue;
        }
        if metadata
            && match source {
                "gemini" => !matches!(
                    path.extension().and_then(|x| x.to_str()),
                    Some("json" | "jsonl")
                ),
                "copilot" => entry.file_name() != "workspace.yaml",
                "nowledge" => path.extension().is_none_or(|x| x != "jsonl"),
                _ => false,
            }
        {
            continue;
        }
        if !metadata
            && (path.extension().and_then(|s| s.to_str()) != Some("jsonl")
                || (source == "kimi"
                    && (entry.file_name() != "wire.jsonl"
                        || path
                            .parent()
                            .and_then(Path::file_name)
                            .is_none_or(|s| s != "main"))))
        {
            continue;
        }
        paths.push(path.to_owned());
    }
    paths.sort_by(|a, b| modified(b).total_cmp(&modified(a)).then_with(|| b.cmp(a)));
    // A parent and its reviewers now each have a rollout. Keep the scan bounded
    // without letting a small burst of children consume the old 40-file budget.
    paths.truncate(if source == "codex" { 120 } else { 40 });
    paths
}
fn records(path: &Path, limit: usize, include_first: bool) -> Result<Vec<Value>> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len() as usize;
    let offset = len.saturating_sub(limit);
    let mut first = Vec::new();
    if offset > 0 && include_first {
        BufReader::new((&mut f).take(2 * 1024 * 1024)).read_until(b'\n', &mut first)?;
        if first.last() != Some(&b'\n') {
            first.clear();
        }
    }
    f.seek(SeekFrom::Start(offset as u64))?;
    let mut bytes = Vec::new();
    f.take(limit as u64).read_to_end(&mut bytes)?;
    if offset > 0 {
        if let Some(i) = bytes.iter().position(|b| *b == b'\n') {
            bytes.drain(..=i);
        } else {
            bytes.clear();
        }
    }
    first.extend(bytes);
    Ok(first
        .split_inclusive(|b| *b == b'\n')
        .filter(|l| l.last() == Some(&b'\n'))
        .filter(|line| {
            limit != SCAN
                || include_first
                || [
                    b"\"event_msg\"".as_slice(),
                    b"\"turn_context\"",
                    b"\"token_usage_record\"",
                    b"\"function_call\"",
                    b"\"custom_tool_call\"",
                    b"request_user_input_async",
                    b"<send_user_message_question_reply>",
                    b"function_call_output",
                    b"custom_tool_call_output",
                ]
                .iter()
                .any(|marker| line.windows(marker.len()).any(|w| w == *marker))
        })
        .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
        .filter(Value::is_object)
        .collect())
}
fn row(source: &str, id: &str, state: &str, at: f64, project: &str, now: f64) -> Option<Value> {
    let age = now - at;
    let active = matches!(state, "working" | "waiting" | "question");
    let active_limit = if source == "workbuddy" { 1800. } else { 600. };
    let recent = if active {
        1800_f64.max(active_limit + 600.)
    } else {
        1800.
    };
    if at <= 0. || at > now + 30. || age > recent {
        return None;
    }
    let state = if active && age > active_limit {
        "stale"
    } else if state == "done" && age > if source == "workbuddy" { 900. } else { 60. } {
        "idle"
    } else if state == "error" && age > 120. {
        "stale"
    } else {
        state
    };
    Some(
        json!({"id":clean(&json!(id),128),"source":source,"state":state,"project":clean(&json!(project),96),"title":clean(&json!(project),96),"updated_at":at}),
    )
}
fn json_value(v: &Value) -> Value {
    if let Some(s) = v.as_str() {
        serde_json::from_str(s).unwrap_or(Value::Null)
    } else {
        v.clone()
    }
}
fn consent(q: &Value) -> &'static str {
    let Some(t) = q["title"].as_str() else {
        return "question";
    };
    static EXPLICIT: OnceLock<regex::Regex> = OnceLock::new();
    let explicit=EXPLICIT.get_or_init(||regex::Regex::new(r"(?i)是否(?:允许|同意|授权|批准)|^\s*(?:(?:may|can)\s+i\s+(?:access|read|use|write|delete|remove|install|connect|send|run|execute|deploy|publish|proceed)\b|(?:do|would)\s+you\s+(?:allow|approve|authorize|authorise|consent)\b|(?:grant|give)\s+(?:me\s+)?permission\b|permission\s+to\b)").unwrap());
    if explicit.is_match(t) {
        return "waiting";
    }
    static HEADING: OnceLock<regex::Regex> = OnceLock::new();
    let heading = HEADING.get_or_init(|| {
        regex::Regex::new(r"^\s*(?:请(?:你|您)?\s*)?(?:允许|同意|授权|批准)").unwrap()
    });
    if !heading.is_match(t) {
        return "question";
    }
    let mut allow = false;
    let mut deny = false;
    static NEGATIVE: OnceLock<regex::Regex> = OnceLock::new();
    let negative = NEGATIVE.get_or_init(|| {
        regex::Regex::new(r"拒绝|暂不|不(?:允许|同意|授权|批准|读取|访问|连接|使用)|取消").unwrap()
    });
    static POSITIVE: OnceLock<regex::Regex> = OnceLock::new();
    let positive = POSITIVE.get_or_init(|| regex::Regex::new(r"允许|同意|授权|批准").unwrap());
    for opt in q["options"].as_array().into_iter().flatten() {
        let label = opt
            .as_str()
            .or_else(|| opt["label"].as_str())
            .or_else(|| opt["title"].as_str())
            .unwrap_or("");
        let neg = negative.is_match(label);
        deny |= neg;
        allow |= !neg && positive.is_match(label);
    }
    if allow && deny {
        "waiting"
    } else {
        "question"
    }
}
#[derive(Default)]
struct CodexOrigin {
    child: bool,
    parent: String,
    agent_path: String,
    nickname: String,
    kind: &'static str,
    history_start: Option<u64>,
    created: f64,
}
impl CodexOrigin {
    fn from_meta(p: &Value) -> Self {
        let spawn = &p["source"]["subagent"]["thread_spawn"];
        let path = clean(
            p.get("agent_path")
                .filter(|v| v.is_string())
                .unwrap_or(&spawn["agent_path"]),
            512,
        );
        let child = p["source"].get("subagent").is_some() || !path.is_empty();
        Self {
            child,
            parent: clean(
                p.get("parent_thread_id")
                    .filter(|v| v.is_string())
                    .unwrap_or(&spawn["parent_thread_id"]),
                128,
            ),
            agent_path: path,
            nickname: clean(
                p.get("agent_nickname")
                    .filter(|v| v.is_string())
                    .unwrap_or(&spawn["agent_nickname"]),
                128,
            ),
            kind: if p["source"]["subagent"]["other"] == "guardian" {
                "guardian"
            } else {
                "subagent"
            },
            history_start: p["subagent_history_start_ordinal"].as_u64(),
            created: stamp(&p["timestamp"]),
        }
    }
    fn owns(&self, r: &Value) -> bool {
        if !self.child {
            return true;
        }
        if let Some(first) = self.history_start {
            // Missing ordinals cannot establish ownership of inherited history.
            return r["ordinal"].as_u64().is_some_and(|n| n >= first);
        }
        self.created > 0. && stamp(&r["timestamp"]) >= self.created
    }
    fn fallback_title(&self, id: &str) -> String {
        let name = basename(&self.agent_path);
        if !name.is_empty() {
            name
        } else if !self.nickname.is_empty() {
            self.nickname.clone()
        } else {
            id.chars()
                .rev()
                .take(8)
                .collect::<String>()
                .chars()
                .rev()
                .collect()
        }
    }
    fn attach(&self, value: &mut Value) {
        if !self.child {
            return;
        }
        value["is_subagent"] = json!(true);
        value["agent_kind"] = json!(self.kind);
        for (field, text) in [
            ("parent_session_id", &self.parent),
            ("agent_path", &self.agent_path),
            ("agent_nickname", &self.nickname),
        ] {
            if !text.is_empty() {
                value[field] = json!(text);
            }
        }
    }
}
fn codex_lifecycle(r: &Value) -> bool {
    r["type"] == "event_msg"
        && matches!(
            string(&r["payload"]["type"]),
            "task_started"
                | "task_complete"
                | "turn_complete"
                | "turn_aborted"
                | "turn_failed"
                | "error"
                | "approval_request"
                | "exec_approval_request"
                | "request_permissions"
                | "request_user_input"
        )
}
#[derive(Clone)]
struct CachedLog {
    source: String,
    modified: SystemTime,
    bytes: u64,
    sampled_at: f64,
    value: Option<Value>,
    title_override: Option<String>,
}
static LOG_CACHE: OnceLock<Mutex<BTreeMap<PathBuf, CachedLog>>> = OnceLock::new();

fn refresh_cached_log(value: &Value, now: f64) -> Option<Value> {
    let mut result = value.clone();
    let fresh = row(
        string(&value["source"]),
        string(&value["id"]),
        string(&value["state"]),
        number(&value["updated_at"], 0.),
        string(&value["project"]),
        now,
    )?;
    result["state"] = fresh["state"].clone();
    if result["is_subagent"] == true
        && !matches!(
            string(&result["state"]),
            "working" | "waiting" | "question" | "error" | "done"
        )
    {
        return None;
    }
    if result["state"] == "stale" {
        result.as_object_mut()?.remove("started_at");
        result.as_object_mut()?.remove("elapsed_seconds");
    }
    if matches!(string(&result["state"]), "working" | "waiting" | "question") {
        if let Some(start) = value["started_at"].as_f64() {
            if (0.0..=21600.).contains(&(now - start)) {
                result["elapsed_seconds"] = json!((now - start) as u64);
            } else {
                result.as_object_mut()?.remove("started_at");
                result.as_object_mut()?.remove("elapsed_seconds");
            }
        }
    }
    details::clear_stale(&mut result);
    Some(result)
}

fn cached_log_session(
    path: &Path,
    source: &str,
    now: f64,
    titles: &BTreeMap<String, String>,
) -> Result<Option<Value>> {
    let metadata = path.metadata()?;
    let modified = metadata.modified()?;
    let cache = LOG_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    let cached = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(path)
        .cloned();
    if let Some(cached) = cached {
        let current_title = cached
            .value
            .as_ref()
            .and_then(|v| titles.get(string(&v["id"])));
        let event_at = cached
            .value
            .as_ref()
            .map(|v| number(&v["updated_at"], 0.))
            .unwrap_or(0.);
        if cached.source == source && cached.modified == modified && cached.bytes == metadata.len()
            && now >= cached.sampled_at && current_title == cached.title_override.as_ref()
            // Near-future work gains its timer only after the clock catches up.
            && (event_at <= cached.sampled_at || now < event_at)
            // A rejected future timestamp may become valid without a write.
            && (cached.value.is_some() || now-cached.sampled_at < 30.)
        {
            return Ok(cached
                .value
                .as_ref()
                .and_then(|v| refresh_cached_log(v, now)));
        }
    }
    let value = log_session(path, source, now, titles)?;
    let after = path.metadata()?;
    if after.len() == metadata.len() && after.modified()? == modified {
        let title_override = value
            .as_ref()
            .and_then(|v| titles.get(string(&v["id"])))
            .cloned();
        let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
        if !cache.contains_key(path) && cache.len() >= 256 {
            if let Some(oldest) = cache
                .iter()
                .min_by(|(_, a), (_, b)| a.sampled_at.total_cmp(&b.sampled_at))
                .map(|(p, _)| p.clone())
            {
                cache.remove(&oldest);
            }
        }
        // Only the same allowlisted scalars returned to callers are cached.
        cache.insert(
            path.to_owned(),
            CachedLog {
                source: source.into(),
                modified,
                bytes: metadata.len(),
                sampled_at: now,
                value: value.clone(),
                title_override,
            },
        );
    }
    Ok(value)
}
fn log_session(
    path: &Path,
    source: &str,
    now: f64,
    titles: &BTreeMap<String, String>,
) -> Result<Option<Value>> {
    let mut id = identity(path);
    let mut project = String::new();
    let mut state = "stale";
    let mut at = 0.;
    let mut explicit = String::new();
    let mut active = None;
    let mut has_meta = false;
    let mut origin = CodexOrigin::default();
    let mut started = 0.;
    let mut ended = 0.;
    let mut turn = String::new();
    let mut recent_records = records(path, TAIL, true)?;
    if source == "codex" {
        // Forked rollouts can contain their parent's session_meta afterwards.
        // The first metadata record is the file's identity; never replace it.
        let Some(meta) = recent_records
            .first()
            .filter(|r| r["type"] == "session_meta")
        else {
            return Ok(None);
        };
        let p = &meta["payload"];
        has_meta = true;
        let ident = clean(&p["id"], 128);
        if !ident.is_empty() {
            id = ident;
        }
        project = basename(string(&p["cwd"]));
        explicit = title(&p["title"]);
        origin = CodexOrigin::from_meta(p);
        recent_records.retain(|r| r["type"] != "session_meta" && origin.owns(r));
    }
    for r in &recent_records {
        let kind = string(&r["type"]);
        let p = &r["payload"];
        let event = string(&p["type"]);
        let timestamp = stamp(r.get("timestamp").unwrap_or(&r["time"]));
        let mut next = None;
        if source == "codex" {
            let t = clean(&p["turn_id"], 128);
            if !t.is_empty() && matches!(kind, "event_msg" | "turn_context" | "token_usage_record")
            {
                if !turn.is_empty() && turn != t {
                    started = 0.;
                    ended = 0.;
                }
                turn = t;
            }
            if kind == "event_msg" {
                match event {
                    "task_started" => {
                        active = Some(true);
                        next = Some("working");
                        started = timestamp;
                        ended = 0.;
                    }
                    "task_complete" | "turn_complete" => {
                        active = Some(false);
                        next = Some("done");
                        ended = timestamp;
                    }
                    "turn_aborted" => {
                        active = Some(false);
                        next = Some("idle");
                        ended = timestamp;
                    }
                    "turn_failed" | "error" => {
                        active = Some(false);
                        next = Some("error");
                        ended = timestamp;
                    }
                    "approval_request" | "exec_approval_request" | "request_permissions" => {
                        next = Some("waiting")
                    }
                    "request_user_input" => next = Some("question"),
                    "token_count" if active != Some(false) => {
                        next = Some(if matches!(state, "waiting" | "question") {
                            state
                        } else {
                            "working"
                        })
                    }
                    _ => {}
                }
            } else if kind == "response_item" {
                match event {
                    "message" if p["role"] == "user" => {
                        active = Some(true);
                        next = Some("working");
                    }
                    "function_call" | "custom_tool_call" => {
                        let name = string(&p["name"]);
                        next = Some(if name.contains("request_user_input") {
                            "question"
                        } else if name.contains("request_permissions")
                            || name.contains("exec_approval_request")
                        {
                            "waiting"
                        } else {
                            "working"
                        });
                        active = Some(true);
                    }
                    "reasoning" | "function_call_output" | "custom_tool_call_output"
                        if active != Some(false) =>
                    {
                        next = Some("working")
                    }
                    "message"
                        if p["role"] == "assistant"
                            && matches!(string(&p["phase"]), "final" | "final_answer")
                            && active.is_none() =>
                    {
                        next = Some("done")
                    }
                    _ => {}
                }
            }
        } else if source == "claude" {
            if r["isSidechain"] == true {
                continue;
            }
            let ident = clean(&r["sessionId"], 128);
            if !ident.is_empty() {
                id = ident;
            }
            if kind == "custom-title" {
                let t = title(&r["customTitle"]);
                if !t.is_empty() {
                    explicit = t;
                }
            }
            if let Some(c) = r["cwd"].as_str() {
                project = basename(c);
            }
            next = match kind {
                "assistant" => Some(if r["message"]["stop_reason"] == "end_turn" {
                    "done"
                } else {
                    "working"
                }),
                "user" => Some("working"),
                "system" if r["subtype"] == "api_error" => Some("error"),
                _ => None,
            };
        } else if source == "kimi" {
            let p = r.get("event").unwrap_or(p);
            let ev = string(&p["type"]);
            if matches!(ev, "TurnBegin" | "turn.prompt") {
                started = timestamp;
                ended = 0.;
            } else if matches!(ev, "TurnEnd" | "turn.cancel" | "StepInterrupted") {
                ended = timestamp;
            }
            next = match ev {
                "step.end" => Some(match string(&p["finishReason"]) {
                    "end_turn" => "done",
                    "error" => "error",
                    _ => "working",
                }),
                "turn.prompt"
                | "tool.call"
                | "tool.result"
                | "permission.record_approval_result"
                | "TurnBegin"
                | "ToolCall"
                | "ToolResult"
                | "ApprovalResponse"
                | "step.begin"
                | "llm.request"
                | "StepBegin" => Some("working"),
                "permission.request" | "ApprovalRequest" => Some("waiting"),
                "QuestionRequest" => Some("question"),
                "turn.cancel" | "StepInterrupted" => Some("idle"),
                "TurnEnd" => Some("done"),
                _ => None,
            };
        }
        if let Some(n) = next {
            if timestamp >= at {
                state = n;
                at = timestamp;
            }
        }
    }
    if source == "codex" && !has_meta {
        return Ok(None);
    }
    let Some(mut result) = row(source, &id, state, at, &project, now) else {
        return Ok(None);
    };
    // Children are useful only while genuinely active or briefly confirming a
    // result. Do not let old reviewers become idle/unknown pages.
    if origin.child
        && !matches!(
            string(&result["state"]),
            "working" | "waiting" | "question" | "error" | "done"
        )
    {
        return Ok(None);
    }
    let mut long_records = None;
    let mut display_details = None;
    if source == "codex"
        && (origin.child
            || matches!(
                string(&result["state"]),
                "working" | "waiting" | "question" | "error" | "done"
            ))
    {
        let all: Vec<_> = records(path, SCAN, false)?
            .into_iter()
            .filter(|r| origin.owns(r))
            .collect();
        if origin.child && !recent_records.iter().chain(all.iter()).any(codex_lifecycle) {
            return Ok(None);
        }
        let observed_details = details::codex(&all);
        if matches!(string(&result["state"]), "working" | "question" | "waiting") {
            let pending = observed_details.pending_state();
            if !pending.is_empty() {
                result["state"] = json!(pending);
            }
        }
        display_details = Some(observed_details);
        long_records = Some(all);
    }
    result["title"] = json!(titles
        .get(&id)
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| if !explicit.is_empty() {
            explicit
        } else if origin.child {
            origin.fallback_title(&id)
        } else {
            project
        }));
    origin.attach(&mut result);
    if matches!(source, "codex" | "kimi") && result["state"] != "stale" {
        let finished = matches!(string(&result["state"]), "done" | "idle" | "error");
        if source == "codex" && started == 0. {
            let all = match long_records {
                Some(r) => r,
                None => records(path, SCAN, false)?,
            };
            for r in all.iter().rev() {
                let p = &r["payload"];
                let t = stamp(&r["timestamp"]);
                if r["type"] != "event_msg"
                    || t <= 0.
                    || t > now
                    || now - t > 21600.
                    || (!turn.is_empty() && clean(&p["turn_id"], 128) != turn)
                {
                    continue;
                }
                let e = string(&p["type"]);
                if e == "task_started" {
                    started = t;
                    break;
                }
                if !finished
                    && matches!(
                        e,
                        "task_complete" | "turn_complete" | "turn_aborted" | "turn_failed"
                    )
                {
                    break;
                }
            }
        }
        let end = if finished { ended } else { now };
        if started > 0.
            && (0.0..=21600.).contains(&(now - started))
            && end >= started
            && (finished || ended == 0.)
        {
            result["started_at"] = json!(started);
            result["elapsed_seconds"] = json!((end - started).max(0.) as u64);
        }
    }
    if let Some(details) = display_details {
        details.attach(&mut result);
    }
    Ok(Some(result))
}

fn sql(path: &Path, query: &str) -> Result<Vec<Value>> {
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    let shm = PathBuf::from(format!("{}-shm", path.display()));
    let before = path.metadata()?;
    let has_wal = wal.exists();
    if has_wal && !shm.exists() {
        bail!("WAL snapshot unavailable");
    }
    let encoded = path
        .canonicalize()?
        .to_string_lossy()
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect::<String>();
    let uri = format!(
        "file:{encoded}?mode=ro{}",
        if has_wal { "" } else { "&immutable=1" }
    );
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_millis(150))?;
    conn.pragma_update(None, "query_only", true)?;
    let mut statement = conn.prepare(query)?;
    let names: Vec<_> = statement
        .column_names()
        .iter()
        .map(|n| n.to_string())
        .collect();
    let mut cursor = statement.query([])?;
    let mut results = Vec::new();
    while let Some(r) = cursor.next()? {
        let mut v = json!({});
        for (i, name) in names.iter().enumerate() {
            use rusqlite::types::ValueRef;
            v[name] = match r.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(n) => json!(n),
                ValueRef::Text(s) => json!(String::from_utf8_lossy(s)),
                ValueRef::Blob(_) => Value::Null,
            };
        }
        results.push(v);
    }
    let after = path.metadata()?;
    if !has_wal
        && (before.len() != after.len() || before.modified()? != after.modified()? || wal.exists())
    {
        bail!("Database changed while reading");
    }
    Ok(results)
}
fn codex_titles(root: &Path) -> BTreeMap<String, String> {
    let mut dbs: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("state_") && s.ends_with(".sqlite"))
        })
        .collect();
    dbs.sort_by_key(|p| {
        std::cmp::Reverse(
            p.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .split('_')
                .next_back()
                .unwrap_or("")
                .parse::<i64>()
                .unwrap_or(-1),
        )
    });
    for db in dbs {
        let attempt = (|| -> Result<BTreeMap<String, String>> {
            let cols: BTreeSet<_> = sql(&db, "PRAGMA table_info(threads)")?
                .iter()
                .map(|r| string(&r["name"]).to_owned())
                .collect();
            let mut fields = Vec::new();
            if cols.contains("name") {
                fields.push("NULLIF(name,'')");
            }
            if cols.contains("title") {
                fields.push("title");
            }
            if fields.is_empty() {
                bail!("No titles");
            }
            let q = format!(
                "SELECT id,COALESCE({}, '') AS display_title FROM threads{}{} LIMIT 1000",
                fields.join(","),
                if cols.contains("archived") {
                    " WHERE archived=0"
                } else {
                    ""
                },
                if cols.contains("updated_at") {
                    " ORDER BY updated_at DESC"
                } else {
                    ""
                }
            );
            Ok(sql(&db, &q)?
                .into_iter()
                .filter_map(|r| {
                    let t = title(&r["display_title"]);
                    if t.is_empty() {
                        None
                    } else {
                        Some((string(&r["id"]).to_owned(), t))
                    }
                })
                .collect())
        })();
        if let Ok(titles) = attempt {
            return titles;
        }
    }
    let mut titles = BTreeMap::new();
    for r in records(&root.join("session_index.jsonl"), TAIL, true).unwrap_or_default() {
        let name = ["thread_name", "name", "title"]
            .iter()
            .map(|k| title(&r[*k]))
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        if !name.is_empty() {
            if let Some(id) = r["id"].as_str() {
                titles.insert(id.to_owned(), name);
            }
        }
    }
    titles
}
fn normalize(raw: &str) -> &'static str {
    match raw.to_lowercase().as_str() {
        "busy" | "running" | "in_progress" | "working" | "thinking" | "reviewing" | "retry" => {
            "working"
        }
        "waiting" | "waiting_for_input" | "needs_input" | "pending_approval" | "permission" => {
            "waiting"
        }
        "question" => "question",
        "complete" | "completed" | "done" | "success" => "done",
        "failed" | "error" => "error",
        "terminated" | "cancelled" | "interrupted" | "idle" => "idle",
        _ => "stale",
    }
}
fn database(source: &str, path: &Path, now: f64) -> Result<Vec<Value>> {
    let query=match source{
        "workbuddy"=>{let cols:BTreeSet<_>=sql(path,"PRAGMA table_info(sessions)")?.iter().map(|r|string(&r["name"]).to_owned()).collect();let mut optional=String::new();if cols.contains("last_activity_at"){optional.push_str(",last_activity_at AS activity_at");}if cols.contains("cwd"){optional.push_str(",cwd");}let mut titles=Vec::new();if cols.contains("custom_title"){titles.push("NULLIF(custom_title,'')");}if cols.contains("title"){titles.push("title");}if !titles.is_empty(){optional.push_str(&format!(",COALESCE({},'') AS display_title",titles.join(",")));}format!("SELECT id,status,updated_at{optional} FROM sessions WHERE deleted_at IS NULL AND status != 'archived' ORDER BY updated_at DESC LIMIT 60")},
        "zcode"=>"SELECT task_id AS id,task_status AS status,updated_at FROM tasks WHERE deleted=0 AND archived=0 ORDER BY updated_at DESC LIMIT 60".into(),
        "opencode"=>"SELECT m.session_id AS id,m.time_updated AS updated_at,json_extract(m.data,'$.role') AS role,json_type(m.data,'$.error') AS error,json_extract(m.data,'$.time.completed') AS completed FROM message m JOIN session s ON s.id=m.session_id WHERE s.time_archived IS NULL ORDER BY m.time_updated DESC LIMIT 100".into(),
        "cursor"=>"SELECT h.composerId AS id,h.lastUpdatedAt AS updated_at,COALESCE(NULLIF(json_extract(h.value,'$.name'),''),json_extract(c.value,'$.name'),'') AS display_title,json_extract(h.value,'$.hasBlockingPendingActions') AS waiting,json_extract(c.value,'$.status') AS status,json_array_length(json_extract(c.value,'$.generatingBubbleIds')) AS generating FROM composerHeaders h LEFT JOIN cursorDiskKV c ON c.key='composerData:'||h.composerId WHERE COALESCE(h.isArchived,0)=0 AND COALESCE(h.isSubagent,0)=0 ORDER BY h.lastUpdatedAt DESC LIMIT 60".into(),_=>return Ok(vec![])
    };
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for r in sql(path, &query)? {
        let id = string(&r["id"]);
        if seen.contains(id) {
            continue;
        }
        let state = if source == "opencode" {
            if !matches!(string(&r["role"]), "user" | "assistant") {
                continue;
            }
            if !r["error"].is_null() && r["error"] != "null" {
                "error"
            } else if r["role"] == "assistant" && !r["completed"].is_null() {
                "done"
            } else {
                "working"
            }
        } else if source == "cursor" {
            if r["waiting"] == true || number(&r["waiting"], 0.) != 0. {
                "waiting"
            } else if number(&r["generating"], 0.) > 0.
                || matches!(string(&r["status"]), "generating" | "running")
            {
                "working"
            } else if matches!(string(&r["status"]), "completed" | "error" | "failed") {
                normalize(string(&r["status"]))
            } else {
                "stale"
            }
        } else {
            normalize(string(&r["status"]))
        };
        seen.insert(id.to_owned());
        let project = if source == "workbuddy" {
            basename(string(&r["cwd"]))
        } else {
            String::new()
        };
        if let Some(mut v) = row(source, id, state, stamp(&r["updated_at"]), &project, now) {
            let t = title(&r["display_title"]);
            v["title"] = json!(if t.is_empty() { project } else { t });
            if source == "workbuddy" {
                let a = stamp(&r["activity_at"]);
                if a > 0. && a <= now + 30. {
                    v["activity_at"] = json!(a);
                }
            }
            rows.push(v);
        }
    }
    Ok(rows)
}
fn cursor_sessions(path: &Path, now: f64, hooks: &Path) -> Result<Vec<Value>> {
    let events = super::cursor::read_events(hooks);
    let mut excluded = BTreeSet::new();
    let mut generations = BTreeMap::new();
    let result = (|| -> Result<Vec<Value>> {
        let rows = if path.exists() {
            database("cursor", path, now)?
        } else {
            vec![]
        };
        if !events.is_empty() && path.exists() {
            for m in sql(path,"SELECT h.composerId AS id,h.isArchived,h.isSubagent,h.lastUpdatedAt AS updated_at,COALESCE(NULLIF(json_extract(h.value,'$.name'),''),json_extract(c.value,'$.name'),'') AS display_title,json_extract(c.value,'$.latestChatGenerationUUID') AS generation_id FROM composerHeaders h LEFT JOIN cursorDiskKV c ON c.key='composerData:'||h.composerId")?{let id=string(&m["id"]).to_owned();if number(&m["isArchived"],0.)!=0.||number(&m["isSubagent"],0.)!=0.{excluded.insert(id.clone());}generations.insert(id,m);}
        }
        Ok(rows)
    })();
    let rows = match result {
        Ok(r) => r,
        Err(e) if events.is_empty() => return Err(e),
        Err(_) => vec![],
    };
    let mut merged: BTreeMap<String, Value> = rows
        .into_iter()
        .map(|r| (string(&r["id"]).to_owned(), r))
        .collect();
    for event in events {
        let id = string(&event["id"]);
        if excluded.contains(id) {
            continue;
        }
        let at = stamp(&event["updated_at"]);
        let null = Value::Null;
        let metadata = generations.get(id).unwrap_or(&null);
        let previous = merged.get(id);
        if metadata["generation_id"]
            .as_str()
            .is_some_and(|g| !g.is_empty() && g != string(&event["generation_id"]))
            && stamp(&metadata["updated_at"]) > at
        {
            continue;
        }
        if previous.is_some_and(|r| {
            number(&r["updated_at"], 0.) > at
                && (matches!(string(&r["state"]), "waiting" | "question" | "working")
                    || event["state"] != "working")
        }) {
            continue;
        }
        if let Some(mut r) = row(
            "cursor",
            id,
            string(&event["state"]),
            at,
            &clean(&event["project"], 96),
            now,
        ) {
            let t = title(&metadata["display_title"]);
            r["title"] = json!(if !t.is_empty() {
                t
            } else {
                previous
                    .map(|p| title(&p["title"]))
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| string(&r["project"]).to_owned())
            });
            let started = stamp(&event["started_at"]);
            if started > 0. && started <= at {
                r["started_at"] = json!(started);
                r["elapsed_seconds"] = json!((if r["state"] == "working" { now } else { at }
                    - started)
                    .max(0.) as u64);
            }
            r["generation_id"] = event["generation_id"].clone();
            merged.insert(id.to_owned(), r);
        }
    }
    Ok(merged.into_values().collect())
}
fn metadata_row(source: &str, id: &Value, at: &Value) -> Value {
    json!({"id":clean(&json!(id.as_str().map(str::to_owned).unwrap_or_else(||id.to_string())),128),"source":source,"state":"stale","project":"","title":"","updated_at":stamp(at),"metadata_only":true})
}
pub(super) fn small_json(path: &Path) -> Result<Value> {
    if path.is_symlink() {
        bail!("Metadata symlink not allowed");
    }
    let mut data = Vec::new();
    File::open(path)?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    if data.len() > 4 * 1024 * 1024 {
        bail!("Metadata exceeds size limit");
    }
    Ok(serde_json::from_slice(&data)?)
}
fn metadata(source: &str, path: &Path) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    match source{
        "mimo"=>for r in sql(path,"SELECT session_id,updated_at FROM role_chat_record ORDER BY updated_at DESC LIMIT 40")?{rows.push(metadata_row(source,&r["session_id"],&r["updated_at"]));},
        "zed"=>for r in sql(path,"SELECT id,updated_at FROM threads WHERE parent_id IS NULL ORDER BY updated_at DESC LIMIT 40")?{rows.push(metadata_row(source,&r["id"],&r["updated_at"]));},
        "antigravity"=>for r in sql(path,"SELECT value FROM ItemTable WHERE key='chat.ChatSessionStore.index'")?{let index=json_value(&r["value"]);if let Some(entries)=index["entries"].as_object(){for(id,entry)in entries.iter().take(40){rows.push(metadata_row(source,&json!(id),entry.get("lastUpdated").unwrap_or(&entry["updatedAt"])));}}},
        "gemini"=>for f in files(path,source,true){if !f.strip_prefix(path)?.components().any(|c|c.as_os_str()=="chats"){continue;}let rs=match f.extension().and_then(|s|s.to_str()){Some("jsonl")=>records(&f,TAIL,true)?,Some("json")=>vec![small_json(&f).unwrap_or(Value::Null)],_=>continue};for r in rs{if r["sessionId"].is_string(){rows.push(metadata_row(source,&r["sessionId"],r.get("lastUpdated").unwrap_or(&r["startTime"])));break;}}},
        "copilot"=>for f in files(path,source,true){if f.file_name().is_none_or(|n|n!="workspace.yaml"){continue;}let mut data=String::new();File::open(&f)?.take(16384).read_to_string(&mut data)?;let mut vals=BTreeMap::new();for line in data.lines(){if line.starts_with([' ','\t']){continue;}if let Some((k,v))=line.split_once(':'){if ["id","updated_at","created_at"].contains(&k){vals.insert(k,v.trim().trim_matches(['"','\'']));}}}if let Some(id)=vals.get("id"){rows.push(metadata_row(source,&json!(id),&json!(vals.get("updated_at").or_else(||vals.get("created_at")).unwrap_or(&""))));}},
        "nowledge"=>for f in files(path,source,true){if f.extension().is_none_or(|n|n!="jsonl"){continue;}for r in records(&f,TAIL,true)?{if r["event_type"].is_string()&&!r["id"].is_null(){rows.push(metadata_row(source,&r["id"],&r["created_at"]));}}},_=>{}
    }
    let unique: BTreeMap<_, _> = rows
        .into_iter()
        .map(|r| (string(&r["id"]).to_owned(), r))
        .collect();
    let mut rows: Vec<_> = unique.into_values().collect();
    rows.sort_by(|a, b| number(&b["updated_at"], 0.).total_cmp(&number(&a["updated_at"], 0.)));
    rows.truncate(40);
    Ok(rows)
}

pub fn fetch_state(home: Option<&Path>, now: f64, runtime: &Path) -> Result<Value> {
    let home = home.map(Path::to_owned).unwrap_or_else(crate::common::home);
    let mut paths = BTreeMap::new();
    for (s, _, p) in SOURCES {
        paths.insert((*s).to_owned(), home.join(p));
    }
    // An explicit fixture home is isolated from the live CODEX_HOME override.
    if home == crate::common::home() {
        if let Some(p) = std::env::var_os("CODEX_HOME") {
            paths.insert("codex".to_owned(), PathBuf::from(p).join("sessions"));
        }
    }
    fetch_paths(
        &paths,
        now,
        &runtime.join("grok-live-status.json"),
        &home.join(".cursor/agent-screen/events"),
    )
}
fn fetch_paths(
    paths: &BTreeMap<String, PathBuf>,
    now: f64,
    grok_cache: &Path,
    cursor_hooks: &Path,
) -> Result<Value> {
    let mut sessions = Vec::new();
    let mut health = Vec::new();
    for (source, path) in paths {
        let name = SOURCES
            .iter()
            .find(|(s, _, _)| s == source)
            .map(|(_, n, _)| *n)
            .unwrap_or(source);
        let supported = SOURCES.iter().any(|(s, _, _)| s == source);
        let available = path.exists() || (source == "cursor" && cursor_hooks.is_dir());
        let mut status = json!({"id":source,"name":name,"available":available,"supported":supported,"capability":if metadata_source(source){"metadata"}else{"lifecycle"},"status":"missing","session_count":0});
        if !available {
            health.push(status);
            continue;
        }
        if !supported {
            status["status"] = json!("unverified");
            health.push(status);
            continue;
        }
        let result = (|| -> Result<Vec<Value>> {
            if matches!(source.as_str(), "codex" | "claude" | "kimi") {
                let titles = if source == "codex" {
                    codex_titles(path.parent().unwrap_or(path))
                } else {
                    BTreeMap::new()
                };
                let mut rows = Vec::new();
                for f in files(path, source, false) {
                    if let Some(r) = cached_log_session(&f, source, now, &titles)? {
                        rows.push(r);
                    }
                }
                Ok(rows)
            } else if source == "grok" {
                let (rows, live) = super::grok::read_live_rows(path, grok_cache, now);
                for (k, v) in live.as_object().unwrap() {
                    status[k] = v.clone();
                }
                Ok(rows)
            } else if source == "cursor" {
                cursor_sessions(path, now, cursor_hooks)
            } else if metadata_source(source) {
                metadata(source, path)
            } else {
                database(source, path, now)
            }
        })();
        match result {
            Ok(rows) => {
                if source != "grok" {
                    status["status"] = json!("readable");
                }
                status["session_count"] = json!(rows.len());
                sessions.extend(rows);
            }
            Err(_) => {
                status["status"] = json!("unavailable");
                status["error"] = json!("本地数据暂不可读或结构尚未适配");
            }
        }
        health.push(status);
    }
    sessions.sort_by(|a, b| {
        number(&b["updated_at"], 0.)
            .total_cmp(&number(&a["updated_at"], 0.))
            .then_with(|| string(&a["source"]).cmp(string(&b["source"])))
            .then_with(|| string(&a["id"]).cmp(string(&b["id"])))
    });
    Ok(json!({"sessions":sessions,"paused":false,"source_status":health}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn iso_timestamps_preserve_microseconds_and_minute_precision() {
        assert!((stamp(&json!("1970-01-01T00:00:01.123456Z")) - 1.123456).abs() < 1e-10);
        assert_eq!(stamp(&json!("1970-01-01T00:01Z")), 60.);
        assert_eq!(stamp(&json!("1970-01-01T08:00:01+0800")), 1.);
        assert_eq!(stamp(&json!(true)), 0.);
    }
    fn meta() -> Value {
        json!({"type":"session_meta","payload":{"id":"parent","cwd":"/workspace/project","source":"vscode","base_instructions":"secret prompt"}})
    }
    fn event(name: &str, at: f64) -> Value {
        json!({"type":"event_msg","timestamp":at,"payload":{"type":name,"text":"private conversation"}})
    }
    fn write(path: &Path, rows: &[Value]) {
        fs::write(
            path,
            rows.iter().map(|r| format!("{r}\n")).collect::<String>(),
        )
        .unwrap();
    }
    fn question(title: Option<&str>, count: usize, at: f64) -> Value {
        let q = if let Some(t) = title {
            json!({"title":t,"options":["允许读取","暂不读取"],"question":"secret body"})
        } else {
            json!({"question":"secret body"})
        };
        json!({"type":"response_item","timestamp":at,"payload":{"type":"function_call","name":"functions.request_user_input_async","call_id":"question-1","arguments":json!({"questions":vec![q;count]}).to_string()}})
    }
    fn output(accepted: bool, at: f64) -> Value {
        json!({"type":"response_item","timestamp":at,"payload":{"type":"function_call_output","call_id":"question-1","output":json!({"accepted":accepted}).to_string()}})
    }
    fn reply(index: usize, at: f64) -> Value {
        json!({"type":"response_item","timestamp":at,"payload":{"type":"message","role":"user","content":[{"type":"input_text","text":format!("<send_user_message_question_reply>\n{}\n</send_user_message_question_reply>",json!([{"questionItemId":json!(["request_user_input_async","question-1",index]).to_string(),"answer":"private answer"}]))}]}})
    }
    fn read(path: &Path, now: f64) -> Value {
        log_session(path, "codex", now, &BTreeMap::new())
            .unwrap()
            .unwrap()
    }
    #[test]
    fn lifecycle_privacy_and_terminal_tokens() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        write(&p, &[meta(), event("task_started", t)]);
        let r = read(&p, t);
        assert_eq!(r["state"], "working");
        assert_eq!(r["title"], "project");
        assert!(!r.to_string().contains("secret"));
        assert!(!r.to_string().contains("private"));
        write(
            &p,
            &[
                meta(),
                event("task_started", t - 10.),
                event("task_complete", t - 1.),
                event("token_count", t),
            ],
        );
        let r = read(&p, t);
        assert_eq!(r["state"], "done");
        assert_eq!(r["elapsed_seconds"], 9);
    }
    #[test]
    fn guardian_lifecycle_is_visible_and_expires_without_idle_noise() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let mut m = meta();
        m["payload"]["id"] = json!("guardian-id");
        m["payload"]["timestamp"] = json!(t - 1200.);
        m["payload"]["source"] = json!({"subagent":{"other":"guardian"}});
        m["payload"]["parent_thread_id"] = json!("parent-id");
        let titles = BTreeMap::from([("guardian-id".into(), "Guardian review a1b2 c3d4".into())]);
        write(&p, &[m.clone(), event("task_started", t)]);
        let r = log_session(&p, "codex", t, &titles).unwrap().unwrap();
        assert_eq!(r["title"], "Guardian review a1b2 c3d4");
        assert_eq!(r["parent_session_id"], "parent-id");
        assert_eq!(r["agent_kind"], "guardian");
        assert_eq!(r["is_subagent"], true);
        for (event_name, age, expected) in [
            ("task_started", 0., Some("working")),
            ("approval_request", 0., Some("waiting")),
            ("request_user_input", 0., Some("question")),
            ("turn_failed", 0., Some("error")),
            ("task_complete", 30., Some("done")),
            ("task_complete", 61., None),
            ("task_started", 601., None),
            ("turn_failed", 121., None),
            ("turn_aborted", 0., None),
        ] {
            write(&p, &[m.clone(), event(event_name, t - age)]);
            let r = log_session(&p, "codex", t, &titles).unwrap();
            assert_eq!(
                r.as_ref().and_then(|r| r["state"].as_str()),
                expected,
                "{event_name}, {age}"
            );
        }
        for rows in [
            vec![m.clone()],
            vec![
                m,
                json!({"type":"response_item","timestamp":t,"payload":{"type":"function_call","name":"exec","arguments":"secret prompt"}}),
            ],
            vec![event("task_started", t)],
        ] {
            write(&p, &rows);
            assert!(log_session(&p, "codex", t, &BTreeMap::new())
                .unwrap()
                .is_none());
        }
    }
    fn child_meta(t: f64) -> Value {
        json!({"type":"session_meta","ordinal":0,"payload":{
            "id":"child-stable-id", "parent_thread_id":"parent-id", "timestamp":t,
            "source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent-id","depth":1,"agent_path":"/root/check_transport","agent_nickname":"reviewer","agent_role":null}}},
            "agent_path":"/root/check_transport", "cwd":"/workspace/project",
            "forked_from_id":"parent-id", "subagent_history_start_ordinal":4,
            "history_mode":"paginated", "base_instructions":"secret prompt"
        }})
    }
    fn ordinal(mut r: Value, n: u64) -> Value {
        r["ordinal"] = json!(n);
        r
    }
    #[test]
    fn child_uses_own_identity_and_lifecycle_after_inherited_history() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let inherited = vec![
            child_meta(t),
            ordinal(meta(), 1),
            ordinal(event("task_started", t), 2),
            ordinal(question(Some("是否允许读取"), 1, t), 3),
        ];
        write(&p, &inherited);
        assert!(log_session(&p, "codex", t, &BTreeMap::new())
            .unwrap()
            .is_none());
        let mut own = inherited;
        own.push(ordinal(event("task_started", t + 1.), 4));
        own.push(ordinal(json!({"type":"response_item","timestamp":t+2.,"payload":{"type":"function_call","name":"exec","arguments":"private tool command"}}), 5));
        write(&p, &own);
        let r = read(&p, t + 3.);
        assert_eq!(r["id"], "child-stable-id");
        assert_eq!(r["parent_session_id"], "parent-id");
        assert_eq!(r["title"], "check_transport");
        assert_eq!(r["state"], "working");
        assert_eq!(r["started_at"], t + 1.);
        assert!(!r.to_string().contains("secret"));
        assert!(!r.to_string().contains("private"));
        own.push(ordinal(question(Some("是否允许读取"), 1, t + 3.), 6));
        write(&p, &own);
        assert_eq!(read(&p, t + 4.)["state"], "waiting");
        let titles = BTreeMap::from([("parent-id".into(), "Explicit parent title".into())]);
        assert_eq!(
            log_session(&p, "codex", t + 4., &titles).unwrap().unwrap()["title"],
            "check_transport"
        );
        let titles = BTreeMap::from([
            ("parent-id".into(), "Explicit parent title".into()),
            ("child-stable-id".into(), "Explicit child title".into()),
        ]);
        assert_eq!(
            log_session(&p, "codex", t + 4., &titles).unwrap().unwrap()["title"],
            "Explicit child title"
        );
    }
    #[test]
    fn child_tail_scan_keeps_own_boundary_and_stable_fallback() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let mut m = child_meta(t);
        m["payload"]["agent_path"] = json!("");
        m["payload"]["source"] = json!({"subagent":{"other":"guardian"}});
        let padding = "private ".repeat(TAIL / 8 + 100);
        write(
            &p,
            &[
                m,
                ordinal(question(Some("是否允许读取"), 1, t), 2),
                ordinal(event("task_started", t + 1.), 4),
                ordinal(
                    json!({"type":"response_item","timestamp":t+2.,"payload":{"type":"message","role":"assistant","content":padding}}),
                    5,
                ),
                ordinal(
                    json!({"type":"response_item","timestamp":t+3.,"payload":{"type":"reasoning"}}),
                    6,
                ),
            ],
        );
        let r = read(&p, t + 4.);
        assert_eq!(r["id"], "child-stable-id");
        assert_eq!(r["title"], "table-id");
        assert_eq!(r["state"], "working");
        assert_eq!(r["started_at"], t + 1.);
        assert!(!r.to_string().contains("private"));
    }
    fn detail_call(name: &str, id: &str, args: Value, at: f64) -> Value {
        json!({"type":"response_item","timestamp":at,"payload":{"type":"function_call","name":name,"call_id":id,"arguments":args.to_string()}})
    }
    fn detail_output(id: &str, value: Value, at: f64) -> Value {
        json!({"type":"response_item","timestamp":at,"payload":{"type":"function_call_output","call_id":id,"output":value.to_string()}})
    }
    #[test]
    fn bounded_scan_retains_plan_calls_and_explicit_current_step() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let plan = json!({"plan":[{"step":"Inspect protocol","status":"completed"},{"step":"Verify reconnect","status":"in_progress"}]});
        let padding = json!({"type":"response_item","timestamp":t-2.,"payload":{"type":"reasoning","content":"private reasoning ".repeat(TAIL / 17 + 200)}});
        write(
            &p,
            &[
                meta(),
                event("task_started", t - 20.),
                detail_call("functions.update_plan", "plan", plan, t - 19.),
                detail_output("plan", json!("Plan updated"), t - 18.),
                padding,
                event("token_count", t),
            ],
        );
        let row = read(&p, t);
        assert_eq!(row["detail"], "Verify reconnect");
        assert_eq!(row["detail_kind"], "step");
        assert_eq!(
            row["progress"],
            json!({"kind":"plan","completed":1,"total":2,"label":"Verify reconnect"})
        );
        assert!(!row.to_string().contains("private reasoning"));
    }
    #[test]
    fn children_do_not_inherit_parent_plan_or_operation_counts() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let plan = json!({"plan":[{"step":"Parent private plan","status":"in_progress"}]});
        write(
            &p,
            &[
                child_meta(t),
                ordinal(detail_call("update_plan", "parent-plan", plan, t), 2),
                ordinal(detail_output("parent-plan", json!("Plan updated"), t), 3),
                ordinal(event("task_started", t + 1.), 4),
                ordinal(
                    detail_call(
                        "exec",
                        "child-tool",
                        json!({"command":"private command"}),
                        t + 2.,
                    ),
                    5,
                ),
                ordinal(
                    detail_output("child-tool", json!({"output":"private output"}), t + 3.),
                    6,
                ),
            ],
        );
        let row = read(&p, t + 4.);
        assert_eq!(row["progress"], json!({"kind":"tools","completed":1}));
        assert!(row["detail"].is_null());
        assert!(!row.to_string().contains("private"));
    }
    #[test]
    fn cached_error_and_done_details_expire_with_their_state() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let mut error = event("turn_failed", t);
        error["payload"]["error"] = json!({"message":"Device timed out","stack":"private trace"});
        write(&p, &[meta(), event("task_started", t - 2.), error]);
        let first = cached_log_session(&p, "codex", t, &BTreeMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(first["detail"], "Device timed out");
        let old = cached_log_session(&p, "codex", t + 121., &BTreeMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(old["state"], "stale");
        for field in ["detail", "detail_kind", "detail_id", "progress"] {
            assert!(old.get(field).is_none());
        }
        write(
            &p,
            &[
                meta(),
                event("task_started", t),
                detail_call("exec", "one", json!({}), t + 1.),
                detail_output("one", json!({}), t + 2.),
                event("task_complete", t + 3.),
            ],
        );
        assert_eq!(
            cached_log_session(&p, "codex", t + 4., &BTreeMap::new())
                .unwrap()
                .unwrap()["progress"]["completed"],
            1
        );
        let idle = cached_log_session(&p, "codex", t + 64., &BTreeMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(idle["state"], "idle");
        assert!(idle.get("progress").is_none());
    }
    #[test]
    fn child_without_reliable_history_boundary_cannot_borrow_parent_lifecycle() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let mut m = child_meta(t);
        m["payload"]["subagent_history_start_ordinal"] = Value::Null;
        m["payload"]["timestamp"] = Value::Null;
        write(&p, &[m.clone(), meta(), event("task_started", t)]);
        assert!(log_session(&p, "codex", t, &BTreeMap::new())
            .unwrap()
            .is_none());
        m["payload"]["timestamp"] = json!(t);
        write(&p, &[m, meta(), event("task_started", t - 1.)]);
        assert!(log_session(&p, "codex", t, &BTreeMap::new())
            .unwrap()
            .is_none());
    }
    #[test]
    fn cached_logs_age_and_tick_without_reparse_and_keep_explicit_renames() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        write(&p, &[child_meta(t), ordinal(event("task_started", t), 4)]);
        let titles = BTreeMap::new();
        assert_eq!(
            cached_log_session(&p, "codex", t, &titles)
                .unwrap()
                .unwrap()["elapsed_seconds"],
            0
        );
        let later = cached_log_session(&p, "codex", t + 12., &titles)
            .unwrap()
            .unwrap();
        assert_eq!(later["elapsed_seconds"], 12);
        assert_eq!(
            LOG_CACHE
                .get()
                .unwrap()
                .lock()
                .unwrap()
                .get(&p)
                .unwrap()
                .sampled_at,
            t
        );
        assert!(cached_log_session(&p, "codex", t + 601., &titles)
            .unwrap()
            .is_none());
        let titles = BTreeMap::from([("child-stable-id".into(), "Renamed child".into())]);
        assert_eq!(
            cached_log_session(&p, "codex", t + 13., &titles)
                .unwrap()
                .unwrap()["title"],
            "Renamed child"
        );
        write(
            &p,
            &[
                child_meta(t),
                ordinal(event("task_started", t), 4),
                ordinal(event("task_complete", t + 14.), 5),
            ],
        );
        assert_eq!(
            cached_log_session(&p, "codex", t + 15., &titles)
                .unwrap()
                .unwrap()["state"],
            "done"
        );
        assert!(cached_log_session(&p, "codex", t + 75., &titles)
            .unwrap()
            .is_none());
    }
    #[test]
    fn cached_near_future_work_gets_timer_when_clock_catches_up() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        write(&p, &[meta(), event("task_started", t + 10.)]);
        let titles = BTreeMap::new();
        let early = cached_log_session(&p, "codex", t, &titles)
            .unwrap()
            .unwrap();
        assert_eq!(early["state"], "working");
        assert!(early["elapsed_seconds"].is_null());
        let ready = cached_log_session(&p, "codex", t + 11., &titles)
            .unwrap()
            .unwrap();
        assert_eq!(ready["started_at"], t + 10.);
        assert_eq!(ready["elapsed_seconds"], 1);
    }
    #[test]
    fn cached_log_rechecks_negative_results_and_nanosecond_file_changes() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let titles = BTreeMap::new();
        write(&p, &[meta(), event("task_started", t + 60.)]);
        assert!(cached_log_session(&p, "codex", t, &titles)
            .unwrap()
            .is_none());
        assert_eq!(
            cached_log_session(&p, "codex", t + 61., &titles)
                .unwrap()
                .unwrap()["state"],
            "working"
        );
        let original_modified = p.metadata().unwrap().modified().unwrap();
        let original_size = p.metadata().unwrap().len();
        write(&p, &[meta(), event("turn_aborted", t + 60.)]);
        assert_eq!(p.metadata().unwrap().len(), original_size);
        File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(original_modified + std::time::Duration::from_nanos(1))
            .unwrap();
        assert_eq!(
            cached_log_session(&p, "codex", t + 62., &titles)
                .unwrap()
                .unwrap()["state"],
            "idle"
        );
    }
    #[test]
    fn codex_file_budget_includes_children_without_changing_other_sources() {
        let d = tempfile::tempdir().unwrap();
        let children = d.path().join("subagents");
        fs::create_dir(&children).unwrap();
        for n in 0..125 {
            write(&children.join(format!("{n}.jsonl")), &[meta()]);
        }
        assert_eq!(files(d.path(), "codex", false).len(), 120);
        assert!(files(d.path(), "claude", false).is_empty());
    }
    #[test]
    fn accepted_async_waits_for_all_matching_answers() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let mut rows = vec![
            meta(),
            event("task_started", t - 10.),
            question(None, 2, t - 5.),
            output(true, t - 4.),
            event("token_count", t - 3.),
        ];
        write(&p, &rows);
        assert_eq!(read(&p, t)["state"], "question");
        rows.push(reply(0, t - 2.));
        write(&p, &rows);
        assert_eq!(read(&p, t)["state"], "question");
        rows.push(reply(1, t - 1.));
        write(&p, &rows);
        assert_eq!(read(&p, t)["state"], "working");
    }
    #[test]
    fn consent_detection_uses_only_explicit_title() {
        for title in [
            "是否允许读取已有登录？",
            "May I access this account?",
            "授权连接",
        ] {
            assert_eq!(
                consent(&json!({"title":title,"options":["允许读取","暂不读取"]})),
                "waiting"
            );
        }
        for title in [
            "Wi-Fi 需要授权吗？",
            "当前读取权限怎么样？",
            "Do you have permission to connect?",
        ] {
            assert_eq!(
                consent(
                    &json!({"title":title,"question":"是否允许读取?","options":["允许读取","暂不读取"]})
                ),
                "question"
            );
        }
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let mut rows = vec![
            meta(),
            event("task_started", t - 10.),
            question(Some("是否允许访问？"), 1, t - 5.),
            output(true, t - 4.),
            event("token_count", t - 1.),
        ];
        write(&p, &rows);
        assert_eq!(read(&p, t)["state"], "waiting");
        rows.push(output(false, t));
        write(&p, &rows);
        assert_eq!(read(&p, t)["state"], "working");
    }
    #[test]
    fn tail_boundaries_recover_start_and_pending_question() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        let huge = json!({"type":"response_item","timestamp":t-2.,"payload":{"type":"reasoning","text":"x".repeat(TAIL+100)}});
        write(
            &p,
            &[
                meta(),
                event("task_started", t - 20.),
                question(None, 1, t - 10.),
                output(true, t - 9.),
                huge,
                event("token_count", t - 1.),
            ],
        );
        let r = read(&p, t);
        assert_eq!(r["state"], "question");
        assert_eq!(r["started_at"], t - 20.);
        assert_eq!(r["elapsed_seconds"], 20);
        use std::io::Write;
        let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
        write!(f, "{}", event("task_complete", t)).unwrap();
        assert_eq!(read(&p, t)["state"], "question");
    }
    #[test]
    fn activity_expires_without_borrowing_mtime() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        write(&p, &[meta(), event("task_started", t - 700.)]);
        assert_eq!(read(&p, t)["state"], "stale");
        assert!(log_session(&p, "codex", t + 2000., &BTreeMap::new())
            .unwrap()
            .is_none());
        write(
            &p,
            &[
                meta(),
                json!({"type":"response_item","timestamp":t,"payload":{"type":"reasoning"}}),
            ],
        );
        assert!(read(&p, t).get("started_at").is_none());
    }
    #[test]
    fn workbuddy_title_activity_and_no_journal_creation() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("workbuddy.db");
        let t = 1800000000.;
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch("CREATE TABLE sessions(id TEXT,status TEXT,updated_at REAL,deleted_at REAL,last_activity_at REAL,cwd TEXT,custom_title TEXT,title TEXT);").unwrap();
            c.execute("INSERT INTO sessions VALUES('one','working',?1,NULL,?2,'/project/folder','Full custom title','Fallback')",[t,t-100.]).unwrap();
        }
        let rows = database("workbuddy", &p, t).unwrap();
        assert_eq!(rows[0]["title"], "Full custom title");
        assert_eq!(rows[0]["activity_at"], t - 100.);
        assert!(rows[0].get("started_at").is_none());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
    #[test]
    fn cursor_hook_can_override_persisted_completion() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("cursor.db");
        let t = 1800000000.;
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch("CREATE TABLE composerHeaders(composerId TEXT,lastUpdatedAt REAL,value TEXT,isArchived INTEGER,isSubagent INTEGER);CREATE TABLE cursorDiskKV(key TEXT,value TEXT);").unwrap();
            c.execute(
                "INSERT INTO composerHeaders VALUES('one',?1,'{\"name\":\"Real title\"}',0,0)",
                [t + 2.],
            )
            .unwrap();
            c.execute(
                "INSERT INTO cursorDiskKV VALUES('composerData:one','{\"status\":\"completed\"}')",
                [],
            )
            .unwrap();
        }
        let hooks = d.path().join("events");
        super::super::cursor::record_cursor_event(&hooks,&json!({"hook_event_name":"beforeSubmitPrompt","conversation_id":"one","generation_id":"g","workspace_roots":["/project/folder"]}),t).unwrap();
        let rows = cursor_sessions(&p, t + 3., &hooks).unwrap();
        assert_eq!(rows[0]["state"], "working");
        assert_eq!(rows[0]["title"], "Real title");
        assert_eq!(rows[0]["started_at"], t);
    }
    #[test]
    fn fixture_home_never_reads_host_sources() {
        let d = tempfile::tempdir().unwrap();
        let result = fetch_state(Some(d.path()), 1800000000., &d.path().join("runtime")).unwrap();
        assert!(result["sessions"].as_array().unwrap().is_empty());
        assert!(result["source_status"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["available"] == false));
    }
    #[test]
    fn claude_custom_title_sidechain_and_kimi_turn_timer() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.jsonl");
        let t = 1800000000.;
        write(
            &p,
            &[
                json!({"type":"custom-title","sessionId":"claude-one","customTitle":"完整的会话标题","timestamp":t-10.}),
                json!({"type":"assistant","sessionId":"claude-one","cwd":"/work/app","timestamp":t-1.,"message":{"stop_reason":"end_turn","content":"private response"}}),
                json!({"type":"user","isSidechain":true,"sessionId":"child","timestamp":t,"message":"private child"}),
            ],
        );
        let r = log_session(&p, "claude", t, &BTreeMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(r["id"], "claude-one");
        assert_eq!(r["title"], "完整的会话标题");
        assert_eq!(r["state"], "done");
        assert!(!r.to_string().contains("private"));
        write(
            &p,
            &[
                json!({"timestamp":t-20.,"event":{"type":"TurnBegin"}}),
                json!({"timestamp":t-10.,"event":{"type":"ApprovalRequest"}}),
            ],
        );
        let r = log_session(&p, "kimi", t, &BTreeMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(r["state"], "waiting");
        assert_eq!(r["elapsed_seconds"], 20);
    }
    #[test]
    fn opencode_and_zcode_use_explicit_lifecycle_not_titles() {
        let d = tempfile::tempdir().unwrap();
        let t = 1800000000.;
        let p = d.path().join("open.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch("CREATE TABLE session(id TEXT,time_archived INTEGER);CREATE TABLE message(session_id TEXT,time_updated REAL,data TEXT);INSERT INTO session VALUES('one',NULL);").unwrap();
            c.execute("INSERT INTO message VALUES('one',?1,?2)",rusqlite::params![t*1000.,json!({"role":"assistant","time":{"completed":t*1000.},"content":"private output"}).to_string()]).unwrap();
        }
        assert_eq!(database("opencode", &p, t).unwrap()[0]["state"], "done");
        let p = d.path().join("zcode.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch("CREATE TABLE tasks(task_id TEXT,task_status TEXT,updated_at REAL,deleted INTEGER,archived INTEGER);").unwrap();
            c.execute(
                "INSERT INTO tasks VALUES('task','pending_approval',?1,0,0)",
                [t],
            )
            .unwrap();
        }
        assert_eq!(database("zcode", &p, t).unwrap()[0]["state"], "waiting");
    }
    #[test]
    fn metadata_file_filters_apply_before_most_recent_limit() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("session");
        fs::create_dir(&folder).unwrap();
        fs::write(
            folder.join("workspace.yaml"),
            "id: only-metadata\nupdated_at: 1800000000\nsummary: private task\n",
        )
        .unwrap();
        for i in 0..60 {
            fs::write(folder.join(format!("noise{i:03}.txt")), "private").unwrap();
        }
        let rows = metadata("copilot", d.path()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "only-metadata");
        assert_eq!(rows[0]["metadata_only"], true);
        assert!(!rows[0].to_string().contains("private"));
    }
}
