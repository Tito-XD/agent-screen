//! Independent launchd jobs. Closing the window leaves workers supervised by macOS.
use crate::common::{home, now, read_json, string, write_atomic, write_json};
use anyhow::{bail, ensure, Context, Result};
use fs2::FileExt;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
pub const IDS: [&str; 2] = ["smalltv", "times-gate"];
pub fn validate(id: &str) -> Result<()> {
    ensure!(IDS.contains(&id), "未知设备");
    Ok(())
}
fn name(id: &str) -> &str {
    if id == "smalltv" {
        "小方屏"
    } else {
        "Times Gate"
    }
}
pub fn runtime(root: &Path, id: &str) -> PathBuf {
    if id == "smalltv" {
        root.join("runtime")
    } else {
        root.join("runtime/times-gate")
    }
}
fn label(id: &str) -> String {
    format!("cafe.tito.agent-screen.{id}")
}
fn domain() -> String {
    format!("gui/{}", unsafe { libc::getuid() })
}
fn target(id: &str) -> String {
    format!("{}/{}", domain(), label(id))
}
fn login(id: &str) -> PathBuf {
    home()
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", label(id)))
}
fn definition_path(root: &Path, id: &str) -> PathBuf {
    root.join("runtime/services")
        .join(format!("{}.plist", label(id)))
}
pub fn command_output(program: &str, args: &[&str], seconds: u64) -> Result<Output> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("无法启动系统服务工具")?;
    let start = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            return Ok(child.wait_with_output()?);
        }
        if start.elapsed() > Duration::from_secs(seconds) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("系统服务操作超时")
        }
        thread::sleep(Duration::from_millis(25));
    }
}
fn ctl(args: &[&str], check: bool) -> Result<Output> {
    let out = command_output(
        "/bin/launchctl",
        args,
        if args.first() == Some(&"bootout") {
            75
        } else {
            15
        },
    )?;
    ensure!(
        !check || out.status.success(),
        "后台服务{}失败（退出码{}）",
        args[0],
        out.status.code().unwrap_or(-1)
    );
    Ok(out)
}
#[derive(Default)]
struct Job {
    loaded: bool,
    pid: Option<i32>,
    text: String,
}
fn job(id: &str) -> Result<Job> {
    let out = ctl(&["print", &target(id)], false)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        ensure!(
            out.status.code() == Some(113) || err.contains("Could not find service"),
            "无法读取后台服务"
        );
        return Ok(Job::default());
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let pid = text.lines().find_map(|s| {
        s.trim()
            .strip_prefix("pid = ")
            .and_then(|p| p.parse::<i32>().ok())
    });
    Ok(Job {
        loaded: true,
        pid,
        text,
    })
}
fn process_matches(root: &Path, id: &str, pid: i32, legacy: bool) -> bool {
    if pid <= 1 {
        return false;
    }
    let Ok(out) = command_output("/bin/ps", &["-p", &pid.to_string(), "-o", "command="], 5) else {
        return false;
    };
    let command = String::from_utf8_lossy(&out.stdout);
    let current = format!("{} run {}", root.join("agent-screen").display(), id);
    if command.trim() == current || command.trim().starts_with(&(current + " ")) {
        return true;
    }
    if legacy {
        let script = if id == "smalltv" {
            "screen.py"
        } else {
            "times_gate.py"
        };
        let expected = format!("{} run", root.join(script).display());
        return command.contains(&(expected.clone() + " ")) || command.trim().ends_with(&expected);
    }
    false
}
fn pid(root: &Path, id: &str, j: &Job, legacy: bool) -> Option<i32> {
    let saved = fs::read_to_string(runtime(root, id).join("bridge.pid"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok());
    [j.pid, saved]
        .into_iter()
        .flatten()
        .find(|p| process_matches(root, id, *p, legacy))
}
fn preferences(root: &Path) -> Value {
    let mut v = read_json(root.join("runtime/services/settings.json"));
    if !v["devices"].is_object() {
        v = json!({"version":1,"devices":{}})
    }
    v
}
fn save_preference(root: &Path, id: &str, values: Value) -> Result<()> {
    let mut p = preferences(root);
    if !p["devices"][id].is_object() {
        p["devices"][id] = json!({})
    }
    for (k, v) in values.as_object().unwrap() {
        p["devices"][id][k] = v.clone()
    }
    write_json(root.join("runtime/services/settings.json"), &p)
}
fn lock(root: &Path) -> Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let p = root.join("runtime/services");
    fs::create_dir_all(&p)?;
    let l = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(p.join("control.lock"))?;
    l.lock_exclusive()?;
    Ok(l)
}
pub fn definition(root: &Path, id: &str) -> Result<plist::Value> {
    validate(id)?;
    let log = home()
        .join("Library/Logs/Agent Screen")
        .join(format!("{id}.log"));
    let mut dict = plist::Dictionary::new();
    dict.insert("Label".into(), label(id).into());
    dict.insert(
        "ProgramArguments".into(),
        plist::Value::Array(vec![
            root.join("agent-screen")
                .to_string_lossy()
                .to_string()
                .into(),
            "run".into(),
            id.into(),
        ]),
    );
    dict.insert(
        "WorkingDirectory".into(),
        home().to_string_lossy().to_string().into(),
    );
    dict.insert("RunAtLoad".into(), true.into());
    dict.insert("KeepAlive".into(), true.into());
    dict.insert("ThrottleInterval".into(), 10i64.into());
    dict.insert("ExitTimeOut".into(), 60i64.into());
    dict.insert("Umask".into(), 63i64.into());
    dict.insert("ProcessType".into(), "Background".into());
    dict.insert(
        "AssociatedBundleIdentifiers".into(),
        plist::Value::Array(vec!["cafe.tito.agent-screen.control".into()]),
    );
    let mut env = plist::Dictionary::new();
    env.insert(
        "AGENT_SCREEN_ROOT".into(),
        root.to_string_lossy().to_string().into(),
    );
    env.insert(
        "PATH".into(),
        "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin".into(),
    );
    dict.insert("EnvironmentVariables".into(), plist::Value::Dictionary(env));
    for field in ["StandardOutPath", "StandardErrorPath"] {
        dict.insert(field.into(), log.to_string_lossy().to_string().into());
    }
    Ok(plist::Value::Dictionary(dict))
}
fn write_definitions(root: &Path, id: &str, autostart: bool) -> Result<()> {
    fs::create_dir_all(runtime(root, id))?;
    fs::create_dir_all(home().join("Library/Logs/Agent Screen"))?;
    let mut bytes = vec![];
    definition(root, id)?.to_writer_xml(&mut bytes)?;
    write_atomic(&definition_path(root, id), &bytes)?;
    if autostart {
        write_atomic(&login(id), &bytes)?;
    } else if login(id).exists() {
        fs::remove_file(login(id))?;
    }
    Ok(())
}
fn configured(root: &Path, id: &str) -> bool {
    id == "smalltv" || runtime(root, id).join("config.json").is_file()
}
pub fn status(root: &Path, id: &str) -> Result<Value> {
    validate(id)?;
    let saved = read_json(runtime(root, id).join("status.json"));
    let mut error = Value::Null;
    let j = match job(id) {
        Ok(j) => j,
        Err(e) => {
            error = json!(e.to_string());
            Job::default()
        }
    };
    let pid = pid(root, id, &j, true);
    let fresh = pid.is_some()
        && saved["pid"].as_i64() == pid.map(|p| p as i64)
        && now() - saved["checked_at"].as_f64().unwrap_or(0.) >= 0.
        && now() - saved["checked_at"].as_f64().unwrap_or(0.) < 35.;
    let acknowledged = fresh
        && saved[if id == "smalltv" {
            "delivered"
        } else {
            "acknowledged"
        }] == true;
    if fresh && saved["error"].is_string() {
        error = json!(string(&saved["error"])
            .chars()
            .take(240)
            .collect::<String>())
    }
    let configured = configured(root, id);
    let state = if !configured {
        "unconfigured"
    } else if !error.is_null() {
        "error"
    } else if acknowledged {
        "synced"
    } else if pid.is_some() {
        "waiting"
    } else if j.loaded {
        "restarting"
    } else {
        "stopped"
    };
    let pref = preferences(root);
    let ip = if id == "smalltv" {
        let v = read_json(root.join("runtime/device-kind.json"));
        if v["ip"].is_string() {
            v["ip"].clone()
        } else {
            json!("192.168.31.151")
        }
    } else {
        read_json(runtime(root, id).join("config.json"))["ip"].clone()
    };
    Ok(
        json!({"id":id,"name":name(id),"configured":configured,"managed":j.loaded||pref["devices"][id]["managed"]==true||login(id).exists(),"loaded":j.loaded,"running":pid.is_some(),"pid":pid,"autostart":login(id).is_file(),"enabled":j.loaded||pref["devices"][id]["enabled"]==true,"auto_restart":j.loaded,"acknowledged":acknowledged,"status":state,"error":error,"ip":ip,"checked_at":if fresh{saved["checked_at"].clone()}else{Value::Null},"preview":if id=="smalltv"{root.join("previews/current.png")}else{runtime(root,id).join("preview/strip.png")},"log":home().join("Library/Logs/Agent Screen").join(format!("{id}.log")),"backend":if pid.is_some_and(|p|process_matches(root,id,p,false)){"rust"}else{"inactive"}}),
    )
}
pub fn all_status(root: &Path) -> Result<Vec<Value>> {
    IDS.iter().map(|id| status(root, id)).collect()
}
fn stop_worker(root: &Path, id: &str) -> Result<()> {
    let j = job(id)?;
    let p = pid(root, id, &j, true);
    if j.loaded {
        let out = ctl(&["bootout", &target(id)], false)?;
        ensure!(out.status.success() || !job(id)?.loaded, "后台停止失败");
    } else if let Some(p) = p {
        unsafe {
            libc::kill(p, libc::SIGTERM);
        }
    }
    let start = Instant::now();
    let rt = runtime(root, id);
    fs::create_dir_all(&rt)?;
    let l = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(rt.join("bridge.lock"))?;
    loop {
        let running = p.is_some_and(|p| process_matches(root, id, p, true));
        if !running && l.try_lock_exclusive().is_ok() {
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(65),
            "后台仍在停止，未强制中断恢复"
        );
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}
fn start_locked(root: &Path, id: &str) -> Result<Value> {
    validate(id)?;
    ensure!(configured(root, id), "设备尚未配置");
    ensure!(root.join("agent-screen").is_file(), "Rust 后台程序不存在");
    let pref = preferences(root);
    let autostart = pref["devices"][id]["autostart"]
        .as_bool()
        .unwrap_or_else(|| login(id).is_file());
    let j = job(id)?;
    let expected = format!("{}", root.join("agent-screen").display());
    let matches = j.loaded
        && j.text.lines().any(|line| line.trim() == expected)
        && j.text.contains("AGENT_SCREEN_ROOT");
    write_definitions(root, id, autostart)?;
    save_preference(
        root,
        id,
        json!({"managed":true,"enabled":true,"autostart":autostart,"backend":"rust"}),
    )?;
    if !matches {
        stop_worker(root, id)?;
        ctl(&["enable", &target(id)], true)?;
        ctl(
            &[
                "bootstrap",
                &domain(),
                &definition_path(root, id).to_string_lossy(),
            ],
            true,
        )?;
    } else {
        ctl(&["kickstart", &target(id)], true)?;
    }
    let start = Instant::now();
    loop {
        let row = status(root, id)?;
        if row["loaded"] == true && row["running"] == true {
            return Ok(row);
        }
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "后台尚未启动，请查看运行日志"
        );
        thread::sleep(Duration::from_millis(200));
    }
}
pub fn start(root: &Path, id: &str) -> Result<Value> {
    validate(id)?;
    let _l = lock(root)?;
    start_locked(root, id)
}
pub fn stop(root: &Path, id: &str) -> Result<Value> {
    validate(id)?;
    let _l = lock(root)?;
    save_preference(root, id, json!({"managed":true,"enabled":false}))?;
    stop_worker(root, id)?;
    if id == "smalltv" {
        crate::worker::restore_small(root)?;
    }
    status(root, id)
}
pub fn autostart(root: &Path, id: &str, enabled: bool) -> Result<Value> {
    validate(id)?;
    let _l = lock(root)?;
    write_definitions(root, id, enabled)?;
    if enabled {
        ctl(&["enable", &target(id)], true)?;
    }
    save_preference(root, id, json!({"managed":true,"autostart":enabled}))?;
    status(root, id)
}
pub fn all_action(root: &Path, action: &str) -> Result<Vec<Value>> {
    if action == "start" {
        crate::grok::ensure_service(root)?;
    }
    let mut errors = vec![];
    for id in IDS {
        if !configured(root, id) {
            continue;
        }
        let r = if action == "start" {
            start(root, id)
        } else {
            stop(root, id)
        };
        if let Err(e) = r {
            errors.push(format!("{}：{}", name(id), e))
        }
    }
    ensure!(errors.is_empty(), "{}", errors.join("；"));
    all_status(root)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn definitions_use_rust_with_recovery_and_no_credentials() {
        let v = definition(Path::new("/tmp/agent-screen-test"), "times-gate").unwrap();
        let d = v.as_dictionary().unwrap();
        let args = d["ProgramArguments"].as_array().unwrap();
        assert_eq!(
            args[0].as_string(),
            Some("/tmp/agent-screen-test/agent-screen")
        );
        assert_eq!(d["RunAtLoad"].as_boolean(), Some(true));
        assert_eq!(d["KeepAlive"].as_boolean(), Some(true));
        let mut bytes = vec![];
        v.to_writer_xml(&mut bytes).unwrap();
        let s = String::from_utf8(bytes).unwrap();
        assert!(!s.contains("python"));
        assert!(!s.contains("local_token"));
    }
    #[test]
    fn rejects_unknown_device() {
        assert!(definition(Path::new("/tmp"), "../x").is_err());
    }
}
