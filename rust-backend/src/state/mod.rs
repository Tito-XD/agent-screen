//! Shared, display-safe observations and bounded lifecycle summaries.
mod cursor;
mod experience;
mod grok;
mod observer;
mod signals;
pub use grok::{grok_scopes, grok_status_candidates, read_grok_roster};

use crate::common::{number, read_json, string, write_json};
use anyhow::Result;
pub use cursor::record_cursor_event;
use fs2::FileExt;
pub use observer::fetch_state;
use serde_json::{json, Value};
use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
};

pub(crate) fn clean(v: &Value, limit: usize) -> String {
    v.as_str()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}
pub(crate) fn title(v: &Value) -> String {
    v.as_str().unwrap_or("").trim().chars().take(2048).collect()
}
pub(crate) fn basename(v: &str) -> String {
    v.replace('\\', "/")
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_owned()
}
pub(crate) fn hash(v: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(v.as_bytes()))
}
pub(crate) fn empty(state: &str) -> Value {
    json!({"state":state,"source":"","project":"","title":"","session_id":""})
}
pub(crate) fn key(v: &Value) -> String {
    format!(
        "{}:{}",
        string(&v["source"]),
        v.get("id")
            .or_else(|| v.get("session_id"))
            .and_then(Value::as_str)
            .unwrap_or("")
    )
}
fn mapped(s: &str) -> &str {
    match s {
        "working" => "working",
        "waiting" | "approval" => "approval",
        "question" => "question",
        "error" => "error",
        "done" => "done",
        "idle" => "idle",
        _ => "unknown",
    }
}
fn priority(s: &str) -> u8 {
    match s {
        "approval" => 0,
        "question" => 1,
        "error" => 2,
        "working" => 3,
        "unknown" => 4,
        "done" => 5,
        _ => 6,
    }
}
fn live(s: &str) -> bool {
    matches!(s, "approval" | "question" | "error" | "working" | "done")
}

/// Keep only explicit summaries that belong to the current lifecycle state.
/// Unknown counts and absent text stay absent instead of becoming made-up data.
pub(crate) fn display_semantics(row: &Value) -> Value {
    let state = mapped(string(&row["state"]));
    let mut fields = json!({});
    let kind = string(&row["detail_kind"]);
    let expected = match state {
        "approval" => "approval",
        "question" => "question",
        "error" => "error",
        "working" => "step",
        _ => "",
    };
    let detail = clean(&row["detail"], 512);
    if !expected.is_empty() && kind == expected && !detail.is_empty() {
        fields["detail"] = json!(detail);
        fields["detail_kind"] = json!(kind);
        let id = clean(&row["detail_id"], 160);
        if !id.is_empty() {
            fields["detail_id"] = json!(id);
        }
    }
    let progress = &row["progress"];
    if matches!(state, "working" | "done") && matches!(string(&progress["kind"]), "plan" | "tools")
    {
        if let Some(completed) = progress["completed"]
            .as_u64()
            .filter(|n| *n <= u32::MAX as u64)
        {
            let mut value = json!({"kind":progress["kind"],"completed":completed});
            if let Some(total) = progress["total"]
                .as_u64()
                .filter(|n| *n >= completed && *n <= u32::MAX as u64)
            {
                value["total"] = json!(total);
            }
            let label = clean(&progress["label"], 160);
            if !label.is_empty() {
                value["label"] = json!(label);
            }
            fields["progress"] = value;
        }
    }
    fields
}

/// Rank only lifecycle observations. Metadata availability must never look like work.
pub fn select_screens(payload: &Value) -> Vec<Value> {
    if !payload.is_object() || payload["paused"] == true {
        return vec![empty("unknown")];
    }
    let Some(sessions) = payload["sessions"].as_array() else {
        return vec![empty("unknown")];
    };
    if sessions.is_empty() {
        let statuses: Vec<_> = payload["source_status"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["supported"] == true && s["available"] == true)
            .collect();
        return vec![empty(
            if !statuses.is_empty() && statuses.iter().all(|s| s["status"] == "unavailable") {
                "unknown"
            } else {
                "idle"
            },
        )];
    }
    let mut ranked: Vec<(u8, f64, Value)> = Vec::new();
    for row in sessions {
        if !row.is_object() || row["metadata_only"] == true {
            continue;
        }
        let state = mapped(string(&row["state"]));
        let project = clean(&row["project"], 96);
        let t = clean(&row["title"], 2048);
        let mut p = json!({"state":state,"source":clean(&row["source"],32),"project":project,"title":if t.is_empty(){project}else{t},"session_id":clean(&row["id"],128)});
        p.as_object_mut()
            .unwrap()
            .extend(display_semantics(row).as_object().unwrap().clone());
        if row["is_subagent"] == true {
            p["is_subagent"] = json!(true);
            for (field, limit) in [
                ("parent_session_id", 128),
                ("agent_path", 512),
                ("agent_nickname", 128),
                ("agent_kind", 32),
            ] {
                let value = clean(&row[field], limit);
                if !value.is_empty() {
                    p[field] = json!(value);
                }
            }
        }
        for field in ["started_at", "elapsed_seconds"] {
            if let Some(n) = row[field].as_f64().filter(|n| n.is_finite() && *n >= 0.) {
                p[field] = json!(n);
            }
        }
        let fields = if state == "working" {
            vec!["activity_at", "started_at", "updated_at"]
        } else {
            vec!["updated_at"]
        };
        let at = fields
            .iter()
            .find_map(|f| row[*f].as_f64().filter(|n| n.is_finite() && *n > 0.))
            .unwrap_or(0.);
        ranked.push((priority(state), at, p));
    }
    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| {
                ["session_id", "source", "project", "title"]
                    .iter()
                    .map(|k| string(&a.2[*k]))
                    .cmp(
                        ["session_id", "source", "project", "title"]
                            .iter()
                            .map(|k| string(&b.2[*k])),
                    )
            })
    });
    if ranked.is_empty() {
        return vec![empty("idle")];
    }
    if !live(string(&ranked[0].2["state"])) {
        return vec![ranked.remove(0).2];
    }
    let mut seen = std::collections::BTreeSet::new();
    ranked
        .into_iter()
        .filter_map(|(_, _, v)| {
            if live(string(&v["state"])) && seen.insert(key(&v)) {
                Some(v)
            } else {
                None
            }
        })
        .take(6)
        .collect()
}

/// Both display workers share one locked sample, preventing duplicated statistics.
pub struct Collector {
    root: PathBuf,
}
impl Collector {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
        }
    }
    pub fn snapshot(&mut self, now: f64) -> Result<Value> {
        let runtime = self.root.join("runtime");
        std::fs::create_dir_all(&runtime)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(runtime.join("rust-collector.lock"))?;
        lock.lock_exclusive()?;
        let cache_path = runtime.join("rust-collector.json");
        let cache = read_json(&cache_path);
        let age = now - number(&cache["view"]["now"], 0.);
        if cache["version"] == 1 && (0.0..2.0).contains(&age) && cache["view"].is_object() {
            return Ok(cache["view"].clone());
        }
        let collected = fetch_state(None, now, &runtime);
        let payload = collected.as_ref().cloned().unwrap_or(Value::Null);
        let source_ok =
            collected.is_ok() && !unavailable_active_source(&payload, &cache["view"]["payload"]);
        let presence = signals::presence(now);
        let mut experience = experience::Experience::load(&runtime, cache.get("experience"));
        let failed_at = if source_ok {
            None
        } else {
            Some(
                cache["source_failed_at"]
                    .as_f64()
                    .filter(|v| *v <= now)
                    .unwrap_or(now),
            )
        };
        if !source_ok {
            experience.pause_observation();
        }
        if failed_at.is_some_and(|t| now - t < 20.) && cache["view"].is_object() {
            let mut view = cache["view"].clone();
            view["now"] = json!(now);
            view["source_fresh"] = json!(false);
            view["statistics_live"] = json!(false);
            view["display_hold"] = json!(true);
            if presence["away"] == true {
                view["mode"] = json!("away");
            }
            view["presence"] = presence;
            write_json(
                &cache_path,
                &json!({"version":1,"view":view,"experience":experience,"source_failed_at":failed_at}),
            )?;
            return Ok(view);
        }
        let mut view = experience.update(
            if source_ok { &payload } else { &Value::Null },
            &presence,
            now,
            &runtime,
        );
        view["now"] = json!(now);
        view["metrics"] = signals::metrics(&runtime, now);
        view["has_active"] = json!(
            source_ok
                && payload["sessions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|r| r["metadata_only"] != true
                        && matches!(
                            string(&r["state"]),
                            "working" | "waiting" | "question" | "error"
                        ))
        );
        view["source_fresh"] = json!(source_ok);
        view["statistics_live"] = json!(source_ok);
        view["payload"] = payload;
        write_json(
            &cache_path,
            &json!({"version":1,"view":view,"experience":experience,"source_failed_at":failed_at}),
        )?;
        Ok(view)
    }
}

fn unavailable_active_source(payload: &Value, previous: &Value) -> bool {
    let statuses: Vec<_> = payload["source_status"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["available"] == true && s["capability"] == "lifecycle")
        .collect();
    if !statuses.is_empty() && statuses.iter().all(|s| s["status"] == "unavailable") {
        return true;
    }
    statuses
        .iter()
        .filter(|s| s["status"] == "unavailable")
        .any(|s| {
            previous["sessions"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|r| {
                    r["source"] == s["id"]
                        && r["metadata_only"] != true
                        && matches!(
                            string(&r["state"]),
                            "working" | "waiting" | "question" | "error"
                        )
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifecycle_summaries_are_bounded_and_state_specific() {
        for (state, kind) in [
            ("waiting", "approval"),
            ("question", "question"),
            ("error", "error"),
            ("working", "step"),
        ] {
            let row = json!({"id":"a","source":"codex","state":state,"detail_kind":kind,"detail":"中".repeat(600),"detail_id":"q".repeat(200)});
            let pages = select_screens(&json!({"sessions":[row]}));
            assert_eq!(pages[0]["detail"].as_str().unwrap().chars().count(), 512);
            assert_eq!(pages[0]["detail_id"].as_str().unwrap().len(), 160);
            assert_eq!(pages[0]["detail_kind"], kind);
        }
        for state in ["working", "done", "idle", "unknown"] {
            let page = select_screens(&json!({"sessions":[{"id":"a","state":state,"detail":"Old approval","detail_kind":"approval","detail_id":"old"}]})).remove(0);
            assert!(page.get("detail").is_none());
            assert!(page.get("detail_kind").is_none());
            assert!(page.get("detail_id").is_none());
        }
    }
    #[test]
    fn progress_keeps_only_explicit_valid_counts() {
        let row = json!({"state":"working","progress":{"kind":"tools","completed":3}});
        assert_eq!(display_semantics(&row)["progress"], row["progress"]);
        let row = json!({"state":"done","progress":{"kind":"plan","completed":2,"total":3,"label":" 验证   更新 "}});
        assert_eq!(
            display_semantics(&row)["progress"],
            json!({"kind":"plan","completed":2,"total":3,"label":"验证 更新"})
        );
        for progress in [
            json!({"kind":"plan","total":3}),
            json!({"kind":"plan","completed":-1}),
            json!({"kind":"plan","completed":4294967296_u64}),
            json!({"kind":"estimate","completed":1}),
        ] {
            assert!(
                display_semantics(&json!({"state":"working","progress":progress}))
                    .get("progress")
                    .is_none()
            );
        }
        for state in ["idle", "unknown", "waiting", "question", "error"] {
            assert!(display_semantics(
                &json!({"state":state,"progress":{"kind":"plan","completed":1,"total":3}})
            )
            .get("progress")
            .is_none());
        }
        for total in [json!(-1), json!(1), json!(4294967296_u64)] {
            let fields = display_semantics(
                &json!({"state":"working","progress":{"kind":"plan","completed":2,"total":total}}),
            );
            assert_eq!(fields["progress"]["completed"], 2);
            assert!(fields["progress"].get("total").is_none());
        }
        assert_eq!(
            display_semantics(
                &json!({"state":"working","progress":{"kind":"plan","completed":0,"total":0}})
            )["progress"]["total"],
            0
        );
    }
    #[test]
    fn metadata_never_works_and_priority_is_stable() {
        assert_eq!(
            select_screens(&json!({"sessions":[{"metadata_only":true,"state":"working"}]}))[0]
                ["state"],
            "idle"
        );
        let pages = select_screens(
            &json!({"sessions":[{"id":"b","source":"codex","state":"working","updated_at":10},{"id":"a","source":"cursor","state":"waiting","updated_at":1}]}),
        );
        assert_eq!(pages[0]["state"], "approval");
        assert_eq!(pages[1]["state"], "working");
    }
    #[test]
    fn unavailable_differs_from_idle() {
        assert_eq!(
            select_screens(
                &json!({"sessions":[],"source_status":[{"supported":true,"available":true,"status":"unavailable"}]})
            )[0]["state"],
            "unknown"
        );
        assert_eq!(select_screens(&json!({"sessions":[]}))[0]["state"], "idle");
    }
    #[test]
    fn children_keep_lineage_and_waiting_priority_with_six_page_limit() {
        let mut rows: Vec<_> = (0..8).map(|n| json!({"id":format!("child-{n}"),"source":"codex","state":"working","title":"Guardian review","is_subagent":true,"parent_session_id":"parent","agent_kind":"guardian","updated_at":100+n})).collect();
        rows.push(json!({"id":"parent","source":"codex","state":"waiting","title":"User task","updated_at":1}));
        let pages = select_screens(&json!({"sessions":rows}));
        assert_eq!(pages.len(), 6);
        assert_eq!(pages[0]["session_id"], "parent");
        assert_eq!(pages[0]["state"], "approval");
        assert_eq!(pages[1]["parent_session_id"], "parent");
        assert_eq!(pages[1]["is_subagent"], true);
        assert_eq!(pages[1]["title"], "Guardian review");
    }
}
