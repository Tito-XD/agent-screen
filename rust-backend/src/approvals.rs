//! One-time decisions for live Claude Code PermissionRequest hooks only.
//! No session logs, desktop automation, persistent permission rules or Codex
//! control channels participate in this broker.
use crate::common;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_INPUT: usize = 256 * 1024;
const MAX_REVIEW: usize = 32 * 1024;
const MAX_ACTIVE: usize = 16;
const LIFETIME: Duration = Duration::from_secs(110);
const HEARTBEAT_LIFETIME: Duration = Duration::from_secs(3);
const VIEWER_LEASE: Duration = Duration::from_secs(6);
const TOMBSTONE_LIFETIME: Duration = Duration::from_secs(600);
const SOCKET_NAME: &str = "android-approvals.sock";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Allow,
    Deny,
}

impl Decision {
    fn name(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }
    fn byte(self) -> u8 {
        match self {
            Self::Allow => b'A',
            Self::Deny => b'D',
        }
    }
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        if !value.as_object().is_some_and(|object| object.len() == 1) {
            return None;
        }
        match value["decision"].as_str()? {
            "allow" => Some(Self::Allow),
            "deny" => Some(Self::Deny),
            _ => None,
        }
    }
}

struct Prompt {
    session_id: String,
    tool_name: String,
    tool_input: Value,
    input_json: String,
    summary: String,
    truncated: bool,
}

fn prefix(text: &str, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

impl Prompt {
    fn parse(input: Value) -> Result<Self> {
        ensure!(
            input["hook_event_name"] == "PermissionRequest",
            "Unsupported hook"
        );
        let session_id = input["session_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .context("Invalid session")?
            .to_owned();
        let tool_name = input["tool_name"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .context("Invalid tool")?
            .to_owned();
        // These tools need answers or plan-specific interaction beyond a
        // permission bit. Keep their complete native workflow in Claude Code.
        ensure!(
            !matches!(tool_name.as_str(), "AskUserQuestion" | "ExitPlanMode"),
            "Interactive tool requires native input"
        );
        ensure!(input["tool_input"].is_object(), "Invalid tool input");
        let tool_input = input["tool_input"].clone();
        let input_json = serde_json::to_string(&tool_input)?;
        ensure!(input_json.len() <= MAX_INPUT, "Tool input too large");
        let summary = prefix(
            tool_input["description"]
                .as_str()
                .or(tool_input["command"].as_str())
                .unwrap_or(&tool_name),
            256,
        );
        let truncated = input_json.len() > MAX_REVIEW;
        Ok(Self {
            session_id,
            tool_name,
            tool_input,
            input_json,
            summary,
            truncated,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Pending,
    Submitted(Decision),
    Delivered(Decision),
    Unavailable,
    Expired,
}

struct Record {
    prompt: Prompt,
    state: State,
    created_at: f64,
    expires_at: f64,
    deadline: Instant,
    live_until: Instant,
    finished: Option<Instant>,
}

impl Record {
    fn finish(&mut self, state: State) {
        self.state = state;
        self.finished = Some(Instant::now());
        // Final records only retain decision identity for idempotency. Review
        // text never persists to disk and is discarded when the channel ends.
        self.prompt.tool_input = Value::Null;
        self.prompt.input_json.clear();
        self.prompt.summary.clear();
    }
    fn refresh(&mut self, now: Instant) {
        if matches!(self.state, State::Pending | State::Submitted(_)) {
            if now >= self.deadline {
                self.finish(State::Expired);
            } else if now >= self.live_until {
                self.finish(State::Unavailable);
            }
        }
    }
    fn active(&self) -> bool {
        matches!(self.state, State::Pending | State::Submitted(_))
    }
    fn public(&self, id: &str) -> Value {
        let identity = serde_json::to_vec(&json!(["claude", self.prompt.session_id])).unwrap();
        let slot_id = format!("t:{}", hex::encode(&Sha256::digest(identity)[..16]));
        let pending = self.state == State::Pending;
        json!({"id":id,"source":"claude","session_id":self.prompt.session_id,"slot_id":slot_id,
            "tool_name":self.prompt.tool_name,"title":self.prompt.tool_name,"summary":self.prompt.summary,
            "tool_input":if self.prompt.truncated {Value::Null} else {self.prompt.tool_input.clone()},
            "tool_input_preview":if self.prompt.truncated {json!(prefix(&self.prompt.input_json,MAX_REVIEW))} else {Value::Null},
            "input_sha256":hex::encode(Sha256::digest(self.prompt.input_json.as_bytes())),
            "truncated":self.prompt.truncated,"actionable":pending,"can_allow":pending && !self.prompt.truncated,"can_deny":pending,
            "created_at":self.created_at,"expires_at":self.expires_at,
            "status":if pending {"pending"} else {"submitted"}})
    }
}

#[derive(Default)]
struct Store {
    records: BTreeMap<String, Record>,
    viewer_until: Option<Instant>,
}

impl Store {
    fn viewer_active(&self, now: Instant) -> bool {
        self.viewer_until.is_some_and(|until| now < until)
    }
    fn refresh(&mut self) {
        let now = Instant::now();
        let viewer_active = self.viewer_active(now);
        for record in self.records.values_mut() {
            record.refresh(now);
            if record.active() && !viewer_active {
                record.finish(State::Unavailable);
            }
        }
        self.records.retain(|_, record| {
            record
                .finished
                .is_none_or(|at| now.saturating_duration_since(at) < TOMBSTONE_LIFETIME)
        });
        while self.records.len() > 256 {
            let oldest = self
                .records
                .iter()
                .filter_map(|(id, record)| record.finished.map(|at| (id.clone(), at)))
                .min_by_key(|(_, at)| *at)
                .map(|(id, _)| id);
            if let Some(id) = oldest {
                self.records.remove(&id);
            } else {
                break;
            }
        }
    }
}

pub(crate) struct Reply {
    pub code: u16,
    pub body: Value,
}
impl Reply {
    fn error(code: u16, message: &str) -> Self {
        Self {
            code,
            body: json!({"ok":false,"error":message,"server_time":common::now()}),
        }
    }
    fn accepted(id: &str, decision: Decision, delivered: bool) -> Self {
        Self {
            code: 200,
            body: json!({"ok":true,"id":id,"decision":decision.name(),"status":if delivered {"delivered"} else {"submitted"},"server_time":common::now()}),
        }
    }
}

pub(crate) struct Broker {
    store: Arc<Mutex<Store>>,
    stop: Arc<AtomicBool>,
    path: PathBuf,
}

impl Broker {
    pub(crate) fn start(root: &Path) -> Result<Self> {
        let runtime = root.join("runtime");
        fs::create_dir_all(&runtime)?;
        let path = runtime.join(SOCKET_NAME);
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            ensure!(
                metadata.file_type().is_socket(),
                "Approval socket path is occupied"
            );
            ensure!(
                UnixStream::connect(&path).is_err(),
                "Approval broker already running"
            );
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let store = Arc::new(Mutex::new(Store::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let state = store.clone();
        let stopping = stop.clone();
        thread::spawn(move || {
            let connections = Arc::new(AtomicUsize::new(0));
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if connections.fetch_add(1, Ordering::Relaxed) >= MAX_ACTIVE * 2 {
                            connections.fetch_sub(1, Ordering::Relaxed);
                            continue;
                        }
                        let state = state.clone();
                        let stopping = stopping.clone();
                        let connections = connections.clone();
                        thread::spawn(move || {
                            let _ = serve_hook(stream, &state, &stopping);
                            connections.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20))
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self { store, stop, path })
    }
    pub(crate) fn list(&self) -> Value {
        let Ok(mut store) = self.store.lock() else {
            return json!({"ok":false,"error":"approvals_unavailable","server_time":common::now()});
        };
        // This method is called only after HTTP Bearer authentication. Clear
        // expired viewer sessions first: reconnecting must not revive a prompt.
        store.refresh();
        store.viewer_until = Some(Instant::now() + VIEWER_LEASE);
        let mut requests: Vec<_> = store
            .records
            .iter()
            .filter(|(_, record)| record.active())
            .map(|(id, record)| record.public(id))
            .collect();
        requests.sort_by(|a, b| {
            a["created_at"]
                .as_f64()
                .unwrap_or(0.)
                .total_cmp(&b["created_at"].as_f64().unwrap_or(0.))
        });
        json!({"ok":true,"server_time":common::now(),"requests":requests})
    }
    pub(crate) fn decide(&self, id: &str, decision: Decision) -> Reply {
        let Ok(mut store) = self.store.lock() else {
            return Reply::error(503, "approvals_unavailable");
        };
        store.refresh();
        let Some(record) = store.records.get_mut(id) else {
            return Reply::error(404, "request_not_found");
        };
        match record.state {
            State::Pending => {
                if record.prompt.truncated && decision == Decision::Allow {
                    return Reply::error(409, "truncated_request");
                }
                record.state = State::Submitted(decision);
                Reply::accepted(id, decision, false)
            }
            State::Submitted(prior) | State::Delivered(prior) => {
                if prior != decision {
                    Reply::error(409, "decision_conflict")
                } else {
                    Reply::accepted(id, decision, matches!(record.state, State::Delivered(_)))
                }
            }
            State::Expired | State::Unavailable => Reply::error(410, "request_expired"),
        }
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut store) = self.store.lock() {
            for record in store.records.values_mut().filter(|record| record.active()) {
                record.finish(State::Unavailable);
            }
        }
        let _ = fs::remove_file(&self.path);
    }
}

fn random_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex::encode(bytes))
}

fn read_exact_until(stream: &mut UnixStream, bytes: &mut [u8], deadline: Instant) -> Result<()> {
    let mut used = 0;
    while used < bytes.len() {
        ensure!(Instant::now() < deadline, "Registration timed out");
        stream.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now())))?;
        let count = stream.read(&mut bytes[used..])?;
        ensure!(count > 0, "Registration disconnected");
        used += count;
    }
    Ok(())
}

fn finish(store: &Arc<Mutex<Store>>, id: &str, state: State) {
    if let Ok(mut store) = store.lock() {
        if let Some(record) = store.records.get_mut(id) {
            if record.active() {
                record.finish(state);
            }
        }
    }
}

fn serve_hook(
    mut stream: UnixStream,
    store: &Arc<Mutex<Store>>,
    stop: &Arc<AtomicBool>,
) -> Result<()> {
    // BSD/macOS may inherit O_NONBLOCK from the accepting listener. The
    // bounded registration reader needs blocking I/O with its own deadline.
    stream.set_nonblocking(false)?;
    let registration_deadline = Instant::now() + Duration::from_secs(3);
    let mut length = [0u8; 4];
    read_exact_until(&mut stream, &mut length, registration_deadline)?;
    let length = u32::from_be_bytes(length) as usize;
    ensure!(length > 0 && length <= MAX_INPUT, "Hook input too large");
    let mut input = vec![0; length];
    read_exact_until(&mut stream, &mut input, registration_deadline)?;
    let prompt = Prompt::parse(serde_json::from_slice(&input)?)?;
    let id = random_id()?;
    let created_at = common::now();
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    {
        let mut store = store
            .lock()
            .map_err(|_| anyhow::anyhow!("Broker unavailable"))?;
        store.refresh();
        ensure!(
            store.viewer_active(Instant::now()),
            "No active approval viewer"
        );
        ensure!(
            store
                .records
                .values()
                .filter(|record| record.active())
                .count()
                < MAX_ACTIVE,
            "Too many pending requests"
        );
        store.records.insert(
            id.clone(),
            Record {
                prompt,
                state: State::Pending,
                created_at,
                expires_at: created_at + LIFETIME.as_secs_f64(),
                deadline: Instant::now() + LIFETIME,
                live_until: Instant::now() + HEARTBEAT_LIFETIME,
                finished: None,
            },
        );
    }
    loop {
        if stop.load(Ordering::Relaxed) {
            finish(store, &id, State::Unavailable);
            return Ok(());
        }
        let mut heartbeat = [0u8; 1];
        match stream.read(&mut heartbeat) {
            Ok(0) => {
                finish(store, &id, State::Unavailable);
                return Ok(());
            }
            Ok(_) if heartbeat[0] == b'H' => {
                if let Ok(mut store) = store.lock() {
                    if let Some(record) = store.records.get_mut(&id) {
                        record.live_until = Instant::now() + HEARTBEAT_LIFETIME;
                    }
                }
            }
            Ok(_) => {
                finish(store, &id, State::Unavailable);
                return Ok(());
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                ()
            }
            Err(_) => {
                finish(store, &id, State::Unavailable);
                return Ok(());
            }
        }
        let decision = {
            let mut store = store
                .lock()
                .map_err(|_| anyhow::anyhow!("Broker unavailable"))?;
            store.refresh();
            let Some(record) = store.records.get_mut(&id) else {
                return Ok(());
            };
            record.refresh(Instant::now());
            match record.state {
                State::Pending => None,
                State::Submitted(decision) => Some(decision),
                _ => return Ok(()),
            }
        };
        if let Some(decision) = decision {
            if stream.write_all(&[decision.byte()]).is_err() {
                finish(store, &id, State::Unavailable);
                return Ok(());
            }
            // Acknowledgment confirms the decision reached the waiting hook,
            // never that Claude executed the requested tool.
            let ack_deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < ack_deadline && !stop.load(Ordering::Relaxed) {
                match stream.read(&mut heartbeat) {
                    Ok(1) if heartbeat[0] == b'K' => {
                        finish(store, &id, State::Delivered(decision));
                        return Ok(());
                    }
                    Ok(1) if heartbeat[0] == b'H' => continue,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        continue
                    }
                    _ => break,
                }
            }
            finish(store, &id, State::Unavailable);
            return Ok(());
        }
    }
}

fn await_decision(root: &Path, input: &[u8]) -> Result<Option<Decision>> {
    ensure!(input.len() <= MAX_INPUT, "Hook input too large");
    Prompt::parse(serde_json::from_slice(input)?)?;
    let deadline = Instant::now() + LIFETIME;
    let mut stream = UnixStream::connect(root.join("runtime").join(SOCKET_NAME))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    stream.write_all(&(input.len() as u32).to_be_bytes())?;
    stream.write_all(input)?;
    let mut heartbeat_at = Instant::now() - Duration::from_secs(1);
    while Instant::now() < deadline {
        if heartbeat_at.elapsed() >= Duration::from_millis(500) {
            stream.write_all(b"H")?;
            heartbeat_at = Instant::now();
        }
        let mut byte = [0u8; 1];
        match stream.read(&mut byte) {
            Ok(1) if byte[0] == b'A' || byte[0] == b'D' => {
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                let decision = if byte[0] == b'A' {
                    Decision::Allow
                } else {
                    Decision::Deny
                };
                stream.write_all(b"K")?;
                return Ok(Some(decision));
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                ()
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn decision_output(decision: Decision) -> Value {
    json!({"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":decision.name()}}})
}

fn hook_io(args: impl IntoIterator<Item = String>, input: impl Read, mut output: impl Write) {
    let result = (|| -> Result<Option<Decision>> {
        let mut root = common::root();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            ensure!(arg == "--root", "Invalid hook argument");
            root = PathBuf::from(args.next().context("Missing root")?);
        }
        let mut bytes = vec![];
        input.take((MAX_INPUT + 1) as u64).read_to_end(&mut bytes)?;
        await_decision(&root, &bytes)
    })();
    if let Ok(Some(decision)) = result {
        // No updatedInput or updatedPermissions: this applies exactly once to
        // the immutable request currently blocked inside Claude Code.
        let _ = writeln!(output, "{}", decision_output(decision));
    }
}

pub fn hook_main(args: impl IntoIterator<Item = String>) {
    hook_io(args, std::io::stdin().lock(), std::io::stdout().lock());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("agent-screen-approval-test-")
            .tempdir_in("/tmp")
            .unwrap()
    }
    fn input(tool_input: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"hook_event_name":"PermissionRequest","session_id":"synthetic-session","tool_name":"Bash","tool_input":tool_input,"transcript_path":"DO_NOT_EXPOSE_TRANSCRIPT","cwd":"DO_NOT_EXPOSE_DIRECTORY","permission_suggestions":["DO_NOT_APPLY_PERMANENT_RULE"]})).unwrap()
    }
    fn wait_for<T>(mut read: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(value) = read() {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "Synthetic broker operation timed out"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    fn pending(broker: &Broker) -> Value {
        wait_for(|| {
            broker.list()["requests"]
                .as_array()
                .and_then(|requests| requests.first())
                .cloned()
        })
    }
    fn register(root: &Path, input: &[u8]) -> UnixStream {
        let mut stream = UnixStream::connect(root.join("runtime").join(SOCKET_NAME)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .write_all(&(input.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(input).unwrap();
        stream.write_all(b"H").unwrap();
        stream
    }

    #[test]
    fn real_hook_channel_delivers_one_time_decision_and_retries_are_idempotent() {
        let root = root();
        let broker = Broker::start(root.path()).unwrap();
        broker.list();
        assert_eq!(
            fs::metadata(root.path().join("runtime").join(SOCKET_NAME))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let path = root.path().to_owned();
        let payload = input(
            json!({"command":"printf synthetic-only","description":"Synthetic approval transport test"}),
        );
        let hook = thread::spawn(move || {
            let mut output = vec![];
            hook_io(
                ["--root".into(), path.to_string_lossy().into_owned()],
                payload.as_slice(),
                &mut output,
            );
            output
        });
        let request = pending(&broker);
        let id = request["id"].as_str().unwrap();
        assert_eq!(request["source"], "claude");
        assert_eq!(request["tool_input"]["command"], "printf synthetic-only");
        assert_eq!(request["can_allow"], true);
        assert!(!request.to_string().contains("DO_NOT_"));
        assert_eq!(broker.decide(id, Decision::Allow).code, 200);
        let output = hook.join().unwrap();
        assert_eq!(output.last(), Some(&b'\n'));
        let output: Value = serde_json::from_slice(&output).unwrap();
        wait_for(|| {
            (broker.decide(id, Decision::Allow).body["status"] == "delivered").then_some(())
        });
        assert_eq!(broker.decide(id, Decision::Deny).code, 409);
        assert!(broker.list()["requests"].as_array().unwrap().is_empty());
        assert_eq!(
            output,
            json!({"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}})
        );
        assert!(!output.to_string().contains("updatedPermissions"));
        assert!(!output.to_string().contains("updatedInput"));
    }

    #[test]
    fn hook_argument_errors_are_silent_before_reading_input_or_touching_state() {
        struct Unreadable;
        impl Read for Unreadable {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                panic!("Invalid arguments must be rejected before reading stdin")
            }
        }
        let directory = root();
        let path = directory.path().join("never-created");
        for args in [
            vec!["--root".into()],
            vec![
                "--root".into(),
                path.to_string_lossy().into_owned(),
                "--unknown".into(),
            ],
        ] {
            let mut output = vec![];
            hook_io(args, Unreadable, &mut output);
            assert!(output.is_empty());
            assert!(!path.exists());
        }
    }

    #[test]
    fn hook_bad_input_or_absent_bridge_emits_nothing_and_creates_no_files() {
        let directory = root();
        let path = directory.path().join("never-created");
        for payload in [
            b"not-json".to_vec(),
            input(json!({"command":"synthetic offline"})),
        ] {
            let mut output = vec![];
            hook_io(
                ["--root".into(), path.to_string_lossy().into_owned()],
                payload.as_slice(),
                &mut output,
            );
            assert!(output.is_empty());
            assert!(!path.exists());
        }
    }

    #[test]
    fn truncated_requests_can_only_be_denied_and_keep_original_input_bound() {
        let root = root();
        let broker = Broker::start(root.path()).unwrap();
        broker.list();
        let path = root.path().to_owned();
        let original = json!({"command":"中".repeat(MAX_REVIEW/3+100)});
        let expected = hex::encode(Sha256::digest(serde_json::to_vec(&original).unwrap()));
        let payload = input(original);
        let hook = thread::spawn(move || await_decision(&path, &payload).unwrap());
        let request = pending(&broker);
        let id = request["id"].as_str().unwrap();
        assert_eq!(request["truncated"], true);
        assert_eq!(request["can_allow"], false);
        assert!(request["tool_input"].is_null());
        assert!(request["tool_input_preview"].as_str().unwrap().len() <= MAX_REVIEW);
        assert_eq!(request["input_sha256"], expected);
        assert_eq!(broker.decide(id, Decision::Allow).code, 409);
        assert_eq!(broker.decide(id, Decision::Deny).code, 200);
        assert_eq!(hook.join().unwrap(), Some(Decision::Deny));
    }

    #[test]
    fn disconnected_or_expired_requests_never_receive_allow() {
        let root = root();
        let broker = Broker::start(root.path()).unwrap();
        broker.list();
        let stream = register(root.path(), &input(json!({"command":"synthetic"})));
        let request = pending(&broker);
        let id = request["id"].as_str().unwrap().to_owned();
        drop(stream);
        wait_for(|| {
            broker.list()["requests"]
                .as_array()
                .unwrap()
                .is_empty()
                .then_some(())
        });
        assert_eq!(broker.decide(&id, Decision::Allow).code, 410);
        let mut expired = register(root.path(), &input(json!({"command":"synthetic expired"})));
        let request = pending(&broker);
        let id = request["id"].as_str().unwrap().to_owned();
        broker
            .store
            .lock()
            .unwrap()
            .records
            .get_mut(&id)
            .unwrap()
            .deadline = Instant::now() - Duration::from_secs(1);
        assert_eq!(broker.decide(&id, Decision::Allow).code, 410);
        let mut byte = [0u8; 1];
        assert_eq!(expired.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn broker_restart_drops_waiting_channels_without_creating_a_decision() {
        let root = root();
        let broker = Broker::start(root.path()).unwrap();
        broker.list();
        let path = root.path().to_owned();
        let payload = input(json!({"command":"synthetic restart"}));
        let hook = thread::spawn(move || await_decision(&path, &payload).ok().flatten());
        let request = pending(&broker);
        let id = request["id"].as_str().unwrap().to_owned();
        drop(broker);
        assert_eq!(hook.join().unwrap(), None);
        let restarted = Broker::start(root.path()).unwrap();
        assert!(restarted.list()["requests"].as_array().unwrap().is_empty());
        assert_eq!(restarted.decide(&id, Decision::Allow).code, 404);
    }

    #[test]
    fn connected_but_silent_hook_expires_without_a_decision() {
        let root = root();
        let broker = Broker::start(root.path()).unwrap();
        broker.list();
        let mut stream = register(root.path(), &input(json!({"command":"synthetic silent"})));
        let request = pending(&broker);
        let id = request["id"].as_str().unwrap().to_owned();
        thread::sleep(HEARTBEAT_LIFETIME + Duration::from_millis(150));
        assert!(broker.list()["requests"].as_array().unwrap().is_empty());
        assert_eq!(broker.decide(&id, Decision::Allow).code, 410);
        let mut byte = [0u8; 1];
        assert_eq!(stream.read(&mut byte).unwrap(), 0);
    }

    #[test]
    fn unsupported_hooks_and_mutated_decision_payloads_are_rejected() {
        assert!(Prompt::parse(json!({"hook_event_name":"SessionStart","session_id":"synthetic","tool_name":"Bash","tool_input":{}})).is_err());
        assert!(Prompt::parse(json!({"hook_event_name":"PermissionRequest","session_id":"synthetic","tool_name":"Bash","tool_input":"command"})).is_err());
        for value in [
            json!({"decision":"always_allow"}),
            json!({"decision":"allow","tool_input":{"command":"changed"}}),
            json!({"decision":"allow","updatedPermissions":[]}),
            json!({}),
            json!(null),
        ] {
            assert!(Decision::parse(&value).is_none());
        }
        assert_eq!(
            Decision::parse(&json!({"decision":"deny"})),
            Some(Decision::Deny)
        );
        let root = root();
        assert!(
            await_decision(root.path(), &input(json!({"command":"synthetic offline"}))).is_err()
        );
    }

    #[test]
    fn tools_requiring_answers_or_plan_interaction_never_register_an_allow_button() {
        let root = root();
        let broker = Broker::start(root.path()).unwrap();
        for tool in ["AskUserQuestion", "ExitPlanMode"] {
            let input = json!({"hook_event_name":"PermissionRequest","session_id":"synthetic-session","tool_name":tool,"tool_input":{"questions":[{"question":"Synthetic question"}]}});
            assert!(Prompt::parse(input.clone()).is_err());
            assert!(await_decision(root.path(), &serde_json::to_vec(&input).unwrap()).is_err());
        }
        assert!(broker.list()["requests"].as_array().unwrap().is_empty());
    }

    #[test]
    fn no_recent_handheld_viewer_immediately_returns_to_native_permissions() {
        let root = root();
        let broker = Broker::start(root.path()).unwrap();
        let path = root.path().to_owned();
        let payload = input(json!({"command":"synthetic no viewer"}));
        let (sent, received) = std::sync::mpsc::channel();
        let hook = thread::spawn(move || {
            sent.send(await_decision(&path, &payload).ok().flatten())
                .unwrap()
        });
        assert_eq!(received.recv_timeout(Duration::from_secs(1)).unwrap(), None);
        hook.join().unwrap();
        assert!(broker.store.lock().unwrap().records.is_empty());
    }

    #[test]
    fn losing_the_handheld_viewer_cancels_even_a_healthy_hook_and_reconnect_cannot_revive_it() {
        let root = root();
        let broker = Broker::start(root.path()).unwrap();
        broker.list();
        let path = root.path().to_owned();
        let payload = input(json!({"command":"synthetic viewer leaves"}));
        let (sent, received) = std::sync::mpsc::channel();
        let hook = thread::spawn(move || {
            sent.send(await_decision(&path, &payload).ok().flatten())
                .unwrap()
        });
        let request = pending(&broker);
        let id = request["id"].as_str().unwrap().to_owned();
        // The hook keeps sending H every 500 ms; only the authenticated
        // handheld's GET lease is allowed to keep this workflow offered.
        assert_eq!(
            received
                .recv_timeout(VIEWER_LEASE + Duration::from_secs(1))
                .unwrap(),
            None
        );
        hook.join().unwrap();
        assert_eq!(broker.decide(&id, Decision::Allow).code, 410);
        assert!(broker.list()["requests"].as_array().unwrap().is_empty());
        assert_eq!(broker.decide(&id, Decision::Allow).code, 410);
    }
}
