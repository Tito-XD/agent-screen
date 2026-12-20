//! Android display bridge with shared settings, rendered frames, and one-time
//! Claude permission decisions backed by live hook connections. It exposes no
//! raw session logs or general Agent/device control endpoints.
use crate::{
    approvals, common, control, render, state::Collector, weather, worker::SmallIdleTimer,
};
use anyhow::{bail, ensure, Context, Result};
use image::{
    codecs::png::{CompressionType, FilterType, PngEncoder},
    ImageEncoder, Rgb, RgbImage,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_HEADERS: usize = 8192;
const MAX_SETTINGS_BODY: usize = 4096;
const TOKEN_BYTES: usize = 32;
const HEADER_TIMEOUT: Duration = Duration::from_secs(3);

mod wireless;

struct Options {
    bind: SocketAddr,
    root: PathBuf,
    token_file: PathBuf,
    fixture: Option<PathBuf>,
    managed: bool,
}

impl Options {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut bind: SocketAddr = "127.0.0.1:18404".parse()?;
        let mut root = common::root();
        let mut token_file = None;
        let mut fixture = None;
        let mut managed = false;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--managed" => managed = true,
                "--bind" => {
                    bind = args.next().context("--bind needs an IP address and port")?
                        .parse().context("Invalid bind address")?;
                }
                "--root" => root = args.next().context("--root needs a directory")?.into(),
                "--token-file" => {
                    token_file = Some(PathBuf::from(args.next().context("--token-file needs a path")?));
                }
                "--fixture" => fixture = Some(PathBuf::from(args.next().context("--fixture needs a path")?)),
                _ => bail!("Usage: agent-screen android-bridge [--managed] [--bind 127.0.0.1:18404] [--root DIRECTORY] [--token-file FILE] [--fixture FILE]"),
            }
        }
        ensure!(
            !managed || bind.ip().is_loopback(),
            "Managed USB must use loopback"
        );
        let token_file = token_file.unwrap_or_else(|| root.join("runtime/android/bridge-token"));
        Ok(Self {
            bind,
            root,
            token_file,
            fixture,
            managed,
        })
    }
}

/// The token is local pairing material, never an argument or a log field.
fn token(path: &Path) -> Result<String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if !parent.exists() {
            fs::create_dir_all(parent).context("Unable to create token directory")?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
    }
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path);
    match created {
        Ok(mut file) => {
            let mut random = [0u8; TOKEN_BYTES];
            File::open("/dev/urandom")?.read_exact(&mut random)?;
            let value = hex::encode(random);
            file.write_all(value.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            Ok(value)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let mut file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(path)
                .context("Unable to read token file")?;
            ensure!(file.metadata()?.is_file(), "Token must be a regular file");
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            let mut bytes = Vec::new();
            (&mut file).take(256).read_to_end(&mut bytes)?;
            let value = std::str::from_utf8(&bytes)
                .context("Invalid token file")?
                .trim();
            ensure!(
                value.len() == TOKEN_BYTES * 2 && value.bytes().all(|c| c.is_ascii_hexdigit()),
                "Invalid token file"
            );
            Ok(value.to_owned())
        }
        Err(error) => Err(error).context("Unable to create token file"),
    }
}

#[derive(Debug)]
struct Request {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn parse_headers(bytes: &[u8]) -> Result<Request> {
    ensure!(
        bytes.len() <= MAX_HEADERS && bytes.ends_with(b"\r\n\r\n"),
        "Invalid headers"
    );
    let text = std::str::from_utf8(bytes).context("Invalid headers")?;
    let mut lines = text[..text.len() - 4].split("\r\n");
    let start: Vec<_> = lines.next().unwrap_or("").split(' ').collect();
    ensure!(
        start.len() == 3 && matches!(start[2], "HTTP/1.0" | "HTTP/1.1"),
        "Invalid request line"
    );
    ensure!(
        start[0].bytes().all(|c| c.is_ascii_uppercase()) && !start[0].is_empty(),
        "Invalid method"
    );
    ensure!(
        start[1].starts_with('/')
            && start[1].len() <= 1024
            && start[1].bytes().all(|c| (33..=126).contains(&c)),
        "Invalid target"
    );
    let mut headers = BTreeMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').context("Invalid header")?;
        ensure!(
            !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
            "Invalid header name"
        );
        ensure!(
            value.bytes().all(|c| c == b'\t' || (32..=126).contains(&c)),
            "Invalid header value"
        );
        ensure!(
            headers
                .insert(name.to_ascii_lowercase(), value.trim().to_owned())
                .is_none(),
            "Duplicate header"
        );
    }
    ensure!(
        !headers.contains_key("transfer-encoding"),
        "Transfer encoding is not supported"
    );
    let request = Request {
        method: start[0].to_owned(),
        target: start[1].to_owned(),
        headers,
        body: vec![],
    };
    content_length(&request)?;
    Ok(request)
}

fn content_length(request: &Request) -> Result<usize> {
    let length = if let Some(value) = request.headers.get("content-length") {
        ensure!(
            !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()),
            "Invalid content length"
        );
        value.parse::<usize>().context("Invalid content length")?
    } else {
        0
    };
    ensure!(length <= MAX_SETTINGS_BODY, "Settings body too large");
    ensure!(
        length == 0
            || (request.method == "POST"
                && (request.target == "/v1/settings"
                    || approval_target(&request.target).is_some())),
        "Unexpected request body"
    );
    Ok(length)
}

fn json_content_type(request: &Request) -> bool {
    request
        .headers
        .get("content-type")
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
}

// Apply a single deadline to all socket reads, including TLS handshakes.
struct Socket {
    stream: TcpStream,
    start: Instant,
}

impl Socket {
    fn new(stream: TcpStream) -> std::io::Result<Self> {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(HEADER_TIMEOUT))?;
        Ok(Self {
            stream,
            start: Instant::now(),
        })
    }
}

impl Read for Socket {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let remaining = HEADER_TIMEOUT.saturating_sub(self.start.elapsed());
        if remaining.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(remaining))?;
        self.stream.read(bytes)
    }
}

impl Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.stream.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

fn read_request(stream: &mut impl Read, token: &str) -> Result<Request> {
    let mut data = Vec::with_capacity(1024);
    let mut buffer = [0u8; 1024];
    loop {
        let count = stream.read(&mut buffer)?;
        ensure!(count > 0, "Incomplete request");
        data.extend_from_slice(&buffer[..count]);
        if let Some(end) = data.windows(4).position(|v| v == b"\r\n\r\n") {
            let end = end + 4;
            let mut request = parse_headers(&data[..end])?;
            // Reject an unauthenticated request without waiting for its body.
            // Mutation authorization is checked again by the request handler.
            if request.target != "/health" && !authorized(&request, token) {
                return Ok(request);
            }
            let length = content_length(&request)?;
            ensure!(data.len() - end <= length, "Unexpected request body");
            request.body.extend_from_slice(&data[end..]);
            while request.body.len() < length {
                let remaining = (length - request.body.len()).min(buffer.len());
                let count = stream.read(&mut buffer[..remaining])?;
                ensure!(count > 0, "Incomplete request body");
                request.body.extend_from_slice(&buffer[..count]);
            }
            return Ok(request);
        }
        ensure!(data.len() <= MAX_HEADERS, "Headers too large");
    }
}

fn authorized(request: &Request, token: &str) -> bool {
    let supplied = request
        .headers
        .get("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("");
    if token.is_empty() || supplied.len() != token.len() {
        return false;
    }
    supplied
        .bytes()
        .zip(token.bytes())
        .fold(0u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Health,
    Status,
    Settings,
    Approvals,
    ApprovalDecision(String),
    Frame {
        theme: Option<String>,
        task: Option<usize>,
        size: u32,
    },
}

fn approval_target(target: &str) -> Option<&str> {
    let id = target.strip_prefix("/v1/approvals/")?;
    (id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
    .then_some(id)
}

fn route(target: &str) -> Result<Option<Route>> {
    if target == "/health" {
        return Ok(Some(Route::Health));
    }
    if target == "/v1/status" {
        return Ok(Some(Route::Status));
    }
    if target == "/v1/settings" {
        return Ok(Some(Route::Settings));
    }
    if target == "/v1/approvals" {
        return Ok(Some(Route::Approvals));
    }
    if let Some(id) = approval_target(target) {
        return Ok(Some(Route::ApprovalDecision(id.to_owned())));
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/v1/frame" {
        return Ok(None);
    }
    let mut theme = None;
    let mut task = None;
    let mut size = None;
    for part in query.split('&').filter(|part| !part.is_empty()) {
        let (name, value) = part.split_once('=').context("Invalid query")?;
        match name {
            "theme" => {
                ensure!(
                    theme.is_none() && matches!(value, "auto" | "clock" | "system" | "sky" | "pet"),
                    "Invalid theme"
                );
                theme = Some(value.to_owned());
            }
            "task" => {
                ensure!(
                    task.is_none()
                        && !value.is_empty()
                        && value.bytes().all(|c| c.is_ascii_digit()),
                    "Invalid task"
                );
                let index = value.parse::<usize>().context("Invalid task")?;
                ensure!(index < 6, "Invalid task");
                task = Some(index);
            }
            "size" => {
                ensure!(
                    size.is_none()
                        && !value.is_empty()
                        && value.bytes().all(|c| c.is_ascii_digit()),
                    "Invalid size"
                );
                let pixels = value.parse::<u32>().context("Invalid size")?;
                ensure!((240..=1440).contains(&pixels), "Invalid size");
                size = Some(pixels);
            }
            _ => bail!("Unknown parameter"),
        }
    }
    Ok(Some(Route::Frame {
        theme,
        task,
        size: size.unwrap_or(720),
    }))
}

fn select(value: &Value, fields: &[&str]) -> Value {
    let mut out = Map::new();
    for field in fields {
        if let Some(v) = value.get(*field) {
            out.insert((*field).to_owned(), v.clone());
        }
    }
    Value::Object(out)
}

fn display_settings(value: &Value) -> Value {
    select(value, common::DISPLAY_SETTING_FIELDS)
}

/// Explicit nested allowlists keep future collector fields private by default.
fn public_view(view: &Value) -> Value {
    let mut out = select(
        view,
        &[
            "mode",
            "now",
            "timezone",
            "has_active",
            "source_fresh",
            "statistics_live",
            "statistics_unavailable",
            "display_hold",
            "holding_request",
            "paused",
        ],
    );
    out["pages"] = Value::Array(
        view["pages"]
            .as_array()
            .into_iter()
            .flatten()
            .take(6)
            .map(|page| {
                let mut row = select(
                    page,
                    &[
                        "source",
                        "session_id",
                        "state",
                        "title",
                        "project",
                        "elapsed_seconds",
                        "detail",
                        "detail_kind",
                        "detail_id",
                    ],
                );
                if page["progress"].is_object() {
                    row["progress"] = select(&page["progress"], &["kind", "completed", "total"]);
                }
                row
            })
            .collect(),
    );
    out["presence"] = select(
        &view["presence"],
        &["available", "locked", "away", "idle_seconds", "checked_at"],
    );
    out["summary"] = select(&view["summary"], &["needs_you", "done", "away_seconds"]);
    out["stats"] = select(&view["stats"], &["completed_today", "today_seconds"]);
    let mut per_source = Map::new();
    if let Some(sources) = view["stats"]["per_source"].as_object() {
        for (source, stats) in sources {
            per_source.insert(source.clone(), select(stats, &["completed", "seconds"]));
        }
    }
    out["stats"]["per_source"] = Value::Object(per_source);
    out["metrics"] = select(&view["metrics"], &["cpu", "memory"]);
    out["metrics"]["history"] = Value::Array(
        view["metrics"]["history"]
            .as_array()
            .into_iter()
            .flatten()
            .take(180)
            .map(|row| select(row, &["at", "cpu", "memory"]))
            .collect(),
    );
    out["weather"] = select(
        &view["weather"],
        &[
            "enabled",
            "usable",
            "status",
            "fresh",
            "stale",
            "updated_at",
            "age_seconds",
        ],
    );
    out["weather"]["city"] = select(&view["weather"]["city"], &["name", "label", "timezone"]);
    out["weather"]["current"] = select(
        &view["weather"]["current"],
        &["temperature_c", "weather_code", "condition", "is_day"],
    );
    out["weather"]["daily"] = select(
        &view["weather"]["daily"],
        &["date", "sunrise", "sunset", "temp_max_c", "temp_min_c"],
    );
    out
}

fn frame_view(view: &Value, theme: &str, task: Option<usize>) -> Result<Value> {
    let mut result = view.clone();
    // Approvals, questions and errors stay visible even when the user selects
    // another task or an idle scene on the handheld.
    if view["holding_request"] == true {
        return Ok(result);
    }
    if theme != "auto" {
        result["mode"] = json!("idle");
        result["idle_theme"] = json!(theme);
    } else if let Some(index) = task {
        if view["mode"] == "work" {
            let page = view["pages"]
                .as_array()
                .and_then(|pages| pages.get(index))
                .context("Task no longer available")?;
            result["pages"] = json!([page]);
        }
    }
    Ok(result)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SlotGeometry {
    x: u32,
    y: u32,
    size: u32,
}

fn layout_geometry(layout: &str, size: u32) -> Vec<SlotGeometry> {
    if layout == "quad" {
        let tile = size / 2;
        let margin = (size - tile * 2) / 2;
        return (0..4)
            .map(|i| SlotGeometry {
                x: margin + i % 2 * tile,
                y: margin + i / 2 * tile,
                size: tile,
            })
            .collect();
    }
    let count = match layout {
        "dual" => 2,
        "triple" => 3,
        "strip" => 4,
        _ => 1,
    };
    let tile = size / count;
    let left = (size - tile * count) / 2;
    (0..count)
        .map(|i| SlotGeometry {
            x: left + i * tile,
            y: (size - tile) / 2,
            size: tile,
        })
        .collect()
}

fn task_identity(page: &Value) -> (String, String) {
    (
        common::string(&page["source"]).to_owned(),
        common::string(&page["session_id"]).to_owned(),
    )
}

/// The collector may pin one request while other real tasks remain active.
/// Sanitize those alternatives once per sample, then discard the raw payload.
fn compact_sample(mut view: Value) -> Value {
    let alternatives =
        if view["mode"] == "work" && view["source_fresh"] != false && view["paused"] != true {
            crate::state::select_screens(&view["payload"])
                .into_iter()
                .filter(|page| {
                    !common::string(&page["session_id"]).is_empty()
                        && matches!(
                            common::string(&page["state"]),
                            "working" | "approval" | "question" | "error"
                        )
                })
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
    if let Some(object) = view.as_object_mut() {
        object.remove("payload");
    }
    view["_android_tasks"] = json!(alternatives);
    view
}

fn clean_slot(view: &Value) -> Value {
    let mut slot = view.clone();
    if let Some(object) = slot.as_object_mut() {
        object.remove("payload");
        object.remove("_android_tasks");
    }
    slot
}

fn slot_views(
    view: &Value,
    theme: &str,
    task: Option<usize>,
    count: usize,
    elapsed: f64,
    settings: &Value,
) -> Result<Vec<Value>> {
    let selected = frame_view(view, theme, task)?;
    if count == 1 {
        return Ok(vec![clean_slot(&selected)]);
    }
    let mut slots = vec![];
    let mut used_themes = std::collections::BTreeSet::new();
    let step = (elapsed.max(0.) / 30.32) as usize;
    if theme == "auto" && view["mode"] == "work" {
        let mut tasks: Vec<Value> = vec![];
        for page in view["pages"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(view["_android_tasks"].as_array().into_iter().flatten())
        {
            if !tasks
                .iter()
                .any(|candidate| task_identity(candidate) == task_identity(page))
            {
                tasks.push(page.clone());
            }
        }
        if !tasks.is_empty() {
            let pinned = view["holding_request"] == true;
            let first = if pinned {
                0
            } else if task.is_some() {
                tasks
                    .iter()
                    .position(|page| task_identity(page) == task_identity(&selected["pages"][0]))
                    .unwrap_or(0)
            } else {
                (step * count) % tasks.len()
            };
            let mut indices = vec![first];
            let remaining: Vec<_> = (0..tasks.len()).filter(|i| *i != first).collect();
            let offset = if pinned || task.is_some() {
                step * count.saturating_sub(1)
            } else {
                remaining.iter().position(|i| *i > first).unwrap_or(0)
            };
            for i in 0..count.saturating_sub(1).min(remaining.len()) {
                indices.push(remaining[(offset + i) % remaining.len()]);
            }
            for index in indices {
                let mut slot = clean_slot(view);
                slot["pages"] = json!([tasks[index]]);
                slot["holding_request"] = json!(matches!(
                    common::string(&tasks[index]["state"]),
                    "approval" | "question" | "error"
                ));
                slots.push(slot);
            }
        }
    }
    if slots.is_empty() {
        let primary = clean_slot(&selected);
        if primary["mode"] == "idle" {
            used_themes.insert(
                primary["idle_theme"]
                    .as_str()
                    .or(settings["idle_theme"].as_str())
                    .unwrap_or("clock")
                    .to_owned(),
            );
        }
        slots.push(primary);
    }
    // A pinned request wins over a manual standby scene; that chosen scene can
    // still occupy the next free slot rather than concealing the request.
    let standby = [theme, "clock", "system", "sky", "pet"];
    for candidate in standby {
        if slots.len() >= count {
            break;
        }
        if candidate == "auto" || !used_themes.insert(candidate.to_owned()) {
            continue;
        }
        let mut slot = clean_slot(view);
        slot["mode"] = json!("idle");
        slot["holding_request"] = json!(false);
        slot["idle_theme"] = json!(candidate);
        slot["pages"] = json!([]);
        slots.push(slot);
    }
    Ok(slots)
}

struct EncodedFrame {
    etag: String,
    png: Vec<u8>,
}

fn etag_matches(request: &Request, etag: &str) -> bool {
    request.method == "GET"
        && request.headers.get("if-none-match").is_some_and(|value| {
            value.split(',').any(|candidate| {
                candidate
                    .trim()
                    .strip_prefix("W/")
                    .unwrap_or(candidate.trim())
                    == etag
                    || candidate.trim() == "*"
            })
        })
}

fn opaque_slot_id(prefix: &str, identity: &Value) -> String {
    let digest = Sha256::digest(serde_json::to_vec(identity).unwrap());
    format!("{prefix}:{}", hex::encode(&digest[..16]))
}

/// Identify semantic tiles independently of their position and animated pixels.
/// Never put task text, source paths or raw session IDs in the header.
fn slot_metadata(panel: &common::Panel, view: &Value, geometry: SlotGeometry) -> Value {
    let task = panel.meta["theme"] == "classic" && view["mode"] == "work";
    let state = if task {
        common::string(&panel.meta["state"])
    } else {
        common::string(&view["mode"])
    };
    let state = match state {
        "working" | "approval" | "question" | "error" | "done" | "idle" | "quiet" | "away"
        | "recap" | "offline" => state,
        _ => "unknown",
    };
    let id = if task {
        opaque_slot_id(
            "t",
            &json!([panel.meta["source"], panel.meta["session_id"]]),
        )
    } else {
        opaque_slot_id("s", &json!([view["mode"], panel.meta["theme"]]))
    };
    let request_id = if task && matches!(state, "approval" | "question") {
        let request = if common::string(&panel.meta["detail_id"]).is_empty() {
            json!(["content", panel.meta["detail_kind"], panel.meta["detail"]])
        } else {
            json!(["id", panel.meta["detail_id"]])
        };
        json!(opaque_slot_id("r", &json!([id, state, request])))
    } else {
        Value::Null
    };
    // Existing transition keys include semantic text/page changes, never the
    // dot animation phase or clock ticks. Hashing keeps private text local.
    let content = panel
        .meta
        .get("transition_key")
        .cloned()
        .unwrap_or_else(|| json!([id, state, request_id]));
    let content_id = opaque_slot_id("c", &content);
    json!({"id":id,"state":state,"request_id":request_id,"content_id":content_id,
        "x":geometry.x,"y":geometry.y,"w":geometry.size,"h":geometry.size})
}

fn frame_metadata(
    layout: &str,
    size: u32,
    slots: Vec<Value>,
    local_dots: bool,
    local_animations: bool,
) -> Option<String> {
    if slots.is_empty() || slots.len() > 4 {
        return None;
    }
    let mut identities = std::collections::BTreeSet::new();
    for slot in &slots {
        if !identities.insert(common::string(&slot["id"]).to_owned()) {
            return None;
        }
    }
    let mut value = json!({"v":1,"layout":layout,"size":size,"slots":slots});
    if local_dots {
        value["local_dots"] = json!(true);
    }
    if local_animations {
        value["local_animations"] = json!(true);
    }
    let encoded = serde_json::to_string(&value).ok()?;
    // Defensive fallback preserves the PNG protocol if a future renderer
    // supplies ambiguous tiles. Clients can display the complete bitmap.
    (encoded.len() <= if local_animations { 7168 } else { 4096 } && encoded.is_ascii())
        .then_some(encoded)
}

struct Response {
    code: u16,
    content_type: &'static str,
    body: Vec<u8>,
    etag: Option<String>,
    source_fresh: Option<bool>,
    statistics_live: Option<bool>,
    deliveries: Vec<(usize, FrameDelivery)>,
    render_ms: Option<f64>,
    frame_metadata: Option<String>,
}

impl Response {
    fn error(code: u16, message: &str) -> Self {
        Self {
            code,
            content_type: "application/json",
            body: serde_json::to_vec(&json!({"ok":false,"error":message})).unwrap(),
            etag: None,
            source_fresh: None,
            statistics_live: None,
            deliveries: vec![],
            render_ms: None,
            frame_metadata: None,
        }
    }
    fn data(content_type: &'static str, body: Vec<u8>, request: &Request) -> Self {
        let etag = format!("\"{}\"", hex::encode(Sha256::digest(&body)));
        let unchanged = etag_matches(request, &etag);
        Self {
            code: if unchanged { 304 } else { 200 },
            content_type,
            body: if unchanged { vec![] } else { body },
            etag: Some(etag),
            source_fresh: None,
            statistics_live: None,
            deliveries: vec![],
            render_ms: None,
            frame_metadata: None,
        }
    }
    fn freshness(mut self, view: &Value) -> Self {
        self.source_fresh = Some(view["source_fresh"] == true);
        self.statistics_live =
            Some(view["statistics_live"] == true && view["statistics_unavailable"] != true);
        self
    }
    fn write(self, stream: &mut impl Write) -> Result<Vec<(usize, FrameDelivery)>> {
        use std::fmt::Write as _;
        let reason = match self.code {
            200 => "OK",
            202 => "Accepted",
            304 => "Not Modified",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            410 => "Gone",
            415 => "Unsupported Media Type",
            _ => "Service Unavailable",
        };
        // Assemble headers before writing so TCP_NODELAY does not turn each
        // formatting fragment into a separate small socket write.
        let mut headers = format!("HTTP/1.1 {} {}\r\nContent-Type: {}\r\nConnection: close\r\nCache-Control: private, no-cache\r\nX-Content-Type-Options: nosniff\r\n", self.code, reason, self.content_type);
        if self.content_type == "image/png" {
            headers.push_str("Vary: X-Agent-Local-Dots, X-Agent-Local-Animations\r\n");
        }
        if self.code != 304 {
            write!(headers, "Content-Length: {}\r\n", self.body.len())?;
        }
        if let Some(etag) = self.etag {
            write!(headers, "ETag: {etag}\r\n")?;
        }
        if let Some(fresh) = self.source_fresh {
            write!(headers, "X-Agent-Source-Fresh: {fresh}\r\n")?;
        }
        if let Some(live) = self.statistics_live {
            write!(headers, "X-Agent-Statistics-Live: {live}\r\n")?;
        }
        if let Some(ms) = self.render_ms {
            write!(headers, "X-Render-Ms: {ms:.3}\r\n")?;
        }
        if let Some(metadata) = self.frame_metadata {
            write!(headers, "X-Agent-Slots: {metadata}\r\n")?;
        }
        if self.code == 401 {
            headers.push_str("WWW-Authenticate: Bearer\r\n");
        }
        if self.code == 405 {
            headers.push_str("Allow: GET\r\n");
        }
        headers.push_str("\r\n");
        stream.write_all(headers.as_bytes())?;
        stream.write_all(&self.body)?;
        stream.flush()?;
        Ok(self.deliveries)
    }
}

struct FrameDelivery {
    panel: common::Panel,
    focus: Value,
}

struct ComposedFrame {
    canvas: RgbImage,
    metadata: Option<String>,
    deliveries: Vec<(usize, FrameDelivery)>,
}

impl FrameDelivery {
    fn new(panel: common::Panel, view: &Value) -> Self {
        let index = panel.meta["task_index"].as_u64().unwrap_or(0) as usize;
        let page = if view["mode"] == "work" && panel.meta["theme"] == "classic" {
            view["pages"]
                .as_array()
                .and_then(|pages| pages.get(index))
                .cloned()
        } else {
            None
        };
        Self {
            panel,
            focus: json!({"pages":page.into_iter().collect::<Vec<_>>()}),
        }
    }
}

#[derive(Default)]
struct Presentation {
    titles: render::TitlePager,
    details: render::DetailPager,
}

impl Presentation {
    fn prepare(&mut self, root: &Path, view: &mut Value, elapsed: f64) -> Result<()> {
        self.titles.apply(root, view, elapsed, true)?;
        self.details.apply(root, view, elapsed, true)
    }

    /// This records a fully written HTTP response (or a validated cached frame),
    /// not an Android display ACK. Failed writes never start reading intervals.
    fn transmitted(&mut self, delivery: &FrameDelivery, elapsed: f64) {
        self.titles.displayed(&delivery.focus, elapsed);
        // Preserve the reading interval even when the APK is still revealing
        // a long explanation. Only the first delivery starts a page's timer.
        let reveal = delivery.panel.meta["reveal_ms"].as_u64().unwrap_or(0);
        self.details
            .displayed(&delivery.panel, elapsed + reveal as f64 / 1000.);
    }
}

struct Bridge {
    root: PathBuf,
    collector: Collector,
    idle_timer: SmallIdleTimer,
    start: Instant,
    token: String,
    fixture: Option<Value>,
    presentations: Vec<Presentation>,
    sample: Option<(Instant, Value)>,
    encoded_frame: Option<EncodedFrame>,
    approvals: Option<approvals::Broker>,
}

impl Bridge {
    fn sample(&mut self, at: f64) -> Result<Value> {
        if let Some(fixture) = &self.fixture {
            return Ok(compact_sample(fixture["view"].clone()));
        }
        if let Some((sampled, view)) = &self.sample {
            if sampled.elapsed() < Duration::from_secs(2) {
                return Ok(view.clone());
            }
        }
        let mut view = self.collector.snapshot(at)?;
        self.idle_timer.apply(&mut view, at);
        view["weather"] = weather::snapshot(&self.root, at);
        let view = compact_sample(view);
        self.sample = Some((Instant::now(), view.clone()));
        Ok(view)
    }

    fn image_response(&mut self, image: &RgbImage, request: &Request) -> Result<Response> {
        let mut digest = Sha256::new();
        digest.update(image.width().to_le_bytes());
        digest.update(image.height().to_le_bytes());
        digest.update(image.as_raw());
        let etag = format!("\"{}\"", hex::encode(digest.finalize()));
        let unchanged = etag_matches(request, &etag);
        let body = if unchanged {
            vec![]
        } else {
            if self
                .encoded_frame
                .as_ref()
                .is_none_or(|cached| cached.etag != etag)
            {
                let mut png = vec![];
                PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
                    .write_image(
                        image.as_raw(),
                        image.width(),
                        image.height(),
                        image::ExtendedColorType::Rgb8,
                    )?;
                self.encoded_frame = Some(EncodedFrame {
                    etag: etag.clone(),
                    png,
                });
            }
            self.encoded_frame.as_ref().unwrap().png.clone()
        };
        Ok(Response {
            code: if unchanged { 304 } else { 200 },
            content_type: "image/png",
            body,
            etag: Some(etag),
            source_fresh: None,
            statistics_live: None,
            deliveries: vec![],
            render_ms: None,
            frame_metadata: None,
        })
    }

    fn settings(&self) -> Value {
        if let Some(fixture) = &self.fixture {
            let mut settings = common::default_settings();
            if let Some(values) = fixture["settings"].as_object() {
                for (key, value) in values {
                    settings[key] = value.clone();
                }
            }
            settings
        } else {
            common::settings(&self.root)
        }
    }

    fn handle_settings(&mut self, request: &Request) -> Response {
        if request.method == "GET" {
            return Response::data("application/json", serde_json::to_vec(&json!({"ok":true,"version":1,"fixture":self.fixture.is_some(),"settings":display_settings(&self.settings())})).unwrap(), request);
        }
        if self.fixture.is_some() {
            return Response::error(403, "fixture_read_only");
        }
        if !json_content_type(request) {
            return Response::error(415, "json_required");
        }
        let length = match content_length(request) {
            Ok(length) if length > 0 && length == request.body.len() => length,
            _ => return Response::error(400, "invalid_body"),
        };
        if length > MAX_SETTINGS_BODY {
            return Response::error(400, "invalid_body");
        }
        let values: Value = match serde_json::from_slice(&request.body) {
            Ok(values) => values,
            Err(_) => return Response::error(400, "invalid_json"),
        };
        let patch = match control::normalize_settings_patch(&values) {
            Ok(patch) => patch,
            Err(_) => return Response::error(400, "invalid_settings"),
        };
        match control::update(&self.root, &patch) {
            Ok(result) => Response::data("application/json", serde_json::to_vec(&json!({"ok":true,"version":1,"fixture":false,"settings":display_settings(&result["settings"])})).unwrap(), request),
            // Transport/config errors can contain local paths or addresses.
            Err(_) => Response::error(503, "settings_update_failed"),
        }
    }

    fn handle_approvals(&mut self, request: &Request, id: Option<&str>) -> Response {
        if id.is_none() {
            let body = if self.fixture.is_some() {
                json!({"ok":true,"fixture":true,"server_time":common::now(),"requests":[]})
            } else if let Some(broker) = &self.approvals {
                broker.list()
            } else {
                return Response::error(503, "approvals_unavailable");
            };
            return Response::data(
                "application/json",
                serde_json::to_vec(&body).unwrap(),
                request,
            );
        }
        if request.method != "POST" {
            return Response::error(405, "method_not_allowed");
        }
        if self.fixture.is_some() {
            return Response::error(403, "fixture_read_only");
        }
        if !json_content_type(request) {
            return Response::error(415, "json_required");
        }
        match content_length(request) {
            Ok(length) if length > 0 && length == request.body.len() => (),
            _ => return Response::error(400, "invalid_body"),
        }
        let value: Value = match serde_json::from_slice(&request.body) {
            Ok(value) => value,
            Err(_) => return Response::error(400, "invalid_json"),
        };
        let Some(decision) = approvals::Decision::parse(&value) else {
            return Response::error(400, "invalid_decision");
        };
        let Some(broker) = &self.approvals else {
            return Response::error(503, "approvals_unavailable");
        };
        let reply = broker.decide(id.unwrap(), decision);
        let mut response = Response::data(
            "application/json",
            serde_json::to_vec(&reply.body).unwrap(),
            request,
        );
        response.code = reply.code;
        response
    }

    fn handle(&mut self, request: &Request) -> Response {
        self.respond(request, authorized(request, &self.token))
    }

    fn respond(&mut self, request: &Request, authenticated: bool) -> Response {
        if request.method != "GET"
            && !(request.method == "POST"
                && (request.target == "/v1/settings" || approval_target(&request.target).is_some()))
        {
            return Response::error(405, "method_not_allowed");
        }
        if request.target == "/health" {
            return Response {
                code: 200,
                content_type: "application/json",
                body: br#"{"ok":true}"#.to_vec(),
                etag: None,
                source_fresh: None,
                statistics_live: None,
                deliveries: vec![],
                render_ms: None,
                frame_metadata: None,
            };
        }
        if !authenticated {
            return Response::error(401, "unauthorized");
        }
        if let Some(id) = request.target.strip_prefix("/v1/pet/") {
            return match render::idle_pet::local_sheet(&self.root, id) {
                Some(sheet) => Response::data("image/png", sheet.as_ref().clone(), request),
                None => Response::error(404, "not_found"),
            };
        }
        let route = match route(&request.target) {
            Ok(Some(route)) => route,
            Ok(None) => return Response::error(404, "not_found"),
            Err(_) => return Response::error(400, "invalid_query"),
        };
        if route == Route::Settings {
            return self.handle_settings(request);
        }
        match &route {
            Route::Approvals => return self.handle_approvals(request, None),
            Route::ApprovalDecision(id) => return self.handle_approvals(request, Some(id)),
            _ => (),
        }
        let at = common::now();
        let view = match self.sample(at) {
            Ok(view) => view,
            Err(_) => return Response::error(503, "source_unavailable"),
        };
        let settings = self.settings();
        match route {
            Route::Status => Response::data("application/json", serde_json::to_vec(&json!({"version":1,"fixture":self.fixture.is_some(),"view":public_view(&view),"settings":display_settings(&settings)})).unwrap(), request).freshness(&view),
            Route::Frame { theme, task, size } => {
                let render_start = Instant::now();
                let theme = theme.as_deref().unwrap_or_else(|| settings["android_theme"].as_str().filter(|value| common::ANDROID_THEMES.contains(value)).unwrap_or("auto"));
                let elapsed = self.fixture.as_ref().map(|fixture| common::number(&fixture["elapsed"], 0.)).unwrap_or_else(|| self.start.elapsed().as_secs_f64());
                let layout = settings["android_layout"].as_str().filter(|layout| common::ANDROID_LAYOUTS.contains(layout)).unwrap_or("single");
                let geometry = layout_geometry(layout, size);
                let mut slots = match slot_views(&view, theme, task, geometry.len(), elapsed, &settings) {
                    Ok(slots) => slots,
                    Err(_) => return Response::error(400, "task_unavailable"),
                };
                let phase = self.fixture.as_ref().map(|fixture| common::number(&fixture["phase"], 0.)).unwrap_or_else(|| elapsed.rem_euclid(render::dot_period_seconds()) / render::dot_period_seconds());
                if self.fixture.is_none() {
                    for (index, slot) in slots.iter_mut().enumerate() {
                        slot["now"] = json!(at);
                        slot["_animation_seconds"] = json!(0.);
                        if self.presentations[index].prepare(&self.root, slot, elapsed).is_err() {
                            return Response::error(503, "render_unavailable");
                        }
                    }
                }
                let local_dots = request.headers.get("x-agent-local-dots").is_some_and(|v| v == "1");
                let local_animations = local_dots && request.headers.get("x-agent-local-animations").is_some_and(|v| v == "1");
                for slot in &mut slots {
                    slot["_local_animations"] = json!(local_animations);
                }
                let compose = |local_dots: bool| -> Result<ComposedFrame> {
                    let render = if local_dots {
                        render::render_small_local_dots
                    } else {
                        render::render_small_native
                    };
                    let mut canvas = RgbImage::from_pixel(size, size, Rgb([0, 0, 0]));
                    let mut deliveries = vec![];
                    let mut metadata = vec![];
                    for (index, (slot, &rect)) in slots.iter().zip(&geometry).enumerate() {
                        let panel = render(&self.root, slot, &settings, elapsed, phase, rect.size)?;
                        image::imageops::overlay(&mut canvas, &panel.image, rect.x.into(), rect.y.into());
                        let mut entry = slot_metadata(&panel, slot, rect);
                        if local_dots {
                            for key in ["dots", "sky", "pet", "text"] {
                                if let Some(spec) = panel.meta.get(key) {
                                    entry[key] = spec.clone();
                                }
                            }
                            // The clock and task timers change at most once per second.
                            // Keep fast polling for continuously animated server pixels.
                            if settings["animation"] != false
                                && ((matches!(common::string(&panel.meta["theme"]), "sky" | "pet")
                                    && entry["sky"].is_null() && entry["pet"].is_null())
                                    || (panel.meta["text_complete"] == false && entry["text"].is_null()))
                            {
                                entry["animated"] = json!(true);
                            }
                        }
                        metadata.push(entry);
                        if self.fixture.is_none() {
                            deliveries.push((index, FrameDelivery::new(panel, slot)));
                        }
                    }
                    Ok(ComposedFrame {
                        canvas,
                        metadata: frame_metadata(layout, size, metadata, local_dots, local_dots && local_animations),
                        deliveries,
                    })
                };
                // A base without an unambiguous overlay description is incomplete.
                // Retry the same prepared pages, never advancing the pagers twice.
                let frame = match compose(local_dots).and_then(|frame| {
                    if local_dots && frame.metadata.is_none() {
                        compose(false)
                    } else {
                        Ok(frame)
                    }
                }) {
                    Ok(frame) => frame,
                    Err(_) => return Response::error(503, "render_unavailable"),
                };
                let mut response = match self.image_response(&frame.canvas, request) {
                    Ok(response) => response.freshness(&view),
                    Err(_) => return Response::error(503, "render_unavailable"),
                };
                response.deliveries = frame.deliveries;
                response.render_ms = Some(render_start.elapsed().as_secs_f64() * 1000.);
                // Even a pixel-identical 304 can represent a different task.
                response.frame_metadata = frame.metadata;
                response
            }
            Route::Health | Route::Settings | Route::Approvals | Route::ApprovalDecision(_) => unreachable!(),
        }
    }
}

pub fn run(args: impl IntoIterator<Item = String>) -> Result<()> {
    let options = Options::parse(args)?;
    let fixture = if let Some(path) = &options.fixture {
        let mut bytes = Vec::new();
        File::open(path)
            .context("Unable to open fixture")?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 1024 * 1024, "Fixture too large");
        let fixture: Value = serde_json::from_slice(&bytes).context("Invalid fixture JSON")?;
        ensure!(
            fixture["view"].is_object() && fixture["settings"].is_object(),
            "Fixture needs view and settings objects"
        );
        Some(fixture)
    } else {
        None
    };
    let listener = TcpListener::bind(options.bind).context("Unable to bind Android bridge")?;
    let token = token(&options.token_file)?;
    let approvals = if fixture.is_none() {
        match approvals::Broker::start(&options.root) {
            Ok(broker) => Some(broker),
            Err(_) => {
                eprintln!("{}", json!({"ok":false,"event":"approvals_unavailable"}));
                None
            }
        }
    } else {
        None
    };
    let bridge = Bridge {
        collector: Collector::new(&options.root),
        root: options.root,
        idle_timer: SmallIdleTimer::default(),
        start: Instant::now(),
        token,
        fixture,
        presentations: (0..4).map(|_| Presentation::default()).collect(),
        sample: None,
        encoded_frame: None,
        approvals,
    };
    println!(
        "{}",
        json!({"ok":true,"event":"listening","address":listener.local_addr()?.to_string(),"version":1,"fixture":bridge.fixture.is_some()})
    );
    if options.managed {
        return wireless::run(listener, bridge);
    }
    serve_http(listener, &std::sync::Mutex::new(bridge));
    Ok(())
}

fn serve_http(listener: TcpListener, bridge: &std::sync::Mutex<Bridge>) {
    let token = bridge.lock().unwrap().token.clone();
    for stream in listener.incoming().flatten() {
        let Ok(mut stream) = Socket::new(stream) else {
            continue;
        };
        let request = read_request(&mut stream, &token);
        let mut bridge = bridge.lock().unwrap();
        let response = match request {
            Ok(request) => bridge.handle(&request),
            Err(_) => Response::error(400, "invalid_request"),
        };
        bridge.send(response, &mut stream);
    }
}

impl Bridge {
    fn send(&mut self, response: Response, stream: &mut impl Write) {
        if let Ok(deliveries) = response.write(stream) {
            let elapsed = self.start.elapsed().as_secs_f64();
            for (index, delivery) in deliveries {
                self.presentations[index].transmitted(&delivery, elapsed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(target: &str, bearer: Option<&str>) -> Request {
        let mut headers = BTreeMap::new();
        if let Some(token) = bearer {
            headers.insert("authorization".into(), format!("Bearer {token}"));
        }
        Request {
            method: "GET".into(),
            target: target.into(),
            headers,
            body: vec![],
        }
    }

    fn settings_post(values: Value, bearer: Option<&str>) -> Request {
        let mut request = request("/v1/settings", bearer);
        request.method = "POST".into();
        request.body = serde_json::to_vec(&values).unwrap();
        request
            .headers
            .insert("content-length".into(), request.body.len().to_string());
        request.headers.insert(
            "content-type".into(),
            "application/json; charset=utf-8".into(),
        );
        request
    }

    fn approval_post(id: &str, values: Value, bearer: Option<&str>) -> Request {
        let mut request = settings_post(values, bearer);
        request.target = format!("/v1/approvals/{id}");
        request
    }

    fn test_bridge(root: &Path, fixture: Option<Value>) -> Bridge {
        Bridge {
            root: root.into(),
            collector: Collector::new(root),
            idle_timer: SmallIdleTimer::default(),
            start: Instant::now(),
            token: "secret".into(),
            fixture,
            presentations: (0..4).map(|_| Presentation::default()).collect(),
            sample: None,
            encoded_frame: None,
            approvals: None,
        }
    }

    #[test]
    fn rejects_ambiguous_headers_bodies_and_unbounded_input() {
        assert!(parse_headers(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n").is_ok());
        for headers in [
            "GET /health HTTP/1.1\r\nAuthorization: Bearer a\r\nauthorization: Bearer b\r\n\r\n",
            "GET /health HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
            "GET /health HTTP/1.1\r\nContent-Length: 1\r\n\r\n",
            "GET /health HTTP/1.1\r\nX-Header: value\nInjected: yes\r\n\r\n",
        ] {
            assert!(parse_headers(headers.as_bytes()).is_err());
        }
        assert!(parse_headers(
            format!(
                "GET /health HTTP/1.1\r\nX: {}\r\n\r\n",
                "a".repeat(MAX_HEADERS)
            )
            .as_bytes()
        )
        .is_err());
    }

    #[test]
    fn authentication_is_required_before_collecting_any_private_data() {
        let dir = tempfile::tempdir().unwrap();
        let mut bridge = Bridge {
            root: dir.path().into(),
            collector: Collector::new(dir.path()),
            idle_timer: SmallIdleTimer::default(),
            start: Instant::now(),
            token: "secret".into(),
            fixture: None,
            presentations: (0..4).map(|_| Presentation::default()).collect(),
            sample: None,
            encoded_frame: None,
            approvals: None,
        };
        assert_eq!(bridge.handle(&request("/health", None)).code, 200);
        assert_eq!(bridge.handle(&request("/v1/status", None)).code, 401);
        assert_eq!(
            bridge.handle(&request("/v1/frame", Some("wrong!"))).code,
            401
        );
        assert!(authorized(&request("/v1/status", Some("secret")), "secret"));
        let mut post = request("/v1/status", Some("secret"));
        post.method = "POST".into();
        assert_eq!(bridge.handle(&post).code, 405);
        assert!(!dir.path().join("runtime").exists());
    }

    #[test]
    fn routes_reject_retired_themes_unknown_parameters_and_bad_task_indexes() {
        assert_eq!(
            route("/v1/frame").unwrap(),
            Some(Route::Frame {
                theme: None,
                task: None,
                size: 720,
            })
        );
        assert_eq!(
            route("/v1/frame?theme=pet&task=5").unwrap(),
            Some(Route::Frame {
                theme: Some("pet".into()),
                task: Some(5),
                size: 720,
            })
        );
        for target in [
            "/v1/frame?theme=matrix",
            "/v1/frame?theme=clock&theme=sky",
            "/v1/frame?task=-1",
            "/v1/frame?task=6",
            "/v1/frame?path=../runtime",
            "/v1/frame?theme=%63lock",
            "/v1/frame?size=239",
            "/v1/frame?size=1441",
            "/v1/frame?size=720&size=240",
        ] {
            assert!(route(target).is_err(), "{target}");
        }
        assert_eq!(route("/runtime/settings.json").unwrap(), None);
    }

    #[test]
    fn public_snapshot_strips_raw_and_nested_private_fields() {
        let view = json!({"mode":"work","payload":{"token":"private"},"unknown":"private","pages":[{"title":"Visible title","session_id":"a","log_path":"private","progress":{"kind":"tools","completed":2,"raw":"private"}}],"stats":{"completed_today":1,"per_source":{"codex":{"completed":1,"seconds":20,"secret":"private"}}},"metrics":{"cpu":null,"memory":44,"history":[{"at":1,"cpu":null,"memory":44,"ticks":"private"}]},"weather":{"city":{"name":"Test city","token":"private"},"current":{"temperature_c":19,"debug":"private"}}});
        let out = public_view(&view);
        assert!(!out.to_string().contains("private"));
        assert_eq!(out["pages"][0]["title"], "Visible title");
        assert!(out["metrics"]["cpu"].is_null());
        assert!(out["pages"][0]["progress"].get("total").is_none());
        assert!(
            display_settings(&json!({"idle_theme":"clock","token":"private"}))
                .get("token")
                .is_none()
        );
    }

    #[test]
    fn pending_request_cannot_be_hidden_by_task_or_theme_selection() {
        let view = json!({"mode":"work","holding_request":true,"pages":[{"state":"question","session_id":"a","detail_id":"question-2"},{"state":"working","session_id":"b"}]});
        assert_eq!(frame_view(&view, "clock", Some(1)).unwrap(), view);
        assert_eq!(frame_view(&view, "auto", Some(1)).unwrap(), view);
        let mut free = view.clone();
        free["holding_request"] = json!(false);
        assert_eq!(
            frame_view(&free, "auto", Some(1)).unwrap()["pages"],
            json!([view["pages"][1]])
        );
        assert_eq!(frame_view(&free, "sky", None).unwrap()["mode"], "idle");
        assert!(frame_view(&free, "auto", Some(5)).is_err());
    }

    #[test]
    fn conditional_requests_keep_etag_without_resending_identical_pixels() {
        let first = Response::data("image/png", b"pixels".to_vec(), &request("/v1/frame", None));
        let mut next = request("/v1/frame", None);
        next.headers
            .insert("if-none-match".into(), first.etag.clone().unwrap());
        let result = Response::data("image/png", b"pixels".to_vec(), &next);
        assert_eq!(result.code, 304);
        assert!(result.body.is_empty());
        assert_eq!(result.etag, first.etag);
        assert_eq!(
            Response::data("image/png", b"changed".to_vec(), &next).code,
            200
        );
    }

    #[test]
    fn settings_endpoint_authenticates_before_mutation_and_does_not_collect() {
        let root = tempfile::tempdir().unwrap();
        let mut bridge = test_bridge(root.path(), None);
        let initial = bridge.handle(&request("/v1/settings", Some("secret")));
        assert_eq!(initial.code, 200);
        let defaults: Value = serde_json::from_slice(&initial.body).unwrap();
        assert_eq!(defaults["settings"]["android_orientation"], "auto");
        assert!(!root.path().join("runtime").exists());
        let patch = json!({"android_orientation":"portrait","android_brightness":60});
        assert_eq!(bridge.handle(&settings_post(patch.clone(), None)).code, 401);
        assert_eq!(
            bridge
                .handle(&settings_post(patch.clone(), Some("wrong")))
                .code,
            401
        );
        assert!(!root.path().join("runtime").exists());
        let saved = bridge.handle(&settings_post(patch, Some("secret")));
        assert_eq!(saved.code, 200);
        let settings: Value = serde_json::from_slice(&saved.body).unwrap();
        assert_eq!(settings["settings"]["android_orientation"], "portrait");
        assert_eq!(settings["settings"]["brightness"], 191);
        assert!(!root.path().join("runtime/rust-collector.json").exists());
        let path = root.path().join("runtime/settings.json");
        let before = fs::read(&path).unwrap();
        assert_eq!(
            bridge
                .handle(&settings_post(json!({"device":"smalltv"}), Some("secret")))
                .code,
            400
        );
        let mut wrong_type =
            settings_post(json!({"android_orientation":"landscape"}), Some("secret"));
        wrong_type
            .headers
            .insert("content-type".into(), "text/plain".into());
        assert_eq!(bridge.handle(&wrong_type).code, 415);
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn fixture_settings_are_readable_but_never_writable() {
        let root = tempfile::tempdir().unwrap();
        let mut bridge = test_bridge(
            root.path(),
            Some(json!({"view":{},"settings":{"android_orientation":"landscape"}})),
        );
        let response = bridge.handle(&request("/v1/settings", Some("secret")));
        assert_eq!(response.code, 200);
        let settings: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(settings["fixture"], true);
        assert_eq!(settings["settings"]["android_orientation"], "landscape");
        assert_eq!(
            bridge
                .handle(&settings_post(
                    json!({"android_orientation":"portrait"}),
                    Some("secret")
                ))
                .code,
            403
        );
        assert_eq!(
            bridge
                .handle(&settings_post(
                    json!({"android_orientation":"portrait"}),
                    None
                ))
                .code,
            401
        );
        assert!(!root.path().join("runtime").exists());
    }

    #[test]
    fn approval_endpoints_require_authentication_and_an_active_unmodified_hook_request() {
        use std::os::unix::net::UnixStream;
        let root = tempfile::Builder::new()
            .prefix("agent-screen-http-approval-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut bridge = test_bridge(root.path(), None);
        assert_eq!(
            bridge
                .handle(&request("/v1/approvals", Some("secret")))
                .code,
            503
        );
        bridge.approvals = Some(approvals::Broker::start(root.path()).unwrap());
        assert_eq!(
            bridge
                .handle(&request("/v1/approvals", Some("secret")))
                .code,
            200
        );
        let payload=serde_json::to_vec(&json!({"hook_event_name":"PermissionRequest","session_id":"synthetic-session","tool_name":"Bash","tool_input":{"command":"synthetic transport only"}})).unwrap();
        let mut hook =
            UnixStream::connect(root.path().join("runtime/android-approvals.sock")).unwrap();
        hook.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        hook.write_all(&(payload.len() as u32).to_be_bytes())
            .unwrap();
        hook.write_all(&payload).unwrap();
        hook.write_all(b"H").unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let id = loop {
            let listed = bridge.approvals.as_ref().unwrap().list();
            if let Some(id) = listed["requests"][0]["id"].as_str() {
                break id.to_owned();
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(bridge.handle(&request("/v1/approvals", None)).code, 401);
        assert_eq!(
            bridge
                .handle(&approval_post(&id, json!({"decision":"allow"}), None))
                .code,
            401
        );
        assert_eq!(
            bridge.approvals.as_ref().unwrap().list()["requests"][0]["status"],
            "pending"
        );
        assert_eq!(
            bridge
                .handle(&approval_post(
                    &id,
                    json!({"decision":"allow","tool_input":{"command":"changed"}}),
                    Some("secret")
                ))
                .code,
            400
        );
        assert_eq!(
            bridge
                .handle(&request(&format!("/v1/approvals/{id}"), Some("secret")))
                .code,
            405
        );
        assert_eq!(
            bridge
                .handle(&approval_post(
                    &"0".repeat(32),
                    json!({"decision":"allow"}),
                    Some("secret")
                ))
                .code,
            404
        );
        let accepted = bridge.handle(&approval_post(
            &id,
            json!({"decision":"allow"}),
            Some("secret"),
        ));
        assert_eq!(accepted.code, 200);
        let body: Value = serde_json::from_slice(&accepted.body).unwrap();
        assert_eq!(body["status"], "submitted");
        assert_eq!(
            bridge
                .handle(&approval_post(
                    &id,
                    json!({"decision":"deny"}),
                    Some("secret")
                ))
                .code,
            409
        );
        let mut command = [0u8; 1];
        assert_eq!(hook.read(&mut command).unwrap(), 1);
        assert_eq!(command[0], b'A');
        hook.write_all(b"K").unwrap();
    }

    #[test]
    fn fixture_never_lists_or_decides_real_approvals_and_ids_cannot_escape_the_route() {
        let root = tempfile::tempdir().unwrap();
        let mut bridge = test_bridge(root.path(), Some(json!({"view":{},"settings":{}})));
        let listed = bridge.handle(&request("/v1/approvals", Some("secret")));
        assert_eq!(listed.code, 200);
        assert!(
            serde_json::from_slice::<Value>(&listed.body).unwrap()["requests"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            bridge
                .handle(&approval_post(
                    &"a".repeat(32),
                    json!({"decision":"allow"}),
                    Some("secret")
                ))
                .code,
            403
        );
        for target in [
            "/v1/approvals/../settings",
            "/v1/approvals/",
            "/v1/approvals/abc?decision=allow",
            "/v1/approvals/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            assert!(approval_target(target).is_none());
            assert_eq!(route(target).unwrap(), None);
        }
        let mut codex = approval_post(&"a".repeat(32), json!({"decision":"allow"}), Some("secret"));
        codex.target = "/v1/codex/approve".into();
        assert_eq!(bridge.handle(&codex).code, 405);
        assert!(!root.path().join("runtime").exists());
    }

    #[test]
    fn settings_wire_reader_bounds_body_and_rejects_unauthorized_without_waiting_for_it() {
        for invalid in [
            "POST /v1/settings HTTP/1.1\r\nContent-Length: 4097\r\n\r\n",
            "POST /v1/settings HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 3\r\n\r\n",
            "POST /v1/settings HTTP/1.1\r\nContent-Length: +2\r\n\r\n",
            "POST /v1/settings HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        ] {
            assert!(parse_headers(invalid.as_bytes()).is_err());
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        let body = br#"{"android_orientation":"landscape"}"#;
        write!(client, "POST /v1/settings HTTP/1.1\r\nAuthorization: Bearer secret\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
        client.write_all(&body[..5]).unwrap();
        client.write_all(&body[5..]).unwrap();
        let parsed = read_request(&mut server, "secret").unwrap();
        assert_eq!(parsed.body, body);
        assert!(json_content_type(&parsed));
        let mut unauthorized = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        unauthorized.write_all(b"POST /v1/settings HTTP/1.1\r\nContent-Length: 4096\r\nContent-Type: application/json\r\n\r\n").unwrap();
        let start = Instant::now();
        let parsed = read_request(&mut server, "secret").unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(parsed.body.is_empty());
        assert!(!authorized(&parsed, "secret"));
    }

    #[test]
    fn omitted_frame_theme_follows_shared_setting_and_explicit_auto_overrides_it() {
        let root = tempfile::tempdir().unwrap();
        let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("fonts");
        std::os::unix::fs::symlink(assets, root.path().join("fonts")).unwrap();
        let mut bridge = test_bridge(
            root.path(),
            Some(
                json!({"view":{"mode":"work","now":1794137640.,"pages":[{"source":"codex","session_id":"fixture","state":"working","title":"Shared theme fixture"}]},"settings":{"android_theme":"clock","animation":false}}),
            ),
        );
        let shared = bridge.handle(&request("/v1/frame", Some("secret")));
        let clock = bridge.handle(&request("/v1/frame?theme=clock", Some("secret")));
        let automatic = bridge.handle(&request("/v1/frame?theme=auto", Some("secret")));
        assert_eq!(shared.code, 200);
        assert_eq!(clock.code, 200);
        assert_eq!(automatic.code, 200);
        assert_eq!(shared.body, clock.body);
        assert_ne!(shared.body, automatic.body);
    }

    #[test]
    fn pairing_token_is_random_persistent_private_and_rejects_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("android/bridge-token");
        let first = token(&path).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(token(&path).unwrap(), first);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_ne!(token(&dir.path().join("second")).unwrap(), first);
        let linked = dir.path().join("linked");
        std::os::unix::fs::symlink(&path, &linked).unwrap();
        assert!(token(&linked).is_err());
    }

    #[test]
    fn fixture_status_never_collects_sources_or_reads_live_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut bridge = Bridge {
            root: dir.path().into(),
            collector: Collector::new(dir.path()),
            idle_timer: SmallIdleTimer::default(),
            start: Instant::now(),
            token: "secret".into(),
            fixture: Some(
                json!({"view":{"mode":"idle","source_fresh":false,"statistics_live":false,"pages":[]},"settings":{"idle_theme":"sky"}}),
            ),
            presentations: (0..4).map(|_| Presentation::default()).collect(),
            sample: None,
            encoded_frame: None,
            approvals: None,
        };
        let response = bridge.handle(&request("/v1/status", Some("secret")));
        assert_eq!(response.code, 200);
        assert_eq!(response.source_fresh, Some(false));
        let data: Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(data["fixture"], true);
        assert_eq!(data["settings"]["idle_theme"], "sky");
        assert!(!dir.path().join("runtime").exists());
    }

    #[test]
    fn long_request_details_advance_after_transmission_and_new_question_resets() {
        let root = tempfile::tempdir().unwrap();
        let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("fonts");
        std::os::unix::fs::symlink(assets, root.path().join("fonts")).unwrap();
        let mut source = json!({"mode":"work","holding_request":true,"now":1794137640.,"pages":[{"source":"codex","session_id":"synthetic-question","state":"question","title":"检查掌机连接","detail_kind":"question","detail_id":"question-1","detail":"请检查长问题正文是否能够完整显示，并在翻页时保留当前请求。".repeat(8)}]});
        let mut presentation = Presentation::default();
        let draw = |presentation: &mut Presentation, source: &Value, at: f64| {
            let mut view = source.clone();
            presentation.prepare(root.path(), &mut view, at).unwrap();
            let panel =
                render::render_small(root.path(), &view, &json!({"animation":false}), at, 0.)
                    .unwrap();
            (view, panel)
        };
        let (_, first) = draw(&mut presentation, &source, 0.);
        assert_eq!(first.meta["detail_page"], 0);
        let (waiting, still_brand) = draw(&mut presentation, &source, 60.);
        assert_eq!(
            still_brand.meta["detail_page"], 0,
            "An unsent response cannot start the reading timer"
        );
        presentation.transmitted(&FrameDelivery::new(still_brand, &waiting), 60.);
        assert_eq!(
            draw(&mut presentation, &source, 62.4).1.meta["detail_page"],
            0
        );
        let (shown, body) = draw(&mut presentation, &source, 62.5);
        assert_eq!(body.meta["detail_page"], 1);
        assert_ne!(
            body.image, first.image,
            "The real request body must replace the short state label"
        );
        assert_eq!(body.meta["detail"], source["pages"][0]["detail"]);
        presentation.transmitted(&FrameDelivery::new(body, &shown), 62.5);
        assert_eq!(
            draw(&mut presentation, &source, 68.).1.meta["detail_page"],
            2
        );
        source["pages"][0]["detail_id"] = json!("question-2");
        source["pages"][0]["detail"] = json!("同一任务的下一道问题，应从第一页重新显示。");
        let (next, panel) = draw(&mut presentation, &source, 68.1);
        assert_eq!(next["holding_request"], true);
        assert_eq!(panel.meta["detail_page"], 0);
        assert_eq!(panel.meta["detail_id"], "question-2");
    }

    #[test]
    fn title_reading_time_only_starts_for_the_transmitted_task() {
        let root = tempfile::tempdir().unwrap();
        let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("fonts");
        std::os::unix::fs::symlink(assets, root.path().join("fonts")).unwrap();
        let source = json!({"mode":"work","now":1794137640.,"pages":[{"source":"codex","session_id":"a","state":"working","title":"第一个任务需要跨页显示完整中文标题".repeat(5)},{"source":"codex","session_id":"b","state":"working","title":"第二个任务尚未出现在屏幕上".repeat(5)}]});
        let mut presentation = Presentation::default();
        let mut view = source.clone();
        presentation.prepare(root.path(), &mut view, 0.).unwrap();
        let panel =
            render::render_small(root.path(), &view, &json!({"animation":false}), 0., 0.).unwrap();
        presentation.transmitted(&FrameDelivery::new(panel, &view), 0.);
        let mut later = source;
        presentation.prepare(root.path(), &mut later, 61.).unwrap();
        assert_eq!(later["pages"][0]["title_page"], 1);
        assert_eq!(later["pages"][1]["title_page"], 0);
    }

    #[test]
    fn layouts_fit_the_requested_canvas_without_upscaling_small_frames() {
        for size in [240, 720, 1440] {
            for (layout, count) in [
                ("single", 1),
                ("dual", 2),
                ("triple", 3),
                ("strip", 4),
                ("quad", 4),
            ] {
                let slots = layout_geometry(layout, size);
                assert_eq!(slots.len(), count);
                for slot in &slots {
                    assert!(slot.size >= 60);
                    assert!(slot.x + slot.size <= size && slot.y + slot.size <= size);
                }
                if layout == "quad" {
                    assert_eq!(
                        slots[3],
                        SlotGeometry {
                            x: size / 2,
                            y: size / 2,
                            size: size / 2
                        }
                    );
                } else {
                    assert_eq!(slots[0].size, size / count as u32);
                    assert_eq!(slots[0].y, (size - slots[0].size) / 2);
                }
            }
        }
    }

    #[test]
    fn pinned_request_stays_first_while_other_real_tasks_rotate_without_duplicates() {
        let pending = json!({"source":"codex","session_id":"request","state":"question","title":"待处理问题","detail_kind":"question","detail":"第二个问题仍需处理","detail_id":"q2"});
        let mut sessions = vec![
            json!({"source":"codex","id":"request","state":"question","title":"待处理问题","detail_kind":"question","detail":"第二个问题仍需处理","detail_id":"q2"}),
        ];
        for i in 1..6 {
            sessions.push(json!({"source":"codex","id":format!("real-{i}"),"state":"working","title":format!("真实任务 {i}"),"private_path":"never expose"}));
        }
        let view = compact_sample(
            json!({"mode":"work","holding_request":true,"source_fresh":true,"pages":[pending],"stats":{"completed_today":3},"payload":{"sessions":sessions,"secret":"never expose"}}),
        );
        assert!(view.get("payload").is_none());
        assert!(!view.to_string().contains("never expose"));
        assert!(public_view(&view).get("_android_tasks").is_none());
        let mut seen = std::collections::BTreeSet::new();
        for elapsed in [0., 31., 62.] {
            let slots = slot_views(
                &view,
                "auto",
                Some(5),
                4,
                elapsed,
                &common::default_settings(),
            )
            .unwrap();
            assert_eq!(slots[0]["pages"][0]["session_id"], "request");
            assert_eq!(slots[0]["pages"][0]["detail_id"], "q2");
            let mut this_frame = std::collections::BTreeSet::new();
            for slot in slots {
                assert_eq!(slot["stats"]["completed_today"], 3);
                let identity = task_identity(&slot["pages"][0]);
                assert!(this_frame.insert(identity.clone()));
                seen.insert(identity);
            }
        }
        assert_eq!(seen.len(), 6, "Every real task must reach an unpinned slot");
    }

    #[test]
    fn empty_slots_use_distinct_standby_scenes_and_cannot_cover_a_request() {
        let settings = common::default_settings();
        let source = json!({"mode":"work","holding_request":false,"pages":[{"source":"codex","session_id":"a","state":"working"}]});
        let slots = slot_views(&source, "auto", None, 4, 0., &settings).unwrap();
        assert_eq!(slots[0]["mode"], "work");
        assert_eq!(slots[1]["idle_theme"], "clock");
        assert_eq!(slots[2]["idle_theme"], "system");
        assert_eq!(slots[3]["idle_theme"], "sky");
        let manual = slot_views(&source, "sky", None, 4, 0., &settings).unwrap();
        assert_eq!(
            manual
                .iter()
                .map(|v| v["idle_theme"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["sky", "clock", "system", "pet"]
        );
        let mut pinned = source;
        pinned["holding_request"] = json!(true);
        pinned["pages"][0]["state"] = json!("approval");
        let selected = slot_views(&pinned, "sky", Some(5), 4, 80., &settings).unwrap();
        assert_eq!(selected[0]["pages"][0]["state"], "approval");
        assert_eq!(selected[1]["idle_theme"], "sky");
    }

    #[test]
    fn every_layout_returns_native_720_png_and_pixel_etags_reuse_identical_frames() {
        let root = tempfile::tempdir().unwrap();
        let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("fonts");
        std::os::unix::fs::symlink(assets, root.path().join("fonts")).unwrap();
        let fixture = json!({"view":{"mode":"work","now":1794137640.,"pages":[{"source":"codex","session_id":"fixture","state":"working","title":"原生分辨率中文标题"}]},"settings":{"animation":false}});
        let mut bridge = test_bridge(root.path(), Some(fixture));
        for layout in common::ANDROID_LAYOUTS {
            bridge.fixture.as_mut().unwrap()["settings"]["android_layout"] = json!(layout);
            let response = bridge.handle(&request("/v1/frame", Some("secret")));
            assert_eq!(response.code, 200, "{layout}");
            let image = image::load_from_memory(&response.body).unwrap().to_rgb8();
            assert_eq!((image.width(), image.height()), (720, 720));
            assert!(response.render_ms.is_some());
            let metadata: Value =
                serde_json::from_str(response.frame_metadata.as_ref().unwrap()).unwrap();
            assert_eq!(metadata["v"], 1);
            assert_eq!(metadata["layout"], *layout);
            assert_eq!(metadata["size"], 720);
            let geometry = layout_geometry(layout, 720);
            assert_eq!(metadata["slots"].as_array().unwrap().len(), geometry.len());
            for (slot, rect) in metadata["slots"].as_array().unwrap().iter().zip(geometry) {
                assert_eq!(slot["x"], rect.x);
                assert_eq!(slot["y"], rect.y);
                assert_eq!(slot["w"], rect.size);
                assert_eq!(slot["h"], rect.size);
            }
            if ["dual", "triple", "strip"].contains(layout) {
                assert_eq!(image.get_pixel(0, 0), &Rgb([0, 0, 0]));
            }
            let mut cached = request("/v1/frame", Some("secret"));
            cached
                .headers
                .insert("if-none-match".into(), response.etag.unwrap());
            let same = bridge.handle(&cached);
            assert_eq!(same.code, 304);
            assert!(same.body.is_empty());
            assert_eq!(same.frame_metadata, response.frame_metadata);
        }
        bridge.fixture.as_mut().unwrap()["settings"]["android_layout"] = json!("strip");
        let minimum = bridge.handle(&request("/v1/frame?size=240", Some("secret")));
        assert_eq!(minimum.code, 200);
        assert_eq!(image::load_from_memory(&minimum.body).unwrap().width(), 240);
    }

    #[test]
    fn slot_identity_survives_state_title_and_position_changes_without_disclosing_text() {
        let mut panel = common::Panel {
            name: "fixture".into(),
            image: RgbImage::new(1, 1),
            meta: json!({"theme":"classic","source":"codex","session_id":"private-session","state":"working","title":"private-title","transition_key":"private-transition-one"}),
        };
        let view = json!({"mode":"work"});
        let first = slot_metadata(
            &panel,
            &view,
            SlotGeometry {
                x: 0,
                y: 0,
                size: 360,
            },
        );
        panel.meta["state"] = json!("done");
        panel.meta["title"] = json!("private-new-title");
        panel.meta["transition_key"] = json!("private-transition-two");
        let moved = slot_metadata(
            &panel,
            &view,
            SlotGeometry {
                x: 360,
                y: 360,
                size: 360,
            },
        );
        assert_eq!(first["id"], moved["id"]);
        assert_ne!(first["content_id"], moved["content_id"]);
        assert_eq!(moved["state"], "done");
        assert_eq!(moved["x"], 360);
        assert!(moved["request_id"].is_null());
        assert!(!first.to_string().contains("private"));
        assert!(!moved.to_string().contains("private"));
        panel.meta["source"] = json!("claude");
        assert_ne!(
            slot_metadata(
                &panel,
                &view,
                SlotGeometry {
                    x: 0,
                    y: 0,
                    size: 360
                }
            )["id"],
            first["id"]
        );
        assert!(
            frame_metadata("dual", 720, vec![first.clone(), first], true, true).is_none(),
            "Ambiguous identities must fall back to the complete bitmap"
        );
    }

    #[test]
    fn request_metadata_tracks_each_question_but_never_exposes_request_text() {
        let mut panel = common::Panel {
            name: "fixture".into(),
            image: RgbImage::new(1, 1),
            meta: json!({"theme":"classic","source":"codex","session_id":"private-session","state":"approval","detail_id":"private-request-1","detail_kind":"approval","detail":"private permission reason","transition_key":"first"}),
        };
        let view = json!({"mode":"work"});
        let geometry = SlotGeometry {
            x: 0,
            y: 0,
            size: 720,
        };
        let first = slot_metadata(&panel, &view, geometry);
        assert!(first["request_id"].as_str().unwrap().starts_with("r:"));
        panel.meta["detail"] = json!("private corrected reason for the same request");
        assert_eq!(
            slot_metadata(&panel, &view, geometry)["request_id"],
            first["request_id"]
        );
        panel.meta["detail_id"] = json!("private-request-2");
        let second = slot_metadata(&panel, &view, geometry);
        assert_eq!(first["id"], second["id"]);
        assert_ne!(first["request_id"], second["request_id"]);
        panel.meta["state"] = json!("question");
        panel.meta["detail_id"] = Value::Null;
        let fallback = slot_metadata(&panel, &view, geometry);
        panel.meta["detail"] = json!("private next question without upstream id");
        let next = slot_metadata(&panel, &view, geometry);
        assert_ne!(fallback["request_id"], next["request_id"]);
        assert!(!next.to_string().contains("private"));
        panel.meta["state"] = json!("working");
        assert!(slot_metadata(&panel, &view, geometry)["request_id"].is_null());
    }

    #[test]
    fn pixel_identical_replacement_returns_new_slot_metadata_even_on_304() {
        let root = tempfile::tempdir().unwrap();
        let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("fonts");
        std::os::unix::fs::symlink(assets, root.path().join("fonts")).unwrap();
        let fixture = json!({"view":{"mode":"work","now":1794137640.,"pages":[{"source":"codex","session_id":"private-a","state":"working","title":"private title"}]},"settings":{"animation":false}});
        let mut bridge = test_bridge(root.path(), Some(fixture));
        let first = bridge.handle(&request("/v1/frame?size=240", Some("secret")));
        assert_eq!(first.code, 200);
        let old: Value = serde_json::from_str(first.frame_metadata.as_ref().unwrap()).unwrap();
        bridge.fixture.as_mut().unwrap()["view"]["pages"][0]["session_id"] = json!("private-b");
        let mut conditional = request("/v1/frame?size=240", Some("secret"));
        conditional
            .headers
            .insert("if-none-match".into(), first.etag.unwrap());
        let second = bridge.handle(&conditional);
        assert_eq!(second.code, 304);
        assert!(second.body.is_empty());
        let new: Value = serde_json::from_str(second.frame_metadata.as_ref().unwrap()).unwrap();
        assert_ne!(new["slots"][0]["id"], old["slots"][0]["id"]);
        assert!(!second.frame_metadata.unwrap().contains("private"));
    }

    #[test]
    fn continuous_dot_frames_keep_semantic_metadata_and_carousel_uses_visible_task() {
        let root = tempfile::tempdir().unwrap();
        let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("fonts");
        std::os::unix::fs::symlink(assets, root.path().join("fonts")).unwrap();
        let fixture = json!({"view":{"mode":"work","now":1794137640.,"pages":[{"source":"codex","session_id":"a","state":"working","title":"first"},{"source":"codex","session_id":"b","state":"working","title":"second"}]},"settings":{"animation":true},"elapsed":0.,"phase":0.});
        let mut bridge = test_bridge(root.path(), Some(fixture));
        let first = bridge.handle(&request("/v1/frame?size=240", Some("secret")));
        bridge.fixture.as_mut().unwrap()["phase"] = json!(0.4);
        let animated = bridge.handle(&request("/v1/frame?size=240", Some("secret")));
        assert_ne!(first.body, animated.body);
        assert_eq!(first.frame_metadata, animated.frame_metadata);
        bridge.fixture.as_mut().unwrap()["elapsed"] = json!(31.);
        let carousel = bridge.handle(&request("/v1/frame?size=240", Some("secret")));
        let first_meta: Value =
            serde_json::from_str(first.frame_metadata.as_ref().unwrap()).unwrap();
        let next_meta: Value =
            serde_json::from_str(carousel.frame_metadata.as_ref().unwrap()).unwrap();
        assert_ne!(first_meta["slots"][0]["id"], next_meta["slots"][0]["id"]);
        assert_eq!(
            next_meta["slots"][0]["id"],
            opaque_slot_id("t", &json!(["codex", "b"]))
        );
    }

    fn dot_fixture(root: &Path) -> Bridge {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("fonts");
        std::os::unix::fs::symlink(fonts, root.join("fonts")).unwrap();
        test_bridge(
            root,
            Some(json!({
                "view": {"mode":"work","now":1794137640.,"pages":[
                    {"source":"codex","session_id":"private-id","state":"working","title":"private-title"}
                ]},
                "settings":{"animation":true,"color_mode":"custom","custom_color":"#34AE07"},
                "elapsed":0., "phase":0.
            })),
        )
    }

    fn dot_request(size: u32) -> Request {
        let mut r = request(&format!("/v1/frame?size={size}"), Some("secret"));
        r.headers.insert("x-agent-local-dots".into(), "1".into());
        r
    }

    fn header(response: &Response) -> Value {
        let header = response.frame_metadata.as_deref().unwrap();
        assert!(!header.contains("private"));
        serde_json::from_str(header).unwrap()
    }

    #[test]
    fn local_animation_negotiation_is_per_request_and_keeps_static_tiles_intact() {
        let root = tempfile::tempdir().unwrap();
        let mut bridge = dot_fixture(root.path());
        bridge.fixture.as_mut().unwrap()["settings"]["android_layout"] = json!("quad");
        let mut r = dot_request(720);
        r.headers
            .insert("x-agent-local-animations".into(), "1".into());
        let base = bridge.handle(&r);
        let spec = header(&base);
        assert_eq!(spec["local_animations"], true);
        assert!(spec["slots"][0]["text"].is_object());
        assert!(spec["slots"][0]["dots"].is_object());
        assert!(spec["slots"][3]["sky"].is_object());
        assert!(spec["slots"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s.get("animated").is_none()));
        bridge.fixture.as_mut().unwrap()["phase"] = json!(0.37);
        r.headers.insert("if-none-match".into(), base.etag.unwrap());
        let cached = bridge.handle(&r);
        assert_eq!(cached.code, 304);
        assert_eq!(header(&cached), spec);
        r.headers
            .insert("x-agent-local-animations".into(), "2".into());
        let old = header(&bridge.handle(&r));
        assert!(old.get("local_animations").is_none());
        assert_eq!(old["slots"][3]["animated"], true);
        assert!(old["slots"][0].get("text").is_none());
        r.headers
            .insert("x-agent-local-animations".into(), "1".into());
        r.headers.remove("if-none-match");
        bridge.fixture.as_mut().unwrap()["settings"]["animation"] = json!(false);
        let still = bridge.handle(&r);
        let legacy = bridge.handle(&request("/v1/frame?size=720", Some("secret")));
        assert_eq!(still.body, legacy.body);
        for tile in header(&still)["slots"].as_array().unwrap() {
            for layer in ["sky", "pet", "text", "dots", "animated"] {
                assert!(tile.get(layer).is_none());
            }
        }
    }

    #[test]
    fn local_reveal_reserves_reading_time_once_per_transmitted_page() {
        let root = tempfile::tempdir().unwrap();
        let _bridge = dot_fixture(root.path());
        let mut p = Presentation::default();
        let mut view = json!({"mode":"work","holding_request":true,"now":1794137640.,
            "_local_animations":true,"pages":[{"source":"codex","state":"approval",
            "session_id":"synthetic","title":"测试","detail_kind":"approval",
            "detail_id":"check","detail":"等待确认，检查本地动画。".repeat(12)}]});
        p.prepare(root.path(), &mut view, 0.).unwrap();
        let panel = render::render_small_local_dots(
            root.path(),
            &view,
            &json!({"animation":true,"show_title":true}),
            0.,
            0.,
            360,
        )
        .unwrap();
        let duration = panel.meta["reveal_ms"].as_u64().unwrap() as f64 / 1000.;
        assert!(duration > 0.);
        let sent = FrameDelivery::new(panel, &view);
        p.transmitted(&sent, 0.);
        p.transmitted(&sent, 2.);
        p.prepare(root.path(), &mut view, 2.5).unwrap();
        assert_eq!(view["pages"][0]["detail_page"], 0);
        p.prepare(root.path(), &mut view, 2.5 + duration + 0.001)
            .unwrap();
        assert_eq!(view["pages"][0]["detail_page"], 1);
    }

    #[test]
    fn local_dots_change_only_the_sprite_and_keep_304_metadata() {
        let root = tempfile::tempdir().unwrap();
        let mut bridge = dot_fixture(root.path());
        let mut r = dot_request(361);
        let base = bridge.handle(&r);
        let spec = header(&base);
        assert_eq!(spec["local_dots"], true);
        assert_eq!(
            spec["slots"][0]["dots"],
            json!({
                "pattern":"agent_status","fg":[52,174,7],"bg":[14,16,15],"x":229,"y":156,"size":96
            })
        );
        assert!(spec["slots"][0].get("animated").is_none());
        let mut unsupported = dot_request(361);
        unsupported
            .headers
            .insert("x-agent-local-dots".into(), "2".into());
        let full = bridge.handle(&unsupported);
        assert!(header(&full).get("local_dots").is_none());
        assert!(header(&full)["slots"][0].get("dots").is_none());
        assert_ne!(base.etag, full.etag);
        let pixels = image::load_from_memory(&base.body).unwrap().to_rgb8();
        let legacy = image::load_from_memory(&full.body).unwrap().to_rgb8();
        for (x, y, pixel) in pixels.enumerate_pixels() {
            if (229..325).contains(&x) && (156..252).contains(&y) {
                assert_eq!(pixel.0, [14, 16, 15]);
            } else {
                assert_eq!(pixel, legacy.get_pixel(x, y));
            }
        }
        r.headers.insert("if-none-match".into(), base.etag.unwrap());
        bridge.fixture.as_mut().unwrap()["phase"] = json!(0.78);
        let again = bridge.handle(&r);
        assert_eq!(again.code, 304);
        assert_eq!(again.frame_metadata, base.frame_metadata);
        bridge.fixture.as_mut().unwrap()["settings"]["dot_pattern"] = json!("thinking");
        let changed = bridge.handle(&r);
        assert_eq!(changed.code, 304);
        assert!(changed.body.is_empty());
        assert_eq!(header(&changed)["slots"][0]["dots"]["pattern"], "thinking");
        let mut response = Vec::new();
        changed.write(&mut response).unwrap();
        let response = String::from_utf8(response).unwrap();
        assert!(response.contains("Vary: X-Agent-Local-Dots, X-Agent-Local-Animations\r\n"));
        assert!(response.contains("X-Agent-Slots: "));
    }

    #[test]
    fn local_dots_follow_tiles_and_do_not_cover_detail_or_approval_pages() {
        let root = tempfile::tempdir().unwrap();
        let mut bridge = dot_fixture(root.path());
        let fixture = bridge.fixture.as_mut().unwrap();
        fixture["settings"]["android_layout"] = json!("quad");
        fixture["view"]["holding_request"] = json!(true);
        fixture["view"]["pages"] = json!([
            {"source":"codex","session_id":"private-1","state":"approval","detail_id":"private-approval"},
            {"source":"claude","session_id":"private-2","state":"working"},
            {"source":"codex","session_id":"private-3","state":"working","detail_page":1,
             "detail_kind":"step","detail":"private-step","_text_reveal":{"complete":false}},
            {"source":"opencode","session_id":"private-4","state":"working"}
        ]);
        let slots = &header(&bridge.handle(&dot_request(720)))["slots"];
        assert_eq!(slots[0]["state"], "approval");
        assert!(slots[0]["request_id"].is_string());
        assert!(slots[0].get("dots").is_none());
        assert!(slots[2].get("dots").is_none());
        assert_eq!(slots[2]["animated"], true);
        for i in [1, 3] {
            assert_eq!(slots[i]["x"], 360);
            assert_eq!(slots[i]["dots"]["x"], 228);
            assert_eq!(slots[i]["dots"]["y"], 156);
            assert_eq!(slots[i]["dots"]["size"], 96);
        }
    }

    #[test]
    fn local_dots_preserve_other_animations_and_static_mode() {
        let root = tempfile::tempdir().unwrap();
        let mut bridge = dot_fixture(root.path());
        bridge.fixture.as_mut().unwrap()["settings"]["android_layout"] = json!("quad");
        let mixed = header(&bridge.handle(&dot_request(240)));
        assert!(mixed["slots"][0]["dots"].is_object());
        assert_eq!(mixed["slots"][3]["animated"], true); // Sky
        for slot in &mixed["slots"].as_array().unwrap()[1..] {
            assert!(slot.get("dots").is_none());
        }
        bridge.fixture.as_mut().unwrap()["settings"]["animation"] = json!(false);
        let still = bridge.handle(&dot_request(240));
        for slot in header(&still)["slots"].as_array().unwrap() {
            assert!(slot.get("dots").is_none() && slot.get("animated").is_none());
        }
        let legacy = bridge.handle(&request("/v1/frame?size=240", Some("secret")));
        assert_eq!(still.body, legacy.body);
    }
}
