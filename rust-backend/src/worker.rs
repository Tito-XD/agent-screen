//! Foreground display workers. launchd owns lifecycle; each device owns its lock.
use crate::{
    common::{self, now, number, read_json, string, write_atomic, write_json, Panel},
    render,
    state::Collector,
    transport::{
        GateTransport, PhotoArchive, SmallTransport, StandbyWeatherFrame, StockDevice,
        TransitionDirection,
    },
    weather,
};
use anyhow::{ensure, Result};
use chrono::{TimeZone, Timelike};
use fs2::FileExt;
use image::{
    codecs::{
        gif::{GifEncoder, Repeat},
        png::PngEncoder,
    },
    Delay, Frame, ImageEncoder, RgbImage,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn terminate(_: i32) {
    STOP.store(true, Ordering::Relaxed)
}
fn sleep(seconds: f64) {
    let end = Instant::now() + Duration::from_secs_f64(seconds.max(0.));
    while !STOP.load(Ordering::Relaxed) && Instant::now() < end {
        thread::sleep(Duration::from_millis(50).min(end.saturating_duration_since(Instant::now())));
    }
}
fn hash(v: &Value) -> String {
    hex::encode(Sha256::digest(v.to_string().as_bytes()))
}
fn image_hash(images: &[RgbImage], speed: u32) -> String {
    let mut h = Sha256::new();
    h.update(speed.to_le_bytes());
    h.update(images.len().to_le_bytes());
    for i in images {
        h.update(i.as_raw())
    }
    hex::encode(h.finalize())
}
fn png(path: &Path, image: &RgbImage) -> Result<()> {
    let mut bytes = vec![];
    PngEncoder::new(&mut bytes).write_image(
        image.as_raw(),
        image.width(),
        image.height(),
        image::ExtendedColorType::Rgb8,
    )?;
    write_atomic(path, &bytes)
}
fn gif(path: &Path, images: &[RgbImage], speed: u32) -> Result<()> {
    let mut bytes = vec![];
    {
        let mut writer = GifEncoder::new_with_speed(&mut bytes, 20);
        writer.set_repeat(Repeat::Infinite)?;
        for i in images {
            writer.encode_frame(Frame::from_parts(
                image::DynamicImage::ImageRgb8(i.clone()).into_rgba8(),
                0,
                0,
                Delay::from_numer_denom_ms(speed, 1),
            ))?;
        }
    }
    write_atomic(path, &bytes)
}
pub fn save_gate_preview(
    root: &Path,
    panels: &[Panel],
    frames: &BTreeMap<usize, Vec<RgbImage>>,
    speed: u32,
) -> Result<()> {
    let folder = root.join("runtime/times-gate/preview");
    fs::create_dir_all(&folder)?;
    let mut strip = RgbImage::new(128 * 5 + 8 * 4, 128);
    for (i, p) in panels.iter().enumerate() {
        png(&folder.join(format!("{}.png", i + 1)), &p.image)?;
        image::imageops::overlay(&mut strip, &p.image, (i * 136) as i64, 0);
        if let Some(seq) = frames.get(&i) {
            gif(&folder.join(format!("{}.gif", i + 1)), seq, speed)?;
        }
    }
    png(&folder.join("strip.png"), &strip)?;
    png(
        &folder.join("strip-2x.png"),
        &image::imageops::resize(
            &strip,
            strip.width() * 2,
            256,
            image::imageops::FilterType::Nearest,
        ),
    )
}
#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub clock: bool,
    pub night: bool,
    pub reason: &'static str,
}
pub fn policy(view: &Value) -> Policy {
    let hour = chrono_tz::Asia::Shanghai
        .timestamp_opt(number(&view["now"], now()) as i64, 0)
        .single()
        .map(|d| d.hour())
        .unwrap_or(0);
    let night = view["clock_override"] == true || hour < 7;
    let active = view["has_active"].as_bool().unwrap_or_else(|| {
        view["pages"].as_array().into_iter().flatten().any(|p| {
            matches!(
                string(&p["state"]),
                "working" | "approval" | "question" | "error"
            )
        })
    });
    let away = view["mode"] == "away";
    if view["display_hold"] == true && !night && !away {
        return Policy {
            clock: false,
            night: false,
            reason: "settling",
        };
    }
    let clock = night || away || view["mode"] == "offline" || !active;
    Policy {
        clock,
        night,
        reason: if view["clock_override"] == true {
            "preview"
        } else if night {
            "night"
        } else if away {
            "away"
        } else if clock {
            "idle"
        } else {
            "active"
        },
    }
}
#[derive(Default)]
struct Settler {
    showing: bool,
    quiet: Option<f64>,
}
impl Settler {
    fn prepare(&mut self, view: &mut Value, elapsed: f64) {
        let p = policy(view);
        if view["work_layout"] != "ribbon" || p.night || view["mode"] == "away" {
            self.showing = !p.clock;
            self.quiet = None;
            return;
        }
        if !p.clock {
            self.showing = true;
            self.quiet = None;
            return;
        }
        if self.showing {
            let start = *self.quiet.get_or_insert(elapsed);
            if elapsed - start < 15. {
                view["display_hold"] = json!(true);
                return;
            }
        }
        self.showing = false;
        self.quiet = None;
    }
}
fn signatures(
    root: &Path,
    v: &Value,
    s: &Value,
    elapsed: f64,
) -> Result<(Vec<String>, Vec<String>, usize)> {
    let p = policy(v);
    if p.clock {
        let digits = chrono_tz::Asia::Shanghai
            .timestamp_opt(number(&v["now"], now()) as i64, 0)
            .single()
            .unwrap()
            .format("%H:%M")
            .to_string();
        let keys: Vec<_> = digits
            .chars()
            .enumerate()
            .map(|(i, c)| hash(&json!(["clock", p.night, i, c.to_string()])))
            .collect();
        return Ok((keys.clone(), keys, 0));
    }
    let pages: Vec<_> = v["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            json!([
                p["source"],
                p["session_id"],
                p["state"],
                p["title"],
                p["project"]
            ])
        })
        .collect();
    let mins: Vec<_> = v["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| (number(&p["elapsed_seconds"], 0.) / 60.) as u64)
        .collect();
    let mut sources = BTreeMap::new();
    if let Some(per) = v["stats"]["per_source"].as_object() {
        for (k, x) in per {
            sources.insert(
                k,
                json!([x["completed"], (number(&x["seconds"], 0.) / 60.) as u64]),
            );
        }
    }
    let stats = json!([
        v["stats"]["completed_today"],
        (number(&v["stats"]["today_seconds"], 0.) / 60.) as u64,
        sources
    ]);
    let shared = json!([
        "agents",
        v["mode"],
        v["source_fresh"],
        s["animation"],
        s["color_mode"],
        s["custom_color"],
        s["show_title"]
    ]);
    let dot_pattern = common::dot_pattern(string(&s["dot_pattern"]));
    let minute = (number(&v["now"], now()) / 60.) as u64;
    let weather = &v["weather"];
    let metrics = json!([
        (number(&v["metrics"]["cpu"], 0.) / 5.).round(),
        (number(&v["metrics"]["memory"], 0.) / 5.).round()
    ]);
    let mut keys = vec![
        hash(&json!([
            shared,
            dot_pattern,
            pages,
            mins,
            (elapsed / 12.) as u64,
            v["summary"],
            v["holding_request"]
        ])),
        hash(&json!([shared, dot_pattern, pages, stats])),
        hash(&json!(["agents", minute])),
        hash(&json!([
            "agents",
            s["animation"],
            minute,
            weather["render_key"],
            weather["current"],
            weather["usable"],
            weather["stale"]
        ])),
        hash(&json!([shared, stats, (elapsed / 30.) as u64, metrics])),
    ];
    let mut count = 0;
    let mut semantic = keys.clone();
    if v["work_layout"] == "ribbon" {
        let content = render::gate_panel_keys(root, v, s, elapsed)?;
        count = content.len().min(5);
        for (i, value) in content.iter().take(count).enumerate() {
            keys[i] = hash(&json!(["ribbon", value]));
            semantic[i] = hash(&json!(["ribbon", value["semantic"]]));
        }
    }
    Ok((keys, semantic, count))
}
pub fn due_screens(
    keys: &[String],
    sent: &BTreeMap<usize, String>,
    uploaded: &BTreeMap<usize, f64>,
    elapsed: f64,
    transition: bool,
    clock: bool,
    words: usize,
    previous_words: usize,
    urgent: bool,
) -> Vec<usize> {
    let count = words.max(previous_words);
    let ready = elapsed
        - (0..count)
            .map(|i| *uploaded.get(&i).unwrap_or(&-100.))
            .fold(-100., f64::max)
        >= if urgent { 2. } else { 3. };
    keys.iter()
        .enumerate()
        .filter_map(|(i, k)| {
            if sent.get(&i) == Some(k) {
                return None;
            }
            if transition
                || clock
                || if i < count {
                    ready
                } else {
                    elapsed - uploaded.get(&i).unwrap_or(&-100.)
                        >= if i == 0 && urgent { 2. } else { 10. }
                }
            {
                Some(i)
            } else {
                None
            }
        })
        .collect()
}
fn gate_frames(
    root: &Path,
    v: &Value,
    s: &Value,
    elapsed: f64,
    indices: &[usize],
) -> Result<(Vec<Panel>, BTreeMap<usize, Vec<RgbImage>>, u32)> {
    let p = policy(v);
    let first = if p.clock {
        render::render_gate_clock(root, number(&v["now"], now()), p.night, 0.)?
    } else {
        render::render_gate(root, v, s, elapsed, 0.)?
    };
    let mut frames: BTreeMap<_, _> = indices
        .iter()
        .map(|i| (*i, vec![first[*i].image.clone()]))
        .collect();
    if p.clock {
        if frames.contains_key(&2) {
            let mut sequence = vec![];
            // The device loops these two frames: one second off, one second on.
            for level in [0., 0.48] {
                sequence.push(
                    render::render_gate_clock(root, number(&v["now"], now()), p.night, level)?[2]
                        .image
                        .clone(),
                );
            }
            frames.insert(2, sequence);
        }
    } else if s["animation"] != false && v["source_fresh"] == true {
        let animated: Vec<_> = indices
            .iter()
            .copied()
            .filter(|i| {
                let name = &first[*i].name;
                !name.starts_with("ribbon:")
                    && !matches!(name.as_str(), "clock" | "system" | "ambient:system")
            })
            .collect();
        for n in 1..12 {
            if animated.is_empty() {
                break;
            }
            let row = render::render_gate(root, v, s, elapsed, n as f64 / 12.)?;
            for i in &animated {
                frames.get_mut(i).unwrap().push(row[*i].image.clone());
            }
        }
        for seq in frames.values_mut() {
            if seq.iter().all(|im| im == &seq[0]) {
                seq.truncate(1);
            }
        }
    }
    Ok((first, frames, if p.clock { 1000 } else { 500 }))
}

#[derive(Default)]
struct GateAcknowledged {
    frames: BTreeMap<usize, String>,
    semantics: BTreeMap<usize, String>,
    pixels: BTreeMap<usize, String>,
    uploaded: BTreeMap<usize, f64>,
    panels: Vec<Panel>,
}
impl GateAcknowledged {
    /// Call only after a successful request, or when these exact pixels have
    /// already been acknowledged. An intermediate text frame is not final text.
    fn record(
        &mut self,
        index: usize,
        key: &str,
        semantic: &str,
        digest: &str,
        panel: &Panel,
        at: f64,
    ) {
        self.frames.insert(index, key.to_owned());
        self.pixels.insert(index, digest.to_owned());
        self.uploaded.insert(index, at);
        if panel.meta["gate_text_complete"] != false {
            self.semantics.insert(index, semantic.to_owned());
        }
        if let Some(previous) = self.panels.get_mut(index) {
            *previous = panel.clone();
        }
    }
    fn forget(&mut self, indices: &[usize]) {
        for index in indices {
            self.frames.remove(index);
            self.semantics.remove(index);
            self.pixels.remove(index);
            self.uploaded.remove(index);
        }
    }
}

/// Times Gate has no verified one-shot movie command. Compose host-side static
/// frames. The old pixels retreat horizontally in the incoming wipe's travel
/// direction, without scaling, dimming, or shifting vertically.
pub fn gate_motion_frame(
    old: &RgbImage,
    target: &RgbImage,
    elapsed: f64,
    from_left: bool,
    position: usize,
    span: usize,
) -> RgbImage {
    if elapsed <= 0. {
        return old.clone();
    }
    if elapsed >= 0.5 {
        return target.clone();
    }
    let retreat = (8. * (elapsed / 0.14).clamp(0., 1.)).round() as i64;
    let mut frame = RgbImage::from_pixel(128, 128, image::Rgb([14, 16, 15]));
    image::imageops::overlay(
        &mut frame,
        old,
        if from_left { retreat } else { -retreat },
        0,
    );
    if elapsed > 0.14 {
        let progress = ((elapsed - 0.14) / 0.36).clamp(0., 1.);
        let width = span.max(1) * 128;
        let revealed = (width as f64 * (1. - (1. - progress).powi(3))).round() as usize;
        for x in 0..128 {
            let column = position * 128 + x;
            if if from_left {
                column < revealed
            } else {
                column >= width.saturating_sub(revealed)
            } {
                for y in 0..128 {
                    frame.put_pixel(x as u32, y, *target.get_pixel(x as u32, y));
                }
            }
        }
    }
    frame
}

fn gate_motion(
    device: &mut GateTransport,
    old: &[Panel],
    target: &[Panel],
    indices: &[usize],
    from_left: bool,
    speed: u32,
) -> Result<Value> {
    let start = Instant::now();
    let first = *indices.first().unwrap();
    let span = indices.last().unwrap() - first + 1;
    let mut confirmed: BTreeMap<_, _> = indices
        .iter()
        .map(|i| (*i, old[*i].image.clone()))
        .collect();
    while start.elapsed().as_secs_f64() < 0.5 && !STOP.load(Ordering::Relaxed) {
        let tick = Instant::now();
        let elapsed = start.elapsed().as_secs_f64();
        let frames: BTreeMap<_, _> = indices
            .iter()
            .filter_map(|i| {
                let frame = gate_motion_frame(
                    &old[*i].image,
                    &target[*i].image,
                    elapsed,
                    from_left,
                    *i - first,
                    span,
                );
                (confirmed.get(i) != Some(&frame)).then(|| (*i, vec![frame]))
            })
            .collect();
        if !frames.is_empty() {
            device.push_frames(&frames, speed)?;
            confirmed.extend(frames.into_iter().map(|(i, frames)| (i, frames[0].clone())));
        }
        // Slow requests consume animation time; never queue old frames behind
        // an ACK or extend the transition by replaying missed intermediate steps.
        sleep((0.08 - tick.elapsed().as_secs_f64()).min(0.5 - start.elapsed().as_secs_f64()));
    }
    let final_frames = indices
        .iter()
        .map(|i| (*i, vec![target[*i].image.clone()]))
        .collect();
    device.push_frames(&final_frames, speed)
}

fn view(root: &Path, collector: &mut Collector) -> Result<Value> {
    let at = now();
    let mut v = collector.snapshot(at)?;
    v["now"] = json!(at);
    let _ = weather::schedule(root, false);
    v["weather"] = weather::snapshot(root, at);
    v["_animation_seconds"] = json!(12.);
    Ok(v)
}
fn run_gate(root: &Path) -> Result<()> {
    let rt = root.join("runtime/times-gate");
    let config = read_json(rt.join("config.json"));
    let mut device = GateTransport::new(root)?;
    let mut collector = Collector::new(root);
    let start = Instant::now();
    let mut ack = GateAcknowledged::default();
    let mut presentation = render::GatePresentation::default();
    let mut sampled_view = Value::Null;
    let mut settings = Value::Null;
    let mut sampled = -100.;
    let mut preview_saved = -100.;
    let mut status_saved = -100.;
    let mut status_key = String::new();
    let mut preview_frames = BTreeMap::new();
    let mut revealing = false;
    let mut cadence = 2.;
    let mut recovery = true;
    let mut transition_key = String::new();
    let mut settler = Settler::default();
    let (mut init, mut brightness, mut checked_brightness) = (false, 0u8, -100.);
    let mut previous = None;
    let mut previous_words = 0;
    let mut confirmed = Value::Null;
    let mut failures = 0;
    let mut last_upload = Value::Null;
    let mut day_brightness = config["work_brightness"]
        .as_u64()
        .or_else(|| read_json(rt.join("before.json"))["Channel/GetAllConf"]["Brightness"].as_u64());
    while !STOP.load(Ordering::Relaxed) {
        let tick = Instant::now();
        let mut flight = vec![];
        let result = (|| -> Result<()> {
            let elapsed = start.elapsed().as_secs_f64();
            if elapsed - sampled >= 2. {
                sampled_view = view(root, &mut collector)?;
                settings = common::settings(root);
                sampled = elapsed;
            }
            // Presentation fields and Settler's temporary hold must not leak
            // into the next tick's original collector observation.
            let mut v = sampled_view.clone();
            v["now"] = json!(now());
            let s = &settings;
            v["work_layout"] = config
                .get("work_layout")
                .cloned()
                .unwrap_or(json!("ribbon"));
            settler.prepare(&mut v, elapsed);
            let p = policy(&v);
            v["_gate_clock"] = json!(p.clock);
            presentation.apply(root, &mut v, s, elapsed, s["animation"] != false)?;
            let was_revealing = revealing;
            revealing = v["pages"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|page| page["_gate_text_reveal"]["complete"] == false);
            cadence = if revealing {
                0.08
            } else if !p.clock && v["work_layout"] == "ribbon" {
                0.2
            } else {
                2.
            };
            let (keys, semantic, words) = signatures(root, &v, s, elapsed)?;
            if !init {
                let conf = device.read_conf()?;
                brightness = conf["Brightness"].as_u64().unwrap_or(25) as u8;
                if day_brightness.is_none() {
                    day_brightness = Some(brightness as u64);
                }
                if !rt.join("before.json").exists() {
                    write_json(
                        rt.join("before.json"),
                        &json!({"Channel/GetAllConf":conf,"Channel/GetIndex":device.read_channel_state()?}),
                    )?;
                }
                device.reset_pic_counter()?;
                init = true;
            }
            let target = if p.clock {
                config["clock_brightness"].as_u64().unwrap_or(25)
            } else {
                day_brightness.unwrap_or(25)
            }
            .clamp(1, 100) as u8;
            if elapsed - checked_brightness >= 30. {
                brightness = device.read_conf()?["Brightness"].as_u64().unwrap_or(0) as u8;
                checked_brightness = elapsed;
            }
            if brightness != target {
                device.set_brightness(target)?;
                sleep(0.2);
                brightness = device.read_conf()?["Brightness"].as_u64().unwrap_or(0) as u8;
                ensure!(brightness == target, "Brightness change was not confirmed");
            }
            let transition = previous != Some((p.clock, p.night));
            let mut indices = due_screens(
                &keys,
                &ack.frames,
                &ack.uploaded,
                elapsed,
                transition,
                p.clock,
                words,
                previous_words,
                v["holding_request"] == true,
            );
            if !p.clock && v["work_layout"] == "ribbon" {
                // Foreground keys already carry exact seconds and visible text
                // prefixes. Do not impose the old 2/3s semantic debounce on them.
                indices.extend(
                    (0..words.max(previous_words)).filter(|i| ack.frames.get(i) != keys.get(*i)),
                );
                if was_revealing && !revealing {
                    // Cursor-off and complete may have identical pixels. Their
                    // existing ACK can prove completion without another upload.
                    indices.extend(0..words);
                }
                if revealing && !transition {
                    indices.retain(|i| *i < words.max(previous_words));
                }
            }
            indices.sort_unstable();
            indices.dedup();
            if !indices.is_empty() {
                let (rendered, frames, speed) = gate_frames(root, &v, s, elapsed, &indices)?;
                let next_transition_key = if p.clock {
                    json!(["clock", p.night]).to_string()
                } else {
                    rendered
                        .first()
                        .map(|p| string(&p.meta["gate_transition_key"]).to_owned())
                        .unwrap_or_default()
                };
                let digests: BTreeMap<_, _> = frames
                    .iter()
                    .map(|(i, seq)| (*i, image_hash(seq, speed)))
                    .collect();
                let mut changed: BTreeMap<_, _> = frames
                    .iter()
                    .filter(|(i, _)| ack.pixels.get(i) != digests.get(i))
                    .map(|(i, seq)| (*i, seq.clone()))
                    .collect();
                let motion: Vec<_> = changed
                    .keys()
                    .copied()
                    .filter(|i| {
                        if transition {
                            true
                        } else {
                            *i < words.max(previous_words)
                        }
                    })
                    .collect();
                if s["animation"] != false
                    && v["work_layout"] == "ribbon"
                    && !recovery
                    && ack.panels.len() == 5
                    && !transition_key.is_empty()
                    && !next_transition_key.is_empty()
                    && transition_key != next_transition_key
                    && !motion.is_empty()
                {
                    flight = motion.clone();
                    last_upload = gate_motion(
                        &mut device,
                        &ack.panels,
                        &rendered,
                        &motion,
                        p.clock || matches!(string(&v["mode"]), "quiet" | "idle" | "away"),
                        speed,
                    )?;
                    confirmed = json!(now());
                    let at = start.elapsed().as_secs_f64();
                    for i in motion {
                        if frames[&i].len() == 1 {
                            ack.record(i, &keys[i], &semantic[i], &digests[&i], &rendered[i], at);
                            preview_frames.insert(i, frames[&i].clone());
                            changed.remove(&i);
                        }
                    }
                    flight.clear();
                }
                if ack.panels.len() != 5 {
                    ack.panels = rendered.clone();
                }
                // Independent auxiliary movies keep their own ACK. A failed
                // weather movie cannot invalidate an already confirmed title.
                let statics: BTreeMap<_, _> = changed
                    .iter()
                    .filter(|(_, seq)| seq.len() == 1)
                    .map(|(i, seq)| (*i, seq.clone()))
                    .collect();
                let mut batches = Vec::new();
                if !statics.is_empty() {
                    batches.push(statics);
                }
                batches.extend(
                    changed
                        .iter()
                        .filter(|(_, seq)| seq.len() > 1)
                        .map(|(i, seq)| BTreeMap::from([(*i, seq.clone())])),
                );
                for batch in batches {
                    flight = batch.keys().copied().collect();
                    last_upload = device.push_frames(&batch, speed)?;
                    confirmed = json!(now());
                    let at = start.elapsed().as_secs_f64();
                    for &i in batch.keys() {
                        ack.record(i, &keys[i], &semantic[i], &digests[&i], &rendered[i], at);
                    }
                    preview_frames.extend(batch);
                    flight.clear();
                }
                let done = start.elapsed().as_secs_f64();
                for i in &indices {
                    // Includes unchanged pixels, which already have a real ACK.
                    ack.record(
                        *i,
                        &keys[*i],
                        &semantic[*i],
                        &digests[i],
                        &rendered[*i],
                        done,
                    );
                }
                transition_key = next_transition_key;
                recovery = false;
                if done - preview_saved >= 2. || transition || !revealing {
                    save_gate_preview(root, &ack.panels, &preview_frames, speed)?;
                    preview_frames.clear();
                    preview_saved = done;
                }
            }
            if (0..words.max(previous_words)).all(|i| ack.frames.get(&i) == keys.get(i)) {
                previous_words = words;
                if ack.panels.len() == 5 {
                    presentation.displayed(&ack.panels, start.elapsed().as_secs_f64());
                }
            }
            previous = Some((p.clock, p.night));
            let pending: Vec<_> = (0..5)
                .filter(|i| ack.semantics.get(i) != semantic.get(*i))
                .map(|i| i + 1)
                .collect();
            let render_pending: Vec<_> = (0..5)
                .filter(|i| ack.frames.get(i) != keys.get(*i))
                .map(|i| i + 1)
                .collect();
            let next_status_key = hash(&json!([
                semantic, pending, p.clock, p.night, brightness, revealing
            ]));
            if next_status_key != status_key || start.elapsed().as_secs_f64() - status_saved >= 2. {
                write_json(
                    rt.join("status.json"),
                    &json!({"running":true,"pid":std::process::id(),"backend":"rust","device":config["ip"],"hardware":400,"acknowledged":pending.is_empty(),"confirmed_at":confirmed,"checked_at":now(),"source_fresh":v["source_fresh"],"mode":v["mode"],"display":if p.clock{"clock"}else{"agents"},"display_reason":p.reason,"work_layout":v["work_layout"],"night":p.night,"night_hours":"00:00-07:00 Asia/Shanghai","statistics_live":v["statistics_live"],"panels":ack.panels.iter().map(|p|&p.name).collect::<Vec<_>>(),"focus":ack.panels.first().map(|p|&p.meta),"pending_screens":pending,"render_pending_screens":render_pending,"animation_pending":revealing,"semantic_revision":hash(&json!(semantic)),"brightness":brightness,"preview":rt.join("preview/strip.png"),"last_upload":last_upload}),
                )?;
                status_key = next_status_key;
                status_saved = start.elapsed().as_secs_f64();
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                failures = 0;
                sleep(cadence - tick.elapsed().as_secs_f64());
            }
            Err(e) => {
                ack.forget(&flight);
                recovery = true;
                status_key.clear();
                failures += 1;
                write_json(
                    rt.join("status.json"),
                    &json!({"running":true,"pid":std::process::id(),"backend":"rust","acknowledged":false,"error":e.to_string(),"checked_at":now()}),
                )?;
                eprintln!("display error: {e}");
                sleep((3. * 2f64.powi(failures.min(4))).min(30.));
            }
        }
    }
    Ok(())
}
pub fn small_ip(root: &Path) -> String {
    read_json(root.join("runtime/device-kind.json"))["ip"]
        .as_str()
        .unwrap_or("192.168.31.151")
        .into()
}
pub fn restore_small(root: &Path) -> Result<Value> {
    let ip = small_ip(root);
    if read_json(root.join("runtime/device-kind.json"))["protocol"] == "native"
        || SmallTransport::new(root, &ip)?.state().is_ok()
    {
        return Ok(json!({"protocol":"native","stopped":true}));
    }
    let device = StockDevice::new(root, &ip)?;
    let archive = PhotoArchive::new(device);
    archive.restore()?;
    let state = archive.device.restore()?;
    archive.device.remove_status_image()?;
    Ok(state)
}
fn small_status(
    root: &Path,
    v: &Value,
    s: &Value,
    p: &Panel,
    brightness: u8,
    protocol: &str,
    delivered: bool,
    carousel_count: usize,
) -> Result<()> {
    let fallback = json!({});
    let page = v["pages"]
        .as_array()
        .and_then(|p| p.first())
        .unwrap_or(&fallback);
    let focus = if p.meta["source"].is_string() {
        &p.meta
    } else {
        page
    };
    let ids: Vec<_> = v["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| json!([p["source"], p["session_id"], p["state"], p["title"]]))
        .collect();
    let state = if v["mode"] == "work" {
        focus["state"].clone()
    } else {
        v["mode"].clone()
    };
    let mut status = json!({"running":true,"pid":std::process::id(),"backend":"rust","device":small_ip(root),"protocol":protocol,"state":state,"source":focus["source"],"session_id":focus["session_id"],"mode":v["mode"],"holding_request":v["holding_request"],"title":focus["title"],"pages":ids,"content_signature":small_content_signature(v),"carousel_count":carousel_count,"stats":v["stats"],"summary":v["summary"],"presence":v["presence"],"metrics":v["metrics"],"delivered":delivered,"checked_at":now(),"brightness":brightness,"render_settings":render_settings(s)});
    if let Some(page) = v["pages"].as_array().into_iter().flatten().find(|page| {
        v["mode"] == "work"
            && page["source"] == focus["source"]
            && page["session_id"] == focus["session_id"]
    }) {
        status.as_object_mut().unwrap().extend(
            crate::state::display_semantics(page)
                .as_object()
                .unwrap()
                .clone(),
        );
    }
    write_json(root.join("runtime/status.json"), &status)
}
pub fn render_settings(s: &Value) -> Value {
    json!([
        s["font_size"],
        s["show_title"],
        s["animation"],
        s["color_mode"],
        if s["color_mode"] == "custom" {
            s["custom_color"].clone()
        } else {
            json!("")
        },
        s["work_theme"],
        s["idle_theme"],
        common::dot_pattern(string(&s["dot_pattern"]))
    ])
}
/// Shared with control's ACK check; independent of the currently visible page
/// within a title/reason so polling the collector does not reset pagination.
pub(crate) fn small_content_signature(v: &Value) -> String {
    let cards: Vec<_> = v["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            json!([
                p["source"],
                p["session_id"],
                p["state"],
                p["title"],
                crate::state::display_semantics(p)
            ])
        })
        .collect();
    hash(&json!(cards))
}
fn small_signature(v: &Value, s: &Value) -> String {
    let cards: Vec<_> = v["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            json!([
                p["source"],
                p["session_id"],
                p["state"],
                p["title"],
                p["title_page"],
                p["detail_page"]
            ])
        })
        .collect();
    let classic = v["mode"] == "work" && v["work_theme"] == "classic";
    let minute = if classic && cards.len() == 1 {
        (number(&v["pages"][0]["elapsed_seconds"], 0.) / 60.) as u64
    } else {
        (number(&v["now"], now()) / 60.) as u64
    };
    hash(&json!([
        v["mode"],
        cards,
        small_content_signature(v),
        render_settings(s),
        minute,
        v["holding_request"],
        v["summary"]["needs_you"],
        v["summary"]["done"],
        (number(&v["summary"]["away_seconds"], 0.) / 60.) as u64,
        if v["mode"] == "idle" {
            v["weather"]["render_key"].clone()
        } else {
            json!("")
        }
    ]))
}

/// Build a stock-safe animation without touching the existing file until the
/// complete candidate fits. Native App previews share this bounded encoder.
pub fn small_animation(root: &Path, v: &Value, s: &Value) -> Result<(Vec<u8>, usize)> {
    use crate::transport::stock_gif::{encode, TimedFrame};
    let classic = v["mode"] == "work" && v["work_theme"] == "classic";
    let pages = v["pages"].as_array().map(Vec::len).unwrap_or(1).clamp(1, 6);
    if classic && pages > 1 && v["holding_request"] != true {
        for shown in (2..=pages).rev() {
            let mut snapshot = v.clone();
            snapshot["pages"] = json!(v["pages"].as_array().unwrap()[..shown]);
            snapshot["_carousel_hold_seconds"] = json!(5.);
            snapshot["_carousel_transition_seconds"] = json!(0.3);
            snapshot["_title_cycle_min_seconds"] = json!(15.);
            snapshot["_animation_seconds"] = json!(0.);
            for (light, steps, colors) in [
                (false, 10, 128),
                (false, 10, 96),
                (false, 8, 64),
                (false, 8, 32),
                (false, 6, 24),
                (false, 4, 16),
                (true, 8, 32),
                (true, 8, 24),
                (true, 6, 20),
                (true, 6, 16),
                (true, 4, 14),
                (true, 4, 10),
            ] {
                snapshot["_carousel_transition_steps"] = json!(steps);
                let mut frames = Vec::new();
                for page in 0..shown {
                    let start = page as f64 * 5.3;
                    let key = render::render_small(root, &snapshot, s, start + 0.0001, 0.)?.image;
                    frames.push(TimedFrame {
                        image: key.clone(),
                        delay_ms: 5000,
                        keyframe: true,
                    });
                    for step in 0..steps {
                        let at = start + 5. + (step as f64 + 0.01) * 0.3 / steps as f64;
                        let image = if light {
                            let mut image = key.clone();
                            let center = -5. + 250. * (step + 1) as f64 / (steps + 1) as f64;
                            for (x, y, pixel) in image.enumerate_pixels_mut() {
                                if (x as f64 - center).abs() <= 5.
                                    && !(x >= 180 && y >= 8 && y <= 35)
                                {
                                    let alpha = 30.
                                        * ((x as f64 - center) * std::f64::consts::PI / 10.)
                                            .cos()
                                            .max(0.)
                                            .powi(2)
                                        / 255.;
                                    for channel in &mut pixel.0 {
                                        *channel = (*channel as f64 * (1. - alpha) + 255. * alpha)
                                            .round()
                                            as u8;
                                    }
                                }
                            }
                            image
                        } else {
                            render::render_small(root, &snapshot, s, at, 0.)?.image
                        };
                        let delay = 10 * (30 / steps + usize::from(step < 30 % steps));
                        frames.push(TimedFrame {
                            image,
                            delay_ms: delay as u16,
                            keyframe: false,
                        });
                    }
                }
                let bytes = encode(&frames, colors)?;
                if bytes.len() <= 50000 {
                    return Ok((bytes, shown));
                }
            }
        }
    }
    let mut snapshot = v.clone();
    snapshot["_native_scene"] = json!(false);
    if classic {
        snapshot["pages"] = json!(v["pages"]
            .as_array()
            .into_iter()
            .flatten()
            .take(1)
            .collect::<Vec<_>>());
    }
    let theme = if v["mode"] == "work" {
        string(&v["work_theme"])
    } else {
        string(&s["idle_theme"])
    };
    let animated = s["animation"] != false
        && !matches!(string(&v["mode"]), "quiet" | "away" | "recap" | "offline")
        && (!classic || v["pages"][0]["state"] == "working");
    let candidates: Vec<(usize, u16, usize)> = if !animated {
        vec![(1, 160, 64)]
    } else if classic {
        let count = render::dot_frame_count();
        let period_ms = (render::dot_period_seconds() * 1000.).round() as u16;
        vec![
            (count, period_ms / count as u16, 64),
            (count / 2, period_ms / (count / 2) as u16, 48),
        ]
    } else if theme == "clock" {
        vec![(60, 1000, 64), (60, 1000, 32), (60, 1000, 16)]
    } else {
        vec![
            (24, 140, 64),
            (20, 160, 48),
            (16, 160, 32),
            (12, 160, 24),
            (8, 200, 16),
        ]
    };
    for (count, delay, colors) in candidates {
        snapshot["_animation_seconds"] = json!(count as f64 * delay as f64 / 1000.);
        let frames = (0..count)
            .map(|i| {
                let mut frame_view = snapshot.clone();
                if theme == "clock" && !classic {
                    frame_view["now"] =
                        json!(number(&v["now"], now()) + i as f64 * delay as f64 / 1000.);
                }
                Ok(TimedFrame {
                    image: render::render_small(root, &frame_view, s, 0., i as f64 / count as f64)?
                        .image,
                    delay_ms: delay,
                    keyframe: i == 0,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let bytes = encode(&frames, colors)?;
        if bytes.len() <= 50000 {
            return Ok((bytes, 1));
        }
    }
    // The original single classic card falls back to a still when its working
    // dot field cannot fit; scene/carousel failures retain their previous image.
    if classic {
        let frame = TimedFrame {
            image: render::render_small(root, &snapshot, s, 0., 0.)?.image,
            delay_ms: 160,
            keyframe: true,
        };
        let bytes = encode(&[frame], 32)?;
        if bytes.len() <= 50000 {
            return Ok((bytes, 1));
        }
    }
    anyhow::bail!("Animation exceeds the stock display's 50 KB limit")
}

#[derive(Default)]
struct StandbyWeatherPanel {
    render_key: Option<String>,
    frame: Option<StandbyWeatherFrame>,
}
impl StandbyWeatherPanel {
    fn prepare(&mut self, root: &Path, weather: &Value) -> Result<&StandbyWeatherFrame> {
        let key = weather["render_key"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| hash(weather));
        if self.render_key.as_ref() != Some(&key) || self.frame.is_none() {
            let image = render::render_standby_weather(root, weather)?;
            let frame = StandbyWeatherFrame::new(&image)?;
            self.frame = Some(frame);
            self.render_key = Some(key);
        }
        Ok(self.frame.as_ref().unwrap())
    }
}

/// SmallTV presentation delay; shared source state and Times Gate stay unchanged.
#[derive(Default)]
pub struct SmallIdleTimer {
    last_active_at: Option<f64>,
    active_sessions: BTreeMap<String, f64>,
    inactive_since: Option<f64>,
    signals: BTreeMap<String, (String, Option<f64>)>,
}
impl SmallIdleTimer {
    /// Apply to a fresh sampled view each tick. Completion timestamps make a
    /// restarted worker and repeated completion notices share the same deadline.
    pub fn apply(&mut self, view: &mut Value, at: f64) {
        if !at.is_finite() {
            return;
        }
        let pages: Vec<_> = view["pages"].as_array().into_iter().flatten().collect();
        if view["display_hold"] == true
            || view["source_fresh"] == false
            || !matches!(string(&view["mode"]), "work" | "quiet" | "idle")
            || pages
                .iter()
                .any(|page| matches!(string(&page["state"]), "unknown" | "offline" | "stale"))
        {
            return;
        }
        let rows = view["payload"]["sessions"]
            .as_array()
            .or_else(|| view["pages"].as_array());
        let active_state = |row: &Value| {
            row["metadata_only"] != true
                && matches!(
                    string(&row["state"]),
                    "working" | "waiting" | "approval" | "question" | "error"
                )
        };
        let identity = |row: &Value| {
            let id = row["id"]
                .as_str()
                .or_else(|| row["session_id"].as_str())
                .unwrap_or("");
            json!([row["source"], id]).to_string()
        };
        let active = view["has_active"] == true
            || view["holding_request"] == true
            || rows.into_iter().flatten().any(&active_state)
            || pages.iter().any(|page| active_state(page));
        if active {
            // Record both the observation and its session's real activity time.
            // Cached working ticks cannot invalidate that same task's completion,
            // but an unrelated old completion cannot stand in for a vanished task.
            let mut active_sessions = BTreeMap::new();
            for row in rows.into_iter().flatten().filter(|row| active_state(row)) {
                let id = identity(row);
                let stamp = ["updated_at", "activity_at", "started_at"]
                    .into_iter()
                    .filter_map(|field| row[field].as_f64())
                    .filter(|stamp| stamp.is_finite() && *stamp > 0.)
                    .map(|stamp| stamp.min(at))
                    .max_by(f64::total_cmp)
                    .unwrap_or_else(|| self.active_sessions.get(&id).copied().unwrap_or(at));
                active_sessions.insert(id, stamp);
            }
            self.active_sessions = active_sessions;
            self.last_active_at = Some(at);
            self.inactive_since = None;
            self.signals.clear();
            return;
        }
        let mut signals = BTreeMap::new();
        let mut latest: Option<f64> = None;
        for row in rows.into_iter().flatten().filter(|row| {
            row["metadata_only"] != true && matches!(string(&row["state"]), "done" | "idle")
        }) {
            let id = identity(row);
            let stamp = row["updated_at"]
                .as_f64()
                .filter(|stamp| stamp.is_finite() && *stamp > 0.);
            signals.insert(id.clone(), (string(&row["state"]).to_owned(), stamp));
            if let Some(stamp) = stamp.filter(|stamp| {
                self.last_active_at
                    .is_none_or(|active_at| *stamp >= active_at)
                    || self
                        .active_sessions
                        .get(&id)
                        .is_some_and(|activity| *stamp >= *activity)
            }) {
                latest = Some(latest.map_or(stamp, |previous| previous.max(stamp)));
            }
        }
        let new_signal = signals.iter().any(|(id, (state, stamp))| {
            self.signals.get(id).is_none_or(|(old_state, old_stamp)| {
                stamp != old_stamp || (state == "done" && old_state != "done")
            })
        });
        if self.inactive_since.is_none() || new_signal {
            // An old completed session cannot consume the grace period for a
            // newly observed task which disappeared without a completion event.
            let since = latest.unwrap_or(at).min(at);
            self.inactive_since = Some(since);
        }
        // Removal or reordering of old rows is not a new completion. Retain the
        // seen identities until another real active period starts.
        self.signals.extend(signals);
        let since = self.inactive_since.as_mut().unwrap();
        *since = (*since).min(at);
        if at - *since >= 15. {
            view["mode"] = json!("idle");
        }
    }
}

/// Task pages reveal toward the left; every standby mode reveals toward the right.
pub fn small_transition_direction(
    previous_key: &str,
    meta: &Value,
    mode: &str,
    enabled: bool,
) -> Option<TransitionDirection> {
    let key = meta["transition_key"].as_str()?;
    if !enabled || previous_key.is_empty() || key.is_empty() || key == previous_key {
        return None;
    }
    Some(if mode == "work" {
        TransitionDirection::FromRight
    } else {
        TransitionDirection::FromLeft
    })
}

fn run_small(root: &Path) -> Result<()> {
    let ip = small_ip(root);
    let mut native = SmallTransport::new(root, &ip)?;
    let kind = read_json(root.join("runtime/device-kind.json"));
    let mut use_native = kind["protocol"] == "native" || native.state().is_ok();
    let mut protocol = if use_native { "native" } else { "stock" };
    write_json(
        root.join("runtime/device-kind.json"),
        &json!({"protocol":protocol,"ip":ip}),
    )?;
    let mut archive = if use_native {
        None
    } else {
        Some(PhotoArchive::new(StockDevice::new(root, &ip)?))
    };
    let mut archive_ready = false;
    let mut collector = Collector::new(root);
    let mut pager = render::TitlePager::default();
    let mut detail_pager = render::DetailPager::default();
    let mut text_reveal = render::reveal::TextReveal::default();
    let mut request_nudge = render::request_nudge::RequestNudge::default();
    let mut standby_weather = StandbyWeatherPanel::default();
    let start = Instant::now();
    let (mut sampled, mut health, mut saved, mut brightness) = (-100., -100., -100., 0u8);
    let mut last_push = -100.;
    let mut sampled_view = json!({});
    let mut v = json!({});
    let mut idle_timer = SmallIdleTimer::default();
    let mut settings = common::settings(root);
    let mut failures = 0;
    let mut previous_signature = String::new();
    let mut previous_transition_key = String::new();
    let mut shown = 1usize;
    // Native images are rendered here; capable firmware executes page wipes.
    // The window reads the latest acknowledged PNG instead of a second movie.
    if use_native {
        let _ = fs::remove_file(root.join("runtime/rust-preview.gif"));
    }
    while !STOP.load(Ordering::Relaxed) {
        let tick = Instant::now();
        let elapsed = start.elapsed().as_secs_f64();
        let result = (|| -> Result<()> {
            let mut check_standby_weather = false;
            if elapsed - sampled >= 2. {
                sampled_view = view(root, &mut collector)?;
                settings = common::settings(root);
                sampled = elapsed;
            }
            v = sampled_view.clone();
            let at = now();
            v["now"] = json!(at);
            idle_timer.apply(&mut v, at);
            v["_animation_seconds"] = json!(0.);
            let urgent = v["holding_request"] == true || v["pages"][0]["state"] == "done";
            let force_classic = v["mode"] == "work"
                && (v["holding_request"] == true
                    || matches!(
                        string(&v["pages"][0]["state"]),
                        "approval" | "question" | "error" | "done" | "unknown" | "offline"
                    ));
            v["work_theme"] = if force_classic {
                json!("classic")
            } else {
                settings["work_theme"].clone()
            };
            pager.apply(root, &mut v, elapsed, use_native)?;
            detail_pager.apply(root, &mut v, elapsed, use_native)?;
            request_nudge.apply(&mut v, elapsed, use_native);
            let text_target = render::text_reveal_target(root, &v, &settings, elapsed)?;
            text_reveal.apply(
                &mut v,
                text_target,
                elapsed,
                use_native && settings["animation"] != false,
            );
            if let Some(a) = &archive {
                if !archive_ready {
                    a.takeover()?;
                    archive_ready = true;
                }
            }
            if elapsed - health >= 15. {
                health = elapsed;
                if use_native {
                    if native.state()?["brightness"].as_u64() != Some(brightness as u64) {
                        brightness = 0;
                    }
                    check_standby_weather = native.standby_weather_supported();
                } else {
                    let a = archive.as_ref().unwrap();
                    let state = a.device.state()?;
                    let theme = state["theme"]
                        .as_i64()
                        .or_else(|| state["theme"].as_str().and_then(|s| s.parse().ok()));
                    if theme != Some(3) {
                        previous_signature.clear();
                    }
                    let actual: Value = serde_json::from_slice(&a.device.get("/brt.json")?)?;
                    if number(
                        &actual["brt"],
                        actual["brt"]
                            .as_str()
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0.),
                    ) as u8
                        != brightness
                    {
                        brightness = 0;
                    }
                }
            }
            let target = number(&settings["brightness"], 191.).clamp(1., 255.) as u8;
            if brightness != target {
                if use_native {
                    native.set_brightness(target)?;
                } else {
                    archive.as_ref().unwrap().device.set_brightness(target)?;
                }
                brightness = target;
            }
            let period = if v["work_theme"] == "classic" {
                render::dot_period_seconds()
            } else {
                3.36
            };
            v["_device_transitions"] = json!(use_native && native.transitions_supported());
            let p =
                render::render_small(root, &v, &settings, elapsed, (elapsed % period) / period)?;
            let signature = small_signature(&v, &settings);
            let interval = if use_native
                || urgent
                || matches!(string(&v["mode"]), "away" | "recap" | "offline")
            {
                1.
            } else {
                15.
            };
            if use_native {
                let direction = small_transition_direction(
                    &previous_transition_key,
                    &p.meta,
                    string(&v["mode"]),
                    settings["animation"] != false && native.transitions_supported(),
                );
                if v["mode"] == "idle" && p.meta["pet_available"] == true {
                    native.frame_idle(&p.image, direction)?;
                } else {
                    native.frame_with_transition(&p.image, direction)?;
                }
                let acknowledged_at = start.elapsed().as_secs_f64();
                pager.displayed(&v, acknowledged_at);
                detail_pager.displayed(&p, acknowledged_at);
                text_reveal.displayed(&p, acknowledged_at);
                request_nudge.displayed(&p, acknowledged_at);
                previous_transition_key = string(&p.meta["transition_key"]).to_owned();
                previous_signature = signature.clone();
                if check_standby_weather {
                    if let Err(error) = standby_weather
                        .prepare(root, &v["weather"])
                        .and_then(|frame| native.standby_weather(frame))
                    {
                        eprintln!("standby weather cache: {error}");
                    }
                }
            } else if signature != previous_signature && elapsed - last_push >= interval {
                let (bytes, count) = small_animation(root, &v, &settings)?;
                let path = root.join("runtime/tito_glance.gif");
                write_atomic(&path, &bytes)?;
                let a = archive.as_ref().unwrap();
                a.ensure_exclusive()?;
                a.device.push(&path, false)?;
                write_atomic(&root.join("runtime/rust-preview.gif"), &bytes)?;
                shown = count;
                previous_signature = signature.clone();
                last_push = start.elapsed().as_secs_f64();
                pager.displayed(&v, last_push);
                detail_pager.displayed(&p, last_push);
                text_reveal.displayed(&p, last_push);
            }
            if elapsed - saved >= 2. {
                png(&root.join("previews/current.png"), &p.image)?;
                let count = if use_native {
                    p.meta["task_count"].as_u64().unwrap_or(1) as usize
                } else {
                    shown
                };
                small_status(
                    root,
                    &v,
                    &settings,
                    &p,
                    brightness,
                    protocol,
                    previous_signature == signature,
                    count,
                )?;
                saved = elapsed;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                failures = 0;
                let cadence = if !use_native {
                    3.
                } else if settings["animation"] == false
                    || matches!(string(&v["mode"]), "away" | "quiet" | "recap" | "offline")
                {
                    0.5
                } else if v["mode"] == "work" {
                    if v["work_theme"] == "classic" {
                        0.08
                    } else {
                        0.14
                    }
                } else {
                    match string(&settings["idle_theme"]) {
                        "clock" => 1.0,
                        "system" => 0.5,
                        "pet" => 0.1,
                        "sky" => 0.2,
                        _ => 0.16,
                    }
                };
                sleep(cadence - tick.elapsed().as_secs_f64());
            }
            Err(e) => {
                failures += 1;
                native.force_full();
                previous_signature.clear();
                write_json(
                    root.join("runtime/status.json"),
                    &json!({"running":true,"pid":std::process::id(),"backend":"rust","delivered":false,"error":e.to_string(),"checked_at":now()}),
                )?;
                eprintln!("display error: {e}");
                if !use_native && failures >= 2 && native.state().is_ok() {
                    use_native = true;
                    protocol = "native";
                    archive = None;
                    brightness = 0;
                    write_json(
                        root.join("runtime/device-kind.json"),
                        &json!({"protocol":protocol,"ip":ip}),
                    )?;
                }
                sleep((2. * 2f64.powi(failures.min(4))).min(30.));
            }
        }
    }
    if let Some(a) = archive {
        a.device.restore()?;
        a.restore()?;
        a.device.remove_status_image()?;
    }
    Ok(())
}
pub fn run(root: &Path, id: &str) -> Result<()> {
    crate::services::validate(id)?;
    use std::os::unix::fs::OpenOptionsExt;
    let rt = crate::services::runtime(root, id);
    fs::create_dir_all(&rt)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(rt.join("bridge.lock"))?;
    lock.try_lock_exclusive()
        .map_err(|_| anyhow::anyhow!("设备后台已经运行"))?;
    STOP.store(false, Ordering::Relaxed);
    unsafe {
        libc::signal(libc::SIGTERM, terminate as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, terminate as *const () as libc::sighandler_t);
    }
    write_atomic(
        &rt.join("bridge.pid"),
        std::process::id().to_string().as_bytes(),
    )?;
    let result = if id == "smalltv" {
        run_small(root)
    } else {
        run_gate(root)
    };
    let mut status = read_json(rt.join("status.json"));
    status["running"] = json!(false);
    status["stopped_at"] = json!(now());
    status["delivered"] = json!(false);
    status["acknowledged"] = json!(false);
    let _ = write_json(rt.join("status.json"), &status);
    if fs::read_to_string(rt.join("bridge.pid")).unwrap_or_default()
        == std::process::id().to_string()
    {
        let _ = fs::remove_file(rt.join("bridge.pid"));
    }
    result
}
pub fn preview(root: &Path, clock: bool) -> Result<Value> {
    preview_themes(root)?;
    let mut collector = Collector::new(root);
    let mut v = view(root, &mut collector)?;
    let s = common::settings(root);
    v["work_layout"] = json!("ribbon");
    if clock {
        v["clock_override"] = json!(true);
    }
    let (p, frames, speed) = gate_frames(root, &v, &s, 0., &[0, 1, 2, 3, 4])?;
    save_gate_preview(root, &p, &frames, speed)?;
    let mut small_view = v.clone();
    SmallIdleTimer::default().apply(&mut small_view, number(&v["now"], now()));
    let small = render::render_small(root, &small_view, &s, 0., 0.)?;
    png(&root.join("previews/current.png"), &small.image)?;
    Ok(
        json!({"preview":root.join("runtime/times-gate/preview/strip.png"),"panels":p.iter().map(|p|&p.name).collect::<Vec<_>>()}),
    )
}

/// Settings thumbnails use a fixed example card, never live session titles or
/// invented progress/statistics. This command needs no collector or device.
pub fn preview_themes(root: &Path) -> Result<Value> {
    let mut settings = common::settings(root);
    settings["animation"] = json!(false);
    let view = json!({
        "mode":"work", "work_theme":"classic", "source_fresh":true,
        "now":1794137640.0,
        "pages":[{"source":"codex","state":"working","session_id":"preview","title":"Agent Screen"}]
    });
    let mut paths = vec![];
    for pattern in common::DOT_PATTERNS {
        settings["dot_pattern"] = json!(pattern);
        let image = render::render_small(root, &view, &settings, 0., 0.)?.image;
        let path = root.join(format!("previews/themes/classic-{pattern}.png"));
        png(&path, &image)?;
        if pattern == "agent_status" {
            png(&root.join("previews/themes/classic.png"), &image)?;
        }
        paths.push(path);
    }
    settings["idle_theme"] = json!("clock");
    let idle = json!({"mode":"idle","now":1794137640.0,"timezone":"Asia/Shanghai"});
    let clock = render::render_small(root, &idle, &settings, 0., 0.)?.image;
    let path = root.join("previews/themes/clock.png");
    png(&path, &clock)?;
    paths.push(path);
    Ok(json!({"ok":true,"previews":paths}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_example_gifs_keep_the_full_cycle_within_stock_device_budget() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let view = json!({"mode":"work", "work_theme":"classic", "source_fresh":true,
            "now":1794137640.0,
            "pages":[{"source":"codex", "state":"working", "session_id":"example", "title":"Agent Screen"}]});
        for pattern in common::DOT_PATTERNS {
            let settings = json!({"animation":true,"dot_pattern":pattern});
            let (bytes, shown) = small_animation(root, &view, &settings).unwrap();
            assert_eq!(shown, 1);
            assert!(
                bytes.len() <= 50000,
                "{pattern} exceeds the stock GIF budget"
            );
            let mut decoder = gif::DecodeOptions::new()
                .read_info(std::io::Cursor::new(&bytes))
                .unwrap();
            let mut frames = 0;
            let mut duration_ms = 0u64;
            while let Some(frame) = decoder.read_next_frame().unwrap() {
                frames += 1;
                duration_ms += u64::from(frame.delay) * 10;
            }
            assert!(frames > 1, "{pattern} silently became a still image");
            assert_eq!(
                duration_ms, 3200,
                "{pattern} changed loop timing while fitting"
            );
        }
    }
    #[test]
    fn theme_previews_replace_legacy_clock_without_changing_settings_or_pet() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(source.join("fonts"), root.path().join("fonts")).unwrap();
        let settings = json!({"brightness":73,"font_size":70,"idle_theme":"pet","dot_pattern":"weave","animation":true});
        write_json(root.path().join("runtime/settings.json"), &settings).unwrap();
        let dir = root.path().join("previews/themes");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("clock.png"), b"old preview").unwrap();
        fs::write(dir.join("pet.png"), b"preserved pet preview").unwrap();
        let result = preview_themes(root.path()).unwrap();
        let paths = result["previews"].as_array().unwrap();
        assert_eq!(paths.len(), 3);
        assert!(paths
            .iter()
            .any(|value| string(value).ends_with("/clock.png")));
        for path in paths {
            let image = image::open(string(path)).unwrap().to_rgb8();
            assert_eq!(image.dimensions(), (240, 240));
            assert!(image.pixels().any(|pixel| pixel != image.get_pixel(0, 0)));
        }
        assert_eq!(
            fs::read(dir.join("classic.png")).unwrap(),
            fs::read(dir.join("classic-agent_status.png")).unwrap()
        );
        assert_eq!(
            fs::read(dir.join("pet.png")).unwrap(),
            b"preserved pet preview"
        );
        assert_eq!(
            read_json(root.path().join("runtime/settings.json")),
            settings
        );
    }
    fn small_done_fixture(stamp: Value) -> Value {
        json!({"mode":"work","has_active":false,"source_fresh":true,
            "pages":[{"state":"done","source":"codex","session_id":"a"}],
            "payload":{"sessions":[{"id":"a","source":"codex","state":"done","updated_at":stamp}]}})
    }
    #[test]
    fn small_idle_deadline_uses_completion_and_fresh_views() {
        let source = small_done_fixture(json!(100.));
        let mut timer = SmallIdleTimer::default();
        for (at, expected) in [
            (100., "work"),
            (114.999, "work"),
            (115., "idle"),
            (116., "idle"),
        ] {
            let mut shown = source.clone();
            timer.apply(&mut shown, at);
            assert_eq!(shown["mode"], expected);
            assert_eq!(source["mode"], "work");
        }
        // Repeated Experience notices, title/progress changes and a worker
        // restart must not create another fifteen seconds for an old result.
        let mut repeated = source.clone();
        repeated["pages"][0]["progress"] = json!({"completed":3});
        timer.apply(&mut repeated, 117.);
        assert_eq!(repeated["mode"], "idle");
        let mut restarted = source.clone();
        SmallIdleTimer::default().apply(&mut restarted, 200.);
        assert_eq!(restarted["mode"], "idle");
    }
    #[test]
    fn small_idle_new_completion_rearms_without_notice_extension() {
        let mut timer = SmallIdleTimer::default();
        let mut old = small_done_fixture(json!(100.));
        timer.apply(&mut old, 115.);
        assert_eq!(old["mode"], "idle");
        let mut next = small_done_fixture(json!(116.));
        next["payload"]["sessions"][0]["id"] = json!("b");
        for (at, expected) in [(120., "work"), (130.999, "work"), (131., "idle")] {
            let mut shown = next.clone();
            timer.apply(&mut shown, at);
            assert_eq!(shown["mode"], expected);
        }
        // A second result with the same event timestamp shares its deadline;
        // the time at which a completion notice rotates onto screen is irrelevant.
        next["payload"]["sessions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source":"codex","id":"c","state":"done","updated_at":116.}));
        let mut shown = next.clone();
        timer.apply(&mut shown, 132.);
        assert_eq!(shown["mode"], "idle");
        next["payload"]["sessions"]
            .as_array_mut()
            .unwrap()
            .reverse();
        timer.apply(&mut next, 133.);
        assert_eq!(next["mode"], "idle");
    }
    #[test]
    fn small_idle_absent_invalid_and_future_times_are_bounded() {
        for stamp in [
            Value::Null,
            json!(0),
            json!(-1),
            json!("NaN"),
            json!(1.0e300),
        ] {
            let source = small_done_fixture(stamp);
            let mut timer = SmallIdleTimer::default();
            for (at, expected) in [(100., "work"), (114.999, "work"), (115., "idle")] {
                let mut shown = source.clone();
                timer.apply(&mut shown, at);
                assert_eq!(shown["mode"], expected);
            }
        }
        let mut timer = SmallIdleTimer::default();
        let mut source = small_done_fixture(json!(100.));
        source["payload"]["sessions"].as_array_mut().unwrap().push(
            json!({"source":"grok","id":"metadata","state":"done","updated_at":1.0e300,"metadata_only":true}));
        timer.apply(&mut source, 115.);
        assert_eq!(source["mode"], "idle");
    }
    #[test]
    fn small_idle_cached_work_ticks_do_not_delay_real_completion() {
        let mut timer = SmallIdleTimer::default();
        let mut working = small_done_fixture(json!(100.));
        working["has_active"] = json!(true);
        working["pages"][0]["state"] = json!("working");
        working["payload"]["sessions"][0]["state"] = json!("working");
        timer.apply(&mut working.clone(), 100.);
        timer.apply(&mut working.clone(), 101.9);
        let completed = small_done_fixture(json!(101.));
        let mut shown = completed.clone();
        timer.apply(&mut shown, 102.);
        assert_eq!(shown["mode"], "work");
        let mut shown = completed.clone();
        timer.apply(&mut shown, 116.);
        assert_eq!(shown["mode"], "idle");
    }
    #[test]
    fn small_idle_unrelated_completion_cannot_replace_vanished_work() {
        let mut timer = SmallIdleTimer::default();
        // B's last activity predates A's completion, but B is still working.
        let source = small_done_fixture(json!(600.));
        let mut active = source.clone();
        active["payload"]["sessions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source":"codex","id":"b","state":"working","updated_at":500.}));
        timer.apply(&mut active, 1000.);
        for (at, expected) in [(1001., "work"), (1015.999, "work"), (1016., "idle")] {
            let mut shown = source.clone();
            timer.apply(&mut shown, at);
            assert_eq!(shown["mode"], expected);
        }
    }
    #[test]
    fn small_idle_removing_untimed_rows_does_not_extend_deadline() {
        let mut timer = SmallIdleTimer::default();
        let source = small_done_fixture(Value::Null);
        timer.apply(&mut source.clone(), 100.);
        let mut removed = source.clone();
        removed["payload"]["sessions"] = json!([]);
        timer.apply(&mut removed.clone(), 110.);
        timer.apply(&mut removed, 115.);
        assert_eq!(removed["mode"], "idle");
        let mut reappeared = source.clone();
        timer.apply(&mut reappeared, 116.);
        assert_eq!(reappeared["mode"], "idle");
    }
    #[test]
    fn small_idle_preserves_held_and_uncertain_presentations() {
        for state in [
            "working", "waiting", "approval", "question", "error", "unknown", "offline", "stale",
        ] {
            let mut shown = small_done_fixture(json!(100.));
            shown["pages"][0]["state"] = json!(state);
            SmallIdleTimer::default().apply(&mut shown, 200.);
            assert_eq!(shown["mode"], "work", "state={state}");
        }
        for flag in ["holding_request", "display_hold"] {
            let mut shown = small_done_fixture(json!(100.));
            shown[flag] = json!(true);
            SmallIdleTimer::default().apply(&mut shown, 200.);
            assert_eq!(shown["mode"], "work");
        }
        let mut stale = small_done_fixture(json!(100.));
        stale["source_fresh"] = json!(false);
        SmallIdleTimer::default().apply(&mut stale, 200.);
        assert_eq!(stale["mode"], "work");
        for mode in ["away", "recap", "offline"] {
            let mut shown = small_done_fixture(json!(100.));
            shown["mode"] = json!(mode);
            SmallIdleTimer::default().apply(&mut shown, 200.);
            assert_eq!(shown["mode"], mode);
        }
    }
    #[test]
    fn small_idle_live_payload_and_new_work_rearm_old_done() {
        let source = small_done_fixture(json!(100.));
        let mut timer = SmallIdleTimer::default();
        let mut notice = source.clone();
        notice["payload"]["sessions"]
            .as_array_mut()
            .unwrap()
            .push(json!({"source":"codex","id":"b","state":"working","updated_at":200.}));
        timer.apply(&mut notice, 200.);
        assert_eq!(notice["mode"], "work");
        // New task disappears without a completion record; old done A must not
        // make the display sleep immediately. Start from first inactive sample.
        for (at, expected) in [(201., "work"), (215.999, "work"), (216., "idle")] {
            let mut shown = source.clone();
            timer.apply(&mut shown, at);
            assert_eq!(shown["mode"], expected);
        }
        let mut active = source.clone();
        active["has_active"] = json!(true);
        timer.apply(&mut active, 300.);
        assert_eq!(active["mode"], "work");
        let completed = small_done_fixture(json!(301.));
        for (at, expected) in [(303., "work"), (315.999, "work"), (316., "idle")] {
            let mut shown = completed.clone();
            timer.apply(&mut shown, at);
            assert_eq!(shown["mode"], expected);
        }
    }
    #[test]
    fn semantic_updates_invalidate_both_display_deliveries() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let settings = common::settings(Path::new("/nonexistent"));
        let noon = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 11, 14, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let mut view = json!({"now":noon,"mode":"work","work_theme":"classic","work_layout":"ribbon","pages":[{"source":"codex","session_id":"a","state":"question","title":"Choose","title_page":0,"detail_kind":"question","detail":"First question","detail_id":"call:0"}]});
        assert!(!policy(&view).clock);
        let small = small_signature(&view, &settings);
        let gate = signatures(root, &view, &settings, 0.).unwrap();
        view["pages"][0]["detail"] = json!("Second question");
        assert_ne!(small, small_signature(&view, &settings));
        assert_ne!(gate, signatures(root, &view, &settings, 0.).unwrap());
        let content = small_content_signature(&view);
        let small = small_signature(&view, &settings);
        view["pages"][0]["detail_page"] = json!(1);
        assert_eq!(content, small_content_signature(&view));
        assert_ne!(small, small_signature(&view, &settings));
        view["pages"][0]["state"] = json!("working");
        view["pages"][0]["progress"] = json!({"kind":"tools","completed":1});
        let small = small_signature(&view, &settings);
        let gate = signatures(root, &view, &settings, 0.).unwrap();
        view["pages"][0]["progress"]["completed"] = json!(2);
        assert_ne!(small, small_signature(&view, &settings));
        assert_ne!(gate, signatures(root, &view, &settings, 0.).unwrap());
    }
    #[test]
    fn pattern_choice_refreshes_work_displays_but_keeps_clock_weather_and_metrics() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut settings = common::settings(Path::new("/nonexistent"));
        let view = json!({"now":1794628800.,"mode":"work","work_theme":"classic","work_layout":"dashboard","source_fresh":true,
            "pages":[{"source":"codex","session_id":"a","state":"working","title":"Example"}]});
        assert!(!policy(&view).clock);
        let before_small = small_signature(&view, &settings);
        let before_gate = signatures(root, &view, &settings, 0.).unwrap().0;
        settings["dot_pattern"] = json!("thinking");
        let after_gate = signatures(root, &view, &settings, 0.).unwrap().0;
        assert_ne!(before_small, small_signature(&view, &settings));
        assert_ne!(before_gate[0], after_gate[0]);
        assert_ne!(before_gate[1], after_gate[1]);
        assert_eq!(before_gate[2..], after_gate[2..]);
        settings.as_object_mut().unwrap().remove("dot_pattern");
        assert_eq!(before_small, small_signature(&view, &settings));
    }
    #[test]
    fn gate_timer_and_progress_invalidate_only_their_own_lcd() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let noon = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 11, 14, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let mut view = json!({"now":noon,"mode":"work","work_layout":"ribbon","pages":[{"source":"codex","session_id":"fixture","state":"working","started_at":noon-20,"title":"验证设备状态","progress":{"kind":"tools","completed":1}}]});
        let (initial, semantic, count) = signatures(root, &view, &json!({}), 0.).unwrap();
        assert_eq!(count, 2);
        view["now"] = json!(noon + 1);
        let (second, second_semantic, _) = signatures(root, &view, &json!({}), 0.).unwrap();
        assert_ne!(initial[0], second[0]);
        assert_eq!(&initial[1..], &second[1..]);
        assert_eq!(semantic, second_semantic);
        view["pages"][0]["progress"]["completed"] = json!(2);
        let (progress, progress_semantic, _) = signatures(root, &view, &json!({}), 0.).unwrap();
        assert_ne!(second[1], progress[1]);
        assert_ne!(second_semantic[1], progress_semantic[1]);
        for i in [0, 2, 3, 4] {
            assert_eq!(second[i], progress[i]);
            assert_eq!(second_semantic[i], progress_semantic[i]);
        }
    }
    #[test]
    fn gate_animation_ack_is_separate_from_final_semantics_and_failure_is_local() {
        let mut ack = GateAcknowledged::default();
        let mut panel = Panel {
            name: "ribbon:fixture:0".into(),
            image: RgbImage::new(128, 128),
            meta: json!({"gate_text_complete":true}),
        };
        ack.record(0, "old-frame", "old-content", "old-pixels", &panel, 0.);
        panel.meta["gate_text_complete"] = json!(false);
        ack.record(
            0,
            "prefix-frame",
            "new-content",
            "prefix-pixels",
            &panel,
            1.,
        );
        assert_eq!(ack.frames[&0], "prefix-frame");
        assert_eq!(ack.semantics[&0], "old-content");
        panel.meta["gate_text_complete"] = json!(true);
        ack.record(
            1,
            "other-frame",
            "other-content",
            "other-pixels",
            &panel,
            1.,
        );
        ack.forget(&[0]);
        assert!(!ack.frames.contains_key(&0));
        assert!(!ack.semantics.contains_key(&0));
        assert!(!ack.pixels.contains_key(&0));
        assert!(!ack.uploaded.contains_key(&0));
        assert_eq!(ack.semantics[&1], "other-content");
        ack.record(0, "final-frame", "new-content", "final-pixels", &panel, 2.);
        assert_eq!(ack.semantics[&0], "new-content");
    }
    #[test]
    fn gate_exit_translates_exact_pixels_in_the_wipe_direction() {
        let old = RgbImage::from_fn(128, 128, |x, y| image::Rgb([x as u8, y as u8, 255]));
        let target = RgbImage::from_pixel(128, 128, image::Rgb([0, 0, 255]));
        assert_eq!(gate_motion_frame(&old, &target, 0., false, 0, 1), old);
        for from_left in [true, false] {
            for (at, offset) in [(0.07, 4_i32), (0.14, 8)] {
                let frame = gate_motion_frame(&old, &target, at, from_left, 0, 1);
                for y in 0..128 {
                    for x in 0..128 {
                        let source_x = x as i32 + if from_left { -offset } else { offset };
                        let expected = if (0..128).contains(&source_x) {
                            *old.get_pixel(source_x as u32, y)
                        } else {
                            image::Rgb([14, 16, 15])
                        };
                        assert_eq!(*frame.get_pixel(x, y), expected);
                    }
                }
            }
            assert_eq!(
                gate_motion_frame(&old, &target, 0.5, from_left, 0, 1),
                target
            );
        }
        let left = gate_motion_frame(&old, &target, 0.32, true, 0, 1);
        let right = gate_motion_frame(&old, &target, 0.32, false, 0, 1);
        assert_eq!(left.get_pixel(0, 64), target.get_pixel(0, 64));
        assert_eq!(right.get_pixel(127, 64), target.get_pixel(127, 64));
        assert_ne!(left.get_pixel(127, 64), target.get_pixel(127, 64));
        assert_ne!(right.get_pixel(0, 64), target.get_pixel(0, 64));
    }
    #[test]
    fn gate_typing_uses_static_frames_and_night_colon_keeps_its_loop() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let noon = chrono_tz::Asia::Shanghai
            .with_ymd_and_hms(2026, 11, 14, 12, 0, 0)
            .single()
            .unwrap()
            .timestamp();
        let mut view = json!({"now":noon,"mode":"work","work_layout":"ribbon","source_fresh":true,"pages":[{"source":"codex","session_id":"fixture","state":"working","title":"验证设备状态","_gate_text_reveal":{"key":"title","visible":1,"cursor":true,"complete":false}}]});
        let (_, frames, _) =
            gate_frames(root, &view, &json!({"animation":true}), 0., &[0, 1]).unwrap();
        assert_eq!(frames[&0].len(), 1);
        assert_eq!(frames[&1].len(), 1);
        view["clock_override"] = json!(true);
        let (_, frames, speed) = gate_frames(
            root,
            &view,
            &json!({"animation":false}),
            0.,
            &[0, 1, 2, 3, 4],
        )
        .unwrap();
        assert_eq!(speed, 1000);
        assert_eq!(frames[&2].len(), 2);
        assert!(frames[&2][0].pixels().all(|pixel| pixel.0 == [0; 3]));
        assert!(frames[&2][1].pixels().any(|pixel| pixel.0 != [0; 3]));
        for i in [0, 1, 3, 4] {
            assert_eq!(frames[&i].len(), 1);
        }
    }
    #[test]
    #[ignore = "exports synthetic render fixtures for visual/device review"]
    fn export_gate_motion_review() {
        let input = Path::new("/private/tmp/agent-screen-gate-details-review");
        let old = image::open(input.join("working-0-0.png"))
            .unwrap()
            .into_rgb8();
        let target = image::open(input.join("approval-0-0.png"))
            .unwrap()
            .into_rgb8();
        assert_eq!(old.dimensions(), (128, 128));
        assert_eq!(target.dimensions(), (128, 128));
        let output = Path::new("/private/tmp/agent-screen-gate-motion-review");
        fs::create_dir_all(output).unwrap();
        for (direction, from_left) in [("from-left", true), ("from-right", false)] {
            let directory = output.join(direction);
            fs::create_dir_all(&directory).unwrap();
            for (name, at) in [
                ("retreat-0", 0.),
                ("retreat-70", 0.07),
                ("retreat-140", 0.14),
                ("wipe-320", 0.32),
                ("final-500", 0.5),
            ] {
                let frame = gate_motion_frame(&old, &target, at, from_left, 0, 1);
                frame.save(directory.join(format!("{name}.png"))).unwrap();
                if !from_left {
                    // Refresh existing review links with the current geometry.
                    let legacy_name = name.replace("retreat", "depth");
                    frame
                        .save(output.join(format!("{legacy_name}.png")))
                        .unwrap();
                }
            }
        }
    }
    #[test]
    fn small_status_records_semantics_for_the_rendered_session() {
        let dir = tempfile::tempdir().unwrap();
        let mut view = json!({"mode":"work","pages":[
            {"source":"codex","session_id":"a","state":"working","title":"One","progress":{"kind":"tools","completed":1}},
            {"source":"cursor","session_id":"b","state":"question","title":"Two","detail":"Pick a target","detail_kind":"question","detail_id":"call:1"}
        ]});
        let panel = Panel {
            name: "test".into(),
            image: RgbImage::new(240, 240),
            meta: json!({"source":"cursor","session_id":"b","state":"question","title":"Two"}),
        };
        small_status(
            dir.path(),
            &view,
            &json!({}),
            &panel,
            100,
            "native",
            false,
            2,
        )
        .unwrap();
        let status = read_json(dir.path().join("runtime/status.json"));
        assert_eq!(status["content_signature"], small_content_signature(&view));
        assert_eq!(status["detail_id"], "call:1");
        assert_eq!(status["detail"], "Pick a target");
        assert!(status.get("progress").is_none());
        assert_eq!(status["delivered"], false);
        view["mode"] = json!("away");
        small_status(
            dir.path(),
            &view,
            &json!({}),
            &panel,
            100,
            "native",
            true,
            1,
        )
        .unwrap();
        let status = read_json(dir.path().join("runtime/status.json"));
        assert!(status.get("detail").is_none());
        assert!(status.get("detail_id").is_none());
    }
    #[test]
    fn transition_direction_tracks_pages_and_preserves_animation_toggle() {
        let meta = json!({"transition_key":"next-page","elapsed_seconds":12,"dot_phase":0.5});
        assert_eq!(small_transition_direction("", &meta, "work", true), None);
        assert_eq!(
            small_transition_direction("next-page", &meta, "work", true),
            None
        );
        assert_eq!(
            small_transition_direction("previous", &meta, "work", false),
            None
        );
        assert_eq!(
            small_transition_direction("idle-page", &meta, "work", true),
            Some(TransitionDirection::FromRight)
        );
        assert_eq!(
            small_transition_direction("work-page", &meta, "work", true),
            Some(TransitionDirection::FromRight)
        );
        for mode in ["quiet", "idle", "away", "recap", "offline", "unknown"] {
            assert_eq!(
                small_transition_direction("previous", &meta, mode, true),
                Some(TransitionDirection::FromLeft)
            );
        }
        assert_eq!(
            small_transition_direction("previous", &json!({}), "idle", true),
            None
        );
        assert_eq!(
            small_transition_direction("previous", &json!({"transition_key":""}), "idle", true),
            None
        );
    }

    #[test]
    fn transition_quiet_to_idle_continues_toward_standby() {
        let clock = json!({"transition_key":"idle-clock"});
        assert_eq!(
            small_transition_direction("quiet-page", &clock, "idle", true),
            Some(TransitionDirection::FromLeft)
        );
        assert_eq!(
            small_transition_direction("idle-clock", &clock, "idle", true),
            None
        );
    }

    #[test]
    fn standby_weather_render_is_cached_by_snapshot_key() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut panel = StandbyWeatherPanel::default();
        let mut weather = json!({"enabled":false,"render_key":"first"});
        panel.prepare(root, &weather).unwrap();
        let missing = tempfile::tempdir().unwrap();
        // The same snapshot needs neither font assets nor another render.
        panel.prepare(missing.path(), &weather).unwrap();
        weather["render_key"] = json!("changed");
        assert!(panel.prepare(missing.path(), &weather).is_err());
        assert_eq!(panel.render_key.as_deref(), Some("first"));
        panel.prepare(root, &weather).unwrap();
        assert_eq!(panel.render_key.as_deref(), Some("changed"));
    }

    #[test]
    fn night_clock_boundaries_override_active_agents() {
        for (hour, minute, clock) in [(0, 0, true), (6, 59, true), (7, 0, false), (23, 59, false)] {
            let now = chrono_tz::Asia::Shanghai
                .with_ymd_and_hms(2026, 11, 8, hour, minute, 0)
                .single()
                .unwrap()
                .timestamp();
            let mut v = json!({"now":now,"mode":"work","has_active":true});
            assert_eq!(policy(&v).clock, clock);
            v["mode"] = json!("away");
            assert!(policy(&v).clock);
        }
    }
    #[test]
    fn changed_word_does_not_refresh_auxiliary() {
        let keys: Vec<String> = ["new", "new", "clock-new", "sky", "system"]
            .map(str::to_string)
            .into();
        let sent = ["old", "old", "clock", "sky", "system"]
            .iter()
            .enumerate()
            .map(|(i, s)| (i, s.to_string()))
            .collect();
        let uploaded = (0..5).map(|i| (i, 9.)).collect();
        assert!(due_screens(&keys, &sent, &uploaded, 10., false, false, 2, 2, true).is_empty());
        assert_eq!(
            due_screens(&keys, &sent, &uploaded, 11., false, false, 2, 2, true),
            vec![0, 1]
        );
        assert_eq!(
            due_screens(&keys, &sent, &uploaded, 19., false, false, 2, 2, false),
            vec![0, 1, 2]
        );
    }
    #[test]
    fn failed_partial_upload_keeps_other_pixel_ack() {
        let seq = vec![RgbImage::new(128, 128)];
        assert_ne!(image_hash(&seq, 125), image_hash(&seq, 500));
    }
    #[test]
    fn quiet_gap_never_fakes_work() {
        let mut s = Settler::default();
        let mut v =
            json!({"now":1794140000.,"has_active":true,"work_layout":"ribbon","mode":"work"});
        s.prepare(&mut v, 0.);
        v["has_active"] = json!(false);
        v["mode"] = json!("idle");
        s.prepare(&mut v, 1.);
        assert_eq!(v["mode"], "idle");
        assert_eq!(v["display_hold"], true);
        v.as_object_mut().unwrap().remove("display_hold");
        s.prepare(&mut v, 17.);
        assert!(policy(&v).clock);
    }
}
