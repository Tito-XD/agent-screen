//! Stock GeekMagic photo mode and resumable restoration of already backed-up albums.
use super::{agent, network_error, private_ip, response_bytes};
use crate::common::write_json;
use anyhow::{anyhow, bail, ensure, Result};
use fs2::FileExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
pub const FILENAME: &str = "tito_glance.gif";
pub(crate) fn percent_encode(s: &str, slashes: bool) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || slashes && b == b'/' {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
fn percent_decode(s: &str) -> Result<String> {
    let mut out = Vec::new();
    let mut i = 0;
    let b = s.as_bytes();
    while i < b.len() {
        if b[i] == b'%' {
            ensure!(i + 2 < b.len(), "Invalid photo path");
            let high = (b[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| anyhow!("Invalid photo path"))?;
            let low = (b[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| anyhow!("Invalid photo path"))?;
            out.push((high * 16 + low) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| anyhow!("Invalid photo path"))
}
fn attributes(tag: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let bytes = tag.as_bytes();
    let mut i = tag.find(char::is_whitespace).unwrap_or(tag.len());
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
        {
            i += 1
        }
        if i == start {
            break;
        }
        let key = tag[start..i].to_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1
        }
        if i == bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1
        }
        if i == bytes.len() {
            break;
        }
        let quote = if bytes[i] == b'\'' || bytes[i] == b'"' {
            let q = bytes[i];
            i += 1;
            Some(q)
        } else {
            None
        };
        let start = i;
        while i < bytes.len()
            && quote.map_or(!bytes[i].is_ascii_whitespace() && bytes[i] != b'>', |q| {
                bytes[i] != q
            })
        {
            i += 1
        }
        out.insert(
            key,
            tag[start..i]
                .replace("&amp;", "&")
                .replace("&quot;", "\"")
                .replace("&#39;", "'"),
        );
        if quote.is_some() && i < bytes.len() {
            i += 1
        }
    }
    out
}
pub fn photo_files(html: &str) -> Result<BTreeMap<String, String>> {
    if html.trim() == "空" {
        return Ok(BTreeMap::new());
    }
    let mut out = BTreeMap::new();
    let mut valid = false;
    for part in html.split('<').skip(1) {
        let Some(end) = part.find('>') else { continue };
        let tag = &part[..end];
        let name = tag.split_whitespace().next().unwrap_or("").to_lowercase();
        let attrs = attributes(tag);
        if name == "table" && attrs.get("id").is_some_and(|s| s == "list") {
            valid = true
        }
        if name != "a" {
            continue;
        }
        let Some(href) = attrs.get("href") else {
            continue;
        };
        let path = percent_decode(href)?;
        let filename = path.rsplit('/').next().unwrap_or("");
        ensure!(
            !filename.is_empty()
                && (path == format!("/image/{filename}") || path == format!("/image//{filename}")),
            "Unexpected photo path in device file list"
        );
        ensure!(
            !out.contains_key(filename),
            "Duplicate photo name in device file list"
        );
        out.insert(filename.to_owned(), path);
    }
    ensure!(valid, "Unrecognized device photo list");
    Ok(out)
}
fn checksum(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
fn matches(data: &[u8], item: &Value) -> bool {
    item["bytes"].as_u64() == Some(data.len() as u64)
        && item["sha256"].as_str() == Some(checksum(data).as_str())
}
fn integer(v: &Value) -> Result<i64> {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .ok_or_else(|| anyhow!("Device returned invalid settings"))
}
pub struct StockDevice {
    pub base: String,
    pub backup_path: PathBuf,
    pub runtime: PathBuf,
    agent: ureq::Agent,
}
impl StockDevice {
    pub fn new(root: &Path, ip: &str) -> Result<Self> {
        let ip = private_ip(ip)?;
        let runtime = root.join("runtime");
        Ok(Self {
            base: format!("http://{ip}"),
            backup_path: runtime.join(format!("device-{ip}.json")),
            runtime,
            agent: agent(12.),
        })
    }
    fn lock(&self) -> Result<fs::File> {
        fs::create_dir_all(&self.runtime)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.runtime.join("device-http.lock"))?;
        lock.lock_exclusive()?;
        Ok(lock)
    }
    pub fn get(&self, path: &str) -> Result<Vec<u8>> {
        let _lock = self.lock()?;
        let mut last = None;
        for attempt in 0..3 {
            let result = self
                .agent
                .get(&format!("{}{path}", self.base))
                .call()
                .map_err(network_error)
                .and_then(|r| response_bytes(r, 16 * 1024 * 1024));
            match result {
                Ok(r) => return Ok(r),
                Err(e) => {
                    last = Some(e);
                    if !path.starts_with("/image/") || attempt == 2 {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
        Err(last.unwrap())
    }
    pub fn state(&self) -> Result<Value> {
        let s: Value = serde_json::from_slice(&self.get("/app.json")?)
            .map_err(|_| anyhow!("Device returned invalid JSON"))?;
        integer(&s["theme"])?;
        Ok(s)
    }
    pub fn backup(&self) -> Result<Value> {
        if self.backup_path.exists() {
            return Ok(serde_json::from_slice(&fs::read(&self.backup_path)?)?);
        }
        let state = self.state()?;
        let files = String::from_utf8(self.get("/filelist?dir=/image/")?)?;
        ensure!(
            !files.contains(FILENAME),
            "Status filename already exists without a backup; refusing to replace it"
        );
        let backup = json!({"device":self.base,"original_theme":integer(&state["theme"])?,"original_filelist":files,"owned_image":format!("/image/{FILENAME}")});
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        fs::create_dir_all(&self.runtime)?;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&self.backup_path)?;
        file.write_all(&serde_json::to_vec_pretty(&backup)?)?;
        file.sync_all()?;
        Ok(backup)
    }
    pub fn set(&self, params: &Value) -> Result<()> {
        let params = params
            .as_object()
            .ok_or_else(|| anyhow!("Invalid device settings"))?;
        let query = params
            .iter()
            .map(|(k, v)| {
                format!(
                    "{}={}",
                    percent_encode(k, false),
                    percent_encode(
                        v.as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| v.to_string())
                            .as_str(),
                        false
                    )
                )
            })
            .collect::<Vec<_>>()
            .join("&");
        ensure!(
            self.get(&format!("/set?{query}"))?
                .iter()
                .copied()
                .filter(|b| !b.is_ascii_whitespace())
                .collect::<Vec<_>>()
                == b"OK",
            "Device did not acknowledge settings"
        );
        Ok(())
    }
    pub fn set_brightness(&self, value: u8) -> Result<Value> {
        ensure!(value > 0, "Brightness must be 1–255");
        let night: Value = serde_json::from_slice(&self.get("/timebrt.json")?)?;
        let enabled = !matches!(&night["en"], Value::Null | Value::Bool(false))
            && night["en"].as_i64() != Some(0)
            && !matches!(night["en"].as_str(), Some("0" | "False" | "false" | ""));
        if enabled {
            self.set(&json!({"t1":night.get("t1").unwrap_or(&json!(22)),"t2":night.get("t2").unwrap_or(&json!(7)),"b1":value,"b2":value,"en":0}))?;
            let confirmed: Value = serde_json::from_slice(&self.get("/timebrt.json")?)?;
            ensure!(
                integer(&confirmed["en"]).unwrap_or(1) == 0 || confirmed["en"] == false,
                "Device did not disable scheduled dimming"
            );
        }
        self.set(&json!({"brt":value}))?;
        let confirmed: Value = serde_json::from_slice(&self.get("/brt.json")?)?;
        ensure!(
            integer(&confirmed["brt"])? == value as i64,
            "Device did not confirm brightness"
        );
        Ok(confirmed)
    }
    pub fn upload(&self, name: &str, data: &[u8], kind: &str) -> Result<()> {
        ensure!(
            !name.contains(['\r', '\n', '\0', '/', '\\']),
            "Invalid upload filename"
        );
        let _lock = self.lock()?;
        let boundary = "AgentScreenRustStock";
        let escaped = name.replace('"', "\\\"");
        let mut body=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{escaped}\"\r\nContent-Type: {kind}\r\n\r\n").into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let r = self
            .agent
            .post(&format!("{}/doUpload?dir=/image/", self.base))
            .set(
                "Content-Type",
                &format!("multipart/form-data; boundary={boundary}"),
            )
            .send_bytes(&body)
            .map_err(network_error)?;
        response_bytes(r, 4096)?;
        Ok(())
    }
    pub fn push(&self, path: &Path, pin: bool) -> Result<Value> {
        self.backup()?;
        let data = fs::read(path)?;
        ensure!(data.len() <= 50000, "Status image exceeds 50 KB limit");
        self.upload(FILENAME, &data, "image/gif")?;
        ensure!(
            checksum(&self.get(&format!("/image/{FILENAME}"))?) == checksum(&data),
            "Image read-back did not match; display was not switched"
        );
        let previous = integer(&self.state()?["theme"])?;
        let switched = (|| {
            self.set(&json!({"theme":3}))?;
            if pin {
                self.set(&json!({"img":format!("/image/{FILENAME}")}))?
            }
            Ok::<_, anyhow::Error>(())
        })();
        if let Err(error) = switched {
            self.set(&json!({"theme":previous}))?;
            return Err(error);
        }
        let state = self.state()?;
        ensure!(
            integer(&state["theme"])? == 3,
            "Photo mode was not accepted"
        );
        Ok(state)
    }
    pub fn remove_status_image(&self) -> Result<()> {
        let backup: Value = serde_json::from_slice(&fs::read(&self.backup_path)?)?;
        ensure!(
            backup["device"] == self.base,
            "Backup belongs to a different device"
        );
        ensure!(
            !backup["original_filelist"]
                .as_str()
                .unwrap_or(FILENAME)
                .contains(FILENAME),
            "Status image was part of the original album"
        );
        self.get(&format!(
            "/delete?file={}",
            percent_encode(&format!("/image/{FILENAME}"), false)
        ))?;
        ensure!(
            !String::from_utf8(self.get("/filelist?dir=/image/")?)?.contains(FILENAME),
            "Status image was not removed"
        );
        Ok(())
    }
    pub fn restore(&self) -> Result<Value> {
        let backup: Value = serde_json::from_slice(&fs::read(&self.backup_path)?)?;
        ensure!(
            backup["device"] == self.base,
            "Backup belongs to a different device"
        );
        let theme = integer(&backup["original_theme"])?;
        self.set(&json!({"theme":theme}))?;
        let state = self.state()?;
        ensure!(
            integer(&state["theme"])? == theme,
            "Device did not confirm restored theme"
        );
        Ok(state)
    }
}
pub struct PhotoArchive {
    pub device: StockDevice,
    directory: PathBuf,
    journal_path: PathBuf,
}
impl PhotoArchive {
    pub fn new(device: StockDevice) -> Self {
        Self {
            directory: device.runtime.join("original-photos"),
            journal_path: device.runtime.join("photo-archive-state.json"),
            device,
        }
    }
    fn validated(&self) -> Result<(Vec<Value>, String)> {
        let backup: Value = serde_json::from_slice(&fs::read(&self.device.backup_path)?)?;
        ensure!(
            backup["device"] == self.device.base,
            "Photo backup belongs to a different device"
        );
        let manifest: Value =
            serde_json::from_slice(&fs::read(self.directory.join("manifest.json"))?)?;
        let entries = manifest
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| anyhow!("Photo manifest is missing or empty"))?;
        let approved = photo_files(backup["original_filelist"].as_str().unwrap_or(""))?;
        let mut names = BTreeSet::new();
        for item in entries {
            let obj = item
                .as_object()
                .ok_or_else(|| anyhow!("Invalid photo manifest entry"))?;
            ensure!(
                obj.keys().map(String::as_str).collect::<BTreeSet<_>>()
                    == BTreeSet::from(["path", "name", "bytes", "sha256"]),
                "Invalid photo manifest entry"
            );
            let name = item["name"].as_str().unwrap_or("");
            ensure!(
                !name.is_empty()
                    && !matches!(name, "." | ".." | FILENAME)
                    && !name.contains(['/', '\\', '\r', '\n', '\0'])
                    && approved.get(name).map(String::as_str) == item["path"].as_str(),
                "Manifest photo is not in original backup"
            );
            let hash = item["sha256"].as_str().unwrap_or("");
            ensure!(
                item["bytes"].as_u64().is_some_and(|v| v > 0)
                    && hash.len() == 64
                    && hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "Invalid photo checksum metadata"
            );
            let path = self.directory.join(name);
            ensure!(
                !path.is_symlink() && path.is_file() && matches(&fs::read(path)?, item),
                "Local photo backup checksum failed"
            );
            ensure!(names.insert(name), "Duplicate manifest photo");
        }
        ensure!(
            names == approved.keys().map(String::as_str).collect(),
            "Manifest must cover exactly the original photos"
        );
        let canonical = serde_json::to_string(entries)?;
        let mut ascii = String::new();
        for c in canonical.chars() {
            if c.is_ascii() {
                ascii.push(c)
            } else {
                let mut units = [0; 2];
                for u in c.encode_utf16(&mut units) {
                    ascii.push_str(&format!("\\u{u:04x}"));
                }
            }
        }
        Ok((entries.clone(), checksum(ascii.as_bytes())))
    }
    fn journal(&self, entries: &[Value], signature: &str) -> Result<Option<Value>> {
        if !self.journal_path.exists() {
            return Ok(None);
        }
        let j: Value = serde_json::from_slice(&fs::read(&self.journal_path)?)?;
        let files = j["files"]
            .as_object()
            .ok_or_else(|| anyhow!("Invalid photo journal"))?;
        ensure!(
            j["version"] == 1
                && j["device"] == self.device.base
                && j["manifest_sha256"] == signature
                && files.keys().map(String::as_str).collect::<BTreeSet<_>>()
                    == entries.iter().filter_map(|v| v["path"].as_str()).collect()
                && files.values().all(|v| matches!(
                    v["state"].as_str(),
                    Some("present" | "delete_pending" | "deleted" | "restore_pending" | "restored")
                )),
            "Photo operation journal does not match backup"
        );
        Ok(Some(j))
    }
    fn save(&self, j: &Value) -> Result<()> {
        write_json(&self.journal_path, j)?;
        fs::File::open(&self.device.runtime)?.sync_all()?;
        Ok(())
    }
    fn remote(&self) -> Result<BTreeMap<String, String>> {
        photo_files(&String::from_utf8(
            self.device.get("/filelist?dir=/image/")?,
        )?)
    }
    fn read(&self, item: &Value) -> Result<Vec<u8>> {
        self.device
            .get(&percent_encode(item["path"].as_str().unwrap_or(""), true))
    }
    pub fn is_active(&self) -> Result<bool> {
        if !self.journal_path.exists() {
            return Ok(false);
        }
        let (e, s) = self.validated()?;
        let j = self.journal(&e, &s)?.unwrap();
        Ok(j["phase"] == "active"
            && j["files"]
                .as_object()
                .unwrap()
                .values()
                .all(|v| v["state"] == "deleted"))
    }
    pub fn ensure_exclusive(&self) -> Result<()> {
        ensure!(
            self.remote()?.keys().all(|k| k == FILENAME),
            "Photo album is not exclusive to status image"
        );
        Ok(())
    }
    pub fn takeover(&self) -> Result<()> {
        let (entries, signature) = self.validated()?;
        if let Some(j) = self.journal(&entries, &signature)? {
            if j["phase"] == "active" {
                ensure!(
                    j["files"]
                        .as_object()
                        .unwrap()
                        .values()
                        .all(|v| v["state"] == "deleted"),
                    "Inconsistent active photo journal"
                );
                return Ok(());
            }
            ensure!(
                !j["files"].as_object().unwrap().values().any(|v| matches!(
                    v["state"].as_str(),
                    Some("delete_pending" | "deleted" | "restore_pending")
                )),
                "Previous photo operation is incomplete; restore before retrying"
            );
        }
        let remote = self.remote()?;
        let approved: BTreeSet<&str> = entries.iter().filter_map(|v| v["name"].as_str()).collect();
        ensure!(
            remote
                .keys()
                .all(|k| approved.contains(k.as_str()) || k == FILENAME),
            "Unapproved photos are present; refusing takeover"
        );
        for item in &entries {
            ensure!(
                remote.contains_key(item["name"].as_str().unwrap())
                    && matches(&self.read(item)?, item),
                "Remote original photo changed or is missing"
            );
        }
        let files: BTreeMap<&str, Value> = entries
            .iter()
            .map(|v| (v["path"].as_str().unwrap(), json!({"state":"present"})))
            .collect();
        let mut journal = json!({"version":1,"device":self.device.base,"manifest_sha256":signature,"phase":"taking_over","files":files});
        self.save(&journal)?;
        let result = (|| {
            for item in &entries {
                let path = item["path"].as_str().unwrap();
                journal["files"][path]["state"] = json!("delete_pending");
                self.save(&journal)?;
                self.device
                    .get(&format!("/delete?file={}", percent_encode(path, false)))?;
                let remaining = self.remote()?;
                ensure!(
                    !remaining.contains_key(item["name"].as_str().unwrap()),
                    "Device did not delete photo"
                );
                ensure!(
                    remaining
                        .keys()
                        .all(|k| approved.contains(k.as_str()) || k == FILENAME),
                    "Unapproved photo appeared during takeover"
                );
                journal["files"][path]["state"] = json!("deleted");
                self.save(&journal)?;
            }
            self.ensure_exclusive()?;
            journal["phase"] = json!("active");
            self.save(&journal)
        })();
        if result.is_err() {
            self.restore_entries(&entries, &mut journal)
                .map_err(|_| anyhow!("Photo takeover failed; recovery is incomplete"))?;
            bail!("Photo takeover failed; removed originals were restored")
        }
        Ok(())
    }
    fn restore_entries(&self, entries: &[Value], journal: &mut Value) -> Result<()> {
        journal["phase"] = json!("restoring");
        self.save(journal)?;
        let mut failed = false;
        for item in entries {
            let path = item["path"].as_str().unwrap();
            let name = item["name"].as_str().unwrap();
            if !matches!(
                journal["files"][path]["state"].as_str(),
                Some("delete_pending" | "deleted" | "restore_pending")
            ) {
                continue;
            }
            let result = (|| {
                let remote = self.remote()?;
                let mut upload = !remote.contains_key(name);
                if !upload {
                    let existing = self.read(item)?;
                    if !matches(&existing, item) {
                        let record = &journal["files"][path];
                        let candidate = &record["candidate"];
                        if record["state"] == "restore_pending"
                            && candidate.is_object()
                            && candidate.as_object().unwrap().len() == 2
                            && matches(&existing, candidate)
                        {
                            upload = true
                        } else {
                            bail!("Conflicting or unverified photo exists; will not overwrite")
                        }
                    }
                }
                if upload {
                    journal["files"][path] = json!({"state":"restore_pending"});
                    self.save(journal)?;
                    let kind = if name.to_lowercase().ends_with(".gif") {
                        "image/gif"
                    } else if name.to_lowercase().ends_with(".png") {
                        "image/png"
                    } else if name.to_lowercase().ends_with(".jpg")
                        || name.to_lowercase().ends_with(".jpeg")
                    {
                        "image/jpeg"
                    } else {
                        "application/octet-stream"
                    };
                    self.device
                        .upload(name, &fs::read(self.directory.join(name))?, kind)?;
                    let uploaded = self.read(item)?;
                    journal["files"][path]["candidate"] =
                        json!({"bytes":uploaded.len(),"sha256":checksum(&uploaded)});
                    self.save(journal)?;
                    ensure!(matches(&uploaded, item), "Restored photo read-back failed");
                }
                journal["files"][path] = json!({"state":"restored"});
                Ok::<_, anyhow::Error>(())
            })();
            if result.is_err() {
                failed = true;
                journal["files"][path]["error"]=json!("Restore was not verified; existing bytes will not be overwritten without verification");
            }
            self.save(journal)?;
        }
        journal["phase"] = json!(if failed { "restore_failed" } else { "restored" });
        self.save(journal)?;
        ensure!(
            !failed,
            "Photo restoration is incomplete; conflicting bytes preserved"
        );
        Ok(())
    }
    pub fn restore(&self) -> Result<()> {
        let (e, s) = self.validated()?;
        if let Some(mut j) = self.journal(&e, &s)? {
            if j["phase"] != "restored" {
                self.restore_entries(&e, &mut j)?
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_list_rejects_unrecognized_and_unsafe_paths() {
        assert!(photo_files("<html>error</html>").is_err());
        assert!(photo_files("<table id='list'><a href='/other/a.gif'>a</a></table>").is_err());
        assert!(photo_files("<table id='list'><a href='/image/%中文.gif'>a</a></table>").is_err());
        assert_eq!(photo_files("空").unwrap().len(), 0);
        assert_eq!(
            photo_files("<table id='list'><a href='/image//a%20b.gif'>a</a></table>").unwrap()
                ["a b.gif"],
            "/image//a b.gif"
        );
    }
    fn fixture() -> (tempfile::TempDir, PhotoArchive) {
        let root = tempfile::tempdir().unwrap();
        let device = StockDevice::new(root.path(), "127.0.0.1").unwrap();
        fs::create_dir_all(device.runtime.join("original-photos")).unwrap();
        write_json(&device.backup_path,&json!({"device":device.base,"original_filelist":"<table id='list'><a href='/image//a.jpg'>a</a></table>"})).unwrap();
        let archive = PhotoArchive::new(device);
        fs::write(archive.directory.join("a.jpg"), b"hello").unwrap();
        write_json(
            archive.directory.join("manifest.json"),
            &json!([{"path":"/image//a.jpg","name":"a.jpg","bytes":5,"sha256":checksum(b"hello")}]),
        )
        .unwrap();
        (root, archive)
    }
    #[test]
    fn manifest_signature_matches_python_sorted_json() {
        let (_root, archive) = fixture();
        let (_, signature) = archive.validated().unwrap();
        assert_eq!(signature,checksum(br#"[{"bytes":5,"name":"a.jpg","path":"/image//a.jpg","sha256":"2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"}]"#));
    }
    #[test]
    fn backup_damage_is_rejected_before_any_device_write() {
        let (_root, archive) = fixture();
        fs::write(archive.directory.join("a.jpg"), b"corrupt").unwrap();
        assert!(archive
            .takeover()
            .err()
            .unwrap()
            .to_string()
            .contains("checksum"));
        assert!(!archive.journal_path.exists());
    }
    #[test]
    fn active_journal_requires_exact_verified_originals() {
        let (_root, archive) = fixture();
        let (entries, signature) = archive.validated().unwrap();
        let journal = json!({"version":1,"device":archive.device.base,"manifest_sha256":signature,"phase":"active","files":{"/image//a.jpg":{"state":"deleted"}}});
        write_json(&archive.journal_path, &journal).unwrap();
        assert!(archive.is_active().unwrap());
        let mut bad = journal;
        bad["manifest_sha256"] = json!("other");
        write_json(&archive.journal_path, &bad).unwrap();
        assert!(archive.journal(&entries, &signature).is_err());
    }
}
