//! JSON command interface used directly by the native window and local tools.
use crate::{
    common::{self, home, now, number, read_json, string, write_atomic, write_json},
    services, state,
    transport::{SmallTransport, StockDevice},
    weather, worker,
};
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read},
    path::Path,
};
fn input(max: u64) -> Result<Value> {
    let mut bytes = Vec::new();
    io::stdin().take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "输入数据过长");
    Ok(serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("输入 JSON 格式无效"))?)
}
use crate::render::{canonical, idle_pet};
fn agent_rows(root: &Path, payload: &Value) -> Vec<Value> {
    let mut rows = vec![];
    for source in payload["source_status"].as_array().into_iter().flatten() {
        let id = string(&source["id"]);
        let records: Vec<_> = payload["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| canonical(string(&r["source"])) == id)
            .cloned()
            .collect();
        let lifecycle = source["capability"] == "lifecycle";
        let live: Vec<_> = records
            .iter()
            .filter(|r| {
                lifecycle
                    && r["metadata_only"] != true
                    && matches!(
                        string(&r["state"]),
                        "working" | "waiting" | "question" | "error" | "done"
                    )
            })
            .cloned()
            .collect();
        let selected = state::select_screens(
            &json!({"sessions":if live.is_empty(){records.iter().filter(|r|r["metadata_only"]!=true).cloned().collect::<Vec<_>>()}else{live.clone()}}),
        );
        let selected = &selected[0];
        let label = match string(&source["status"]) {
            "missing" => "未发现",
            "unverified" => "未验证",
            "readable" => {
                if lifecycle {
                    "已读取"
                } else {
                    "仅记录"
                }
            }
            "unavailable" => "读取失败",
            _ => "未收到",
        };
        let sessions: Vec<_> = live.iter().map(|r| {
            let selected = state::select_screens(&json!({"sessions":[r]}));
            let s = &selected[0];
            let mut row = json!({"id":s["session_id"],"source":id,"state":s["state"],"title":s["title"],"project":s["project"],"elapsed_seconds":s["elapsed_seconds"]});
            for field in ["is_subagent", "parent_session_id", "agent_path", "agent_nickname", "agent_kind"] {
                if let Some(value) = s.get(field) {
                    row[field] = value.clone();
                }
            }
            row.as_object_mut().unwrap().extend(state::display_semantics(s).as_object().unwrap().clone());
            row
        }).collect();
        let icon = root.join("icons").join(format!("{}.png", canonical(id)));
        let mut row = json!({"id":id,"name":source["name"],"status":label,"capability":source["capability"],"active":!live.is_empty(),"state":if lifecycle{selected["state"].clone()}else{json!("unknown")},"active_session_count":live.len(),"project":selected["project"],"title":selected["title"],"received":!records.is_empty(),"session_count":records.len(),"sessions":sessions,"icon_path":if icon.is_file(){icon.to_string_lossy().to_string()}else{String::new()}});
        if lifecycle {
            row.as_object_mut().unwrap().extend(
                state::display_semantics(selected)
                    .as_object()
                    .unwrap()
                    .clone(),
            );
        }
        rows.push(row);
    }
    fn rank(r: &Value) -> (bool, u8, String) {
        (
            !r["active"].as_bool().unwrap_or(false),
            match string(&r["state"]) {
                "approval" => 0,
                "question" => 1,
                "error" => 2,
                "working" => 3,
                "done" => 4,
                "unknown" => 5,
                _ => 6,
            },
            string(&r["name"]).to_lowercase(),
        )
    }
    rows.sort_by_key(rank);
    rows
}
fn device_status(root: &Path) -> Value {
    let path = root.join("runtime/device-status.json");
    let cached = read_json(&path);
    let kind = read_json(root.join("runtime/device-kind.json"));
    let protocol = kind["protocol"].as_str().unwrap_or("stock");
    if now() - number(&cached["checked_at"], 0.) >= 0.
        && now() - number(&cached["checked_at"], 0.) < 12.
        && cached["device"]["protocol"] == protocol
    {
        return cached["device"].clone();
    }
    let ip = worker::small_ip(root);
    let mut value =
        json!({"ip":ip,"reachable":false,"brightness":null,"theme":null,"protocol":protocol});
    let native = SmallTransport::new(root, &ip).and_then(|d| d.state());
    if let Ok(state) = native {
        value["reachable"] = json!(true);
        value["theme"] = json!("native");
        value["protocol"] = json!("native");
        value["brightness"] = state["brightness"].clone();
        let _ = write_json(
            root.join("runtime/device-kind.json"),
            &json!({"protocol":"native","ip":ip}),
        );
    } else if protocol != "native" {
        if let Ok(device) = StockDevice::new(root, &ip) {
            if let Ok(state) = device.state() {
                value["reachable"] = json!(true);
                value["theme"] = state["theme"].clone();
                if let Ok(bytes) = device.get("/brt.json") {
                    if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                        value["brightness"] = v["brt"].clone();
                    }
                }
            }
        }
    }
    let _ = write_json(path, &json!({"checked_at":now(),"device":value}));
    value
}
fn current_display_matches(persisted: &Value, view: &Value) -> bool {
    // The shared collector keeps completion notices for other consumers. ACK
    // matching must use the same 15-second SmallTV presentation as its worker.
    let mut expected = view.clone();
    worker::SmallIdleTimer::default().apply(&mut expected, number(&view["now"], now()));
    let view = &expected;
    if persisted["mode"] != view["mode"] {
        return false;
    }
    if view["mode"] != "work" {
        return true;
    }
    let current_pages: Vec<_> = view["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| json!([p["source"], p["session_id"], p["state"], p["title"]]))
        .collect();
    persisted["pages"] == json!(current_pages)
        && persisted["content_signature"] == worker::small_content_signature(view)
}
pub fn snapshot(root: &Path) -> Result<Value> {
    let s = common::settings(root);
    let mut collector = state::Collector::new(root);
    let view = collector.snapshot(now())?;
    let payload = &view["payload"];
    let persisted = read_json(root.join("runtime/status.json"));
    let devices = services::all_status(root)?;
    let device = device_status(root);
    let small = devices
        .iter()
        .find(|d| d["id"] == "smalltv")
        .cloned()
        .unwrap_or(json!({}));
    let running = small["running"] == true;
    let selected = view["pages"]
        .as_array()
        .and_then(|p| p.first())
        .cloned()
        .unwrap_or(json!({}));
    let mode = persisted["mode"].as_str().unwrap_or("work");
    let delivered = small["acknowledged"] == true
        && persisted["delivered"] == true
        && device["reachable"] == true
        && device["brightness"] == s["brightness"]
        && persisted["render_settings"] == worker::render_settings(&s)
        && current_display_matches(&persisted, &view);
    let _ = weather::schedule(root, false);
    let mut result = json!({"running":running,"device":device,"devices":devices,"screen":{"source":selected["source"],"state":if mode=="work"{selected["state"].clone()}else{json!(mode)},"mode":mode,"updated_at":persisted["checked_at"],"carousel_count":persisted["carousel_count"],"carousel_interval_seconds":if device["protocol"]=="native"{30}else{5}},"settings":s,"agents":agent_rows(root,payload),"delivered":delivered,"stats":view["stats"],"integrations":{"grok":crate::grok::integration_status(root)},"weather":weather::snapshot(root,now()),"backend":"rust"});
    result["pets"] = idle_pet::catalog(root);
    if mode == "work" {
        result["screen"].as_object_mut().unwrap().extend(
            state::display_semantics(&selected)
                .as_object()
                .unwrap()
                .clone(),
        );
    }
    let mut problems = vec![];
    if device["reachable"] != true {
        problems.push("小屏未连接")
    }
    if payload["paused"] == true {
        problems.push("状态读取已暂停")
    }
    if !problems.is_empty() {
        result["error"] = json!(problems.join("；"));
    }
    Ok(result)
}
fn validate_settings(v: &Value) -> Result<()> {
    let obj = v
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("设置格式无效"))?;
    ensure!(
        obj.keys().all(|k| [
            "font_size",
            "brightness",
            "show_title",
            "animation",
            "color_mode",
            "custom_color",
            "work_theme",
            "idle_theme",
            "dot_pattern"
        ]
        .contains(&k.as_str())),
        "设置格式无效"
    );
    for (k, lo, hi) in [("font_size", 60, 82), ("brightness", 1, 255)] {
        ensure!(
            v[k].as_i64().is_some_and(|n| n >= lo && n <= hi),
            "{k}超出范围"
        );
    }
    for k in ["show_title", "animation"] {
        ensure!(v[k].is_boolean(), "{k}必须是开关值");
    }
    ensure!(
        ["agent", "custom"].contains(&string(&v["color_mode"])),
        "颜色模式无效"
    );
    ensure!(
        v["work_theme"] == "classic"
            && ["clock", "system", "sky", "pet"].contains(&string(&v["idle_theme"])),
        "主题无效"
    );
    ensure!(
        common::DOT_PATTERNS.contains(&string(&v["dot_pattern"])),
        "点阵动画无效"
    );
    let c = string(&v["custom_color"]);
    ensure!(
        c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()),
        "颜色必须为 #RRGGBB"
    );
    Ok(())
}
fn update(root: &Path, values: &Value) -> Result<Value> {
    let before = common::settings(root);
    let mut after = before.clone();
    for (k, v) in values
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("设置格式无效"))?
    {
        after[k] = v.clone()
    }
    common::migrate_retired_themes(&mut after);
    validate_settings(&after)?;
    after["custom_color"] = json!(string(&after["custom_color"]).to_uppercase());
    if before["brightness"] != after["brightness"] {
        let ip = worker::small_ip(root);
        let brightness = after["brightness"].as_u64().unwrap() as u8;
        if read_json(root.join("runtime/device-kind.json"))["protocol"] == "native" {
            SmallTransport::new(root, &ip)?.set_brightness(brightness)?;
        } else {
            StockDevice::new(root, &ip)?.set_brightness(brightness)?;
        }
        let _ = fs::remove_file(root.join("runtime/device-status.json"));
    }
    write_json(root.join("runtime/settings.json"), &after)?;
    Ok(json!({"ok":true,"settings":after}))
}
fn device_action(root: &Path, action: &str, v: &Value) -> Result<Value> {
    let obj = v
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("设备操作格式无效"))?;
    ensure!(
        obj.len() == if action == "device-autostart" { 2 } else { 1 }
            && obj
                .keys()
                .all(|k| k == "device" || (action == "device-autostart" && k == "enabled")),
        "设备操作格式无效"
    );
    let id = string(&v["device"]);
    let row = match action {
        "device-start" => services::start(root, id)?,
        "device-stop" => services::stop(root, id)?,
        _ => services::autostart(
            root,
            id,
            v["enabled"]
                .as_bool()
                .ok_or_else(|| anyhow::anyhow!("登录启动设置必须为开或关"))?,
        )?,
    };
    Ok(json!({"ok":true,"device":row}))
}
fn pet_select(root: &Path, value: &Value) -> Result<Value> {
    ensure!(
        value.as_object().is_some_and(|object| object.len() == 1) && value["id"].is_string(),
        "桌宠选择格式无效"
    );
    Ok(json!({"ok":true,"pets":idle_pet::select(root, string(&value["id"]))?}))
}
fn quote(s: &str) -> String {
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b))
    {
        s.into()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}
pub fn migrate_hooks(root: &Path) -> Result<Value> {
    let path = home().join(".cursor/hooks.json");
    if !path.exists() {
        return Ok(json!({"ok":true,"changed":false}));
    }
    ensure!(!path.is_symlink(), "不能替换符号链接 hooks 配置");
    let original = fs::read(&path)?;
    ensure!(original.len() <= 4 * 1024 * 1024, "Hooks 配置过大");
    let mut v: Value = serde_json::from_slice(&original)?;
    ensure!(
        v["version"] == 1 && v["hooks"].is_object(),
        "Hooks 配置格式无效"
    );
    let installed = read_json(root.join("runtime/services/installation.json"));
    let source = installed["source_root"].as_str().unwrap_or("");
    let mut helpers = vec![
        home().join(".cursor/agent-screen/cursor_hook.py"),
        root.join("cursor_hook.py"),
    ];
    if Path::new(source).is_absolute() && Path::new(source).join("cursor_hook.py").is_file() {
        helpers.push(Path::new(source).join("cursor_hook.py"));
    }
    let owned: Vec<_> = helpers
        .iter()
        .map(|p| format!("/usr/bin/python3 {}", quote(&p.to_string_lossy())))
        .collect();
    let command = format!(
        "{} cursor-hook",
        quote(&root.join("agent-screen").to_string_lossy())
    );
    let mut changes = 0;
    for entries in v["hooks"].as_object_mut().unwrap().values_mut() {
        let entries = entries
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("Hooks 配置格式无效"))?;
        for entry in entries {
            if owned.iter().any(|old| entry["command"] == *old) {
                entry["command"] = json!(command);
                changes += 1;
            }
        }
    }
    if changes > 0 {
        let backup = root
            .join("runtime/cursor-hooks-backups")
            .join(format!("before-rust-{}.json", now() as u64));
        write_atomic(&backup, &original)?;
        ensure!(fs::read(&path)? == original, "Hooks 配置已变化，请重试");
        write_json(path, &v)?;
    }
    Ok(json!({"ok":true,"changed":changes>0,"entry_count":changes}))
}
pub fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let action = args.first().map(String::as_str).unwrap_or("status");
    let root = common::root();
    let result = match action {
        "run" => {
            worker::run(&root, args.get(1).map(String::as_str).unwrap_or("smalltv"))?;
            return Ok(());
        }
        "install" => {
            ensure!(args.len() >= 2, "需要源码目录");
            crate::install::install(
                &root,
                Path::new(&args[1]),
                args.get(2).is_some_and(|s| s == "--dry-run"),
            )?
        }
        "status" => snapshot(&root)?,
        "pets" => idle_pet::catalog(&root),
        "pet-select" => pet_select(&root, &input(4096)?)?,
        "observe" => state::fetch_state(None, now(), &root.join("runtime"))?,
        "snapshot" => state::Collector::new(&root).snapshot(now())?,
        "set" => update(&root, &input(4096)?)?,
        "start" | "stop" => json!({"ok":true,"devices":services::all_action(&root,action)?}),
        "device-start" | "device-stop" | "device-autostart" => {
            device_action(&root, action, &input(4096)?)?
        }
        "weather-search" => {
            let v = input(4096)?;
            ensure!(
                v.as_object().is_some_and(|o| o.len() == 1) && v["query"].is_string(),
                "城市搜索格式无效"
            );
            json!({"ok":true,"results":weather::search(string(&v["query"]))?})
        }
        "weather-set" => json!({"ok":true,"weather":weather::configure(&root,&input(4096)?)?}),
        "weather-refresh" => {
            weather::schedule(&root, true)?;
            json!({"ok":true,"weather":weather::snapshot(&root,now())})
        }
        "weather-fetch" => {
            ensure!(args.len() == 3, "天气任务参数无效");
            weather::fetch(&root, &args[1], &args[2])?;
            return Ok(());
        }
        "wifi-status" => {
            json!({"ok":true,"device":SmallTransport::new(&root,"192.168.4.1")?.state()?})
        }
        "wifi" => {
            let v = input(4096)?;
            ensure!(
                v.as_object().is_some_and(|o| o.len() == 2)
                    && v["ssid"].is_string()
                    && v["password"].is_string(),
                "Wi-Fi 设置格式无效"
            );
            let result = SmallTransport::new(&root, "192.168.4.1")?
                .configure_wifi(string(&v["ssid"]), string(&v["password"]))?;
            let _ = fs::remove_file(root.join("runtime/device-status.json"));
            result
        }
        "grok-connect" => crate::grok::connect(&root)?,
        "grok-disconnect" => crate::grok::disconnect(&root)?,
        "grok-run" => {
            crate::grok::run_loop(&root)?;
            return Ok(());
        }
        "cursor-hook" => state::record_cursor_event(
            &home().join(".cursor/agent-screen/events"),
            &input(1024 * 1024)?,
            now(),
        )?,
        "migrate-hooks" => migrate_hooks(&root)?,
        "preview" => worker::preview(&root, args.iter().any(|v| v == "--clock"))?,
        "preview-themes" => worker::preview_themes(&root)?,
        "restore" => services::stop(&root, "smalltv")?,
        "render-fixture" => {
            ensure!(args.len() == 3, "Fixture 参数无效");
            let fixture = read_json(&args[1]);
            let out = Path::new(&args[2]);
            fs::create_dir_all(out)?;
            let view = &fixture["view"];
            let settings = &fixture["settings"];
            let elapsed = number(&fixture["elapsed"], 0.);
            let small = crate::render::render_small(
                &root,
                view,
                settings,
                elapsed,
                number(&fixture["phase"], 0.),
            )?;
            small.image.save(out.join("small.png"))?;
            let panels = crate::render::render_gate(
                &root,
                view,
                settings,
                elapsed,
                number(&fixture["phase"], 0.),
            )?;
            for (i, p) in panels.iter().enumerate() {
                p.image.save(out.join(format!("gate-{}.png", i + 1)))?;
            }
            json!({"ok":true,"small":small.meta,"gate":panels.iter().map(|p|&p.meta).collect::<Vec<_>>()})
        }
        _ => bail!("未知操作"),
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pet_selection_command_rejects_unexpected_input_without_writing_state() {
        let root = tempfile::tempdir().unwrap();
        for value in [
            json!(null),
            json!([]),
            json!({}),
            json!({"id":3}),
            json!({"id":"original","path":"/tmp"}),
            json!({"id":"../standby"}),
        ] {
            assert!(pet_select(root.path(), &value).is_err());
        }
        assert!(!root.path().join("runtime").exists());
    }
    #[test]
    fn control_sessions_preserve_current_reason_and_known_progress() {
        let rows = agent_rows(
            Path::new("/tmp"),
            &json!({
                "source_status":[{"id":"codex","name":"Codex","status":"readable","capability":"lifecycle"}],
                "sessions":[
                    {"id":"approval","source":"codex","state":"waiting","detail":"Allow local fixture export","detail_kind":"approval","detail_id":"request:1"},
                    {"id":"work","source":"codex","state":"working","progress":{"kind":"tools","completed":3}},
                    {"id":"unknown","source":"codex","state":"working"}
                ]
            }),
        );
        assert_eq!(rows[0]["detail"], "Allow local fixture export");
        assert_eq!(rows[0]["sessions"][0]["detail_id"], "request:1");
        let sessions = rows[0]["sessions"].as_array().unwrap();
        let work = sessions.iter().find(|r| r["id"] == "work").unwrap();
        assert_eq!(work["progress"], json!({"kind":"tools","completed":3}));
        let unknown = sessions.iter().find(|r| r["id"] == "unknown").unwrap();
        assert!(unknown.get("progress").is_none());
        assert!(unknown.get("detail").is_none());
    }
    #[test]
    fn delivery_requires_the_current_reason_and_progress_snapshot() {
        let mut view = json!({"mode":"work","pages":[{"source":"codex","session_id":"a","state":"question","title":"Choose","detail_kind":"question","detail":"First question","detail_id":"call:0"}]});
        let persisted = json!({"mode":"work","pages":[["codex","a","question","Choose"]],"content_signature":worker::small_content_signature(&view)});
        assert!(current_display_matches(&persisted, &view));
        view["pages"][0]["detail"] = json!("Second question");
        assert!(!current_display_matches(&persisted, &view));
        view["pages"][0]["detail"] = json!("First question");
        view["pages"][0]["detail_id"] = json!("call:1");
        assert!(!current_display_matches(&persisted, &view));
        view["pages"][0] = json!({"source":"codex","session_id":"a","state":"working","title":"Task","progress":{"kind":"plan","completed":1,"total":3}});
        let persisted = json!({"mode":"work","pages":[["codex","a","working","Task"]],"content_signature":worker::small_content_signature(&view)});
        assert!(current_display_matches(&persisted, &view));
        view["pages"][0]["progress"]["completed"] = json!(2);
        assert!(!current_display_matches(&persisted, &view));
        let mut old_status = persisted.clone();
        old_status
            .as_object_mut()
            .unwrap()
            .remove("content_signature");
        assert!(!current_display_matches(&old_status, &view));
    }
    #[test]
    fn delivery_uses_small_standby_deadline_without_changing_shared_state() {
        let ended = 1800000000.;
        let mut view = json!({"now":ended+14.999,"mode":"work","source_fresh":true,"has_active":false,
            "pages":[{"source":"codex","session_id":"a","state":"done","title":"Task"}],
            "payload":{"sessions":[{"source":"codex","id":"a","state":"done","updated_at":ended}]}});
        let shown = json!({"mode":"idle"});
        assert!(!current_display_matches(&shown, &view));
        view["now"] = json!(ended + 15.);
        assert!(current_display_matches(&shown, &view));
        assert_eq!(view["mode"], "work");
        view["has_active"] = json!(true);
        view["pages"][0]["state"] = json!("working");
        assert!(!current_display_matches(&shown, &view));
    }
    #[test]
    fn cursor_and_claude_live_sessions_keep_their_source_identity() {
        for source in ["cursor", "claude"] {
            let rows = agent_rows(
                Path::new("/tmp"),
                &json!({
                    "source_status":[{"id":source,"name":source,"status":"readable","capability":"lifecycle"}],
                    "sessions":[{"id":"live","source":source,"state":"working","title":"Project"}]
                }),
            );
            assert_eq!(rows[0]["active"], true);
            assert_eq!(rows[0]["active_session_count"], 1);
        }
    }
    #[test]
    fn settings_reject_unknown_keys() {
        let mut v = common::settings(Path::new("/nonexistent"));
        assert!(validate_settings(&v).is_ok());
        v["idle_theme"] = json!("pet");
        assert!(validate_settings(&v).is_ok());
        for (key, removed) in [
            ("work_theme", "fireflies"),
            ("work_theme", "weather"),
            ("work_theme", "sand"),
            ("work_theme", "pushbox"),
            ("idle_theme", "lava"),
            ("idle_theme", "matrix"),
            ("idle_theme", "garden"),
            ("idle_theme", "aquarium"),
        ] {
            let mut invalid = v.clone();
            invalid[key] = json!(removed);
            assert!(validate_settings(&invalid).is_err());
        }
        v["token"] = json!("x");
        assert!(validate_settings(&v).is_err());
    }
    #[test]
    fn settings_update_migrates_retired_themes_but_rejects_unknown_names() {
        let root = tempfile::tempdir().unwrap();
        let result = update(
            root.path(),
            &json!({"work_theme":"fireflies","idle_theme":"lava","show_title":false}),
        )
        .unwrap();
        assert_eq!(result["settings"]["work_theme"], "classic");
        assert_eq!(result["settings"]["idle_theme"], "clock");
        assert_eq!(result["settings"]["show_title"], false);
        let before = read_json(root.path().join("runtime/settings.json"));
        assert!(update(root.path(), &json!({"idle_theme":"typo"})).is_err());
        assert_eq!(read_json(root.path().join("runtime/settings.json")), before);
    }
    #[test]
    fn dot_pattern_updates_preserve_preferences_and_reject_invalid_values() {
        let root = tempfile::tempdir().unwrap();
        let mut original = common::settings(root.path());
        original["brightness"] = json!(73);
        original["font_size"] = json!(70);
        original["idle_theme"] = json!("pet");
        original["show_title"] = json!(false);
        write_json(root.path().join("runtime/settings.json"), &original).unwrap();
        for pattern in common::DOT_PATTERNS {
            let result = update(root.path(), &json!({"dot_pattern":pattern})).unwrap();
            let mut expected = original.clone();
            expected["dot_pattern"] = json!(pattern);
            assert_eq!(result["settings"], expected);
            for invalid in [
                json!("spin"),
                json!("breathe"),
                json!("ripple"),
                json!("wave"),
                json!("weave"),
                json!("orbit"),
                json!(""),
                json!(null),
                json!(true),
            ] {
                assert!(update(root.path(), &json!({"dot_pattern":invalid})).is_err());
                assert_eq!(
                    read_json(root.path().join("runtime/settings.json")),
                    expected
                );
            }
        }
    }
    #[test]
    fn metadata_is_not_live_activity() {
        let rows = agent_rows(
            Path::new("/tmp"),
            &json!({"source_status":[{"id":"codex","name":"Codex","status":"readable","capability":"metadata"}],"sessions":[{"id":"a","source":"codex","state":"working","metadata_only":true}]}),
        );
        assert_eq!(rows[0]["active"], false);
        assert_eq!(rows[0]["status"], "仅记录");
    }
    #[test]
    fn child_sessions_remain_inspectable_with_parent_identity() {
        let rows = agent_rows(
            Path::new("/tmp"),
            &json!({
                "source_status":[{"id":"codex","name":"Codex","status":"readable","capability":"lifecycle"}],
                "sessions":[{"id":"child","source":"codex","state":"working","title":"Guardian review","is_subagent":true,"parent_session_id":"parent","agent_kind":"guardian"}]
            }),
        );
        assert_eq!(rows[0]["active_session_count"], 1);
        assert_eq!(rows[0]["sessions"][0]["id"], "child");
        assert_eq!(rows[0]["sessions"][0]["parent_session_id"], "parent");
        assert_eq!(rows[0]["sessions"][0]["is_subagent"], true);
    }
}
