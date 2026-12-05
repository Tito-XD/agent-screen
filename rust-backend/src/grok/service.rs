//! Opt-in launchd supervision, independent of either display's lifecycle.
use super::{consent, GrokPoller};
use crate::{
    common::{home, now, write_atomic},
    services::command_output,
};
use anyhow::{ensure, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Output,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
const LABEL: &str = "cafe.tito.agent-screen.grok";
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn terminate(_: i32) {
    STOP.store(true, Ordering::Relaxed)
}
fn domain() -> String {
    format!("gui/{}", unsafe { libc::getuid() })
}
fn target() -> String {
    format!("{}/{LABEL}", domain())
}
fn login() -> PathBuf {
    home()
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"))
}
fn ctl(args: &[&str]) -> Result<Output> {
    command_output(
        "/bin/launchctl",
        args,
        if args.first() == Some(&"bootout") {
            65
        } else {
            15
        },
    )
}
fn loaded() -> Result<Option<String>> {
    let out = ctl(&["print", &target()])?;
    if out.status.success() {
        return Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned()));
    }
    let error = String::from_utf8_lossy(&out.stderr);
    ensure!(
        out.status.code() == Some(113) || error.contains("Could not find service"),
        "无法读取 Grok 后台服务"
    );
    Ok(None)
}
pub fn definition(root: &Path) -> Result<plist::Value> {
    let mut dict = plist::Dictionary::new();
    dict.insert("Label".into(), LABEL.into());
    dict.insert(
        "ProgramArguments".into(),
        plist::Value::Array(vec![
            root.join("agent-screen")
                .to_string_lossy()
                .to_string()
                .into(),
            "grok-run".into(),
        ]),
    );
    dict.insert(
        "WorkingDirectory".into(),
        home().to_string_lossy().to_string().into(),
    );
    dict.insert("RunAtLoad".into(), true.into());
    dict.insert("KeepAlive".into(), true.into());
    dict.insert("ThrottleInterval".into(), 10i64.into());
    dict.insert("ExitTimeOut".into(), 30i64.into());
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
    env.insert("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into());
    dict.insert("EnvironmentVariables".into(), plist::Value::Dictionary(env));
    let log = home().join("Library/Logs/Agent Screen/grok.log");
    for key in ["StandardOutPath", "StandardErrorPath"] {
        dict.insert(key.into(), log.to_string_lossy().to_string().into());
    }
    Ok(plist::Value::Dictionary(dict))
}
pub fn ensure_service(root: &Path) -> Result<()> {
    if !consent(root) {
        return stop_service(root);
    }
    ensure!(
        root.join("agent-screen").is_file(),
        "Rust Grok 后台程序不存在"
    );
    let path = login();
    let mut bytes = Vec::new();
    definition(root)?.to_writer_xml(&mut bytes)?;
    fs::create_dir_all(home().join("Library/Logs/Agent Screen"))?;
    write_atomic(&path, &bytes)?;
    let current = loaded()?;
    let expected = root.join("agent-screen").to_string_lossy().to_string();
    let matches = current.as_ref().is_some_and(|text| {
        text.lines().any(|line| line.trim() == expected)
            && text.contains("grok-run")
            && text.contains("AGENT_SCREEN_ROOT")
    });
    if !matches {
        if current.is_some() {
            let out = ctl(&["bootout", &target()])?;
            ensure!(
                out.status.success() || loaded()?.is_none(),
                "Grok 后台停止失败"
            );
        }
        ensure!(
            ctl(&["enable", &target()])?.status.success(),
            "Grok 后台启用失败"
        );
        ensure!(
            ctl(&["bootstrap", &domain(), &path.to_string_lossy()])?
                .status
                .success(),
            "Grok 后台启动失败"
        );
    } else {
        ensure!(
            ctl(&["kickstart", &target()])?.status.success(),
            "Grok 后台启动失败"
        );
    }
    Ok(())
}
pub fn stop_service(_root: &Path) -> Result<()> {
    let path = login();
    if path.exists() {
        fs::remove_file(path)?;
    }
    if loaded()?.is_some() {
        let out = ctl(&["bootout", &target()])?;
        ensure!(
            out.status.success() || loaded()?.is_none(),
            "Grok 后台停止失败"
        );
    }
    Ok(())
}
pub fn run_loop(root: &Path) -> Result<()> {
    if !consent(root) {
        return Ok(());
    }
    STOP.store(false, Ordering::Relaxed);
    unsafe {
        libc::signal(libc::SIGTERM, terminate as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, terminate as *const () as libc::sighandler_t);
    }
    let mut poller = GrokPoller::new(root);
    while !STOP.load(Ordering::Relaxed) && consent(root) {
        poller.poll(now())?;
        let next = Instant::now() + Duration::from_secs(1);
        while !STOP.load(Ordering::Relaxed) && Instant::now() < next {
            thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grok_job_is_rust_only_and_never_carries_credentials() {
        let value = definition(Path::new("/tmp/agent-screen-test")).unwrap();
        let d = value.as_dictionary().unwrap();
        assert_eq!(
            d["ProgramArguments"].as_array().unwrap()[1].as_string(),
            Some("grok-run")
        );
        assert_eq!(d["RunAtLoad"].as_boolean(), Some(true));
        assert_eq!(d["KeepAlive"].as_boolean(), Some(true));
        let mut bytes = Vec::new();
        value.to_writer_xml(&mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("python"));
        assert!(!text.contains("token"));
        assert!(!text.contains("Authorization"));
    }
}
