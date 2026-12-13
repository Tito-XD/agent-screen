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

pub const DISPLAY_SETTING_FIELDS: &[&str] = &[
    "font_size",
    "brightness",
    "show_title",
    "animation",
    "color_mode",
    "custom_color",
    "work_theme",
    "idle_theme",
    "dot_pattern",
    "android_theme",
    "android_orientation",
    "android_brightness",
    "android_night_dim",
    "android_poll_ms",
    "android_layout",
    "android_fps",
];
pub const ANDROID_THEMES: &[&str] = &["auto", "clock", "system", "sky", "pet"];
pub const ANDROID_LAYOUTS: &[&str] = &["single", "dual", "triple", "strip", "quad"];
pub const ANDROID_ORIENTATIONS: &[&str] = &[
    "auto",
    "portrait",
    "landscape",
    "reverse_portrait",
    "reverse_landscape",
];

pub fn default_settings() -> Value {
    json!({"font_size":76,"brightness":191,"show_title":true,"animation":true,
        "color_mode":"agent","custom_color":"#FFFFFF","work_theme":"classic","idle_theme":"clock","dot_pattern":"agent_status",
        "android_theme":"auto","android_orientation":"auto","android_brightness":0,"android_night_dim":true,"android_poll_ms":250,
        "android_layout":"single","android_fps":30})
}

pub fn settings(root: &Path) -> Value {
    let mut settings = default_settings();
    if let Some(values) = read_json(root.join("runtime/settings.json")).as_object() {
        for (key, value) in values {
            settings[key] = value.clone();
        }
    }
    settings["work_theme"] = serde_json::json!(theme_name(string(&settings["work_theme"]), true));
    settings["idle_theme"] = serde_json::json!(theme_name(string(&settings["idle_theme"]), false));
    settings["dot_pattern"] = json!(dot_pattern(string(&settings["dot_pattern"])));
    settings
}

pub const DOT_PATTERNS: [&str; 2] = ["agent_status", "thinking"];

/// Reading old or externally edited settings is safe; control updates still
/// validate the requested ID before saving it.
pub fn dot_pattern(value: &str) -> &'static str {
    DOT_PATTERNS
        .iter()
        .copied()
        .find(|candidate| *candidate == value)
        .unwrap_or("agent_status")
}

/// Normalize only known retired IDs before validating a settings update.
/// Unknown names still fail validation, so client typos cannot silently save.
pub fn migrate_retired_themes(settings: &mut Value) {
    if matches!(
        string(&settings["work_theme"]),
        "fireflies" | "weather" | "sand" | "pushbox"
    ) {
        settings["work_theme"] = json!("classic");
    }
    if matches!(
        string(&settings["idle_theme"]),
        "lava" | "matrix" | "garden" | "aquarium"
    ) {
        settings["idle_theme"] = json!("clock");
    }
}

/// Read old settings safely without rewriting device configuration. Retired
/// work scenes resolve to the task card, retired idle scenes to the dot clock.
pub fn theme_name(value: &str, working: bool) -> &'static str {
    if working {
        "classic"
    } else {
        match value {
            "system" => "system",
            "sky" => "sky",
            "pet" => "pet",
            _ => "clock",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retired_themes_fall_back_without_rewriting_saved_preferences() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("runtime/settings.json");
        for (work, idle) in [
            ("fireflies", "lava"),
            ("weather", "matrix"),
            ("sand", "garden"),
            ("pushbox", "aquarium"),
        ] {
            let original =
                json!({"work_theme":work,"idle_theme":idle,"brightness":73,"show_title":false});
            write_json(&path, &original).unwrap();
            let loaded = settings(root.path());
            assert_eq!(loaded["work_theme"], "classic");
            assert_eq!(loaded["idle_theme"], "clock");
            assert_eq!(loaded["brightness"], 73);
            assert_eq!(loaded["show_title"], false);
            assert_eq!(loaded["dot_pattern"], "agent_status");
            assert_eq!(read_json(&path), original);
        }
        for idle in ["clock", "system", "sky", "pet"] {
            write_json(&path, &json!({"idle_theme":idle})).unwrap();
            assert_eq!(settings(root.path())["idle_theme"], idle);
        }
    }
    #[test]
    fn dot_settings_keep_supported_patterns_and_default_older_settings() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("runtime/settings.json");
        for pattern in DOT_PATTERNS {
            write_json(
                &path,
                &json!({"dot_pattern":pattern,"brightness":73,"animation":false}),
            )
            .unwrap();
            let loaded = settings(root.path());
            assert_eq!(loaded["dot_pattern"], pattern);
            assert_eq!(loaded["brightness"], 73);
            assert_eq!(loaded["animation"], false);
        }
        for value in [
            json!(null),
            json!("unknown"),
            json!(7),
            json!("breathe"),
            json!("ripple"),
            json!("wave"),
            json!("weave"),
            json!("orbit"),
        ] {
            let original =
                json!({"dot_pattern":value,"brightness":73,"idle_theme":"pet","animation":false});
            write_json(&path, &original).unwrap();
            assert_eq!(settings(root.path())["dot_pattern"], "agent_status");
            assert_eq!(read_json(&path), original);
            assert_eq!(settings(root.path())["brightness"], 73);
            assert_eq!(settings(root.path())["idle_theme"], "pet");
            assert_eq!(settings(root.path())["animation"], false);
        }
    }
}
