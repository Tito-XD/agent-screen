use super::*;
use crate::transport::{changed_rectangles, encode_compact_transition, encode_patch};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}
fn fixture(state: &str, detail: &str) -> Value {
    json!({"mode":"work","work_theme":"classic","source_fresh":true,"now":1794137640.,"timezone":"Asia/Shanghai",
        "holding_request":matches!(state,"approval"|"question"),"_device_transitions":true,
        "pages":[{"source":"codex","session_id":"public-fixture","started_at":1794137617.,
            "title":"优化小屏切换动画","state":state,"elapsed_seconds":23,
            "detail_kind":if state=="working" {"step"} else {state},"detail":detail,"detail_id":"request-1"}],
        "weather":{"enabled":true,"usable":true,"city":{"name":"武汉"},"current":{
            "temperature_c":14,"weather_code":3,"condition":"多云","cloud_cover":60,"wind_speed_kmh":12,"wind_direction_deg":160}}})
}
fn draw(v: &Value) -> Panel {
    render_small(&root(), v, &json!({"animation":false}), 0., 0.).unwrap()
}

fn nudge_frame(
    source: &Value,
    pager: &mut DetailPager,
    tracker: &mut request_nudge::RequestNudge,
    at: f64,
) -> (Value, Panel) {
    let mut shown = source.clone();
    pager.apply(&root(), &mut shown, at, true).unwrap();
    tracker.apply(&mut shown, at, true);
    let panel = draw(&shown);
    (shown, panel)
}

fn acknowledge_nudge(
    pager: &mut DetailPager,
    tracker: &mut request_nudge::RequestNudge,
    panel: &Panel,
    at: f64,
) {
    pager.displayed(panel, at);
    tracker.displayed(panel, at);
}

#[test]
fn request_nudge_changes_brand_pixels_without_changing_reason_or_semantics() {
    for state in ["approval", "question"] {
        let mut original = fixture(state, "需要连接局域网设备，安装已验证的固件。");
        original["pages"][0]["progress"] = json!({"kind":"plan","completed":2,"total":5});
        let brand = draw(&original);
        let text = text_reveal_target(&root(), &original, &json!({}), 0.).unwrap();
        let mut nudged = original.clone();
        nudged["pages"][0]["_request_nudge"] = json!({"key":"public-request","active":true});
        let reminder = draw(&nudged);
        assert_ne!(reminder.image, brand.image);
        assert_eq!(reminder.meta["request_nudge_active"], true);
        assert_eq!(reminder.meta["request_nudge_key"], "public-request");
        for field in [
            "source",
            "session_id",
            "state",
            "title",
            "detail",
            "detail_kind",
            "detail_id",
            "progress",
            "detail_key",
            "transition_key",
            "text_key",
            "text_complete",
        ] {
            assert_eq!(
                reminder.meta[field], brand.meta[field],
                "state={state}, field={field}"
            );
        }
        assert_eq!(
            text_reveal_target(&root(), &nudged, &json!({}), 0.).unwrap(),
            text
        );
        for (x, y, pixel) in reminder.image.enumerate_pixels() {
            if pixel != brand.image.get_pixel(x, y) {
                assert!(
                    (44..175).contains(&y),
                    "reminder changed header/title at {x},{y}"
                );
            }
        }
        // A reminder flag cannot cover, alter or advance the actual reason page.
        original["pages"][0]["detail_page"] = json!(1);
        nudged["pages"][0]["detail_page"] = json!(1);
        let reason = draw(&original);
        let flagged_reason = draw(&nudged);
        assert_eq!(flagged_reason.image, reason.image);
        assert_eq!(flagged_reason.meta["detail_key"], reason.meta["detail_key"]);
        assert_eq!(
            flagged_reason.meta["transition_key"],
            reason.meta["transition_key"]
        );
        assert_eq!(
            text_reveal_target(&root(), &nudged, &json!({}), 0.).unwrap(),
            text_reveal_target(&root(), &original, &json!({}), 0.).unwrap()
        );
    }
}

#[test]
fn request_nudge_waits_for_natural_brand_entry_and_preserves_reason_reading() {
    let source = fixture("approval", "连接局域网设备，安装已验证的固件。");
    let mut pager = DetailPager::default();
    let mut tracker = request_nudge::RequestNudge::default();
    let (_, brand) = nudge_frame(&source, &mut pager, &mut tracker, 0.);
    acknowledge_nudge(&mut pager, &mut tracker, &brand, 0.);
    let (shown, reason) = nudge_frame(&source, &mut pager, &mut tracker, 2.5);
    assert_eq!(shown["pages"][0]["detail_page"], 1);
    acknowledge_nudge(&mut pager, &mut tracker, &reason, 2.5);

    let (shown, brand) = nudge_frame(&source, &mut pager, &mut tracker, 118.);
    assert_eq!(shown["pages"][0]["detail_page"], 0);
    acknowledge_nudge(&mut pager, &mut tracker, &brand, 118.);
    let (shown, midway) = nudge_frame(&source, &mut pager, &mut tracker, 120.1);
    assert_eq!(shown["pages"][0]["detail_page"], 0);
    assert_eq!(midway.meta["request_nudge_active"], false);
    assert_eq!(midway.image, brand.image); // Never interrupt a brand page mid-hold.

    let (shown, next_reason) = nudge_frame(&source, &mut pager, &mut tracker, 120.5);
    assert_eq!(shown["pages"][0]["detail_page"], 1);
    assert_eq!(next_reason.image, reason.image);
    acknowledge_nudge(&mut pager, &mut tracker, &next_reason, 120.5);
    let (shown, reminder) = nudge_frame(&source, &mut pager, &mut tracker, 126.);
    assert_eq!(shown["pages"][0]["detail_page"], 0);
    assert_eq!(reminder.meta["request_nudge_active"], true);
    assert_eq!(reminder.meta["detail_key"], brand.meta["detail_key"]);
    assert_eq!(
        reminder.meta["transition_key"],
        brand.meta["transition_key"]
    );
    acknowledge_nudge(&mut pager, &mut tracker, &reminder, 126.4);
    let (_, still_visible) = nudge_frame(&source, &mut pager, &mut tracker, 128.89);
    assert_eq!(still_visible.meta["request_nudge_active"], true);
    let (shown, restored_reason) = nudge_frame(&source, &mut pager, &mut tracker, 129.);
    assert_eq!(shown["pages"][0]["detail_page"], 1);
    assert_eq!(restored_reason.image, reason.image);
    assert_eq!(source["pages"][0]["detail_page"], Value::Null); // Source never gets presentation state.
}

#[test]
fn request_nudge_same_request_reason_edit_keeps_original_wait_deadline() {
    let mut source = fixture("approval", "连接局域网设备。");
    let mut pager = DetailPager::default();
    let mut tracker = request_nudge::RequestNudge::default();
    let (_, initial) = nudge_frame(&source, &mut pager, &mut tracker, 0.);
    let request_key = initial.meta["request_nudge_key"].clone();
    acknowledge_nudge(&mut pager, &mut tracker, &initial, 0.);
    let (_, reason) = nudge_frame(&source, &mut pager, &mut tracker, 2.5);
    acknowledge_nudge(&mut pager, &mut tracker, &reason, 2.5);

    source["pages"][0]["detail"] = json!("连接局域网设备，安装已验证的固件。");
    let (shown, edited_brand) = nudge_frame(&source, &mut pager, &mut tracker, 119.);
    assert_eq!(shown["pages"][0]["detail_page"], 0);
    assert_eq!(edited_brand.meta["request_nudge_key"], request_key);
    assert_ne!(edited_brand.meta["detail_key"], initial.meta["detail_key"]);
    acknowledge_nudge(&mut pager, &mut tracker, &edited_brand, 119.);
    let (_, edited_reason) = nudge_frame(&source, &mut pager, &mut tracker, 121.5);
    assert_eq!(edited_reason.meta["detail_page"], 1);
    acknowledge_nudge(&mut pager, &mut tracker, &edited_reason, 121.5);
    let (_, reminder) = nudge_frame(&source, &mut pager, &mut tracker, 127.);
    assert_eq!(reminder.meta["request_nudge_key"], request_key);
    assert_eq!(reminder.meta["request_nudge_active"], true);
    assert_eq!(reminder.meta["detail"], source["pages"][0]["detail"]);
}

#[test]
fn request_nudge_ack_timing_does_not_restart_completed_title_typing() {
    let source = fixture("approval", "");
    let settings = json!({"animation":true});
    let mut tracker = request_nudge::RequestNudge::default();
    let mut reveal = reveal::TextReveal::default();
    let mut initial = source.clone();
    tracker.apply(&mut initial, 0., true);
    let target = text_reveal_target(&root(), &initial, &settings, 0.).unwrap();
    reveal.apply(&mut initial, target.clone(), 0., true);
    let incomplete = draw(&initial);
    assert_eq!(incomplete.meta["text_complete"], false);
    tracker.displayed(&incomplete, 0.);
    reveal.displayed(&incomplete, 0.);

    let mut completed = source.clone();
    tracker.apply(&mut completed, 20., true);
    reveal.apply(&mut completed, target.clone(), 20., true);
    let normal = draw(&completed);
    assert_eq!(normal.meta["text_complete"], true);
    tracker.displayed(&normal, 20.);
    reveal.displayed(&normal, 20.);
    for (at, expected) in [(120., false), (139.999, false), (140., true), (150., true)] {
        let mut shown = source.clone();
        tracker.apply(&mut shown, at, true);
        let next_target = text_reveal_target(&root(), &shown, &settings, at).unwrap();
        assert_eq!(next_target, target);
        reveal.apply(&mut shown, next_target, at, true);
        let panel = draw(&shown);
        assert_eq!(panel.meta["request_nudge_active"], expected);
        assert_eq!(panel.meta["text_complete"], true);
        assert_eq!(panel.meta["text_key"], normal.meta["text_key"]);
        assert_eq!(panel.meta["transition_key"], normal.meta["transition_key"]);
        if at == 150. {
            tracker.displayed(&panel, at); // No earlier ACK: reminder remains visible.
        }
    }
    for (at, expected) in [
        (152.49, true),
        (152.5, false),
        (449.999, false),
        (450., true),
    ] {
        let mut shown = source.clone();
        tracker.apply(&mut shown, at, true);
        reveal.apply(&mut shown, target.clone(), at, true);
        let panel = draw(&shown);
        assert_eq!(panel.meta["request_nudge_active"], expected);
        assert_eq!(panel.meta["text_complete"], true);
        if at == 152.5 {
            assert_eq!(panel.image, normal.image);
        }
    }
}

#[test]
fn request_nudge_identity_resets_and_held_requests_never_become_idle_or_carousel() {
    let mut source = fixture("approval", "");
    source["pages"].as_array_mut().unwrap().push(
        json!({"source":"claude","session_id":"other-request","state":"question",
            "title":"另一个问题","detail_id":"request-1"}),
    );
    let mut tracker = request_nudge::RequestNudge::default();
    let mut idle = crate::worker::SmallIdleTimer::default();
    let mut first = source.clone();
    tracker.apply(&mut first, 0., true);
    let first_panel = draw(&first);
    let first_key = first_panel.meta["request_nudge_key"].clone();
    tracker.displayed(&first_panel, 0.);
    let mut reminder = source.clone();
    idle.apply(&mut reminder, 1000.);
    tracker.apply(&mut reminder, 120., true);
    let reminder_panel =
        render_small(&root(), &reminder, &json!({"animation":false}), 600., 0.).unwrap();
    assert_eq!(reminder["mode"], "work");
    assert_eq!(reminder_panel.meta["task_index"], 0);
    assert_eq!(reminder_panel.meta["session_id"], "public-fixture");
    assert_eq!(reminder_panel.meta["state"], "approval");
    assert_eq!(reminder_panel.meta["request_nudge_active"], true);
    assert_ne!(reminder["pages"][1]["_request_nudge"]["active"], true);

    // Explicit upstream request/session changes reset the timer, not elapsed carousel time.
    source["pages"].as_array_mut().unwrap().swap(0, 1);
    let mut switched = source.clone();
    tracker.apply(&mut switched, 121., true);
    let switched_panel = draw(&switched);
    assert_ne!(switched_panel.meta["request_nudge_key"], first_key);
    assert_eq!(switched_panel.meta["session_id"], "other-request");
    assert_eq!(switched_panel.meta["request_nudge_active"], false);
    tracker.displayed(&switched_panel, 121.);
    for (at, expected) in [(240.999, false), (241., true)] {
        let mut shown = source.clone();
        idle.apply(&mut shown, at);
        tracker.apply(&mut shown, at, true);
        let panel = draw(&shown);
        assert_eq!(shown["mode"], "work");
        assert_eq!(panel.meta["request_nudge_active"], expected);
        assert_eq!(panel.meta["session_id"], "other-request");
    }
    source["pages"][0]["detail_id"] = json!("request-2");
    let mut newer = source.clone();
    tracker.apply(&mut newer, 242., true);
    assert_eq!(draw(&newer).meta["request_nudge_active"], false);
    assert_ne!(
        draw(&newer).meta["request_nudge_key"],
        switched_panel.meta["request_nudge_key"]
    );

    source["pages"].as_array_mut().unwrap().truncate(1);
    source["holding_request"] = json!(false);
    source["pages"][0]["state"] = json!("working");
    tracker.apply(&mut source, 243., true);
    assert_ne!(draw(&source).meta["request_nudge_active"], true);
    source["holding_request"] = json!(true);
    source["pages"][0]["state"] = json!("question");
    tracker.apply(&mut source, 500., true);
    let resumed = draw(&source);
    assert_eq!(resumed.meta["request_nudge_active"], false);
    tracker.displayed(&resumed, 500.);
    let mut later = source.clone();
    tracker.apply(&mut later, 619.999, true);
    assert_eq!(draw(&later).meta["request_nudge_active"], false);
    tracker.apply(&mut later, 620., true);
    assert_eq!(draw(&later).meta["request_nudge_active"], true);
}

#[test]
fn reason_reading_interval_waits_for_full_text_ack_and_keeps_request_focus() {
    let mut v = fixture("approval", "需要连接局域网设备，安装已验证的固件。");
    v["pages"].as_array_mut().unwrap().push(
        json!({"source":"claude","session_id":"other","state":"working","title":"另一个任务"}),
    );
    let mut pager = DetailPager::default();
    pager.apply(&root(), &mut v, 0., true).unwrap();
    pager.apply(&root(), &mut v, 10., true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 0);
    let mut incomplete = draw(&v);
    incomplete.meta["text_complete"] = json!(false);
    pager.displayed(&incomplete, 10.);
    pager.apply(&root(), &mut v, 20., true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 0);
    pager.displayed(&draw(&v), 20.);
    pager.apply(&root(), &mut v, 22.49, true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 0);
    pager.apply(&root(), &mut v, 22.5, true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 1);
    assert_eq!(
        render_small(&root(), &v, &json!({}), 90., 0.).unwrap().meta["task_index"],
        0
    );
    pager.apply(&root(), &mut v, 100., true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 1); // no ACK: still readable
    pager.displayed(&draw(&v), 100.);
    pager.apply(&root(), &mut v, 105.49, true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 1);
    pager.apply(&root(), &mut v, 105.5, true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 0);
}

#[test]
fn new_request_resets_reason_page_and_resumed_work_clears_old_reason() {
    let mut v = fixture("approval", "连接设备以更新固件。");
    let mut pager = DetailPager::default();
    pager.apply(&root(), &mut v, 0., true).unwrap();
    pager.displayed(&draw(&v), 0.);
    pager.apply(&root(), &mut v, 3., true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 1);
    v["pages"][0]["detail_id"] = json!("request-2");
    pager.apply(&root(), &mut v, 4., true).unwrap();
    assert_eq!(v["pages"][0]["detail_page"], 0);
    v["pages"][0]["state"] = json!("working");
    pager.apply(&root(), &mut v, 10., true).unwrap();
    assert!(detail_text(&v["pages"][0]).is_empty());
    assert_eq!(pager.count, 0);
}

#[test]
fn progress_changes_are_patches_without_restarting_text_or_transition() {
    let mut v = fixture("working", "");
    let initial = draw(&v);
    let initial_target = text_reveal_target(&root(), &v, &json!({}), 0.).unwrap();
    for n in [1, 7, 31] {
        v["pages"][0]["progress"] = json!({"kind":"tools","completed":n});
        let panel = draw(&v);
        assert_eq!(panel.meta["transition_key"], initial.meta["transition_key"]);
        assert_eq!(
            text_reveal_target(&root(), &v, &json!({}), 0.).unwrap(),
            initial_target
        );
        assert_eq!(progress_label(&v["pages"][0]), Some(format!("操作 {n} 次")));
    }
    v["pages"][0]["progress"] = json!({"kind":"plan","completed":2,"total":5});
    assert_eq!(
        progress_label(&v["pages"][0]).as_deref(),
        Some("完成 2/5 步")
    );
    v["pages"][0]["progress"]["completed"] = json!(6);
    assert_eq!(progress_label(&v["pages"][0]), None);
}

#[test]
fn text_reveal_changes_only_selected_region_and_finishes_at_static_pixels() {
    for (state, detail_page, top) in [("working", 0, 184), ("approval", 1, 54), ("error", 1, 54)] {
        let mut v = fixture(state, "无法连接设备，请检查 Wi-Fi 后重试。");
        v["pages"][0]["detail_page"] = json!(detail_page);
        let full = draw(&v);
        let target = text_reveal_target(&root(), &v, &json!({}), 0.)
            .unwrap()
            .unwrap();
        let mut reveal = reveal::TextReveal::default();
        reveal.apply(&mut v, Some(target.clone()), 0., true);
        let blank = draw(&v);
        assert_ne!(blank.image, full.image);
        for (x, y, p) in blank.image.enumerate_pixels() {
            if p != full.image.get_pixel(x, y) {
                assert!(y >= top && (12..227).contains(&x));
            }
        }
        assert_eq!(blank.meta["transition_key"], full.meta["transition_key"]);
        reveal.displayed(&blank, 1.);
        reveal.apply(&mut v, Some(target), 100., true);
        let finished = draw(&v);
        assert_eq!(finished.image, full.image);
        assert_eq!(finished.meta["text_complete"], true);
    }
}

#[test]
fn question_and_step_details_show_immediately_but_their_titles_can_type() {
    for state in ["question", "working"] {
        let mut v = fixture(state, "正在检查设备连接。");
        assert!(text_reveal_target(&root(), &v, &json!({}), 0.)
            .unwrap()
            .is_some());
        v["pages"][0]["detail_page"] = json!(1);
        assert!(text_reveal_target(&root(), &v, &json!({}), 0.)
            .unwrap()
            .is_none());
    }
}

#[test]
fn hidden_title_pagination_does_not_wipe_a_reason_page() {
    let mut v = fixture("approval", "安装已验证的固件。");
    v["pages"][0]["title"] =
        json!("这是很长的任务名称需要多个标题分页但不应该在原因页重复触发切换动画");
    v["pages"][0]["detail_page"] = json!(1);
    let first = draw(&v);
    v["pages"][0]["title_page"] = json!(1);
    let next = draw(&v);
    assert_eq!(first.image, next.image);
    assert_eq!(first.meta["transition_key"], next.meta["transition_key"]);
}

#[test]
fn long_reasons_wrap_without_lost_characters_and_fit_prepared_cache() {
    let a = assets(&root()).unwrap();
    for text in [
        "需要访问局域网设备并更新固件，先确认连接稳定，再将已验证的界面发送到设备。".repeat(4),
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".repeat(8),
        "e\u{301}中👩🏽‍💻".repeat(20),
    ] {
        let mut v = fixture("approval", &text);
        let chunks = detail_pages(&a, &v["pages"][0]);
        assert!(chunks.len() > 1);
        assert_eq!(chunks.iter().flatten().cloned().collect::<String>(), text);
        for (i, lines) in chunks.iter().enumerate() {
            assert!(lines.len() <= 4);
            assert!(lines
                .iter()
                .all(|line| !line.starts_with(['，', '。', '！', '？', '、', '；', '：'])));
            assert!(lines
                .iter()
                .all(|line| a.bounds(line, 22, false).advance <= 212.));
            assert!(lines
                .iter()
                .all(|line| !line.starts_with('\u{301}') && !line.starts_with('\u{200d}')));
            v["pages"][0]["detail_page"] = json!(i + 1);
            let packet = encode_compact_transition(&draw(&v).image).unwrap();
            assert!(
                packet.len() <= 16384,
                "reason page exceeded firmware cache: {}",
                packet.len()
            );
        }
    }
}

#[test]
fn gate_rendering_does_not_change_for_small_screen_pagination() {
    let mut v = fixture("working", "");
    v["pages"][0]["detail"] = json!("验证动画与设备连接");
    v["pages"][0]["progress"] = json!({"kind":"plan","completed":2,"total":5});
    let before = render_gate(&root(), &v, &json!({}), 0., 0.).unwrap();
    v["pages"][0]["detail_page"] = json!(1);
    v["pages"][0]["_text_reveal"] = json!({"visible":0,"cursor":true,"complete":false});
    let after = render_gate(&root(), &v, &json!({}), 0., 0.).unwrap();
    assert!(before
        .iter()
        .zip(after.iter())
        .all(|(a, b)| a.image == b.image));
}

/// Public fixtures only. These packets can be played temporarily on the device
/// without altering the observer or writing fabricated live task state.
#[test]
#[ignore]
fn export_detail_review_and_demo() {
    let dir = Path::new("/private/tmp/agent-screen-details-review");
    std::fs::create_dir_all(dir).unwrap();
    let mut gallery = RgbImage::from_pixel(1200, 480, Rgb(BG));
    let samples=[("approval","需要连接局域网设备，安装已验证的固件。"),("error","连接设备超时：未收到帧确认。请检查 Wi-Fi 后重试。"),("working","验证固件并检查屏幕切换"),("question","打字效果你更想用在哪些文字上？"),("approval","需要读取设备状态和缓存天气，以便断开连接后继续显示时间。当前操作只会更新我们的小屏，不会修改其他设备。")];
    for (i, (state, detail)) in samples.iter().enumerate() {
        let mut v = fixture(state, detail);
        if *state == "working" {
            v["pages"][0]["progress"] =
                json!({"kind":"plan","completed":2,"total":5,"label":detail});
        }
        for page in 0..2 {
            v["pages"][0]["detail_page"] = json!(page);
            let p = draw(&v);
            p.image.save(dir.join(format!("{i}-{page}.png"))).unwrap();
            image::imageops::overlay(&mut gallery, &p.image, (i * 240) as i64, page * 240);
        }
    }
    gallery.save(dir.join("gallery.png")).unwrap();
    let mut previous: Option<Panel> = None;
    let mut frames = vec![];
    let settings = json!({"animation":true,"idle_theme":"sky"});
    let mut clock = 0.;
    let scenes = [
        ("working", 0, 4.),
        ("idle", 0, 2.),
        ("approval", 0, 4.),
        ("approval", 1, 7.),
        ("error", 0, 4.),
        ("error", 1, 7.),
        ("idle", 0, 2.),
        ("working", 0, 4.),
    ];
    let mut reveal = reveal::TextReveal::default();
    for (scene, page, duration) in scenes {
        let detail = match scene {
            "approval" => "需要连接局域网设备，安装已验证的固件。",
            "error" => "连接设备超时：未收到帧确认。请检查 Wi-Fi 后重试。",
            _ => "",
        };
        let mut v = fixture(scene, detail);
        if scene == "idle" {
            v["mode"] = json!("idle");
        }
        if scene == "working" {
            v["pages"][0]["progress"] = json!({"kind":"tools","completed":7});
        }
        v["pages"][0]["detail_page"] = json!(page);
        for tick in 0..(duration / 0.08) as usize {
            let target = text_reveal_target(&root(), &v, &settings, clock).unwrap();
            reveal.apply(&mut v, target, clock, true);
            let p = render_small(
                &root(),
                &v,
                &settings,
                clock,
                (clock % dot_period_seconds()) / dot_period_seconds(),
            )
            .unwrap();
            let transition = previous
                .as_ref()
                .is_some_and(|old| old.meta["transition_key"] != p.meta["transition_key"]);
            let mut packets = vec![];
            if transition {
                let data = encode_compact_transition(&p.image).unwrap();
                assert!(data.len() <= 16384);
                let file = format!("{:04}.asw3", frames.len());
                std::fs::write(dir.join(&file), data).unwrap();
                packets.push(json!({"file":file,"path":"/api/transition","direction":if scene=="idle" {"from-left"} else {"from-right"}}));
            } else {
                let rectangles = previous
                    .as_ref()
                    .map(|old| changed_rectangles(&p.image, &old.image, 1).unwrap())
                    .unwrap_or(vec![(0, 0, 240, 240)]);
                for rect in rectangles {
                    let file = format!("{:04}.asr2", frames.len());
                    std::fs::write(dir.join(&file), encode_patch(&p.image, Some(rect)).unwrap())
                        .unwrap();
                    packets.push(json!({"file":file,"path":"/api/frame"}));
                }
            }
            if tick == 0 {
                p.image
                    .save(dir.join(format!("start-{}-{page}.png", scene)))
                    .unwrap();
            }
            reveal.displayed(&p, clock + if transition { 0.5 } else { 0. });
            p.image
                .save(dir.join(format!("{:04}.png", frames.len())))
                .unwrap();
            frames.push(json!({"scene":scene,"page":page,"packets":packets,"delay_ms":80}));
            previous = Some(p);
            clock += if transition { 0.58 } else { 0.08 };
        }
    }
    std::fs::write(dir.join("demo.json"), serde_json::to_vec(&frames).unwrap()).unwrap();
}
