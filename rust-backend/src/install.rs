//! Reversible installation into Application Support, retaining private state.
use crate::{
    common::{home, now, read_json, write_atomic, write_json},
    services,
};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::Path,
};
fn tree(source: &Path, dest: &Path) -> Result<()> {
    ensure!(!source.is_symlink(), "资源目录不能是符号链接");
    fs::create_dir_all(dest)?;
    for e in fs::read_dir(source)? {
        let e = e?;
        let p = e.path();
        let d = dest.join(e.file_name());
        ensure!(!p.is_symlink(), "资源文件不能是符号链接");
        if p.is_dir() {
            tree(&p, &d)?;
        } else if p.is_file() {
            write_atomic(&d, &fs::read(&p)?)?;
        }
    }
    Ok(())
}
pub fn install(root: &Path, source: &Path, dry: bool) -> Result<Value> {
    let source = source.canonicalize()?;
    ensure!(
        source.join("fonts/MiSans-Bold.ttf").is_file() && source.join("icons").is_dir(),
        "源目录缺少显示资源"
    );
    let exe = std::env::current_exe()?;
    let plan = json!({"ok":true,"dry_run":dry,"source_root":source,"backend_root":root,"binary":root.join("agent-screen"),"preserve_runtime":true,"devices":services::all_status(root)?});
    if dry {
        return Ok(plan);
    }
    // Import a first installation before creating the backup directory under runtime.
    // Subsequent updates always retain the already installed state.
    if !root.join("runtime").exists() && source.join("runtime").is_dir() {
        tree(&source.join("runtime"), &root.join("runtime"))?;
    }
    let stamp = now() as u64;
    let backup = root
        .join("runtime/services")
        .join(format!("before-rust-{stamp}"));
    fs::create_dir_all(&backup)?;
    for id in services::IDS {
        let p = home()
            .join("Library/LaunchAgents")
            .join(format!("cafe.tito.agent-screen.{id}.plist"));
        if p.exists() {
            write_atomic(&backup.join(p.file_name().unwrap()), &fs::read(&p)?)?;
        }
        if services::status(root, id)?["configured"] == true {
            services::stop(root, id)?;
        }
    }
    fs::create_dir_all(root)?;
    let old = root.join("agent-screen");
    if old.exists() {
        fs::copy(&old, backup.join("agent-screen"))?;
        fs::set_permissions(
            backup.join("agent-screen"),
            fs::Permissions::from_mode(0o700),
        )?;
    }
    for folder in ["fonts", "icons", "licenses", "visuals"] {
        let src = source.join(folder);
        if src.is_dir() {
            tree(&src, &root.join(folder))?;
        }
    }
    for folder in ["runtime", "previews"] {
        let src = source.join(folder);
        let dst = root.join(folder);
        if !dst.exists() {
            if src.is_dir() {
                tree(&src, &dst)?;
            } else {
                fs::create_dir_all(&dst)?;
            }
        }
        if src.exists() && !src.is_symlink() && src != dst {
            let old = source.join(format!("{folder}.before-rust-{stamp}"));
            fs::rename(&src, &old)?;
            symlink(&dst, &src)?;
        } else if !src.exists() {
            symlink(&dst, &src)?;
        }
    }
    let credentials = root.join("runtime/native-credentials.json");
    if !credentials.exists() && source.join("firmware/credentials.local.json").is_file() {
        write_atomic(
            &credentials,
            &fs::read(source.join("firmware/credentials.local.json"))?,
        )?;
    }
    write_atomic(&old, &fs::read(exe)?)?;
    fs::set_permissions(&old, fs::Permissions::from_mode(0o700))?;
    crate::worker::preview_themes(root)?;
    let mut metadata = read_json(root.join("runtime/services/installation.json"));
    metadata["backend_root"] = json!(root);
    metadata["source_root"] = json!(source);
    metadata["backend"] = json!("rust");
    metadata["version"] = json!(env!("CARGO_PKG_VERSION"));
    metadata["installed_at"] = json!(now());
    write_json(root.join("runtime/services/installation.json"), &metadata)?;
    let hooks = crate::control::migrate_hooks(root)?;
    stop_legacy_grok(root)?;
    crate::grok::ensure_service(root)?;
    Ok(json!({"ok":true,"installed":root,"backup":backup,"hooks":hooks,"started":false}))
}

fn stop_legacy_grok(root: &Path) -> Result<()> {
    let pid = fs::read_to_string(root.join("runtime/grok-worker.pid"))
        .ok()
        .and_then(|p| p.trim().parse::<i32>().ok())
        .filter(|p| *p > 1);
    let Some(pid) = pid else { return Ok(()) };
    let expected = format!("{} run", root.join("grok_bridge.py").display());
    let matches = || -> bool {
        services::command_output("/bin/ps", &["-p", &pid.to_string(), "-o", "command="], 5)
            .ok()
            .is_some_and(|o| {
                let text = String::from_utf8_lossy(&o.stdout);
                text.trim().ends_with(&expected) || text.contains(&(expected.clone() + " "))
            })
    };
    if !matches() {
        return Ok(());
    }
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let started = std::time::Instant::now();
    while matches() {
        ensure!(
            started.elapsed().as_secs() < 15,
            "旧 Grok 后台仍在退出，未启动重复进程"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(())
}
