//! Optional, explicitly consented, read-only Grok Bot integration.
//! All network errors are reduced to fixed messages before leaving this module.
mod auth;
pub mod protocol;
pub mod service;
use crate::common::{home, now, read_json, write_json};
use anyhow::{anyhow, ensure, Result};
use fs2::FileExt;
use serde_json::{json, Value};
pub use service::{ensure_service, run_loop, stop_service};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};
const ORIGIN: &str = "https://api2.cursor.sh";
const STATUS_PATH: &str = "/aiserver.v1.GrokBotService/ListGrokBotAgentStatuses";
const WATCH_PATH: &str = "/aiserver.v1.GrokBotService/WatchGrokBotTranscripts";

pub fn consent(root: &Path) -> bool {
    let value = read_json(root.join("runtime/grok-consent.json"));
    value["enabled"] == true && value["origin"] == ORIGIN
}
pub fn connect(root: &Path) -> Result<Value> {
    enable_config(root)?;
    ensure_service(root)?;
    Ok(json!({"ok":true,"pending":true}))
}
fn enable_config(root: &Path) -> Result<()> {
    write_json(
        root.join("runtime/grok-consent.json"),
        &json!({"enabled":true,"origin":ORIGIN,"approved_at":now()}),
    )?;
    write_json(
        root.join("runtime/grok-live-status.json"),
        &json!({"version":1,"authorized":true,"ok":false,"checked_at":now(),"pending":true,"rows":[]}),
    )?;
    Ok(())
}
pub fn disconnect(root: &Path) -> Result<Value> {
    disable_config(root)?;
    stop_service(root)?;
    Ok(json!({"ok":true}))
}
fn disable_config(root: &Path) -> Result<()> {
    write_json(
        root.join("runtime/grok-consent.json"),
        &json!({"enabled":false,"origin":ORIGIN}),
    )?;
    write_json(
        root.join("runtime/grok-live-status.json"),
        &json!({"version":1,"authorized":false,"ok":false,"checked_at":now(),"rows":[]}),
    )?;
    Ok(())
}
pub fn integration_status(root: &Path) -> Value {
    let enabled = consent(root);
    let cache = read_json(root.join("runtime/grok-live-status.json"));
    let age = now() - cache["checked_at"].as_f64().unwrap_or(0.);
    let connected = enabled && cache["ok"] == true && (0.0..=20.).contains(&age);
    let status = if !enabled {
        "disabled"
    } else if connected {
        "connected"
    } else if cache["pending"] == true {
        "pending"
    } else {
        "unavailable"
    };
    let mut value = json!({"enabled":enabled,"connected":connected,"status":status});
    if enabled && cache.get("error").is_some() {
        value["error"] = json!("登录不可用或状态读取失败，请断开后重新连接");
    }
    value
}
pub fn normalize(status: &Value, now: f64) -> Value {
    let live = &status["live"];
    let updated = live["updated_at_ms"].as_f64().unwrap_or(0.) / 1000.;
    let mut row = json!({"id":status["agent_id"],"state":"idle"});
    if updated > 0. {
        row["updated_at"] = json!(updated)
    }
    if let Some(awaiting) = live.get("awaiting") {
        row["state"] = json!("question");
        let since = awaiting["since_ms"].as_f64().unwrap_or(0.) / 1000.;
        if since > 0. {
            row["updated_at"] = json!(since)
        }
        return row;
    }
    let running = status["is_running"] == true
        || [
            "is_running",
            "has_running_subagents",
            "is_composing_message",
            "is_retrying",
        ]
        .iter()
        .any(|k| live[k] == true);
    let ttl = live["stale_after_ms"]
        .as_f64()
        .filter(|v| *v > 0.)
        .unwrap_or(90000.)
        / 1000.;
    if running {
        row["state"] = json!(
            if updated <= 0. || (now - updated >= 0. && now - updated < ttl) {
                "working"
            } else {
                "unknown"
            }
        );
        return row;
    }
    let settled = &live["last_turn_settlement"];
    let stamp = settled["settled_at_ms"].as_f64().unwrap_or(0.) / 1000.;
    if stamp > 0. && stamp <= now && now - stamp <= 900. {
        if let Some(outcome) = settled["outcome"].as_str() {
            if matches!(outcome, "success" | "error") {
                row["state"] = json!(if outcome == "success" {
                    "done"
                } else {
                    "error"
                });
                row["updated_at"] = json!(stamp);
                row["settled_at"] = json!(stamp);
            }
        }
    }
    row
}

struct AuthError;
#[derive(Debug)]
struct NetworkFailure(String);
impl std::fmt::Display for NetworkFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NetworkFailure {}
impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Grok 登录不可用或尚未完成钥匙串授权")
    }
}
impl std::fmt::Debug for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
impl std::error::Error for AuthError {}
fn http_agent(timeout: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .timeout(Duration::from_secs(timeout))
        .build()
}
fn request(
    identity: &auth::Identity,
    path: &str,
    body: &[u8],
    watch: bool,
) -> Result<ureq::Response> {
    ensure!(
        matches!(path, STATUS_PATH | WATCH_PATH),
        "Untrusted Grok method"
    );
    let agent = http_agent(if watch { 10 } else { 5 });
    let kind = if watch {
        "application/connect+proto"
    } else {
        "application/proto"
    };
    let mut req = agent
        .post(&format!("{ORIGIN}{path}"))
        .set("content-type", kind)
        .set("accept", kind)
        .set("connect-protocol-version", "1")
        .set("accept-encoding", "identity");
    if watch {
        req = req.set("connect-accept-encoding", "identity");
    }
    for (k, v) in &identity.headers {
        req = req.set(k, v);
    }
    let mut bearer = format!("Bearer {}", identity.token);
    req = req.set("authorization", &bearer);
    let response = req.send_bytes(body);
    unsafe { bearer.as_bytes_mut().fill(0) }
    let response = match response {
        Ok(r) => r,
        Err(ureq::Error::Status(401 | 403, _)) => return Err(AuthError.into()),
        Err(error) => {
            return Err(NetworkFailure(crate::transport::network_error(error).to_string()).into())
        }
    };
    ensure!(response.status() == 200, "Grok 状态服务不可用");
    ensure!(
        response
            .header("content-type")
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case(kind),
        "Unexpected Grok response format"
    );
    for header in ["content-encoding", "connect-content-encoding"] {
        ensure!(
            matches!(response.header(header), None | Some("identity" | "")),
            "Compressed Grok response is unsupported"
        );
    }
    Ok(response)
}

pub struct GrokPoller {
    root: PathBuf,
    roster_path: PathBuf,
    secrets_path: PathBuf,
    identity: Option<auth::Identity>,
    stamp: Option<SystemTime>,
    next_poll: f64,
    consent_stamp: Option<SystemTime>,
    blocked: bool,
    lock: Option<fs::File>,
}
impl GrokPoller {
    pub fn new(root: &Path) -> Self {
        Self::with_home(root, &home())
    }
    fn with_home(root: &Path, user_home: &Path) -> Self {
        Self {
            root: root.into(),
            roster_path: user_home
                .join("Library/Application Support/Grok Bot/sand-client-persistence"),
            secrets_path: user_home.join("Library/Application Support/Grok Bot/sand-secrets.json"),
            identity: None,
            stamp: None,
            next_poll: 0.,
            consent_stamp: None,
            blocked: false,
            lock: None,
        }
    }
    pub fn poll(&mut self, time: f64) -> Result<()> {
        if !consent(&self.root) {
            self.identity = None;
            self.blocked = false;
            self.next_poll = 0.;
            self.lock = None;
            return Ok(());
        }
        if self.lock.is_none() {
            use std::os::unix::fs::OpenOptionsExt;
            fs::create_dir_all(self.root.join("runtime"))?;
            let lock = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(self.root.join("runtime/grok-worker.lock"))?;
            if lock.try_lock_exclusive().is_err() {
                return Ok(());
            }
            self.lock = Some(lock);
        }
        let current_consent = fs::metadata(self.root.join("runtime/grok-consent.json"))
            .and_then(|m| m.modified())
            .ok();
        if current_consent != self.consent_stamp {
            self.consent_stamp = current_consent;
            self.identity = None;
            self.blocked =
                read_json(self.root.join("runtime/grok-live-status.json"))["auth_blocked"] == true;
            self.next_poll = 0.;
        }
        if self.blocked || time < self.next_poll {
            return Ok(());
        }
        self.next_poll = time + 5.;
        let mut value =
            json!({"version":1,"authorized":true,"ok":false,"checked_at":time,"rows":[]});
        let result = self.fetch(time);
        match result {
            Ok(rows) => {
                value["ok"] = json!(true);
                value["checked_at"] = json!(now());
                value["rows"] = json!(rows)
            }
            Err(error) => {
                if error.downcast_ref::<AuthError>().is_some() {
                    self.blocked = true;
                    self.identity = None;
                    value["error"] = json!("Grok 登录不可用或尚未完成钥匙串授权");
                    value["auth_blocked"] = json!(true);
                } else {
                    value["error"] = json!("Grok 状态读取暂不可用");
                    if let Some(network) = error.downcast_ref::<NetworkFailure>() {
                        value["diagnostic"] = json!(network.0);
                    }
                }
            }
        }
        if consent(&self.root) {
            write_json(self.root.join("runtime/grok-live-status.json"), &value)?;
        }
        Ok(())
    }
    fn fetch(&mut self, time: f64) -> Result<Vec<Value>> {
        let stamp = fs::metadata(&self.secrets_path)
            .and_then(|m| m.modified())
            .map_err(|_| AuthError)?;
        if self.stamp != Some(stamp) {
            self.identity = None;
            self.stamp = Some(stamp)
        }
        if self
            .identity
            .as_ref()
            .map_or(true, |i| i.expires_at <= time + 30.)
        {
            self.identity = None;
            self.identity = Some(
                auth::load_identity(&self.secrets_path, consent(&self.root), time)
                    .map_err(|_| AuthError)?,
            );
        }
        let identity = self.identity.as_ref().unwrap();
        let ids = self.requested_ids(identity.scope.as_deref())?;
        let body = protocol::encode_request(&ids)?;
        ensure!(consent(&self.root), "Grok 登录访问已撤销");
        let response = request(identity, STATUS_PATH, &body, false)?;
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(protocol::MAX_RESPONSE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| anyhow!("Grok 状态请求失败"))?;
        ensure!(consent(&self.root), "Grok 登录访问已撤销");
        let decoded = protocol::decode_response(&bytes)?;
        let time = now();
        Ok(decoded
            .iter()
            .filter(|s| {
                s["agent_id"]
                    .as_str()
                    .is_some_and(|id| ids.iter().any(|wanted| wanted == id))
            })
            .map(|s| normalize(s, time))
            .collect())
    }
    fn requested_ids(&self, scope: Option<&str>) -> Result<Vec<String>> {
        // Secret-envelope account hashes and persistence namespaces are not
        // interchangeable. Use an exact match when present; otherwise preserve
        // the original bridge's single-namespace selection. Ambiguous metadata
        // still fails closed rather than choosing a first account.
        let scopes = crate::state::grok_scopes(&self.roster_path)?;
        let roster_scope = scope.filter(|scope| scopes.iter().any(|item| item == scope));
        let rows = crate::state::read_grok_roster(&self.roster_path, roster_scope)?;
        Ok(rows
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect())
    }
}

/// Explicit bounded watch trial, never enabled by the background poller.
/// It does not inspect local transcripts or follow returned blob references.
pub fn watch_once(
    root: &Path,
    wanted_ids: Option<&[String]>,
    cursors: &[Value],
) -> Result<Vec<Value>> {
    ensure!(consent(root), "尚未授权访问 Grok 登录身份");
    if let Some(ids) = wanted_ids {
        protocol::encode_request(ids)?;
    }
    let body = protocol::envelope(&protocol::encode_watch_request(cursors)?, 0)?;
    let path = home().join("Library/Application Support/Grok Bot/sand-secrets.json");
    let identity = auth::load_identity(&path, true, now()).map_err(|_| AuthError)?;
    ensure!(consent(root), "Grok 登录访问已撤销");
    let response = request(&identity, WATCH_PATH, &body, true)?;
    let mut reader = response.into_reader();
    let mut parser = protocol::ConnectStreamParser::new();
    let mut output = Vec::new();
    let started = Instant::now();
    let mut chunk = [0; 8192];
    loop {
        ensure!(consent(root), "Grok 登录访问已撤销");
        ensure!(
            started.elapsed() < Duration::from_secs(12),
            "Grok watch reached time limit"
        );
        let read = reader
            .read(&mut chunk)
            .map_err(|_| anyhow!("Grok watch transport failed"))?;
        if read == 0 {
            break;
        }
        for mut event in parser.feed(&chunk[..read])? {
            if event["kind"] == "agent_state" {
                if let Some(wanted) = wanted_ids {
                    if let Some(rows) = event["statuses"].as_array_mut() {
                        rows.retain(|r| {
                            r["agent_id"]
                                .as_str()
                                .is_some_and(|id| wanted.iter().any(|w| w == id))
                        });
                    }
                }
            }
            output.push(event);
        }
        if parser.ended {
            break;
        }
    }
    parser.finish()?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_running_does_not_reuse_prior_success() {
        let s = json!({"agent_id":"a","is_running":true,"live":{"updated_at_ms":1000,"last_turn_settlement":{"settled_at_ms":100000,"outcome":"success"}}});
        assert_eq!(normalize(&s, 200.)["state"], "unknown");
    }
    #[test]
    fn awaiting_wins_and_completion_has_real_timestamp() {
        let s = json!({"agent_id":"a","live":{"awaiting":{"since_ms":1000}}});
        assert_eq!(
            normalize(&s, 10.),
            json!({"id":"a","state":"question","updated_at":1.})
        );
        assert_eq!(
            normalize(
                &json!({"agent_id":"a","live":{"last_turn_settlement":{"outcome":"success"}}}),
                10.
            )["state"],
            "idle"
        );
    }
    #[test]
    fn disabled_poller_never_reads_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let mut poller = GrokPoller::new(temp.path());
        poller.poll(100.).unwrap();
        assert!(!temp.path().join("runtime/grok-live-status.json").exists());
        assert_eq!(integration_status(temp.path())["status"], "disabled");
    }
    #[test]
    fn revoke_clears_live_cache() {
        let temp = tempfile::tempdir().unwrap();
        enable_config(temp.path()).unwrap();
        assert_eq!(integration_status(temp.path())["status"], "pending");
        disable_config(temp.path()).unwrap();
        assert!(!consent(temp.path()));
        assert_eq!(
            read_json(temp.path().join("runtime/grok-live-status.json"))["rows"],
            json!([])
        );
    }
    #[test]
    fn blocked_auth_never_reprompts_and_workers_share_one_lock() {
        let temp = tempfile::tempdir().unwrap();
        enable_config(temp.path()).unwrap();
        write_json(
            temp.path().join("runtime/grok-live-status.json"),
            &json!({"auth_blocked":true}),
        )
        .unwrap();
        let mut first = GrokPoller::new(temp.path());
        let mut second = GrokPoller::new(temp.path());
        first.poll(100.).unwrap();
        second.poll(100.).unwrap();
        assert!(first.blocked && first.identity.is_none() && first.lock.is_some());
        assert!(second.lock.is_none());
        drop(first);
        second.poll(110.).unwrap();
        assert!(second.blocked && second.identity.is_none() && second.lock.is_some());
    }
    #[test]
    fn poller_reads_injected_grok_roster_not_backend_installation() {
        let temp = tempfile::tempdir().unwrap();
        let backend = temp.path().join("backend");
        let user_home = temp.path().join("user");
        let poller = GrokPoller::with_home(&backend, &user_home);
        fn encode32(s: &str) -> String {
            let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
            let (mut bits, mut count, mut out) = (0u32, 0u32, String::new());
            for b in s.bytes() {
                bits = (bits << 8) | b as u32;
                count += 8;
                while count >= 5 {
                    count -= 5;
                    out.push(alphabet[((bits >> count) & 31) as usize] as char);
                }
                bits &= (1 << count) - 1;
            }
            if count > 0 {
                out.push(alphabet[((bits << (5 - count)) & 31) as usize] as char);
            }
            out
        }
        let filename = format!("{}.blob", encode32("roster.last-roster"));
        write_json(
            poller.roster_path.join(&filename),
            &json!({"value":{"rows":[{"id":"grok-fixture","title":"Fixture"}]}}),
        )
        .unwrap();
        write_json(
            backend.join(&filename),
            &json!({"value":{"rows":[{"id":"wrong-installation-root"}]}}),
        )
        .unwrap();
        assert_eq!(poller.requested_ids(None).unwrap(), vec!["grok-fixture"]);
        assert!(poller.secrets_path.starts_with(&user_home));
        assert!(!poller.secrets_path.exists());
    }
    #[test]
    fn encryption_scope_does_not_replace_roster_namespace() {
        let temp = tempfile::tempdir().unwrap();
        let poller = GrokPoller::with_home(&temp.path().join("backend"), &temp.path().join("user"));
        fn encode32(s: &str) -> String {
            let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
            let (mut bits, mut count, mut out) = (0u32, 0u32, String::new());
            for b in s.bytes() {
                bits = (bits << 8) | b as u32;
                count += 8;
                while count >= 5 {
                    count -= 5;
                    out.push(alphabet[((bits >> count) & 31) as usize] as char);
                }
                bits &= (1 << count) - 1;
            }
            if count > 0 {
                out.push(alphabet[((bits << (5 - count)) & 31) as usize] as char);
            }
            out
        }
        let source = |scope: &str| {
            poller.roster_path.join(format!(
                "{}.blob",
                encode32(&format!(
                    "sand.client.slice.account.{scope}.roster.last-roster"
                ))
            ))
        };
        write_json(
            source("metadata-namespace-one"),
            &json!({"value":{"rows":[{"id":"first"}]}}),
        )
        .unwrap();
        let encryption_hash = "a".repeat(64);
        assert_eq!(
            poller.requested_ids(Some(&encryption_hash)).unwrap(),
            vec!["first"]
        );
        write_json(
            source("metadata-namespace-two"),
            &json!({"value":{"rows":[{"id":"second"}]}}),
        )
        .unwrap();
        assert!(poller.requested_ids(Some(&encryption_hash)).is_err());
        assert_eq!(
            poller
                .requested_ids(Some("metadata-namespace-two"))
                .unwrap(),
            vec!["second"]
        );
    }
}
