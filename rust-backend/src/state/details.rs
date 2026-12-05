//! Bounded, explicit display details. No commands, reasoning or tool output text.
use super::{clean, consent, json_value};
use crate::common::string;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

pub(super) fn safe_text(value: &Value, limit: usize) -> String {
    let text: String = value.as_str().unwrap_or("").chars().take(8192)
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
        .collect();
    static SECRETS: OnceLock<Vec<regex::Regex>> = OnceLock::new();
    let patterns = SECRETS.get_or_init(|| [
        r"(?i)-----BEGIN [A-Z ]*PRIVATE KEY-----.*",
        r#"(?i)["']?\b(?:[A-Za-z0-9]+_)*(?:api[_-]?key|access[_-]?token|refresh[_-]?token|token|password|passwd|secret(?:_access_key)?|authorization)["']?\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)"#,
        r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]+",
        r"\b(?:sk-[A-Za-z0-9_-]{12,}|gh[pousr]_[A-Za-z0-9]{12,}|github_pat_[A-Za-z0-9_]{12,}|AKIA[A-Z0-9]{16}|AIza[A-Za-z0-9_-]{20,})\b",
        r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b",
        r"(?i)https?://[^\s/:@]+:[^\s/@]+@",
    ].iter().map(|p| regex::Regex::new(p).unwrap()).collect());
    let mut text = text;
    for pattern in patterns {
        text = pattern.replace_all(&text, "[已隐藏]").into_owned();
    }
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}
fn first_text(values: &[&Value], limit: usize) -> String {
    values
        .iter()
        .map(|v| safe_text(v, limit))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}
#[derive(Clone)]
struct Request {
    kind: &'static str,
    text: String,
    id: String,
}
#[derive(Default)]
pub(super) struct Details {
    pending: BTreeMap<String, BTreeMap<i64, Request>>,
    native: Option<Request>,
    error: String,
    plan: Option<Value>,
    proposed_plans: BTreeMap<String, Option<Value>>,
    called: BTreeSet<String>,
    completed: BTreeSet<String>,
    turn: String,
    started: bool,
    terminal: bool,
    count_bounded: bool,
}
fn request_id(p: &Value, r: &Value, kind: &str) -> String {
    let id = ["request_id", "call_id", "id"]
        .iter()
        .map(|k| clean(&p[*k], 128))
        .find(|v| !v.is_empty());
    id.unwrap_or_else(|| {
        format!(
            "{kind}:{}",
            r.get("ordinal")
                .or_else(|| r.get("timestamp"))
                .unwrap_or(&Value::Null)
        )
    })
    .chars()
    .take(160)
    .collect()
}
fn plan(value: &Value) -> Option<Option<Value>> {
    let items = value.as_array()?;
    if items.len() > 128 {
        return None;
    }
    if items.is_empty() {
        return Some(None);
    }
    let mut completed = 0u32;
    let mut label = String::new();
    for item in items {
        let step = safe_text(&item["step"], 160);
        if step.is_empty() {
            return None;
        }
        match string(&item["status"]) {
            "completed" => completed += 1,
            "in_progress" => {
                if label.is_empty() {
                    label = step;
                }
            }
            "pending" => (),
            _ => return None,
        }
    }
    let mut progress = json!({"kind":"plan", "completed":completed, "total":items.len() as u32});
    if !label.is_empty() {
        progress["label"] = json!(label);
    }
    Some(Some(progress))
}
impl Details {
    pub(super) fn pending_state(&self) -> &'static str {
        if self
            .pending
            .values()
            .flat_map(|p| p.values())
            .any(|q| q.kind == "approval")
        {
            "waiting"
        } else if self.pending.is_empty() {
            ""
        } else {
            "question"
        }
    }
    fn reset(&mut self, turn: String, started: bool) {
        *self = Self {
            turn,
            started,
            count_bounded: true,
            ..Self::default()
        };
    }
    fn add_questions(&mut self, args: &Value, call: &str, asynchronous: bool) {
        let mut questions = BTreeMap::new();
        for (index, q) in args["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let kind = if consent(q) == "waiting" {
                "approval"
            } else {
                "question"
            };
            let text = if asynchronous {
                first_text(&[&q["title"], &q["question"]], 512)
            } else {
                first_text(&[&q["question"], &q["title"]], 512)
            };
            questions.insert(
                index as i64,
                Request {
                    kind,
                    text,
                    id: format!("{call}:{index}").chars().take(160).collect(),
                },
            );
        }
        if questions.is_empty() {
            questions.insert(
                -1,
                Request {
                    kind: "question",
                    text: String::new(),
                    id: call.chars().take(160).collect(),
                },
            );
        }
        if asynchronous {
            self.pending.insert(call.to_owned(), questions);
        } else {
            self.native = questions.into_values().next();
        }
    }
    fn answer(&mut self, p: &Value) -> bool {
        let blocks = p["content"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![p["content"].clone()]);
        let mut reply = false;
        for block in blocks {
            let text = block
                .as_str()
                .or_else(|| block["text"].as_str())
                .unwrap_or("")
                .trim_start();
            let Some(rest) = text.strip_prefix("<send_user_message_question_reply>") else {
                continue;
            };
            let Some((body, _)) = rest.split_once("</send_user_message_question_reply>") else {
                continue;
            };
            reply = true;
            let replies: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            for answer in replies.as_array().into_iter().flatten() {
                let key = json_value(&answer["questionItemId"]);
                let Some(k) = key.as_array().filter(|k| k.len() >= 3) else {
                    continue;
                };
                if string(&k[0]).rsplit('.').next() != Some("request_user_input_async") {
                    continue;
                }
                let (Some(call), Some(index)) = (k[1].as_str(), k[2].as_i64().filter(|n| *n >= 0))
                else {
                    continue;
                };
                if let Some(questions) = self.pending.get_mut(call) {
                    questions.remove(&index);
                    questions.remove(&-1);
                    if questions.is_empty() {
                        self.pending.remove(call);
                    }
                }
            }
        }
        reply
    }
    pub(super) fn attach(&self, row: &mut Value) {
        let state = string(&row["state"]).to_owned();
        let kind = match state.as_str() {
            "waiting" | "approval" => "approval",
            "question" => "question",
            _ => "",
        };
        if !kind.is_empty() {
            let request = self
                .pending
                .values()
                .flat_map(|q| q.values())
                .find(|q| q.kind == kind)
                .or_else(|| self.native.as_ref().filter(|q| q.kind == kind));
            if let Some(q) = request.filter(|q| !q.text.is_empty()) {
                row["detail"] = json!(q.text);
                row["detail_kind"] = json!(q.kind);
                row["detail_id"] = json!(q.id);
            }
        } else if state == "error" && !self.error.is_empty() {
            row["detail"] = json!(self.error);
            row["detail_kind"] = json!("error");
        }
        if matches!(state.as_str(), "working" | "done") {
            if let Some(progress) = &self.plan {
                row["progress"] = progress.clone();
                if state == "working" && progress["label"].as_str().is_some_and(|s| !s.is_empty()) {
                    row["detail"] = progress["label"].clone();
                    row["detail_kind"] = json!("step");
                }
            } else if self.started && self.count_bounded && !self.called.is_empty() {
                row["progress"] = json!({"kind":"tools","completed":self.completed.len() as u32});
            }
        }
    }
}
pub(super) fn codex(records: &[Value]) -> Details {
    let mut details = Details {
        count_bounded: true,
        ..Details::default()
    };
    for r in records {
        let p = &r["payload"];
        let kind = string(&r["type"]);
        let event = string(&p["type"]);
        let turn = clean(&p["turn_id"], 128);
        if !turn.is_empty() && matches!(kind, "event_msg" | "turn_context" | "token_usage_record") {
            if !details.turn.is_empty() && turn != details.turn {
                details.reset(turn.clone(), false);
            }
            details.turn = turn;
        }
        if kind == "event_msg" {
            match event {
                "task_started" => {
                    details.reset(details.turn.clone(), true);
                }
                "task_complete" | "turn_complete" | "turn_aborted" => {
                    details.pending.clear();
                    details.native = None;
                    details.error.clear();
                    details.terminal = true;
                }
                "turn_failed" | "error" => {
                    details.pending.clear();
                    details.native = None;
                    details.terminal = true;
                    details.error = first_text(
                        &[
                            &p["error"]["message"],
                            &p["message"],
                            &p["error"],
                            &p["reason"],
                        ],
                        512,
                    );
                }
                "approval_request" | "exec_approval_request" | "request_permissions" => {
                    let text = first_text(
                        &[
                            &p["justification"],
                            &p["reason"],
                            &p["request"]["justification"],
                            &p["request"]["reason"],
                        ],
                        512,
                    );
                    details.native = Some(Request {
                        kind: "approval",
                        text,
                        id: request_id(p, r, "approval"),
                    });
                }
                "request_user_input" => {
                    if p["questions"].is_array() {
                        details.add_questions(p, &request_id(p, r, "question"), false);
                    } else {
                        details.native = Some(Request {
                            kind: "question",
                            text: first_text(&[&p["title"], &p["question"]], 512),
                            id: request_id(p, r, "question"),
                        });
                    }
                }
                "approval_response"
                | "exec_approval_response"
                | "request_permissions_response"
                | "request_user_input_response" => {
                    details.native = None;
                }
                "plan_update" | "plan_updated" => {
                    if let Some(plan) = plan(&p["plan"]) {
                        details.plan = plan;
                    }
                }
                _ => (),
            }
        } else if kind == "response_item" {
            let call = clean(&p["call_id"], 128);
            match event {
                "message" if p["role"] == "user" => {
                    if !details.answer(p) && details.terminal {
                        details.reset(details.turn.clone(), false);
                    }
                }
                "function_call" | "custom_tool_call" => {
                    let name = string(&p["name"]).rsplit('.').next().unwrap_or("");
                    let args = if matches!(
                        name,
                        "request_user_input_async"
                            | "request_user_input"
                            | "request_permissions"
                            | "exec_approval_request"
                            | "update_plan"
                            | "plan_update"
                    ) {
                        json_value(p.get("arguments").unwrap_or(&p["input"]))
                    } else {
                        Value::Null
                    };
                    match name {
                        "request_user_input_async" if !call.is_empty() => {
                            details.add_questions(&args, &call, true)
                        }
                        "request_user_input" if !call.is_empty() => {
                            details.add_questions(&args, &call, false)
                        }
                        "request_permissions" | "exec_approval_request" => {
                            details.native = Some(Request {
                                kind: "approval",
                                text: first_text(&[&args["justification"], &args["reason"]], 512),
                                id: call.clone(),
                            });
                        }
                        "update_plan" | "plan_update" if !call.is_empty() => {
                            if let Some(plan) = plan(&args["plan"]) {
                                details.proposed_plans.insert(call.clone(), plan);
                            }
                        }
                        _ if !call.is_empty() => {
                            if details.called.len() < 4096 {
                                details.called.insert(call);
                            } else {
                                details.count_bounded = false;
                            }
                        }
                        _ => (),
                    }
                }
                "function_call_output" | "custom_tool_call_output" => {
                    // Ordinary tool bodies are irrelevant to operation counts.
                    // Decode only responses to the small control requests above.
                    let output = if details.pending.contains_key(&call)
                        || details.proposed_plans.contains_key(&call)
                    {
                        json_value(&p["output"])
                    } else {
                        Value::Null
                    };
                    let failed = output["accepted"] == false
                        || output["isError"] == true
                        || output["ok"] == false
                        || output["error"].as_object().is_some_and(|e| !e.is_empty())
                        || output["error"].as_str().is_some_and(|e| !e.is_empty());
                    if failed {
                        details.pending.remove(&call);
                    }
                    if let Some(plan) = details.proposed_plans.remove(&call) {
                        // A returned result is not necessarily a successful plan
                        // update: malformed/unsupported calls can return plain
                        // error text. Accept only an explicit positive ACK.
                        let acknowledged = output["accepted"] == true
                            || output["ok"] == true
                            || output.as_str().is_some_and(|s| s.trim() == "Plan updated")
                            || p["output"]
                                .as_str()
                                .is_some_and(|s| s.trim() == "Plan updated");
                        if !failed && acknowledged {
                            details.plan = plan;
                        }
                    }
                    if details.called.contains(&call) {
                        details.completed.insert(call.clone());
                    }
                    if details
                        .native
                        .as_ref()
                        .is_some_and(|q| q.id == call || q.id.starts_with(&format!("{call}:")))
                    {
                        details.native = None;
                    }
                }
                _ => (),
            }
        }
    }
    details
}

/// Cached rows must obey the same current-state boundaries as a fresh parse.
pub(super) fn clear_stale(row: &mut Value) {
    let state = string(&row["state"]);
    let expected = match state {
        "working" => "step",
        "waiting" | "approval" => "approval",
        "question" => "question",
        "error" => "error",
        _ => "",
    };
    let keep_detail = !expected.is_empty() && row["detail_kind"] == expected;
    let keep_progress = matches!(state, "working" | "done");
    if let Some(row) = row.as_object_mut() {
        if !keep_detail {
            for field in ["detail", "detail_kind", "detail_id"] {
                row.remove(field);
            }
        }
        if !keep_progress {
            row.remove("progress");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(name: &str, turn: &str) -> Value {
        json!({"type":"event_msg","timestamp":100,"payload":{"type":name,"turn_id":turn}})
    }
    fn call(name: &str, id: &str, args: Value) -> Value {
        json!({"type":"response_item","payload":{"type":"function_call","name":name,"call_id":id,"arguments":args.to_string()}})
    }
    fn output(id: &str, v: Value) -> Value {
        json!({"type":"response_item","payload":{"type":"function_call_output","call_id":id,"output":v.to_string()}})
    }
    fn reply(id: &str, index: i64) -> Value {
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"text":format!("<send_user_message_question_reply>{}</send_user_message_question_reply>",json!([{"questionItemId":json!(["request_user_input_async",id,index]).to_string(),"answer":"private response"}]))}]}})
    }
    fn shown(records: &[Value], state: &str) -> Value {
        let mut row = json!({"state":state});
        codex(records).attach(&mut row);
        row
    }
    fn plan_args() -> Value {
        json!({"explanation":"private explanation", "plan":[{"step":"Inspect the failing import","status":"completed"},{"step":"Fix the decoder","status":"in_progress"},{"step":"Verify large files","status":"pending"}]})
    }
    #[test]
    fn asynchronous_reasons_follow_each_unanswered_item_and_rejection() {
        let mut rs = vec![
            event("task_started", "one"),
            call(
                "functions.request_user_input_async",
                "ask",
                json!({"questions":[{"title":"是否允许读取设备状态？"},{"title":"Choose the clock style"}]}),
            ),
            output("ask", json!({"accepted":true})),
        ];
        assert_eq!(codex(&rs).pending_state(), "waiting");
        assert_eq!(shown(&rs, "waiting")["detail"], "是否允许读取设备状态？");
        assert_eq!(shown(&rs, "waiting")["detail_id"], "ask:0");
        rs.push(call(
            "exec",
            "background",
            json!({"command":"secret command"}),
        ));
        rs.push(output("background", json!({"output":"secret tool output"})));
        assert_eq!(shown(&rs, "waiting")["detail_id"], "ask:0");
        rs.push(reply("different", 0));
        assert_eq!(codex(&rs).pending_state(), "waiting");
        rs.push(reply("ask", 0));
        assert_eq!(codex(&rs).pending_state(), "question");
        let remaining = shown(&rs, "question");
        assert_eq!(remaining["detail"], "Choose the clock style");
        assert_eq!(remaining["detail_id"], "ask:1");
        rs.push(reply("ask", 1));
        assert_eq!(codex(&rs).pending_state(), "");
        assert!(shown(&rs, "working")["detail"].is_null());
        rs.push(call(
            "request_user_input_async",
            "ask2",
            json!({"questions":[{"question":"Which destination?"}]}),
        ));
        assert_eq!(shown(&rs, "question")["detail"], "Which destination?");
        rs.push(output("ask2", json!({"accepted":false})));
        assert!(shown(&rs, "question")["detail"].is_null());
    }
    #[test]
    fn native_approval_and_question_never_use_commands_as_reasons() {
        let mut approval = event("exec_approval_request", "one");
        approval["payload"]["justification"] = json!("Read the device status");
        approval["payload"]["request_id"] = json!("permission-1");
        approval["payload"]["command"] = json!("PRIVATE_COMMAND");
        let rs = vec![event("task_started", "one"), approval];
        let row = shown(&rs, "waiting");
        assert_eq!(row["detail"], "Read the device status");
        assert_eq!(row["detail_id"], "permission-1");
        assert!(!row.to_string().contains("PRIVATE_COMMAND"));
        assert!(shown(&rs, "working")["detail"].is_null());
        let mut q = event("request_user_input", "one");
        q["payload"]["question"] = json!("Which device should be updated?");
        assert_eq!(
            shown(&[q], "question")["detail"],
            "Which device should be updated?"
        );
        let rs = vec![
            event("task_started", "one"),
            call(
                "request_permissions",
                "p",
                json!({"reason":"Read local build artifacts","command":"PRIVATE_COMMAND"}),
            ),
        ];
        assert_eq!(
            shown(&rs, "waiting")["detail"],
            "Read local build artifacts"
        );
    }
    #[test]
    fn errors_are_explicit_current_and_cannot_survive_a_new_turn() {
        let mut error = event("turn_failed", "one");
        error["payload"]["error"] =
            json!({"message":"Connection timed out","stack":"PRIVATE_STACK"});
        let mut rs = vec![
            event("task_started", "one"),
            call("exec", "a", json!({"command":"PRIVATE_COMMAND"})),
            output(
                "a",
                json!({"output":"PRIVATE_OUTPUT","error":{"message":"Unrelated tool failure"}}),
            ),
            error,
        ];
        assert_eq!(shown(&rs, "error")["detail"], "Connection timed out");
        assert!(shown(&rs, "working")["detail"].is_null());
        rs.push(event("task_started", "two"));
        assert!(shown(&rs, "error")["detail"].is_null());
        assert!(shown(&rs, "working")["progress"].is_null());
        rs.push(event("turn_failed", "two"));
        assert!(shown(&rs, "error")["detail"].is_null());
    }
    #[test]
    fn plans_require_valid_structure_and_ack_then_report_true_counts() {
        let mut rs = vec![
            event("task_started", "one"),
            call("functions.update_plan", "plan", plan_args()),
        ];
        assert!(shown(&rs, "working")["progress"].is_null());
        rs.push(output("plan", json!("Plan updated")));
        let row = shown(&rs, "working");
        assert_eq!(
            row["progress"],
            json!({"kind":"plan","completed":1,"total":3,"label":"Fix the decoder"})
        );
        assert_eq!(row["detail_kind"], "step");
        assert!(!row.to_string().contains("private explanation"));
        assert!(shown(&rs, "waiting")["progress"].is_null());
        assert!(shown(&rs, "done")["detail"].is_null());
        let mut updated = event("plan_update", "one");
        updated["payload"]["plan"] =
            json!([{"step":"Inspect","status":"completed"},{"step":"Fix","status":"completed"}]);
        rs.push(updated);
        assert_eq!(shown(&rs, "done")["progress"]["completed"], 2);
        assert_eq!(shown(&rs, "done")["progress"]["total"], 2);
        rs.push(event("task_started", "two"));
        assert!(shown(&rs, "working")["progress"].is_null());
    }
    #[test]
    fn rejected_plans_and_unknown_status_do_not_invent_progress() {
        for response in [
            json!({"isError":true}),
            json!({"accepted":true,"error":"Update rejected"}),
            json!({"ok":true,"isError":true}),
            json!("Error: permission denied"),
            json!(null),
            json!({}),
            json!("Unknown response"),
        ] {
            let rs = vec![
                event("task_started", "one"),
                call("update_plan", "plan", plan_args()),
                output("plan", response),
            ];
            assert!(shown(&rs, "working")["progress"].is_null());
        }
        // Real rollout output may be unencoded plain text, rather than a JSON
        // string inside the output field.
        for response in ["Error: permission denied", "null", ""] {
            let mut result = output("plan", Value::Null);
            result["payload"]["output"] = json!(response);
            let rs = vec![
                event("task_started", "one"),
                call("update_plan", "plan", plan_args()),
                result,
            ];
            assert!(shown(&rs, "working")["progress"].is_null());
        }
        let mut e = event("plan_update", "one");
        e["payload"]["plan"] = json!([{"step":"Unknown completion","status":"mostly_done"}]);
        assert!(shown(&[e], "working")["progress"].is_null());
    }
    #[test]
    fn plan_updates_require_a_recognized_positive_ack() {
        for response in [
            json!({"ok":true}),
            json!({"accepted":true}),
            json!("Plan updated"),
        ] {
            let rs = vec![
                event("task_started", "one"),
                call("update_plan", "plan", plan_args()),
                output("plan", response),
            ];
            assert_eq!(shown(&rs, "working")["progress"]["total"], 3);
        }
        let mut result = output("plan", Value::Null);
        result["payload"]["output"] = json!("Plan updated");
        let rs = vec![
            event("task_started", "one"),
            call("update_plan", "plan", plan_args()),
            result,
        ];
        assert_eq!(shown(&rs, "working")["progress"]["total"], 3);
    }
    #[test]
    fn paired_operations_are_deduplicated_without_an_invented_total() {
        let mut rs = vec![
            event("task_started", "one"),
            output("unknown", json!({})),
            call("exec", "a", json!({"command":"private"})),
            call("exec", "b", json!({"command":"private"})),
            output("a", json!({"output":"private result"})),
            output("a", json!({"output":"duplicate result"})),
        ];
        assert_eq!(
            shown(&rs, "working")["progress"],
            json!({"kind":"tools","completed":1})
        );
        rs.push(output("b", json!({"error":{"message":"tool failed"}})));
        assert_eq!(shown(&rs, "working")["progress"]["completed"], 2);
        assert!(shown(&rs, "working")["detail"].is_null());
        rs.remove(0);
        assert!(
            shown(&rs, "working")["progress"].is_null(),
            "a partial tail cannot claim a turn-wide count"
        );
    }
    #[test]
    fn turn_context_changes_and_terminal_user_messages_reset_pending_details() {
        let mut rs = vec![
            event("task_started", "one"),
            call(
                "request_user_input_async",
                "ask",
                json!({"questions":[{"title":"Which file?"}]}),
            ),
        ];
        rs.push(json!({"type":"turn_context","payload":{"turn_id":"two"}}));
        assert_eq!(codex(&rs).pending_state(), "");
        rs.push(call(
            "request_user_input_async",
            "ask2",
            json!({"questions":[{"title":"Which screen?"}]}),
        ));
        rs.push(event("task_complete", "two"));
        assert!(shown(&rs, "question")["detail"].is_null());
    }
    #[test]
    fn sanitization_redacts_credentials_controls_and_limits_unicode() {
        let text=json!("\u{1b}[31m api_key=sk-proj-abcdefghijklmnop password='private password' Bearer abcdefghijklmnopqrstuvwxyz https://user:secret@example.org \u{202e} next\nline");
        let clean = safe_text(&text, 512);
        for secret in [
            "sk-proj",
            "private password",
            "abcdefghijklmnopqrstuvwxyz",
            "user:secret",
            "\u{1b}",
            "\u{202e}",
        ] {
            assert!(!clean.contains(secret), "{secret}");
        }
        assert!(clean.contains("next line"));
        let serialized = safe_text(
            &json!(
                r#"{"password":"private-json","token":"private-token"} AWS_SECRET_ACCESS_KEY=private-aws OPENAI_API_KEY=private-openai"#
            ),
            512,
        );
        for secret in [
            "private-json",
            "private-token",
            "private-aws",
            "private-openai",
        ] {
            assert!(!serialized.contains(secret));
        }
        assert_eq!(
            safe_text(&json!("钟".repeat(700)), 512).chars().count(),
            512
        );
        let mut stale = json!({"state":"stale","detail":"previous","detail_kind":"error","detail_id":"old","progress":{"kind":"plan","completed":1,"total":2}});
        clear_stale(&mut stale);
        for field in ["detail", "detail_kind", "detail_id", "progress"] {
            assert!(stale.get(field).is_none());
        }
    }
}
