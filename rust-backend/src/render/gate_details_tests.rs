use super::*;
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}
fn view(state: &str) -> Value {
    json!({"mode":"work","work_layout":"ribbon","now":1794628800.,"has_active":true,"source_fresh":true,
        "holding_request":matches!(state,"approval"|"question"),
        "pages":[{"source":"codex","session_id":"public-gate-fixture","state":state,
            "title":"优化小屏切换动画","started_at":1794628777.,"elapsed_seconds":23,
            "detail_id":"request-1","detail_kind":state,
            "detail":match state {"approval"=>"需要连接局域网设备，安装已验证的固件。","error"=>"连接设备超时：未收到帧确认。请检查 Wi-Fi 后重试。",_=>""}}],
        "metrics":{"cpu":27,"memory":64},"stats":{"completed_today":3,"today_seconds":1800},
        "weather":{"enabled":true,"usable":true,"city":{"name":"武汉"},"current":{"temperature_c":14,"condition":"多云","cloud_cover":60}}})
}
fn draw(v: &Value) -> Vec<Panel> {
    render_gate(&root(), v, &json!({"animation":false}), 0., 0.).unwrap()
}

#[test]
fn seconds_and_progress_update_only_their_own_lcd() {
    let mut v = view("working");
    let before = gate_panel_keys(&root(), &v, &json!({}), 0.).unwrap();
    let p = draw(&v);
    v["now"] = json!(1794628801.);
    let next = gate_panel_keys(&root(), &v, &json!({}), 0.).unwrap();
    assert_ne!(before[0], next[0]);
    assert_eq!(before[1], next[1]);
    assert_eq!(before[0]["semantic"], next[0]["semantic"]);
    let q = draw(&v);
    assert_ne!(p[0].image, q[0].image);
    assert_eq!(p[1].image, q[1].image);
    assert_eq!(
        p[0].meta["gate_transition_key"],
        q[0].meta["gate_transition_key"]
    );
    v["pages"][0]["progress"] = json!({"kind":"plan","completed":2,"total":5});
    let progress = gate_panel_keys(&root(), &v, &json!({}), 0.).unwrap();
    assert_eq!(next[0], progress[0]);
    assert_ne!(next[1], progress[1]);
    assert_eq!(
        q[0].meta["gate_transition_key"],
        draw(&v)[0].meta["gate_transition_key"]
    );
}

#[test]
fn details_reuse_only_occupied_lcds_and_preserve_title_baselines() {
    for (state, count) in [("approval", 2), ("question", 3), ("error", 1)] {
        let mut v = view(state);
        v["pages"][0]["detail_kind"] = json!(state);
        v["pages"][0]["detail"] = json!("检查连接并等待操作确认。");
        let plain = draw(&v);
        v["pages"][0]["gate_detail_page"] = json!(1);
        let details = draw(&v);
        for i in count..5 {
            assert_eq!(plain[i].image, details[i].image);
        }
        for i in 0..count {
            assert_ne!(plain[i].image, details[i].image);
            assert_eq!(plain[i].meta["title_lines"], details[i].meta["title_lines"]);
            for y in 102..128 {
                for x in 0..128 {
                    assert_eq!(
                        plain[i].image.get_pixel(x, y),
                        details[i].image.get_pixel(x, y)
                    );
                }
            }
        }
    }
}

#[test]
fn typing_starts_after_ack_then_returns_to_exact_static_content() {
    let mut v = view("approval");
    let settings = json!({});
    let mut p = GatePresentation::default();
    p.apply(&root(), &mut v, &settings, 0., true).unwrap();
    let first = draw(&v);
    p.apply(&root(), &mut v, &settings, 50., true).unwrap();
    assert_eq!(first[0].image, draw(&v)[0].image);
    p.displayed(&first, 50.);
    p.apply(&root(), &mut v, &settings, 55., true).unwrap();
    let done = draw(&v);
    assert_eq!(done[0].meta["text_complete"], true);
    p.displayed(&done, 55.);
    p.apply(&root(), &mut v, &settings, 57.49, true).unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 0);
    p.apply(&root(), &mut v, &settings, 57.5, true).unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 1);
    assert_eq!(v["pages"][0]["_gate_text_reveal"]["visible"], 0);
    let first_detail = draw(&v);
    p.displayed(&first_detail, 58.);
    p.apply(&root(), &mut v, &settings, 65., true).unwrap();
    let final_detail = draw(&v);
    let mut static_view = v.clone();
    static_view["pages"][0]
        .as_object_mut()
        .unwrap()
        .remove("_gate_text_reveal");
    let static_detail = draw(&static_view);
    assert!(final_detail
        .iter()
        .zip(static_detail.iter())
        .all(|(a, b)| a.image == b.image));
    p.displayed(&final_detail, 65.);
    p.apply(&root(), &mut v, &settings, 70.49, true).unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 1);
    p.apply(&root(), &mut v, &settings, 70.5, true).unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 0);
    assert_eq!(v["pages"][0]["_gate_text_reveal"]["complete"], true);
}

#[test]
fn changed_request_resets_and_clock_policy_clears_gate_animation() {
    let mut v = view("error");
    let mut p = GatePresentation::default();
    p.apply(&root(), &mut v, &json!({}), 0., false).unwrap();
    p.displayed(&draw(&v), 0.);
    p.apply(&root(), &mut v, &json!({}), 3., false).unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 1);
    v["pages"][0]["detail_id"] = json!("request-2");
    p.apply(&root(), &mut v, &json!({}), 4., true).unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 0);
    v["_gate_clock"] = json!(true);
    p.apply(&root(), &mut v, &json!({}), 5., true).unwrap();
    assert!(v["pages"][0].get("_gate_text_reveal").is_none());
    assert!(v["pages"][0].get("gate_detail_page").is_none());
}

#[test]
fn same_text_new_request_invalidates_lcd_ack_and_restarts_its_reading_interval() {
    let mut v = view("approval");
    let settings = json!({"animation":false});
    let mut presentation = GatePresentation::default();
    presentation
        .apply(&root(), &mut v, &settings, 0., false)
        .unwrap();
    let old_keys = gate_panel_keys(&root(), &v, &settings, 0.).unwrap();
    let old_panels = draw(&v);
    presentation.displayed(&old_panels, 0.);

    // A second request can legitimately ask the same words within one turn.
    v["pages"][0]["detail_id"] = json!("request-2");
    presentation
        .apply(&root(), &mut v, &settings, 2., false)
        .unwrap();
    let next_keys = gate_panel_keys(&root(), &v, &settings, 2.).unwrap();
    let next_panels = draw(&v);
    for i in 0..2 {
        assert_eq!(old_panels[i].image, next_panels[i].image);
        assert_ne!(old_keys[i]["semantic"], next_keys[i]["semantic"]);
        assert_ne!(old_keys[i], next_keys[i]);
    }
    presentation.displayed(&old_panels, 2.1);
    presentation
        .apply(&root(), &mut v, &settings, 6., false)
        .unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 0);
    presentation.displayed(&draw(&v), 6.);
    presentation
        .apply(&root(), &mut v, &settings, 8.49, false)
        .unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 0);
    presentation
        .apply(&root(), &mut v, &settings, 8.5, false)
        .unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 1);
}

#[test]
fn changed_title_after_completed_ack_gets_its_own_typing_and_reading_interval() {
    let mut v = view("approval");
    let settings = json!({});
    let mut presentation = GatePresentation::default();
    presentation
        .apply(&root(), &mut v, &settings, 0., true)
        .unwrap();
    presentation.displayed(&draw(&v), 0.);
    presentation
        .apply(&root(), &mut v, &settings, 3., true)
        .unwrap();
    let old_complete = draw(&v);
    assert_eq!(old_complete[0].meta["text_complete"], true);
    presentation.displayed(&old_complete, 3.);

    v["pages"][0]["title"] = json!("检查新的显示效果");
    presentation
        .apply(&root(), &mut v, &settings, 4., true)
        .unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 0);
    assert_eq!(v["pages"][0]["_gate_text_reveal"]["visible"], 0);
    // A late ACK of the previous title must neither start the new typing nor
    // consume its reading interval; the request identity itself is unchanged.
    presentation.displayed(&old_complete, 4.1);
    presentation
        .apply(&root(), &mut v, &settings, 6.61, true)
        .unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 0);
    assert_eq!(v["pages"][0]["_gate_text_reveal"]["visible"], 0);
    presentation.displayed(&draw(&v), 6.61);
    presentation
        .apply(&root(), &mut v, &settings, 10., true)
        .unwrap();
    let current = draw(&v);
    assert_eq!(current[0].meta["text_complete"], true);
    presentation.displayed(&current, 10.);
    presentation
        .apply(&root(), &mut v, &settings, 12.49, true)
        .unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 0);
    presentation
        .apply(&root(), &mut v, &settings, 12.5, true)
        .unwrap();
    assert_eq!(v["pages"][0]["gate_detail_page"], 1);
}

#[test]
fn long_reason_pagination_preserves_text_without_clipping() {
    let a = assets(&root()).unwrap();
    for count in 1..=3 {
        let text = "连接检查失败，请重试。e\u{301}中👩🏽‍💻ABCDEFGHIJKLMNOPQRSTUVWXYZ".repeat(4);
        let pages = reason_chunks(&a, &text, count);
        assert_eq!(pages.iter().flatten().cloned().collect::<String>(), text);
        for lines in pages {
            assert!(lines.len() <= 3 * count);
            for line in lines {
                assert!(a.bounds(&line, 16, false).advance <= 112.);
                assert!(!line.starts_with(['，', '。', '\u{301}', '\u{200d}']));
            }
        }
    }
}

#[test]
fn small_reveal_fields_do_not_change_gate_pixels() {
    let mut v = view("approval");
    let before = draw(&v);
    v["pages"][0]["detail_page"] = json!(1);
    v["pages"][0]["_text_reveal"] = json!({"visible":0,"cursor":true,"complete":false});
    assert!(before
        .iter()
        .zip(draw(&v).iter())
        .all(|(a, b)| a.image == b.image));
}

#[test]
#[ignore]
fn export_gate_details_review() {
    let dir = Path::new("/private/tmp/agent-screen-gate-details-review");
    std::fs::create_dir_all(dir).unwrap();
    let mut gallery = RgbImage::from_pixel(672, 128 * 8, Rgb([38, 40, 42]));
    for (row, state) in ["working", "approval", "error", "question"]
        .iter()
        .enumerate()
    {
        let mut v = view(state);
        if *state == "working" {
            v["pages"][0]["progress"] =
                json!({"kind":"plan","completed":2,"total":5,"label":"检查画面与设备连接"});
        }
        if *state == "question" {
            v["pages"][0]["detail"] = json!("文字效果你更想用在哪里？");
        }
        for detail in 0..2 {
            v["pages"][0]["gate_detail_page"] = json!(detail);
            let panels = draw(&v);
            for (i, p) in panels.iter().enumerate() {
                image::imageops::overlay(
                    &mut gallery,
                    &p.image,
                    (i * 136) as i64,
                    ((row * 2 + detail) * 128) as i64,
                );
                p.image
                    .save(dir.join(format!("{state}-{detail}-{i}.png")))
                    .unwrap();
            }
        }
        std::fs::write(
            dir.join(format!("{state}.json")),
            serde_json::to_vec(&v).unwrap(),
        )
        .unwrap();
    }
    gallery.save(dir.join("gallery.png")).unwrap();
}
