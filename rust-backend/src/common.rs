use anyhow::{Context, Result};
use image::RgbImage;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub struct Panel {
    pub name: String,
    pub image: RgbImage,
    pub meta: Value,
}

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn root() -> PathBuf {
    if let Some(value) = std::env::var_os("AGENT_SCREEN_ROOT") {
        return PathBuf::from(value);
    }
    home().join("Library/Application Support/Agent Screen")
}

pub fn read_json(path: impl AsRef<Path>) -> Value {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}))
}

pub fn write_json(path: impl AsRef<Path>, value: &Value) -> Result<()> {
    write_atomic(path.as_ref(), &serde_json::to_vec_pretty(value)?)
}

pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temporary = path.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .context("Unable to prepare local state")?;
    file.write_all(data)?;
    file.sync_data()?;
    fs::rename(&temporary, path).context("Unable to save local state")?;
    Ok(())
}

pub fn number(value: &Value, default: f64) -> f64 {
    value.as_f64().filter(|v| v.is_finite()).unwrap_or(default)
}

pub fn string(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

pub fn settings(root: &Path) -> Value {
    let mut settings = json!({"font_size":76,"brightness":191,"show_title":true,"animation":true,
        "color_mode":"agent","custom_color":"#FFFFFF","work_theme":"classic","idle_theme":"clock"});
    if let Some(values) = read_json(root.join("runtime/settings.json")).as_object() {
        for (key, value) in values {
            settings[key] = value.clone();
        }
    }
    settings
}
