//! Only the Mac app's private control pipe can open a pairing window or
//! authorize a device. The USB token is never accepted on the TLS listener.
use super::*;
use rustls::{
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    ServerConfig, ServerConnection, StreamOwned,
};
use std::{
    io::{self, ErrorKind},
    os::fd::{AsFd, AsRawFd},
    sync::{mpsc, Arc, Mutex},
    thread,
};

const WINDOW: Duration = Duration::from_secs(120);
const COMMIT_TIMEOUT: Duration = Duration::from_secs(10);
type Secret = [u8; TOKEN_BYTES];

fn random() -> Result<Secret> {
    let mut bytes = [0; TOKEN_BYTES];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn load_private(path: &Path) -> Result<Option<Vec<u8>>> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 16384 && meta.permissions().mode() & 0o077 == 0,
        "Invalid wireless state"
    );
    let mut bytes = Vec::new();
    (&mut file).take(16384).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

struct Identity {
    tls: Arc<ServerConfig>,
    pin: Secret,
}

impl Identity {
    fn load(directory: &Path) -> Result<Self> {
        let path = directory.join("wireless-identity.json");
        let identity = if let Some(bytes) = load_private(&path)? {
            serde_json::from_slice(&bytes)?
        } else {
            let key = rcgen::generate_simple_self_signed(vec!["agent-screen.local".to_owned()])?;
            let identity = json!({
                "cert": hex::encode(key.cert.der()),
                "key": hex::encode(key.signing_key.serialize_der()),
            });
            common::write_json(&path, &identity)?;
            identity
        };
        let cert = CertificateDer::from(hex::decode(common::string(&identity["cert"]))?);
        let key = PrivatePkcs8KeyDer::from(hex::decode(common::string(&identity["key"]))?);
        let pin = Sha256::digest(&cert).into();
        let tls = ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key.into())?;
        Ok(Self {
            tls: Arc::new(tls),
            pin,
        })
    }
}

// The APK commits to a fresh high-entropy credential before seeing the Mac's
// random contribution. It reveals the credential only over the pinned channel.
// Neither peer sends the comparison digits over the network.
struct Attempt {
    commitment: Secret,
    salt: Secret,
    started: Instant,
    token: Option<String>,
}
impl Attempt {
    fn reveal(&mut self, token: Secret, pin: Secret) -> Option<String> {
        if self.token.is_some() || Sha256::digest(token)[..] != self.commitment {
            return None;
        }
        self.token = Some(hex::encode(token));
        let digest = Sha256::new()
            .chain_update(self.salt)
            .chain_update(token)
            .chain_update(pin)
            .finalize();
        let number = u32::from_be_bytes(digest[..4].try_into().unwrap()) % 1_000_000;
        Some(format!("{number:06}"))
    }
    fn id(&self) -> String {
        hex::encode(&self.salt[..16])
    }
}

struct Window {
    deadline: Instant,
    attempt: Option<Attempt>,
}

struct Network {
    listener: TcpListener,
    identity: Identity,
    address: SocketAddr,
}

struct Wireless {
    directory: PathBuf,
    token: Option<String>,
    network: Option<Network>,
    window: Option<Window>,
}

impl Wireless {
    fn new(root: &Path) -> Self {
        Self {
            directory: root.join("runtime/android"),
            token: None,
            network: None,
            window: None,
        }
    }

    fn token_path(&self) -> PathBuf {
        self.directory.join("wireless-token")
    }

    fn event(&self, state: &str) -> Value {
        json!({"event":"wireless", "state":state, "paired":self.token.is_some(),
            "address":self.network.as_ref().map(|n| n.address.to_string())})
    }

    fn finish(&mut self, reason: &str) {
        self.window = None;
        if self.token.is_none() {
            self.network = None;
        }
        let mut event = self.event(if self.network.is_some() {
            "ready"
        } else {
            "off"
        });
        event["reason"] = json!(reason);
        println!("{event}");
    }

    fn expire(&mut self, now: Instant) {
        if let Some(window) = &mut self.window {
            if now >= window.deadline {
                self.finish("expired");
            } else if window.attempt.as_ref().is_some_and(|a| {
                a.token.is_none() && now.duration_since(a.started) >= COMMIT_TIMEOUT
            }) {
                window.attempt = None;
            }
        }
    }

    fn start(&mut self, address: SocketAddr, pair: bool) -> Result<(), &'static str> {
        let std::net::IpAddr::V4(ip) = address.ip() else {
            return Err("bind");
        };
        if !(ip.is_loopback() || ip.is_private() || ip.is_link_local()) {
            return Err("bind");
        }
        if self.token.is_none() {
            if let Some(bytes) = load_private(&self.token_path()).map_err(|_| "failed")? {
                let value = String::from_utf8(bytes).map_err(|_| "failed")?;
                if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("failed");
                }
                self.token = Some(value);
            }
        }
        if !pair && self.token.is_none() {
            return Err("unpaired");
        }
        if self
            .network
            .as_ref()
            .is_none_or(|net| net.address != address)
        {
            let listener = TcpListener::bind(address).map_err(|_| "bind")?;
            let address = listener.local_addr().map_err(|_| "bind")?;
            listener.set_nonblocking(true).map_err(|_| "bind")?;
            let identity = Identity::load(&self.directory).map_err(|_| "failed")?;
            self.network = Some(Network {
                listener,
                identity,
                address,
            });
        }
        self.window = pair.then(|| Window {
            deadline: Instant::now() + WINDOW,
            attempt: None,
        });
        println!("{}", self.event(if pair { "pairing" } else { "ready" }));
        Ok(())
    }

    fn command(&mut self, input: &Value) -> Result<(), &'static str> {
        match common::string(&input["command"]) {
            action @ ("wireless-start" | "wireless-pair") => {
                let address = common::string(&input["address"])
                    .parse()
                    .map_err(|_| "bind")?;
                self.start(address, action == "wireless-pair")?;
            }
            "wireless-approve" => {
                let token = self
                    .window
                    .as_ref()
                    .and_then(|w| w.attempt.as_ref())
                    .filter(|a| a.id() == common::string(&input["id"]))
                    .and_then(|a| a.token.as_ref())
                    .ok_or("expired")?;
                common::write_atomic(&self.token_path(), token.as_bytes()).map_err(|_| "failed")?;
                self.token = Some(token.clone());
                self.finish("approved");
            }
            "wireless-cancel" => self.finish("cancelled"),
            "wireless-stop" | "wireless-pause" => {
                self.network = None;
                self.window = None;
                if input["command"] == "wireless-stop" {
                    match fs::remove_file(self.token_path()) {
                        Err(e) if e.kind() != ErrorKind::NotFound => return Err("failed"),
                        _ => self.token = None,
                    }
                }
                self.finish("stopped");
            }
            _ => return Err("failed"),
        }
        Ok(())
    }

    fn pairing(&mut self, request: &Request) -> Response {
        let reply = |code, body: Value| {
            let mut response = Response::data(
                "application/json",
                serde_json::to_vec(&body).unwrap(),
                request,
            );
            response.code = code;
            response.etag = None;
            response
        };
        let denied = || Response::error(403, "pairing_denied");
        let bearer = |key: &String| authorized(request, key);
        let path = (request.method.as_str(), request.target.as_str());
        if path == ("GET", "/v1/pair") && self.token.as_ref().is_some_and(bearer) {
            return reply(200, json!({"ok":true}));
        }
        let Some(window) = &mut self.window else {
            return denied();
        };
        if Instant::now() >= window.deadline {
            return denied();
        }
        if matches!(path, ("GET" | "DELETE", "/v1/pair")) {
            if !window
                .attempt
                .as_ref()
                .and_then(|a| a.token.as_ref())
                .is_some_and(bearer)
            {
                return denied();
            }
            if request.method == "DELETE" {
                window.attempt = None;
                println!("{}", self.event("pairing"));
                return reply(200, json!({"ok":true}));
            }
            return reply(202, json!({"ok":false}));
        }
        let Some(secret) = request
            .headers
            .get("authorization")
            .and_then(|v| v.strip_prefix("Pair "))
            .and_then(|s| hex::decode(s).ok())
            .and_then(|b| Secret::try_from(b).ok())
        else {
            return denied();
        };
        match path {
            ("POST", "/v1/pair") => {
                if window.attempt.is_some() {
                    return Response::error(409, "busy");
                }
                let Ok(salt) = random() else {
                    return Response::error(503, "unavailable");
                };
                window.attempt = Some(Attempt {
                    commitment: secret,
                    salt,
                    started: Instant::now(),
                    token: None,
                });
                reply(200, json!({"salt":hex::encode(salt)}))
            }
            ("POST", "/v1/pair/confirm") => {
                let Some(attempt) = &mut window.attempt else {
                    return denied();
                };
                let Some(code) =
                    attempt.reveal(secret, self.network.as_ref().unwrap().identity.pin)
                else {
                    return denied();
                };
                let id = attempt.id();
                let mut event = self.event("confirm");
                event["code"] = json!(code);
                event["id"] = json!(id);
                println!("{event}");
                reply(202, json!({"ok":false}))
            }
            _ => denied(),
        }
    }
}

struct Client {
    socket: Socket,
    tls: Arc<ServerConfig>,
    token: String,
}

impl Client {
    fn serve(self, wireless: &Mutex<Wireless>, bridge: &Mutex<Bridge>) -> Result<()> {
        let mut stream = StreamOwned::new(ServerConnection::new(self.tls.clone())?, self.socket);
        let request = read_request(&mut stream, &self.token)?;
        let current = |wifi: &Wireless| {
            wifi.network
                .as_ref()
                .is_some_and(|n| Arc::ptr_eq(&n.identity.tls, &self.tls))
        };
        if matches!(request.target.as_str(), "/v1/pair" | "/v1/pair/confirm") {
            let mut wifi = wireless.lock().unwrap();
            if !current(&wifi) {
                return Ok(());
            }
            let response = wifi.pairing(&request);
            drop(wifi);
            response.write(&mut stream)?;
        } else if !authorized(&request, &self.token) {
            Response::error(401, "unauthorized").write(&mut stream)?;
        } else {
            // A request may have waited behind another frame while the user
            // revoked the pairing or switched networks.
            let mut bridge = bridge.lock().unwrap();
            let wifi = wireless.lock().unwrap();
            if !current(&wifi) || wifi.token.as_ref() != Some(&self.token) {
                return Ok(());
            }
            drop(wifi);
            let response = bridge.respond(&request, true);
            bridge.send(response, &mut stream);
        }
        stream.conn.send_close_notify();
        stream.flush()?;
        Ok(())
    }
}

// Only this thread creates or closes listeners. Sleep until a control command,
// a new connection, or the pairing deadline. No polling timer during idle use.
pub(super) fn run(usb: TcpListener, bridge: Bridge) -> Result<()> {
    let wireless = Arc::new(Mutex::new(Wireless::new(&bridge.root)));
    let bridge = Arc::new(Mutex::new(bridge));
    let renderer = bridge.clone();
    thread::spawn(move || serve_http(usb, &renderer));
    // Slow or malformed TLS handshakes cannot stall USB or the control pipe.
    let (send, receive) = mpsc::sync_channel::<Client>(4);
    let receive = Arc::new(Mutex::new(receive));
    for _ in 0..3 {
        let (receive, wireless, bridge) = (receive.clone(), wireless.clone(), bridge.clone());
        thread::spawn(move || loop {
            let client = receive.lock().unwrap().recv();
            let Ok(client) = client else { break };
            let _ = client.serve(&wireless, &bridge);
        });
    }

    let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut pending = Vec::new();
    let watch = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let mut wifi = wireless.lock().unwrap();
        wifi.expire(Instant::now());
        let timeout = wifi.window.as_ref().map_or(-1, |w| {
            let deadline = w
                .attempt
                .as_ref()
                .filter(|a| a.token.is_none())
                .map_or(w.deadline, |a| w.deadline.min(a.started + COMMIT_TIMEOUT));
            deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as i32
                + 1
        });
        let mut fds = [
            watch(input.as_raw_fd()),
            watch(wifi.network.as_ref().map_or(-1, |n| n.listener.as_raw_fd())),
        ];
        drop(wifi);
        // SAFETY: fds is valid for two entries, and only this thread can close either descriptor.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(e.into());
        }
        let mut wifi = wireless.lock().unwrap();
        wifi.expire(Instant::now());
        if fds[0].revents != 0 {
            let mut bytes = [0; 4096];
            let count = input.read(&mut bytes)?;
            if count == 0 {
                return Ok(());
            }
            pending.extend_from_slice(&bytes[..count]);
            while let Some(end) = pending.iter().position(|&b| b == b'\n') {
                let command = serde_json::from_slice(&pending[..end]).unwrap_or(Value::Null);
                pending.drain(..=end);
                if let Err(reason) = wifi.command(&command) {
                    let mut event = wifi.event("error");
                    event["reason"] = json!(reason);
                    println!("{event}");
                }
            }
            ensure!(pending.len() < 4096, "Invalid control command");
        } else if fds[1].revents != 0 {
            let Some(net) = &wifi.network else { continue };
            if let Ok((stream, _)) = net.listener.accept() {
                let Ok(socket) = stream
                    .set_nonblocking(false)
                    .and_then(|_| Socket::new(stream))
                else {
                    continue;
                };
                let _ = send.try_send(Client {
                    socket,
                    token: wifi.token.clone().unwrap_or_default(),
                    tls: net.identity.tls.clone(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn committed(now: Instant) -> Attempt {
        Attempt {
            commitment: Sha256::digest([1; 32]).into(),
            salt: [0; 32],
            started: now,
            token: None,
        }
    }

    #[test]
    fn comparison_matches_apk_vector_and_accepts_only_one_reveal() {
        let mut attempt = committed(Instant::now());
        assert!(attempt.reveal([2; 32], [17; 32]).is_none());
        assert_eq!(attempt.reveal([1; 32], [17; 32]).as_deref(), Some("007217"));
        assert!(attempt.reveal([1; 32], [17; 32]).is_none());
        assert_ne!(
            committed(Instant::now())
                .reveal([1; 32], [18; 32])
                .as_deref(),
            Some("007217")
        );
    }

    #[test]
    fn abandoned_commit_expires_before_window_and_late_approval_cannot_replace_pairing() {
        let root = tempfile::tempdir().unwrap();
        let mut wifi = Wireless::new(root.path());
        let now = Instant::now();
        wifi.token = Some("original".to_owned());
        wifi.window = Some(Window {
            deadline: now + WINDOW,
            attempt: Some(committed(now)),
        });
        wifi.expire(now + COMMIT_TIMEOUT);
        assert!(wifi.window.as_ref().unwrap().attempt.is_none());
        let mut attempt = committed(now + COMMIT_TIMEOUT);
        attempt.reveal([1; 32], [17; 32]).unwrap();
        let id = attempt.id();
        wifi.window.as_mut().unwrap().attempt = Some(attempt);
        wifi.expire(now + COMMIT_TIMEOUT * 2);
        assert!(wifi.window.as_ref().unwrap().attempt.is_some());
        wifi.expire(now + WINDOW);
        assert_eq!(
            wifi.command(&json!({"command":"wireless-approve", "id":id})),
            Err("expired")
        );
        assert_eq!(wifi.token.as_deref(), Some("original"));
        assert!(!wifi.token_path().exists());
    }

    #[test]
    fn no_public_or_wildcard_listener_or_unpaired_autostart() {
        let root = tempfile::tempdir().unwrap();
        let mut wifi = Wireless::new(root.path());
        for address in ["0.0.0.0:0", "[::]:0", "8.8.8.8:0"] {
            assert_eq!(wifi.start(address.parse().unwrap(), true), Err("bind"));
            assert!(Options::parse(["--managed", "--bind", address].map(String::from)).is_err());
        }
        assert_eq!(
            wifi.start("127.0.0.1:0".parse().unwrap(), false),
            Err("unpaired")
        );
        assert!(wifi.network.is_none());
        assert!(!wifi.directory.exists());
    }

    #[test]
    fn rejects_symlink_and_world_readable_pairing_files() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("file");
        let link = root.path().join("link");
        fs::write(&path, b"fixture").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_private(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(load_private(&link).is_err());
        assert!(load_private(&path).unwrap().is_some());
    }
}
