use super::{basename, clean, hash};
use crate::common::{number, read_json, string, write_json};
use anyhow::{bail, Result};
use fs2::FileExt;
use serde_json::{json, Value};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    fs::{self, OpenOptions},
    path::Path,
};

const EVENTS: &[&str] = &[
    "beforeSubmitPrompt",
    "afterShellExecution",
    "afterMCPExecution",
    "afterFileEdit",
    "afterAgentThought",
    "afterAgentResponse",
    "stop",
];
fn identifier(v: &Value) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control))
}
fn generation(v: &Value) -> Option<String> {
    let s = identifier(v)?;
    static GENERATION: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = GENERATION.get_or_init(|| {
        regex::Regex::new(
            r"^([a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12})-\d+-[a-z0-9]{4}$",
        )
        .unwrap()
    });
    Some(
        re.captures(s)
            .map(|c| c[1].to_owned())
            .unwrap_or_else(|| s.to_owned()),
    )
}
fn read(path: &Path) -> Value {
    if path.metadata().map(|m| m.len() <= 16384).unwrap_or(false) {
        read_json(path)
    } else {
        json!({})
    }
}

/// `directory` is the Cursor event directory, normally ~/.cursor/agent-screen/events.
/// Only allowlisted identifiers and lifecycle fields are retained from hook input.
pub fn record_cursor_event(directory: &Path, payload: &Value, now: f64) -> Result<Value> {
    let event = string(&payload["hook_event_name"]);
    if !EVENTS.contains(&event) {
        bail!("Unsupported hook event");
    }
    let response = if event == "beforeSubmitPrompt" {
        json!({"continue":true})
    } else {
        json!({})
    };
    let id = identifier(&payload["conversation_id"])
        .or_else(|| identifier(&payload["session_id"]))
        .ok_or_else(|| anyhow::anyhow!("Missing hook identity"))?;
    let gen = generation(&payload["generation_id"])
        .ok_or_else(|| anyhow::anyhow!("Missing generation identity"))?;
    let transcript = string(&payload["transcript_path"]).replace('\\', "/");
    if payload["is_subagent"] == true
        || payload["subagent_type"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        || transcript.split('/').any(|p| p == "subagents")
    {
        return Ok(response);
    }
    if !now.is_finite() || now <= 0. {
        bail!("Invalid hook timestamp");
    }
    fs::create_dir_all(directory)?;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(directory.join(".lock"))?;
    lock.lock_exclusive()?;
    let path = directory.join(format!("{}.json", hash(id)));
    let previous = read(&path);
    let previous_gen = generation(&previous["generation_id"]).unwrap_or_default();
    let mut history: Vec<String> = Vec::new();
    for value in previous["previous_generations"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(g) = generation(value) {
            if g != previous_gen && !history.contains(&g) {
                history.push(g);
            }
        }
    }
    if previous["id"] == id {
        if now < number(&previous["updated_at"], 0.) {
            return Ok(response);
        }
        if gen != previous_gen {
            if history.contains(&gen) || event == "stop" {
                return Ok(response);
            }
            if !previous_gen.is_empty() {
                history.push(previous_gen.clone());
            }
        } else if previous["event"] == "stop" && event != "beforeSubmitPrompt" {
            return Ok(response);
        }
    }
    let state = if event == "stop" {
        match string(&payload["status"]) {
            "completed" => "done",
            "aborted" => "idle",
            "error" => "error",
            _ => "stale",
        }
    } else {
        "working"
    };
    let project = payload["workspace_roots"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .map(basename)
        .unwrap_or_default();
    let project = clean(&json!(project), 96);
    let same = previous["id"] == id && previous_gen == gen;
    let mut record = json!({"version":1,"id":id,"generation_id":gen,"state":state,"updated_at":now,"event":event,"project":if !project.is_empty(){project}else if same{clean(&previous["project"],96)}else{String::new()},"previous_generations":history.into_iter().rev().take(16).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>()});
    let start = if event == "beforeSubmitPrompt" {
        now
    } else if same {
        number(&previous["started_at"], 0.)
    } else {
        0.
    };
    if start > 0. && start <= now {
        record["started_at"] = json!(start);
    }
    write_json(&path, &record)?;
    Ok(response)
}
pub(super) fn read_events(directory: &Path) -> Vec<Value> {
    let mut paths: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json") && !p.is_symlink())
        .collect();
    paths.sort();
    paths
        .into_iter()
        .take(1000)
        .filter_map(|p| {
            let r = read(&p);
            if r["version"] != 1
                || identifier(&r["id"]).is_none()
                || identifier(&r["generation_id"]).is_none()
                || !EVENTS.contains(&string(&r["event"]))
                || !matches!(
                    string(&r["state"]),
                    "working" | "done" | "idle" | "error" | "stale"
                )
            {
                return None;
            }
            let mut v = json!({});
            for k in [
                "id",
                "generation_id",
                "state",
                "updated_at",
                "project",
                "started_at",
            ] {
                if let Some(value) = r.get(k) {
                    v[k] = value.clone();
                }
            }
            Some(v)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(gen: &str, name: &str) -> Value {
        json!({"conversation_id":"session","generation_id":gen,"hook_event_name":name,"workspace_roots":["/private/project"],"prompt":"private prompt","status":"completed"})
    }
    #[test]
    fn privacy_generations_and_terminal_ordering() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        assert_eq!(
            record_cursor_event(p, &event("one", "beforeSubmitPrompt"), 10.).unwrap(),
            json!({"continue":true})
        );
        record_cursor_event(p, &event("two", "beforeSubmitPrompt"), 20.).unwrap();
        record_cursor_event(p, &event("one", "stop"), 21.).unwrap();
        assert_eq!(read_events(p)[0]["generation_id"], "two");
        record_cursor_event(p, &event("two", "stop"), 22.).unwrap();
        record_cursor_event(p, &event("two", "afterAgentThought"), 23.).unwrap();
        let row = read_events(p).remove(0);
        assert_eq!(row["state"], "done");
        assert_eq!(row["started_at"], 20.);
        assert!(!row.to_string().contains("private"));
        record_cursor_event(p, &event("three", "afterAgentThought"), 24.).unwrap();
        assert!(read_events(p)[0].get("started_at").is_none());
    }
    #[test]
    fn thinking_suffix_and_subagents() {
        let d = tempfile::tempdir().unwrap();
        let gen = "01234567-89ab-cdef-0123-456789abcdef";
        record_cursor_event(d.path(), &event(gen, "beforeSubmitPrompt"), 10.).unwrap();
        record_cursor_event(
            d.path(),
            &event(&format!("{gen}-123-ab12"), "afterAgentThought"),
            11.,
        )
        .unwrap();
        assert_eq!(read_events(d.path())[0]["generation_id"], gen);
        let mut child = event("child", "beforeSubmitPrompt");
        child["transcript_path"] = json!("/logs/subagents/child.jsonl");
        record_cursor_event(d.path(), &child, 12.).unwrap();
        assert_eq!(read_events(d.path())[0]["generation_id"], gen);
    }
}
