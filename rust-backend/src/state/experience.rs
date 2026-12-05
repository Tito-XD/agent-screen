use super::{empty, hash, key, select_screens};
use crate::common::{number, read_json, string, write_json};
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::Path,
};
#[derive(Clone, Default, Serialize, Deserialize)]
struct SourceStats {
    completed: u64,
    seconds: f64,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Stats {
    completed_today: u64,
    today_seconds: f64,
    per_source: BTreeMap<String, SourceStats>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Episode {
    generation: u64,
    done: bool,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Experience {
    day: String,
    stats: Stats,
    seen: BTreeSet<String>,
    episodes: BTreeMap<String, Episode>,
    require_observed_work: bool,
    last_tick: Option<f64>,
    last_working: BTreeSet<String>,
    last_saved: f64,
    away_since: Option<f64>,
    away_done: BTreeSet<String>,
    pending_summary: Option<Value>,
    recap_until: Option<f64>,
    quiet_since: Option<f64>,
    request_key: Option<String>,
    notice_queue: VecDeque<Value>,
    notice: Option<Value>,
    notice_until: f64,
    persistence_error: bool,
}
fn day(now: f64) -> String {
    Local
        .timestamp_opt(now as i64, 0)
        .single()
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}
fn request(v: &Value) -> bool {
    matches!(string(&v["state"]), "approval" | "question")
}
fn legacy_token(v: &Value) -> String {
    let mark = ["started_at", "activity_at", "updated_at"]
        .iter()
        .find_map(|k| v.get(*k).filter(|v| number(v, 0.) > 0.))
        .map(Value::to_string)
        .unwrap_or_else(|| "0".into());
    hash(&format!("{}:{mark}", key(v)))
}
impl Experience {
    pub fn pause_observation(&mut self) {
        self.last_tick = None;
        self.last_working.clear();
    }
    pub fn load(runtime: &Path, internal: Option<&Value>) -> Self {
        if let Some(value) = internal.filter(|v| v.is_object()) {
            if let Ok(state) = serde_json::from_value::<Self>(value.clone()) {
                return state;
            }
        }
        let data = read_json(&runtime.join("experience-state.json"));
        let mut state = Self::default();
        if !matches!(data["version"].as_u64(), Some(1 | 2))
            || !data["day"].is_string()
            || !data["stats"]["per_source"].is_object()
        {
            return state;
        }
        state.day = string(&data["day"]).to_owned();
        state.stats.completed_today = number(&data["stats"]["completed_today"], 0.).max(0.) as u64;
        state.stats.today_seconds = number(&data["stats"]["today_seconds"], 0.).max(0.);
        for (s, v) in data["stats"]["per_source"].as_object().unwrap() {
            if v.is_object() {
                state.stats.per_source.insert(
                    s.clone(),
                    SourceStats {
                        completed: number(&v["completed"], 0.).max(0.) as u64,
                        seconds: number(&v["seconds"], 0.).max(0.),
                    },
                );
            }
        }
        state.seen = data["seen_completions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        if data["version"] == 2 && data["episodes"].is_object() {
            for (k, v) in data["episodes"].as_object().unwrap() {
                if let Some(done) = v["done"].as_bool() {
                    state.episodes.insert(
                        k.clone(),
                        Episode {
                            generation: number(&v["generation"], 0.).max(0.) as u64,
                            done,
                        },
                    );
                }
            }
            state.require_observed_work = data["require_observed_work"] == true;
        } else {
            state.require_observed_work = !state.seen.is_empty() || state.stats.completed_today > 0;
        }
        state
    }
    fn save(&mut self, runtime: &Path, now: f64, force: bool) {
        if !force && now - self.last_saved < 30. {
            return;
        }
        let seen: Vec<_> = self.seen.iter().rev().take(2048).rev().cloned().collect();
        let value = json!({"version":2,"day":self.day,"stats":self.stats,"seen_completions":seen,"episodes":self.episodes,"require_observed_work":self.require_observed_work});
        match write_json(&runtime.join("experience-state.json"), &value) {
            Ok(()) => {
                self.last_saved = now;
                self.persistence_error = false;
            }
            Err(_) => self.persistence_error = true,
        }
    }
    fn observe(&mut self, rows: &[Value], now: f64, runtime: &Path) -> Vec<(String, Value, bool)> {
        let changed = self.day != day(now);
        if changed {
            self.day = day(now);
            self.stats = Stats::default();
            self.last_tick = None;
            self.last_working.clear();
        }
        if let Some(previous) = self.last_tick {
            let elapsed = now - previous;
            if elapsed > 0. && elapsed <= 30. && !self.last_working.is_empty() {
                self.stats.today_seconds += elapsed;
                for source in &self.last_working {
                    self.stats
                        .per_source
                        .entry(source.clone())
                        .or_default()
                        .seconds += elapsed;
                }
            }
        }
        self.last_tick = Some(now);
        self.last_working = rows
            .iter()
            .filter(|r| r["state"] == "working")
            .map(|r| string(&r["source"]).to_owned())
            .collect();
        let mut new_done = Vec::new();
        let mut episodes_changed = false;
        for row in rows {
            let state = string(&row["state"]);
            if !matches!(state, "working" | "done") {
                continue;
            }
            let session = hash(&key(row));
            let existing = self.episodes.get(&session).cloned();
            if state == "working" {
                if existing.as_ref().is_none_or(|e| e.done) {
                    self.episodes.insert(
                        session,
                        Episode {
                            generation: existing.map(|e| e.generation + 1).unwrap_or(1),
                            done: false,
                        },
                    );
                    episodes_changed = true;
                }
                continue;
            }
            if existing.as_ref().is_some_and(|e| e.done) {
                continue;
            }
            let observed = existing.is_some();
            let generation = existing.map(|e| e.generation).unwrap_or(0);
            self.episodes.insert(
                session.clone(),
                Episode {
                    generation,
                    done: true,
                },
            );
            episodes_changed = true;
            let at = number(&row["updated_at"], 0.);
            let token = hash(&format!("{session}:{generation}"));
            if !observed && (self.require_observed_work || self.seen.contains(&legacy_token(row))) {
                continue;
            }
            if self.seen.contains(&token) || at <= 0. || day(at) != self.day || at > now + 30. {
                continue;
            }
            self.seen.insert(token.clone());
            // Reviewers and delegated steps can be displayed individually, but
            // completing them must not multiply the user's task count.
            if row["is_subagent"] != true {
                self.stats.completed_today += 1;
                self.stats
                    .per_source
                    .entry(string(&row["source"]).to_owned())
                    .or_default()
                    .completed += 1;
            }
            new_done.push((token, row.clone(), observed));
        }
        self.save(
            runtime,
            now,
            changed || episodes_changed || !new_done.is_empty(),
        );
        new_done
    }
    pub fn update(&mut self, payload: &Value, presence: &Value, now: f64, runtime: &Path) -> Value {
        let valid = payload.is_object() && payload["sessions"].is_array();
        let rows: Vec<_> = payload["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r.is_object() && r["metadata_only"] != true)
            .cloned()
            .collect();
        let new_done = self.observe(&rows, now, runtime);
        let mut pages = if valid {
            select_screens(payload)
        } else {
            vec![empty("offline")]
        };
        let mut by_key = BTreeMap::new();
        for row in &rows {
            if let Some(page) = select_screens(&json!({"sessions":[row]})).first() {
                by_key.insert(key(row), page.clone());
            }
        }
        let idle = number(&presence["idle_seconds"], -1.);
        let known_away = presence["locked"] == true || idle >= 300.;
        let present = presence["locked"] == false && (0.0..300.0).contains(&idle);
        let away = known_away || (self.away_since.is_some() && !present);
        let needs = by_key
            .values()
            .filter(|p| request(p) || p["state"] == "error")
            .count();
        let mut summary = json!({"needs_you":0,"done":0,"away_seconds":0});
        let mut mode = "work";
        let mut held = false;
        if away {
            if self.away_since.is_none() {
                self.away_since = Some(now);
                self.away_done.clear();
                self.notice_queue.clear();
                self.notice = None;
            }
            for (token, row, observed) in &new_done {
                if *observed
                    && row["is_subagent"] != true
                    && number(&row["updated_at"], 0.) >= self.away_since.unwrap()
                {
                    self.away_done.insert(token.clone());
                }
            }
            summary = json!({"needs_you":needs,"done":self.away_done.len(),"away_seconds":(now-self.away_since.unwrap()).max(0.) as u64});
            mode = "away";
            pages.truncate(1);
        } else {
            if let Some(since) = self.away_since.take() {
                self.pending_summary = Some(
                    json!({"needs_you":needs,"done":self.away_done.len(),"away_seconds":(now-since).max(0.) as u64}),
                );
                self.away_done.clear();
                self.recap_until = None;
            }
            for (_, row, _) in &new_done {
                if (0.0..=60.0).contains(&(now - number(&row["updated_at"], 0.))) {
                    if let Some(page) = by_key.get(&key(row)) {
                        self.notice_queue.push_back(page.clone());
                    }
                }
            }
            // Notices are scheduling records, not frozen copies of a session.
            // A resumed task must never be covered by its previous completion.
            self.notice_queue = self
                .notice_queue
                .drain(..)
                .filter_map(|p| {
                    by_key
                        .get(&key(&p))
                        .filter(|p| p["state"] == "done")
                        .cloned()
                })
                .collect();
            self.notice = self
                .notice
                .as_ref()
                .and_then(|p| by_key.get(&key(p)))
                .filter(|p| p["state"] == "done")
                .cloned();
            while self.notice_queue.len() > 6 {
                self.notice_queue.pop_front();
            }
            let pinned = self
                .request_key
                .as_ref()
                .and_then(|k| by_key.get(k))
                .filter(|p| request(p))
                .cloned();
            // Pin the session identity while always using its latest request:
            // details can change, and answered questions advance within it.
            if pinned.is_none() {
                self.request_key = None;
            }
            let pinned = pinned.or_else(|| pages.iter().find(|p| request(p)).cloned());
            if let Some(p) = pinned {
                self.request_key = Some(key(&p));
                pages = vec![p];
                held = true;
            } else if let Some(error) = pages.iter().find(|p| p["state"] == "error").cloned() {
                pages = vec![error];
                held = true;
            } else if let Some(pending) = self.pending_summary.as_mut() {
                pending["needs_you"] = json!(needs);
                let until = self.recap_until.get_or_insert(now + 20.);
                if now < *until {
                    mode = "recap";
                    summary = pending.clone();
                    pages = vec![empty("idle")];
                } else {
                    self.pending_summary = None;
                    self.recap_until = None;
                }
            }
            if mode == "work" && !held {
                if self.notice.is_some() && now >= self.notice_until {
                    self.notice = None;
                }
                if self.notice.is_none() {
                    if let Some(next) = self.notice_queue.pop_front() {
                        self.notice = Some(next);
                        self.notice_until = now + 8.;
                    }
                }
                if let Some(notice) = &self.notice {
                    pages = vec![notice.clone()];
                } else if !valid || pages.first().is_some_and(|p| p["state"] == "offline") {
                    mode = "offline";
                } else if pages.iter().all(|p| p["state"] == "idle") {
                    let since = self.quiet_since.get_or_insert(now);
                    mode = if now - *since < 12. { "quiet" } else { "idle" };
                } else {
                    self.quiet_since = None;
                }
            }
        }
        if !matches!(mode, "quiet" | "idle") {
            self.quiet_since = None;
        }
        pages.truncate(6);
        let mut v = json!({"mode":mode,"pages":pages,"stats":self.stats,"summary":summary,"presence":presence,"paused":away,"holding_request":held});
        if self.persistence_error {
            v["statistics_unavailable"] = json!(true);
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn child_completion_does_not_multiply_parent_totals_or_interrupt_approval() {
        let d = tempfile::tempdir().unwrap();
        let t = 1800000000.;
        let mut e = Experience::default();
        let present = json!({"locked":false,"idle_seconds":0});
        let mut child = json!({"id":"child","source":"codex","state":"working","is_subagent":true,"parent_session_id":"parent","updated_at":t});
        let mut parent = json!({"id":"parent","source":"codex","state":"working","updated_at":t});
        e.update(
            &json!({"sessions":[parent.clone(),child.clone()]}),
            &present,
            t,
            d.path(),
        );
        child["state"] = json!("done");
        child["updated_at"] = json!(t + 2.);
        parent["state"] = json!("waiting");
        let waiting = e.update(
            &json!({"sessions":[parent.clone(),child.clone()]}),
            &present,
            t + 2.,
            d.path(),
        );
        assert_eq!(waiting["stats"]["completed_today"], 0);
        assert_eq!(waiting["stats"]["today_seconds"], 2.);
        assert_eq!(waiting["holding_request"], true);
        assert_eq!(waiting["pages"][0]["session_id"], "parent");
        parent["state"] = json!("done");
        parent["updated_at"] = json!(t + 4.);
        let done = e.update(
            &json!({"sessions":[parent.clone(),child.clone()]}),
            &present,
            t + 4.,
            d.path(),
        );
        assert_eq!(done["stats"]["completed_today"], 1);
        assert_eq!(done["stats"]["per_source"]["codex"]["completed"], 1);
        let repeat = e.update(
            &json!({"sessions":[parent,child]}),
            &present,
            t + 6.,
            d.path(),
        );
        assert_eq!(repeat["stats"]["completed_today"], 1);
    }
    fn payload(id: &str, state: &str, now: f64) -> Value {
        json!({"sessions":[{"id":id,"source":"codex","state":state,"updated_at":now}]})
    }
    fn present() -> Value {
        json!({"locked":false,"idle_seconds":0})
    }
    #[test]
    fn restart_retitles_do_not_duplicate_and_work_rearms() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let t = 1800000000.;
        let mut e = Experience::load(p, None);
        let v = e.update(&payload("a", "done", t), &present(), t, p);
        assert_eq!(v["stats"]["completed_today"], 1);
        let mut e = Experience::load(p, None);
        let v = e.update(&payload("a", "done", t + 2.), &present(), t + 2., p);
        assert_eq!(v["stats"]["completed_today"], 1);
        e.update(&payload("a", "working", t + 3.), &present(), t + 3., p);
        let mut e = Experience::load(p, None);
        let v = e.update(&payload("a", "done", t + 4.), &present(), t + 4., p);
        assert_eq!(v["stats"]["completed_today"], 2);
    }
    #[test]
    fn parallel_wall_time_and_sleep_gap() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let mut e = Experience::load(p, None);
        let t = 1800000000.;
        let v = json!({"sessions":[{"id":"a","source":"codex","state":"working","updated_at":t},{"id":"b","source":"cursor","state":"working","updated_at":t}]});
        e.update(&v, &present(), t, p);
        let view = e.update(&v, &present(), t + 5., p);
        assert_eq!(view["stats"]["today_seconds"], 5.);
        let view = e.update(&v, &present(), t + 100., p);
        assert_eq!(view["stats"]["today_seconds"], 5.);
    }
    #[test]
    fn question_pins_and_unknown_presence_never_unlocks() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let mut e = Experience::load(p, None);
        let t = 1800000000.;
        e.update(&payload("a", "question", t), &present(), t, p);
        let v = json!({"sessions":[{"id":"a","source":"codex","state":"question","updated_at":t},{"id":"b","source":"cursor","state":"waiting","updated_at":t+1.}]});
        let out = e.update(&v, &present(), t + 1., p);
        assert_eq!(out["pages"][0]["session_id"], "a");
        e.update(&v, &json!({"locked":true}), t + 2., p);
        let out = e.update(&v, &json!({}), t + 3., p);
        assert_eq!(out["mode"], "away");
    }
    #[test]
    fn held_request_refreshes_details_and_advances_to_next_unanswered_question() {
        let d = tempfile::tempdir().unwrap();
        let mut e = Experience::default();
        let t = 1800000000.;
        let mut a = json!({"id":"a","source":"codex","state":"question","title":"Choose","detail":"First question","detail_kind":"question","detail_id":"call:0","updated_at":t});
        let b = json!({"id":"b","source":"cursor","state":"waiting","detail":"Another approval","detail_kind":"approval","detail_id":"request-b","updated_at":t+1.});
        e.update(&json!({"sessions":[a.clone()]}), &present(), t, d.path());
        a["detail"] = json!("Updated first question");
        let out = e.update(
            &json!({"sessions":[a.clone(),b.clone()]}),
            &present(),
            t + 1.,
            d.path(),
        );
        assert_eq!(out["pages"][0]["session_id"], "a");
        assert_eq!(out["pages"][0]["detail"], "Updated first question");
        assert_eq!(out["pages"][0]["detail_id"], "call:0");
        a["detail"] = json!("Second question");
        a["detail_id"] = json!("call:1");
        let out = e.update(
            &json!({"sessions":[a.clone(),b.clone()]}),
            &present(),
            t + 2.,
            d.path(),
        );
        assert_eq!(out["holding_request"], true);
        assert_eq!(out["pages"][0]["detail"], "Second question");
        assert_eq!(out["pages"][0]["detail_id"], "call:1");
        a["state"] = json!("working");
        let out = e.update(
            &json!({"sessions":[a.clone(),b]}),
            &present(),
            t + 3.,
            d.path(),
        );
        assert_eq!(out["pages"][0]["session_id"], "b");
        assert_eq!(out["pages"][0]["detail_id"], "request-b");
        let out = e.update(&json!({"sessions":[a]}), &present(), t + 4., d.path());
        assert_eq!(out["holding_request"], false);
        assert_eq!(out["pages"][0]["state"], "working");
        assert!(out["pages"][0].get("detail").is_none());
    }
    #[test]
    fn completion_notice_uses_current_progress_and_cannot_cover_resumed_work() {
        let d = tempfile::tempdir().unwrap();
        let mut e = Experience::default();
        let t = 1800000000.;
        let mut row = json!({"id":"a","source":"codex","state":"working","updated_at":t,"progress":{"kind":"plan","completed":1,"total":2}});
        e.update(&json!({"sessions":[row.clone()]}), &present(), t, d.path());
        row["state"] = json!("done");
        row["updated_at"] = json!(t + 1.);
        e.update(
            &json!({"sessions":[row.clone()]}),
            &present(),
            t + 1.,
            d.path(),
        );
        row["progress"]["completed"] = json!(2);
        let out = e.update(
            &json!({"sessions":[row.clone()]}),
            &present(),
            t + 2.,
            d.path(),
        );
        assert_eq!(out["pages"][0]["progress"]["completed"], 2);
        row["state"] = json!("working");
        row.as_object_mut().unwrap().remove("progress");
        let out = e.update(&json!({"sessions":[row]}), &present(), t + 3., d.path());
        assert_eq!(out["pages"][0]["state"], "working");
        assert!(out["pages"][0].get("progress").is_none());
    }
    #[test]
    fn v1_migration_conservative_and_metadata_never_counts() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let t = 1800000000.;
        write_json(&p.join("experience-state.json"),&json!({"version":1,"day":day(t),"stats":{"completed_today":4,"today_seconds":20,"per_source":{}},"seen_completions":["old"]})).unwrap();
        let mut e = Experience::load(p, None);
        let out = e.update(&payload("a", "done", t), &present(), t, p);
        assert_eq!(out["stats"]["completed_today"], 4);
        let out=e.update(&json!({"sessions":[{"id":"b","source":"grok","state":"working","metadata_only":true}]}),&present(),t+1.,p);
        assert_eq!(out["stats"]["today_seconds"], 20.);
    }
    #[test]
    fn away_counts_only_observed_episodes() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let mut e = Experience::load(p, None);
        let t = 1800000000.;
        let away = json!({"locked":true});
        let out = e.update(&payload("a", "done", t), &away, t, p);
        assert_eq!(out["summary"]["done"], 0);
        e.update(&payload("a", "working", t + 1.), &away, t + 1., p);
        let out = e.update(&payload("a", "done", t + 2.), &away, t + 2., p);
        assert_eq!(out["summary"]["done"], 1);
        let out = e.update(&payload("a", "done", t + 3.), &present(), t + 3., p);
        assert_eq!(out["mode"], "recap");
        assert_eq!(out["summary"]["done"], 1);
    }
}
