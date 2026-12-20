//! Pixel renderers for both physical displays. Only immutable asset files are
//! read here: observing agents, clocks, metrics and sending frames are separate.
use crate::common::{number, string, Panel};
use ab_glyph::{Font, FontArc, ScaleFont};
use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, TimeZone};
use chrono_tz::Tz;
use image::{
    imageops::{resize, FilterType},
    Rgb, RgbImage, RgbaImage,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    f64::consts::{PI, TAU},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

#[cfg(test)]
mod detail_tests;
mod dots;
mod gate_details;
pub mod idle_pet;
pub mod request_nudge;
pub mod reveal;
mod scenes;
pub use gate_details::{gate_panel_keys, GatePresentation};

type Color = [u8; 3];
const BG: Color = [14, 16, 15];
const WHITE: Color = [255, 255, 255];
const MUTED: Color = [140, 145, 138];
const GRID: Color = [36, 42, 38];
const GREEN: Color = [167, 217, 133];
const PURPLE: Color = [151, 143, 248];
const ORANGE: Color = [245, 161, 75];

#[derive(Clone, Copy, Default)]
struct Metrics {
    xmin: i32,
    ymin: i32,
    width: usize,
    height: usize,
    advance_width: f32,
}
struct Glyph {
    metrics: Metrics,
    alpha: Vec<u8>,
}
#[derive(Default)]
struct GlyphCache {
    items: HashMap<(bool, u16, char), Arc<Glyph>>,
    order: VecDeque<(bool, u16, char)>,
    bytes: usize,
}
#[derive(Default)]
struct DotCache {
    items: HashMap<(&'static str, &'static str, Color, u8), RgbImage>,
    order: VecDeque<(&'static str, &'static str, Color, u8)>,
}
struct Assets {
    root: PathBuf,
    bold: FontArc,
    medium: FontArc,
    glyphs: Mutex<GlyphCache>,
    icons: Mutex<HashMap<(String, u32), Option<Arc<RgbaImage>>>>,
    dots: Mutex<DotCache>,
}

fn assets(root: &Path) -> Result<Arc<Assets>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<Assets>>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap();
    if let Some(value) = cache.get(root) {
        return Ok(value.clone());
    }
    let font = |name: &str| -> Result<FontArc> {
        let bytes = std::fs::read(root.join("fonts").join(name))
            .with_context(|| format!("Reading {name}"))?;
        // FontArc keeps the compact TTF and parses only requested outlines.
        // Eagerly flattening every CJK glyph costs hundreds of megabytes.
        FontArc::try_from_vec(bytes).map_err(|e| anyhow::anyhow!("{name}: {e}"))
    };
    let result = Arc::new(Assets {
        root: root.into(),
        bold: font("MiSans-Bold.ttf")?,
        medium: font("MiSans-Medium.ttf")?,
        glyphs: Mutex::new(GlyphCache::default()),
        icons: Mutex::new(HashMap::new()),
        dots: Mutex::new(DotCache::default()),
    });
    if cache.len() >= 2 {
        cache.clear();
    }
    cache.insert(root.into(), result.clone());
    Ok(result)
}

#[derive(Clone, Copy, Default, Debug)]
struct Bounds {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    advance: f32,
}
impl Bounds {
    fn width(self) -> f32 {
        self.right.max(self.advance) - self.left.min(0.)
    }
    fn height(self) -> f32 {
        self.bottom - self.top
    }
}
impl Assets {
    fn font(&self, bold: bool) -> &FontArc {
        if bold {
            &self.bold
        } else {
            &self.medium
        }
    }
    fn scale(&self, size: u16, bold: bool) -> f32 {
        let face = self.font(bold);
        size as f32 * face.height_unscaled() / face.units_per_em().unwrap_or(1000.)
    }
    fn kern(&self, left: char, right: char, size: u16, bold: bool) -> f32 {
        let f = self.font(bold).as_scaled(self.scale(size, bold));
        f.kern(f.glyph_id(left), f.glyph_id(right))
    }
    fn glyph(&self, ch: char, size: u16, bold: bool) -> Arc<Glyph> {
        let mut cache = self.glyphs.lock().unwrap();
        let key = (bold, size, ch);
        if let Some(g) = cache.items.get(&key) {
            return g.clone();
        }
        let face = self.font(bold);
        let scaled = face.as_scaled(self.scale(size, bold));
        let id = face.glyph_id(ch);
        let mut metrics = Metrics {
            advance_width: scaled.h_advance(id),
            ..Metrics::default()
        };
        let mut alpha = vec![];
        if let Some(outline) = face.outline_glyph(id.with_scale(self.scale(size, bold))) {
            let bounds = outline.px_bounds();
            metrics.xmin = bounds.min.x as i32;
            metrics.ymin = -bounds.max.y as i32;
            metrics.width = bounds.width() as usize;
            metrics.height = bounds.height() as usize;
            alpha.resize(metrics.width * metrics.height, 0);
            outline.draw(|x, y, coverage| {
                alpha[y as usize * metrics.width + x as usize] =
                    (coverage.clamp(0., 1.) * 255.).round() as u8
            });
        }
        let glyph = Arc::new(Glyph { metrics, alpha });
        // Titles change over the lifetime of a background service. Keep this
        // cache bounded instead of retaining every CJK glyph at every size.
        while cache.items.len() >= 4096 || cache.bytes + glyph.alpha.len() > 16 * 1024 * 1024 {
            let Some(old) = cache.order.pop_front() else {
                break;
            };
            if let Some(g) = cache.items.remove(&old) {
                cache.bytes -= g.alpha.len();
            }
        }
        cache.bytes += glyph.alpha.len();
        cache.order.push_back(key);
        cache.items.insert(key, glyph.clone());
        glyph
    }
    fn bounds(&self, text: &str, size: u16, bold: bool) -> Bounds {
        let mut out = Bounds {
            left: f32::MAX,
            top: f32::MAX,
            right: f32::MIN,
            bottom: f32::MIN,
            advance: 0.,
        };
        let mut previous = None;
        for ch in text.chars() {
            if let Some(prev) = previous {
                out.advance += self.kern(prev, ch, size, bold);
            }
            let g = self.glyph(ch, size, bold);
            let m = g.metrics;
            if m.width > 0 && m.height > 0 {
                let x = out.advance.round() + m.xmin as f32;
                let y = -(m.ymin as f32) - m.height as f32;
                out.left = out.left.min(x);
                out.right = out.right.max(x + m.width as f32);
                out.top = out.top.min(y);
                out.bottom = out.bottom.max(y + m.height as f32);
            }
            out.advance += m.advance_width;
            previous = Some(ch);
        }
        if out.left == f32::MAX {
            out.left = 0.;
            out.right = 0.;
            out.top = 0.;
            out.bottom = 0.;
        }
        // Pillow's baseline bbox includes the origin and advance width. Keep
        // those side bearings so the approved MiSans layout is unchanged.
        out.left = out.left.min(0.);
        out.right = out.right.max(out.advance.ceil());
        out
    }
    fn icon(&self, source: &str, size: u32) -> Option<Arc<RgbaImage>> {
        let key = (canonical(source), size);
        let mut cache = self.icons.lock().unwrap();
        if cache.len() >= 128 && !cache.contains_key(&key) {
            cache.clear();
        }
        cache
            .entry(key.clone())
            .or_insert_with(|| {
                let img = image::open(self.root.join("icons").join(format!("{}.png", key.0)))
                    .ok()?
                    .to_rgba8();
                let ratio = (size as f64 / img.width() as f64)
                    .min(size as f64 / img.height() as f64)
                    .min(1.);
                Some(Arc::new(resize(
                    &img,
                    (img.width() as f64 * ratio).round().max(1.) as u32,
                    (img.height() as f64 * ratio).round().max(1.) as u32,
                    FilterType::Lanczos3,
                )))
            })
            .clone()
    }
}

struct Canvas<'a> {
    image: RgbImage,
    assets: &'a Assets,
    /// Layout coordinates stay in the device's logical grid; rasterization
    /// happens at the requested physical resolution, including font outlines.
    scale: f64,
    logical_size: f64,
}
impl<'a> Canvas<'a> {
    fn new(size: u32, assets: &'a Assets) -> Self {
        Self::scaled(size, size, assets)
    }
    fn scaled(logical_size: u32, pixel_size: u32, assets: &'a Assets) -> Self {
        Self {
            image: RgbImage::from_pixel(pixel_size, pixel_size, Rgb(BG)),
            assets,
            scale: pixel_size as f64 / logical_size as f64,
            logical_size: logical_size as f64,
        }
    }
    fn from(image: RgbImage, assets: &'a Assets) -> Self {
        let logical_size = image.width() as f64;
        Self {
            image,
            assets,
            scale: 1.,
            logical_size,
        }
    }
    fn pixel(&mut self, x: i32, y: i32, color: Color) {
        if self.scale != 1. {
            self.rect(x as f64, y as f64, x as f64, y as f64, color);
            return;
        }
        self.pixel_raw(x, y, color);
    }
    fn pixel_raw(&mut self, x: i32, y: i32, color: Color) {
        if x >= 0 && y >= 0 && x < self.image.width() as i32 && y < self.image.height() as i32 {
            self.image.put_pixel(x as u32, y as u32, Rgb(color));
        }
    }
    fn blend(&mut self, x: i32, y: i32, color: Color, alpha: f64) {
        if x >= 0 && y >= 0 && x < self.image.width() as i32 && y < self.image.height() as i32 {
            let old = self.image.get_pixel(x as u32, y as u32).0;
            self.pixel_raw(x, y, mix(color, alpha, old));
        }
    }
    fn rect(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: Color) {
        let edge = if self.scale == 1. {
            0.
        } else {
            self.scale - 1.
        };
        for y in ((y1 * self.scale) as i32).max(0)
            ..=((y2 * self.scale + edge) as i32).min(self.image.height() as i32 - 1)
        {
            for x in ((x1 * self.scale) as i32).max(0)
                ..=((x2 * self.scale + edge) as i32).min(self.image.width() as i32 - 1)
            {
                self.pixel_raw(x, y, color);
            }
        }
    }
    fn ellipse(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: Color) {
        if self.scale != 1. {
            let cx = (x1 + x2) / 2. * self.scale;
            let cy = (y1 + y2) / 2. * self.scale;
            let rx = (x2 - x1 + 1.) / 2. * self.scale;
            let ry = (y2 - y1 + 1.) / 2. * self.scale;
            if rx <= 0. || ry <= 0. {
                return;
            }
            for y in ((cy - ry - 1.).floor() as i32).max(0)
                ..=((cy + ry + 1.).ceil() as i32).min(self.image.height() as i32 - 1)
            {
                for x in ((cx - rx - 1.).floor() as i32).max(0)
                    ..=((cx + rx + 1.).ceil() as i32).min(self.image.width() as i32 - 1)
                {
                    let distance = ((x as f64 - cx) / rx).hypot((y as f64 - cy) / ry);
                    let coverage = ((1. - distance) * rx.min(ry) + 0.5).clamp(0., 1.);
                    if coverage > 0. {
                        self.blend(x, y, color, coverage);
                    }
                }
            }
            return;
        }
        let cx = (x1 + x2) / 2.;
        let cy = (y1 + y2) / 2.;
        // The established pixel-art dot is a five-pixel diamond, matching the
        // inclusive 3x3 ellipse used by Pillow, not a filled 3x3 square.
        if (x2 - x1 - 2.).abs() < 0.001 && (y2 - y1 - 2.).abs() < 0.001 {
            let x = cx as i32;
            let y = cy as i32;
            for (dx, dy) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
                self.pixel(x + dx, y + dy, color);
            }
            return;
        }
        let rx = (x2 - x1 + 1.) / 2.;
        let ry = (y2 - y1 + 1.) / 2.;
        if rx <= 0. || ry <= 0. {
            return;
        }
        for y in y1.floor() as i32..=y2.ceil() as i32 {
            for x in x1.floor() as i32..=x2.ceil() as i32 {
                if ((x as f64 - cx) / rx).powi(2) + ((y as f64 - cy) / ry).powi(2) <= 1. {
                    self.pixel(x, y, color);
                }
            }
        }
    }
    fn circle(&mut self, x: f64, y: f64, r: f64, color: Color) {
        self.ellipse(x - r, y - r, x + r, y + r, color);
    }
    fn line(&mut self, points: &[(f64, f64)], color: Color, width: f64) {
        for p in points.windows(2) {
            if width * self.scale <= 1. {
                imageproc::drawing::draw_line_segment_mut(
                    &mut self.image,
                    ((p[0].0 * self.scale) as f32, (p[0].1 * self.scale) as f32),
                    ((p[1].0 * self.scale) as f32, (p[1].1 * self.scale) as f32),
                    Rgb(color),
                );
            } else {
                let dx = p[1].0 - p[0].0;
                let dy = p[1].1 - p[0].1;
                let length = dx.hypot(dy);
                if length > 0. {
                    let ox = -dy / length * width / 2.;
                    let oy = dx / length * width / 2.;
                    self.polygon(
                        &[
                            (p[0].0 + ox, p[0].1 + oy),
                            (p[1].0 + ox, p[1].1 + oy),
                            (p[1].0 - ox, p[1].1 - oy),
                            (p[0].0 - ox, p[0].1 - oy),
                        ],
                        color,
                    );
                }
                self.circle(p[0].0, p[0].1, width / 2., color);
                self.circle(p[1].0, p[1].1, width / 2., color);
            }
        }
    }
    fn polygon(&mut self, points: &[(f64, f64)], color: Color) {
        let p: Vec<_> = points
            .iter()
            .map(|(x, y)| {
                imageproc::point::Point::new((*x * self.scale) as i32, (*y * self.scale) as i32)
            })
            .collect();
        imageproc::drawing::draw_polygon_mut(&mut self.image, &p, Rgb(color));
    }
    fn outline(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, color: Color, width: f64) {
        self.line(
            &[(x1, y1), (x2, y1), (x2, y2), (x1, y2), (x1, y1)],
            color,
            width,
        );
    }
    fn rgba(&mut self, image: &RgbaImage, x: i32, y: i32) {
        if self.scale != 1. {
            let sprite = resize(
                image,
                (image.width() as f64 * self.scale).round().max(1.) as u32,
                (image.height() as f64 * self.scale).round().max(1.) as u32,
                FilterType::Nearest,
            );
            self.rgba_pixels(
                &sprite,
                (x as f64 * self.scale).round() as i32,
                (y as f64 * self.scale).round() as i32,
            );
        } else {
            self.rgba_pixels(image, x, y);
        }
    }
    fn rgba_pixels(&mut self, image: &RgbaImage, x: i32, y: i32) {
        for (px, py, p) in image.enumerate_pixels() {
            if p[3] > 0 {
                self.blend(
                    x + px as i32,
                    y + py as i32,
                    [p[0], p[1], p[2]],
                    p[3] as f64 / 255.,
                );
            }
        }
    }
    fn icon(&mut self, source: &str, size: u32, x: i32, y: i32) -> bool {
        let physical_size = (size as f64 * self.scale).round().max(1.) as u32;
        if let Some(img) = self.assets.icon(source, physical_size) {
            self.rgba_pixels(
                &img,
                (x as f64 * self.scale).round() as i32,
                (y as f64 * self.scale).round() as i32
                    + (physical_size as i32 - img.height() as i32) / 2,
            );
            true
        } else {
            false
        }
    }
    fn baseline(&mut self, text: &str, x: f64, y: f64, size: u16, color: Color, bold: bool) {
        let size = (size as f64 * self.scale).round().max(1.) as u16;
        let x = x * self.scale;
        let y = y * self.scale;
        let mut advance = 0f32;
        let mut previous = None;
        for ch in text.chars() {
            if let Some(prev) = previous {
                advance += self.assets.kern(prev, ch, size, bold);
            }
            let glyph = self.assets.glyph(ch, size, bold);
            let m = glyph.metrics;
            let left = x.round() as i32 + advance.round() as i32 + m.xmin;
            let top = y.round() as i32 - m.ymin - m.height as i32;
            for gy in 0..m.height {
                for gx in 0..m.width {
                    let a = glyph.alpha[gy * m.width + gx];
                    if a > 0 {
                        self.blend(left + gx as i32, top + gy as i32, color, a as f64 / 255.);
                    }
                }
            }
            advance += m.advance_width;
            previous = Some(ch);
        }
    }
    fn text(&mut self, text: &str, x: f64, y: f64, size: u16, color: Color, bold: bool) {
        let b = self.assets.bounds(text, size, bold);
        self.baseline(text, x, y - b.top as f64, size, color, bold);
    }
    fn fit(
        &mut self,
        text: &str,
        x: f64,
        y: f64,
        mut size: u16,
        color: Color,
        bold: bool,
        width: f32,
    ) {
        while size > 8 && self.assets.bounds(text, size, bold).advance > width {
            size -= 1;
        }
        self.text(text, x, y, size, color, bold);
    }
    fn elide(
        &mut self,
        text: &str,
        x: f64,
        y: f64,
        size: u16,
        color: Color,
        bold: bool,
        width: f32,
    ) {
        let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut result = String::new();
        let mut overflow = false;
        for ch in normalized.chars() {
            let next = format!("{result}{ch}");
            if self.assets.bounds(&next, size, bold).advance > width {
                overflow = true;
                break;
            }
            result = next;
        }
        if overflow {
            while !result.is_empty()
                && self
                    .assets
                    .bounds(&format!("{result}…"), size, bold)
                    .advance
                    > width
            {
                result.pop();
            }
            result.push('…');
        }
        self.text(&result, x, y, size, color, bold);
    }
    fn right(&mut self, text: &str, y: f64, size: u16, color: Color, bold: bool, pad: f64) {
        let x = self.logical_size - pad - self.assets.bounds(text, size, bold).advance as f64;
        self.text(text, x, y, size, color, bold);
    }
}

fn color(hex: &str) -> Option<Color> {
    let h = hex.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    Some([
        u8::from_str_radix(&h[0..2], 16).ok()?,
        u8::from_str_radix(&h[2..4], 16).ok()?,
        u8::from_str_radix(&h[4..6], 16).ok()?,
    ])
}
fn rgb(hex: &str) -> Color {
    color(hex).unwrap_or(WHITE)
}
fn mix(color: Color, amount: f64, background: Color) -> Color {
    std::array::from_fn(|i| {
        (background[i] as f64 + (color[i] as f64 - background[i] as f64) * amount.clamp(0., 1.))
            .round() as u8
    })
}
fn num(v: &Value) -> f64 {
    number(v, 0.)
}
fn count(v: &Value) -> usize {
    num(v).max(0.) as usize
}
fn enabled(settings: &Value, key: &str) -> bool {
    settings[key].as_bool() != Some(false)
}
fn mode(view: &Value) -> &str {
    view["mode"].as_str().unwrap_or("work")
}
fn pages(view: &Value) -> Vec<&Value> {
    view["pages"]
        .as_array()
        .map(|p| p.iter().filter(|p| p.is_object()).collect())
        .unwrap_or_default()
}
fn needs(state: &str) -> bool {
    matches!(state, "approval" | "question" | "error")
}
fn title(page: &Value) -> &str {
    let t = string(&page["title"]);
    if t.is_empty() {
        string(&page["project"])
    } else {
        t
    }
}
fn words(state: &str) -> &'static [&'static str] {
    match state {
        "working" => &["on", "it."],
        "approval" => &["your", "turn."],
        "question" => &["over", "to you."],
        "error" => &["check."],
        "done" => &["all", "set."],
        "idle" => &["all", "quiet."],
        "offline" => &["link", "lost."],
        _ => &["still", "there?"],
    }
}
pub(crate) fn canonical(source: &str) -> String {
    let s = source
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    match s.as_str() {
        "openaicodex" | "codexcli" => "codex",
        "claudecode" => "claude",
        "geminicli" => "gemini",
        "kiroide" | "kirocli" => "kiro",
        "qwencode" => "qwen",
        "qodercli" => "qoder",
        "factory" | "factorydroid" => "droid",
        "githubcopilot" | "githubcopilotcli" | "copilotcli" => "copilot",
        "juniecli" => "junie",
        "grokbuild" => "grok",
        "augment" | "augmentauggie" => "auggie",
        "kimicode" => "kimi",
        "mistral" | "mistralvibe" => "vibe",
        "hermesagent" => "hermes",
        _ => &s,
    }
    .to_string()
}
fn identity(source: &str) -> (String, Color) {
    let key = canonical(source);
    let (label, c) = match key.as_str() {
        "codex" => ("Codex", "978FF8"),
        "claude" => ("Claude Code", "D97757"),
        "gemini" => ("Gemini CLI", "3186FF"),
        "cursor" => ("Cursor", "FFFFFF"),
        "opencode" => ("OpenCode", "FFFFFF"),
        "kiro" => ("Kiro", "9046FF"),
        "qwen" => ("Qwen Code", "6F69F7"),
        "qoder" => ("Qoder CLI", "2ADB5C"),
        "droid" => ("Factory Droid", "D8D8D2"),
        "zcode" => ("ZCode", "FFFFFF"),
        "copilot" => ("GitHub Copilot", "FFFFFF"),
        "windsurf" => ("Windsurf", "FFFFFF"),
        "codebuddy" => ("CodeBuddy", "2EA99D"),
        "junie" => ("Junie", "47E054"),
        "antigravity" => ("Antigravity", "3186FF"),
        "grok" => ("Grok", "FFFFFF"),
        "cline" => ("Cline", "FFFFFF"),
        "auggie" => ("Augment Auggie", "D8D8D2"),
        "kimi" => ("Kimi Code", "1783FF"),
        "vibe" => ("Mistral Vibe", "FF8205"),
        "hermes" => ("Hermes Agent", "FFFFFF"),
        "pi" => ("pi", "FFFFFF"),
        "goose" => ("goose", "FFFFFF"),
        "openclaw" => ("OpenClaw", "FF4D4D"),
        "amp" => ("Amp", "F34E3F"),
        "workbuddy" => ("WorkBuddy", "0DC8A6"),
        "mimo" => ("MiMo", "FFFFFF"),
        "zed" => ("Zed", "FFFFFF"),
        "nowledge" => ("Nowledge Mem", "92BCF4"),
        _ => (source, "D8D8D2"),
    };
    (label.chars().take(32).collect(), rgb(&format!("#{c}")))
}
fn foreground(source: &str, settings: &Value) -> Color {
    if string(&settings["color_mode"]) == "custom" {
        if let Some(c) = color(string(&settings["custom_color"])) {
            return c;
        }
    }
    identity(source).1
}
fn duration(seconds: f64) -> String {
    let seconds = seconds.max(0.) as u64;
    let minutes = seconds / 60;
    if minutes == 0 {
        if seconds == 0 {
            "0m".into()
        } else {
            "<1m".into()
        }
    } else if minutes >= 60 {
        format!("{}h {}m", minutes / 60, minutes % 60)
    } else {
        format!("{minutes}m")
    }
}
/// Live task time comes from its actual start, never from UI uptime. Completed
/// tasks retain the collector's final duration even while their card is held.
pub(crate) fn session_elapsed(page: &Value, now: f64) -> Option<f64> {
    if page["state"] == "working" && now.is_finite() {
        if let Some(start) = page["started_at"]
            .as_f64()
            .filter(|start| start.is_finite() && *start > 0. && *start <= now)
        {
            return Some((now - start).floor());
        }
    }
    page["elapsed_seconds"]
        .as_f64()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.)
        .map(f64::floor)
}
fn session_duration(seconds: f64) -> String {
    let seconds = seconds.max(0.) as u64;
    if seconds >= 3600 {
        format!(
            "{}h {:02}m {:02}s",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else if seconds >= 60 {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}
fn session_label(page: &Value, now: f64) -> String {
    if let Some(seconds) = session_elapsed(page, now) {
        let duration = session_duration(seconds);
        if page["state"] == "done" {
            format!("took {duration}")
        } else {
            duration
        }
    } else {
        identity(string(&page["source"])).0
    }
}
fn when(view: &Value) -> DateTime<Tz> {
    let name = view["timezone"]
        .as_str()
        .or(view["weather"]["timezone"].as_str())
        .unwrap_or("Asia/Shanghai");
    let tz = name.parse::<Tz>().unwrap_or(chrono_tz::Asia::Shanghai);
    tz.timestamp_opt(num(&view["now"]) as i64, 0)
        .single()
        .unwrap_or_else(|| tz.timestamp_opt(0, 0).unwrap())
}
fn date(view: &Value) -> String {
    let n = when(view);
    format!(
        "{}  周{}",
        n.format("%m月%d日"),
        "一二三四五六日"
            .chars()
            .nth(n.weekday().num_days_from_monday() as usize)
            .unwrap()
    )
}
fn panel(name: impl Into<String>, canvas: Canvas<'_>, meta: Value) -> Panel {
    Panel {
        name: name.into(),
        image: canvas.image,
        meta,
    }
}

// Keep grapheme-like units intact for combining marks, variation selectors and
// joined emoji, including when a very long Latin token needs to be wrapped.
fn combining(c: char) -> bool {
    matches!(c as u32,0x300..=0x36f|0x1ab0..=0x1aff|0x1dc0..=0x1dff|0x20d0..=0x20ff|0xfe00..=0xfe0f|0xfe20..=0xfe2f|0x1f3fb..=0x1f3ff|0xe0100..=0xe01ef|0x200d)
}
fn graphemes(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for c in text.chars() {
        if !out.is_empty() && (combining(c) || out.last().unwrap().ends_with('\u{200d}')) {
            out.last_mut().unwrap().push(c);
        } else {
            out.push(c.to_string());
        }
    }
    out
}
fn ribbon_titles(a: &Assets, title: &str, panels: usize) -> Vec<Vec<String>> {
    let mut tokens: Vec<String> = vec![];
    let mut latin = String::new();
    for g in graphemes(title) {
        let is_latin = g.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if is_latin {
            latin.push_str(&g);
        } else {
            if !latin.is_empty() {
                tokens.push(std::mem::take(&mut latin));
            }
            tokens.push(g);
        }
    }
    if !latin.is_empty() {
        tokens.push(latin);
    }
    let mut chunks = vec![];
    let mut line = String::new();
    for token in tokens {
        if token == "\n" || token == "\r" {
            if !line.is_empty() {
                chunks.push(std::mem::take(&mut line));
            }
            continue;
        }
        let pieces = if a.bounds(&token, 14, false).width() <= 112. {
            vec![token]
        } else {
            graphemes(&token)
        };
        for piece in pieces {
            if !line.is_empty() && a.bounds(&format!("{line}{piece}"), 14, false).width() > 112. {
                chunks.push(std::mem::take(&mut line));
            }
            line.push_str(&piece);
        }
    }
    if !line.is_empty() || chunks.is_empty() {
        chunks.push(line);
    }
    chunks
        .chunks(panels.clamp(1, 5) * 2)
        .map(|p| p.to_vec())
        .collect()
}
fn title_lines(
    a: &Assets,
    title: &str,
    size: u16,
    width: f32,
    word_break: bool,
) -> Vec<Vec<String>> {
    let mut lines = vec![];
    let mut line = String::new();
    for ch in graphemes(title) {
        if ch == "\n" {
            lines.push(std::mem::take(&mut line));
            continue;
        }
        if !line.is_empty() && a.bounds(&format!("{line}{ch}"), size, false).advance > width {
            let split = if word_break {
                line.rfind(' ')
                    .filter(|&i| i > 0 && a.bounds(&line[..i], size, false).advance >= 70.)
            } else {
                None
            };
            if let Some(i) = split {
                lines.push(line[..i].to_string());
                line = line[i + 1..].to_string();
            } else {
                lines.push(std::mem::take(&mut line));
            }
        }
        line.push_str(&ch);
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines.chunks(2).map(|l| l.to_vec()).collect()
}

fn progress_label(page: &Value) -> Option<String> {
    let p = &page["progress"];
    let completed = p["completed"].as_u64()?;
    if !matches!(string(&page["state"]), "working" | "done") {
        return None;
    }
    match string(&p["kind"]) {
        "tools" if completed > 0 => Some(format!("操作 {completed} 次")),
        "plan" => match p["total"].as_u64() {
            Some(total) if total > 0 && completed <= total => {
                Some(format!("完成 {completed}/{total} 步"))
            }
            None => Some(format!("完成 {completed} 步")),
            _ => None,
        },
        _ => None,
    }
}
fn detail_text(page: &Value) -> &str {
    let valid = matches!(
        (string(&page["state"]), string(&page["detail_kind"])),
        ("approval", "approval")
            | ("question", "question")
            | ("error", "error")
            | ("working", "step")
    );
    if valid && !string(&page["detail"]).trim().is_empty() {
        return string(&page["detail"]);
    }
    if page["state"] == "working" && page["progress"]["kind"] == "plan" {
        return string(&page["progress"]["label"]);
    }
    ""
}
fn detail_pages(a: &Assets, page: &Value) -> Vec<Vec<String>> {
    let text = detail_text(page);
    if text.trim().is_empty() {
        return vec![];
    }
    let mut lines = vec![];
    let mut line = String::new();
    for unit in graphemes(text) {
        if unit == "\r" {
            continue;
        }
        if unit == "\n" {
            lines.push(std::mem::take(&mut line));
            continue;
        }
        if !line.is_empty() && a.bounds(&format!("{line}{unit}"), 22, false).advance > 212. {
            if "，。！？、；：）】》”’".contains(unit.as_str()) {
                // A closing mark belongs with the preceding glyph, never at
                // the start of the next line or alone on a detail page.
                let mut units = graphemes(&line);
                let previous = units.pop().unwrap();
                lines.push(units.concat());
                line = previous;
            } else if let Some(i) = line
                .rfind(' ')
                .filter(|&i| a.bounds(&line[..i], 22, false).advance >= 70.)
            {
                lines.push(line[..i].to_owned());
                line = line[i + 1..].to_owned();
            } else {
                lines.push(std::mem::take(&mut line));
            }
        }
        line.push_str(&unit);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines.chunks(4).map(|part| part.to_vec()).collect()
}
fn small_focus_index(view: &Value, elapsed: f64) -> usize {
    let count = pages(view).len();
    if count == 0 || view["holding_request"] == true {
        return 0;
    }
    let period = number(&view["_carousel_hold_seconds"], 30.).max(1.)
        + number(&view["_carousel_transition_seconds"], 0.32).max(0.01);
    (elapsed.max(0.) / period) as usize % count
}
fn detail_key(page: &Value) -> String {
    json!([
        page["source"],
        page["session_id"],
        page["state"],
        page["detail_kind"],
        page["detail_id"],
        detail_text(page),
    ])
    .to_string()
}

pub(crate) fn text_reveal_target(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
) -> Result<Option<(usize, String, usize)>> {
    if mode(view) != "work" || view["work_theme"].as_str().unwrap_or("classic") != "classic" {
        return Ok(None);
    }
    let a = assets(root)?;
    let choices = pages(view);
    let index = small_focus_index(view, elapsed);
    let Some(page) = choices.get(index) else {
        return Ok(None);
    };
    let detail_page = page["detail_page"].as_u64().unwrap_or(0) as usize;
    if detail_page > 0 && !matches!(string(&page["state"]), "approval" | "error") {
        return Ok(None);
    }
    let title_page = page["title_page"].as_u64().unwrap_or(0) as usize;
    let sections = if detail_page > 0 {
        detail_pages(&a, page)
    } else if enabled(settings, "show_title") {
        title_lines(&a, title(page), 24, 212., true)
    } else {
        return Ok(None);
    };
    if sections.is_empty() {
        return Ok(None);
    }
    let section = if detail_page > 0 {
        (detail_page - 1) % sections.len()
    } else {
        title_page % sections.len()
    };
    let lines = &sections[section];
    let count = lines.iter().map(|line| graphemes(line).len()).sum();
    if count == 0 {
        return Ok(None);
    }
    let key = json!([
        page["source"],
        page["session_id"],
        page["state"],
        page["started_at"],
        page["detail_id"],
        detail_page > 0,
        section,
        lines
    ])
    .to_string();
    Ok(Some((index, key, count)))
}

fn reveal_lines(
    c: &mut Canvas<'_>,
    lines: &[String],
    page: &Value,
    top: f64,
    size: u16,
    line_height: f64,
    cursor_color: Color,
    local_section: Option<usize>,
) -> Option<(Value, u64)> {
    if let Some(section) = local_section {
        // The handheld progressively unmasks the final raster. Its PNG and
        // ETag stay unchanged while the cursor moves.
        for (i, line) in lines.iter().enumerate() {
            c.text(line, 12., top + i as f64 * line_height, size, WHITE, false);
        }
        return reveal::android_text(
            c,
            lines,
            page,
            section,
            top,
            size,
            line_height,
            cursor_color,
        );
    }
    let reveal = &page["_text_reveal"];
    let total: usize = lines.iter().map(|line| graphemes(line).len()).sum();
    let visible = reveal["visible"]
        .as_u64()
        .map(|n| n as usize)
        .unwrap_or(total)
        .min(total);
    let mut remaining = visible;
    let mut cursor = (12., top);
    for (i, line) in lines.iter().enumerate() {
        let units = graphemes(line);
        let count = remaining.min(units.len());
        let text = units[..count].concat();
        let y = top + i as f64 * line_height;
        c.text(&text, 12., y, size, WHITE, false);
        cursor = (12. + c.assets.bounds(&text, size, false).advance as f64, y);
        remaining -= count;
        if count < units.len() {
            break;
        }
        if remaining == 0 && visible < total && i + 1 < lines.len() {
            cursor = (12., top + (i + 1) as f64 * line_height);
            break;
        }
    }
    if reveal["cursor"] == true {
        let x = cursor.0.clamp(12., 224.);
        c.rect(
            x,
            cursor.1 + 2.,
            x + 2.,
            cursor.1 + size as f64 - 1.,
            cursor_color,
        );
    }
    None
}

/// The pinned session stays pinned; only its own explanation pages advance.
/// A reading interval starts after the actual visible page is acknowledged.
#[derive(Default)]
pub struct DetailPager {
    key: String,
    page: usize,
    count: usize,
    shown: Option<f64>,
}
impl DetailPager {
    pub fn apply(&mut self, root: &Path, view: &mut Value, now: f64, native: bool) -> Result<()> {
        let index = small_focus_index(view, now);
        let a = assets(root)?;
        let active = native
            && mode(view) == "work"
            && view["work_theme"].as_str().unwrap_or("classic") == "classic";
        let Some(pages) = view["pages"].as_array_mut() else {
            return Ok(());
        };
        for p in pages.iter_mut().filter(|p| p.is_object()) {
            p["detail_page"] = json!(0);
        }
        let Some(page) = pages.get_mut(index).filter(|p| p.is_object()) else {
            return Ok(());
        };
        let count = if active {
            detail_pages(&a, page).len()
        } else {
            0
        };
        if count == 0 {
            *self = Self::default();
            return Ok(());
        }
        let key = detail_key(page);
        if self.key != key || self.count != count {
            *self = Self {
                key,
                page: 0,
                count,
                shown: None,
            };
        }
        let hold = if self.page == 0 { 2.5 } else { 5.5 };
        if self.shown.is_some_and(|at| now - at >= hold) {
            self.page = (self.page + 1) % (self.count + 1);
            self.shown = None;
        }
        page["detail_page"] = json!(self.page);
        Ok(())
    }
    pub fn displayed(&mut self, panel: &Panel, now: f64) {
        if !self.key.is_empty()
            && panel.meta["detail_key"] == self.key
            && panel.meta["detail_page"].as_u64() == Some(self.page as u64)
            && panel.meta["text_complete"] != false
        {
            self.shown.get_or_insert(now);
        }
    }
}

#[derive(Default)]
pub struct TitlePager {
    records: HashMap<(String, String), TitleRecord>,
}
struct TitleRecord {
    title: String,
    page: usize,
    shown: Option<f64>,
    count: usize,
}
impl TitlePager {
    /// Apply the existing display_plan policy. New titles begin on page zero;
    /// each subsequent page requires one complete, successfully displayed
    /// session cycle. Failed device writes never consume a title page.
    pub fn apply(&mut self, root: &Path, view: &mut Value, now: f64, native: bool) -> Result<()> {
        let a = assets(root)?;
        let Some(pages) = view["pages"].as_array_mut() else {
            return Ok(());
        };
        let interval = ((if native { 30.32 } else { 5.3 }) * pages.len() as f64).max(if native {
            5.
        } else {
            15.
        });
        for page in pages {
            if !page.is_object() {
                continue;
            }
            let key = (
                string(&page["source"]).to_string(),
                string(&page["session_id"]).to_string(),
            );
            let text = title(page).to_string();
            let record = self.records.entry(key).or_insert_with(|| TitleRecord {
                title: text.clone(),
                page: 0,
                shown: None,
                count: title_lines(&a, &text, 24, 212., true).len(),
            });
            if record.title != text {
                *record = TitleRecord {
                    title: text.clone(),
                    page: 0,
                    shown: None,
                    count: title_lines(&a, &text, 24, 212., true).len(),
                };
            }
            if record.shown.is_some_and(|shown| now - shown >= interval) {
                record.page = (record.page + 1) % record.count;
                record.shown = None;
            }
            page["title_page"] = json!(record.page);
        }
        Ok(())
    }
    pub fn displayed(&mut self, view: &Value, now: f64) {
        for page in pages(view) {
            let key = (
                string(&page["source"]).to_string(),
                string(&page["session_id"]).to_string(),
            );
            if let Some(record) = self.records.get_mut(&key) {
                if record.shown.is_none() {
                    record.shown = Some(now);
                }
            }
        }
    }
}
pub fn dot_period_seconds() -> f64 {
    dots::period_seconds()
}
pub fn dot_frame_count() -> usize {
    dots::frame_count()
}

fn dot_sprite(a: &Assets, foreground: Color, pattern: &str, state: &str, phase: f64) -> RgbImage {
    // The observed scene belongs in the key: waiting and completed marks must
    // never reuse a working frame. Static results share one cached frame.
    let pattern = crate::common::dot_pattern(pattern);
    let scene = dots::scene(pattern, state);
    let frames = dots::frame_count() as f64;
    let phase = if dots::animated(scene) && phase.is_finite() {
        phase
    } else {
        0.
    };
    let step = (phase.rem_euclid(1.) * frames)
        .floor()
        .clamp(0., frames - 1.) as u8;
    let key = (pattern, scene, foreground, step);
    if let Some(image) = a.dots.lock().unwrap().items.get(&key) {
        return image.clone();
    }
    let phase = step as f64 / frames;
    let image = dots::pattern(a, foreground, pattern, scene, phase);
    let mut cache = a.dots.lock().unwrap();
    if !cache.items.contains_key(&key) {
        while cache.items.len() >= 256 {
            if let Some(old) = cache.order.pop_front() {
                cache.items.remove(&old);
            } else {
                break;
            }
        }
        cache.order.push_back(key);
        cache.items.insert(key, image.clone());
    }
    image
}

fn dot_animation(
    a: &Assets,
    foreground: Color,
    settings: &Value,
    state: &str,
    phase: f64,
) -> RgbImage {
    let pattern = crate::common::dot_pattern(string(&settings["dot_pattern"]));
    let phase = if enabled(settings, "animation") {
        phase
    } else {
        dots::representative_phase(pattern)
    };
    dot_sprite(a, foreground, pattern, state, phase)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DotTarget {
    Sprite,
    Native,
    AndroidOverlay,
}

#[derive(Default)]
struct ClassicOverlays {
    dots: Option<Value>,
    text: Option<(Value, u64)>,
}

fn classic<'a>(
    a: &'a Assets,
    page: &Value,
    settings: &Value,
    title_page: usize,
    phase: f64,
    now: f64,
    header_width: f64,
    pixel_size: u32,
    target: DotTarget,
    local_text: bool,
) -> (Canvas<'a>, ClassicOverlays) {
    let mut c = Canvas::scaled(240, pixel_size, a);
    let mut overlays = ClassicOverlays::default();
    let source = string(&page["source"]);
    let state = page["state"].as_str().unwrap_or("unknown");
    let fg = foreground(source, settings);
    if !c.icon(source, 24, 12, 12) {
        c.outline(12., 12., 35., 35., rgb("#D8D8D2"), 1.);
        c.line(&[(17., 18.), (21., 23.), (17., 28.)], WHITE, 1.);
        c.line(&[(24., 28.), (30., 28.)], WHITE, 1.);
    }
    let label = session_label(page, now);
    let mut label_size = 18;
    while label_size > 13 && a.bounds(&label, label_size, false).width() as f64 > header_width {
        label_size -= 1;
    }
    let b = a.bounds(&label, label_size, false);
    c.elide(
        &label,
        44.,
        24. - b.height() as f64 / 2.,
        label_size,
        WHITE,
        false,
        header_width as f32,
    );
    let details = detail_pages(a, page);
    let detail_index = page["detail_page"].as_u64().unwrap_or(0) as usize;
    if detail_index > 0 && !details.is_empty() {
        let index = (detail_index - 1) % details.len();
        overlays.text = reveal_lines(
            &mut c,
            &details[index],
            page,
            54.,
            22,
            29.,
            fg,
            local_text.then_some(index),
        );
        if let Some(progress) = progress_label(page) {
            c.fit(&progress, 12., 190., 16, fg, false, 212.);
        }
        if details.len() > 1 {
            let dots = details.len().min(12);
            let left = 120. - (dots.saturating_sub(1) as f64 * 6.) / 2.;
            for n in 0..dots {
                c.ellipse(
                    left + n as f64 * 6. - 1.5,
                    205.,
                    left + n as f64 * 6. + 1.5,
                    208.,
                    if n == index * dots / details.len() {
                        fg
                    } else {
                        rgb("#505452")
                    },
                );
            }
        }
        if enabled(settings, "show_title") {
            c.elide(title(page), 12., 218., 14, MUTED, false, 212.);
        }
        return (c, overlays);
    }
    let progress = progress_label(page);
    let phrase =
        if page["_request_nudge"]["active"] == true && matches!(state, "approval" | "question") {
            &["still", "there?"][..]
        } else {
            words(state)
        };
    let mut size = number(&settings["font_size"], 76.).clamp(60., 82.) as u16;
    while size > 1 {
        let boxes: Vec<_> = phrase.iter().map(|w| a.bounds(w, size, true)).collect();
        if boxes.iter().all(|b| b.right - b.left <= 212.)
            && boxes.iter().map(|b| b.height()).sum::<f32>()
                + if phrase.len() == 2 { 4. } else { 0. }
                <= if progress.is_some() { 116. } else { 130. }
        {
            break;
        }
        size -= 1;
    }
    let mut top = if phrase.len() == 1 {
        76f64.min(174. - a.bounds(phrase[0], size, true).height() as f64)
    } else {
        44.
    };
    for (i, w) in phrase.iter().enumerate() {
        let b = a.bounds(w, size, true);
        c.baseline(
            w,
            11. - b.left as f64,
            top - b.top as f64,
            size,
            if i == 0 { WHITE } else { fg },
            true,
        );
        top += b.height() as f64 + 4.;
    }
    if state == "working" {
        let pattern = crate::common::dot_pattern(string(&settings["dot_pattern"]));
        let x = (152. * c.scale).round() as u32;
        let y = (104. * c.scale).round() as u32;
        let size = (64. * c.scale).round().max(1.) as u32;
        if target == DotTarget::AndroidOverlay && enabled(settings, "animation") {
            // The opaque sprite normally covers the edge of the word area.
            // Keep the exact same background and pixel rounding on the base PNG.
            imageproc::drawing::draw_filled_rect_mut(
                &mut c.image,
                imageproc::rect::Rect::at(x as i32, y as i32).of_size(size, size),
                Rgb(BG),
            );
            overlays.dots =
                Some(json!({"pattern":pattern,"fg":fg,"bg":BG,"x":x,"y":y,"size":size}));
        } else {
            let tile = if target == DotTarget::Sprite {
                dot_animation(a, fg, settings, state, phase)
            } else {
                let phase = if enabled(settings, "animation") {
                    phase
                } else {
                    dots::representative_phase(pattern)
                };
                dots::pattern_native(a, fg, pattern, dots::scene(pattern, state), phase, size)
            };
            image::imageops::overlay(&mut c.image, &tile, x.into(), y.into());
        }
    }
    if let Some(progress) = progress {
        c.fit(&progress, 12., 165., 15, fg, false, 132.);
    }
    if enabled(settings, "show_title") {
        let parts = title_lines(a, title(page), 24, 212., true);
        let index = title_page % parts.len();
        let lines = &parts[index];
        let top = if lines.len() > 1 { 184. } else { 210. };
        overlays.text = reveal_lines(
            &mut c,
            lines,
            page,
            top,
            24,
            26.,
            fg,
            local_text.then_some(index),
        );
    }
    (c, overlays)
}

/// The native small display holds each session for thirty seconds. Title pages
/// advance only after every session has had its turn, never at animation ticks.
pub fn render_small(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
    phase: f64,
) -> Result<Panel> {
    render_small_at(root, view, settings, elapsed, phase, 240, DotTarget::Sprite)
}

/// Render at the destination resolution. Layout stays in a 240-unit coordinate
/// system while fonts, circles and shapes are rasterized directly to pixels.
/// Only original pixel-art sprites may use nearest-neighbour scaling.
pub fn render_small_native(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
    phase: f64,
    pixel_size: u32,
) -> Result<Panel> {
    render_small_at(
        root,
        view,
        settings,
        elapsed,
        phase,
        pixel_size,
        DotTarget::Native,
    )
}

/// Only for Android clients that explicitly negotiated slot-local animations.
/// Such clients already animate task changes, so the base has no baked-in wipe.
pub(crate) fn render_small_local_dots(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
    phase: f64,
    pixel_size: u32,
) -> Result<Panel> {
    render_small_at(
        root,
        view,
        settings,
        elapsed,
        phase,
        pixel_size,
        DotTarget::AndroidOverlay,
    )
}

fn render_small_at(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
    phase: f64,
    pixel_size: u32,
    target: DotTarget,
) -> Result<Panel> {
    anyhow::ensure!(
        (60..=1440).contains(&pixel_size),
        "Native panel size must be 60–1440 pixels"
    );
    let a = assets(root)?;
    let elapsed = elapsed.max(0.);
    let phase = if enabled(settings, "animation") {
        phase.rem_euclid(1.)
    } else {
        0.
    };
    let working = mode(view) == "work";
    let key = if working { "work_theme" } else { "idle_theme" };
    let theme = crate::common::theme_name(
        view[key].as_str().or(settings[key].as_str()).unwrap_or(""),
        working,
    );
    if mode(view) == "work" && theme == "classic" {
        let hold = number(&view["_carousel_hold_seconds"], 30.).max(1.);
        let transition = number(&view["_carousel_transition_seconds"], 0.32).max(0.01);
        let steps = number(&view["_carousel_transition_steps"], 4.).clamp(1., 100.);
        let period = hold + transition;
        let pages = pages(view);
        let held = view["holding_request"].as_bool() == Some(true);
        let index = small_focus_index(view, elapsed);
        let fallback = json!({"state":"idle"});
        let page = pages.get(index).copied().unwrap_or(&fallback);
        let title_cycle = (period * if held { 1 } else { pages.len().max(1) } as f64)
            .max(number(&view["_title_cycle_min_seconds"], 0.));
        let title_page = page["title_page"]
            .as_u64()
            .map(|n| n as usize)
            .unwrap_or((elapsed / title_cycle) as usize);
        let header_width = if pages.len() > 1 && !held { 128. } else { 182. };
        let local_text = target == DotTarget::AndroidOverlay
            && view["_local_animations"] == true
            && enabled(settings, "animation");
        let (mut c, overlays) = classic(
            &a,
            page,
            settings,
            title_page,
            phase,
            num(&view["now"]),
            header_width,
            pixel_size,
            target,
            local_text,
        );
        // Four 80ms feathered frames preserve the native carousel's original
        // 320ms reveal. Indicator dots remain anchored to the outgoing page.
        let in_hold = elapsed.rem_euclid(period);
        if target != DotTarget::AndroidOverlay
            && view["_device_transitions"] != true
            && pages.len() > 1
            && !held
            && in_hold >= hold
        {
            let next = (index + 1) % pages.len();
            let next_page = pages[next];
            let next_title = next_page["title_page"]
                .as_u64()
                .map(|n| n as usize)
                .unwrap_or(((elapsed + transition) / title_cycle) as usize);
            let (target, _) = classic(
                &a,
                next_page,
                settings,
                next_title,
                0.,
                num(&view["now"]),
                header_width,
                pixel_size,
                target,
                false,
            );
            let step = ((in_hold - hold) / (transition / steps))
                .floor()
                .clamp(0., steps - 1.)
                + 1.;
            let width = if hold < 10. { 48. } else { 16. };
            let center = -width / 2. + (240. + width) * step / (steps + 1.);
            for (x, y, p) in c.image.enumerate_pixels_mut() {
                let alpha = ((center + width / 2. - x as f64 / c.scale) / width).clamp(0., 1.);
                *p = Rgb(mix(target.image.get_pixel(x, y).0, alpha, p.0));
            }
        }
        if pages.len() > 1 && !held {
            c.rect(180., 8., 235., 35., BG);
            let left = 226. - (pages.len() - 1) as f64 * 7.;
            for i in 0..pages.len() {
                c.ellipse(
                    left + i as f64 * 7. - 2.,
                    21.,
                    left + i as f64 * 7. + 2.,
                    25.,
                    if i == index { WHITE } else { rgb("#505452") },
                );
            }
        }
        let mut result = panel(
            format!(
                "agent:{}/{}",
                canonical(string(&page["source"])),
                string(&page["state"])
            ),
            c,
            json!({"source":page["source"],"session_id":page["session_id"],"state":page["state"],"title":title(page),"task_index":index,"task_count":pages.len(),"title_page":title_page,"theme":"classic","dot_pattern":crate::common::dot_pattern(string(&settings["dot_pattern"])),
                "detail":page["detail"],"detail_kind":page["detail_kind"],"detail_id":page["detail_id"],"progress":page["progress"],
                "detail_page":page["detail_page"].as_u64().unwrap_or(0),"detail_key":detail_key(page),
                "text_key":page["_text_reveal"]["key"],"text_complete":page["_text_reveal"]["complete"] != false,
                "request_nudge_key":page["_request_nudge"]["key"],
                "request_nudge_active":page["_request_nudge"]["active"] == true && page["detail_page"].as_u64().unwrap_or(0) == 0 && matches!(string(&page["state"]),"approval"|"question"),
                "transition_key":json!([mode(view),"classic",page["source"],page["session_id"],page["state"],title(page),if page["detail_page"].as_u64().unwrap_or(0)>0 {0} else {title_page % title_lines(&a,title(page),24,212.,true).len()},detail_key(page),page["detail_page"].as_u64().unwrap_or(0)]).to_string()}),
        );
        if let Some(overlay) = overlays.dots {
            result.meta["dots"] = overlay;
        }
        if local_text {
            result.meta["text_complete"] = json!(true);
            result.meta["text_key"] = Value::Null;
            if let Some((text, duration)) = overlays.text {
                result.meta["text"] = text;
                result.meta["reveal_ms"] = json!(duration);
            }
        }
        return Ok(result);
    }
    let theme = if matches!(mode(view), "quiet" | "away" | "recap" | "offline") {
        mode(view)
    } else {
        theme
    };
    let mut frozen;
    let scene_view = if !enabled(settings, "animation") && theme != "system" {
        frozen = view.clone();
        frozen["now"] = json!((num(&view["now"]) / 60.).floor() * 60.);
        frozen["_animation_seconds"] = json!(0.);
        &frozen
    } else {
        view
    };
    let local = target == DotTarget::AndroidOverlay
        && view["_local_animations"] == true
        && enabled(settings, "animation");
    if local && mode(view) == "idle" && theme == "pet" {
        if let Some(spec) = idle_pet::local_spec(root) {
            return Ok(panel(
                "scene:pet".to_string(),
                scenes::pet_foreground(&a, scene_view, pixel_size),
                json!({"theme":theme,"mode":"idle","pet_available":true,"pet":spec,
                    "transition_key":json!(["idle",theme]).to_string()}),
            ));
        }
    }
    // An optional local pet is an idle scene only. Missing or invalid artwork
    // falls back to the existing sky, without affecting task presentation.
    let pet = if mode(view) == "idle" && theme == "pet" {
        idle_pet::frame(
            root,
            if enabled(settings, "animation") {
                elapsed
            } else {
                0.
            },
        )
    } else {
        None
    };
    if local && pet.is_none() && matches!(theme, "sky" | "pet") {
        let (base, sky) = scenes::sky_local(&a, scene_view, pixel_size);
        return Ok(panel(
            format!("scene:{theme}"),
            base,
            json!({"theme":theme,"mode":mode(view),"pet_available":false,"sky":sky,
                "transition_key":json!([mode(view),theme]).to_string()}),
        ));
    }
    let c = if let Some(frame) = &pet {
        scenes::pet(&a, scene_view, frame, pixel_size)
    } else {
        scenes::scene_native(
            &a,
            scene_view,
            if theme == "pet" { "sky" } else { theme },
            phase,
            pixel_size,
        )
    };
    Ok(panel(
        format!("scene:{theme}"),
        c,
        json!({"theme":theme,"mode":mode(view),"pet_available":pet.is_some(),
            "transition_key":json!([mode(view),theme]).to_string()}),
    ))
}

fn word_geometry(a: &Assets, words: &[&str]) -> (u16, f64) {
    for size in (1..=72).rev() {
        let b: Vec<_> = words.iter().map(|w| a.bounds(w, size, true)).collect();
        let top = b.iter().map(|b| b.top).fold(f32::MAX, f32::min);
        let bottom = b.iter().map(|b| b.bottom).fold(f32::MIN, f32::max);
        if b.iter().all(|b| b.width() <= 112.) && bottom - top <= 62. {
            return (
                size,
                (27. + (62. - (bottom - top) as f64) / 2. - top as f64).round(),
            );
        }
    }
    (1, 59.)
}

/// Only visible semantics belong in the gate's incremental-upload key. A new
/// metric sample, elapsed second or animation phase cannot restart word LCDs.
pub fn ribbon_content_key(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
) -> Result<Value> {
    gate_details::semantic_key(root, view, settings, elapsed)
}

pub fn render_gate(
    root: &Path,
    view: &Value,
    settings: &Value,
    elapsed: f64,
    phase: f64,
) -> Result<Vec<Panel>> {
    let a = assets(root)?;
    let elapsed = elapsed.max(0.);
    let animated = enabled(settings, "animation") && mode(view) != "away";
    let phase = if animated { phase.rem_euclid(1.) } else { 0. };
    let mut frozen;
    let view = if !animated {
        frozen = view.clone();
        frozen["_freeze_scene"] = json!(true);
        frozen["_animation_seconds"] = json!(0.);
        &frozen
    } else {
        view
    };
    let panels = dashboard(&a, view, settings, elapsed, phase);
    if view["work_layout"].as_str().unwrap_or("ribbon") == "dashboard" {
        return Ok(panels);
    }
    Ok(gate_details::render_words(
        &a, panels, view, settings, elapsed,
    ))
}

pub fn render_gate_clock(
    root: &Path,
    now: f64,
    night: bool,
    colon_level: f64,
) -> Result<Vec<Panel>> {
    let a = assets(root)?;
    let now = chrono_tz::Asia::Shanghai
        .timestamp_opt(now as i64, 0)
        .single()
        .context("Invalid clock timestamp")?;
    let text = now.format("%H:%M").to_string();
    let fg = if night {
        rgb("#C58B50")
    } else {
        rgb("#F5DFC3")
    };
    let names = [
        "hour-tens",
        "hour-ones",
        "colon",
        "minute-tens",
        "minute-ones",
    ];
    Ok(text
        .chars()
        .enumerate()
        .map(|(i, ch)| {
            let mut c = Canvas::new(128, &a);
            c.image = RgbImage::from_pixel(128, 128, Rgb([0; 3]));
            if ch == ':' {
                let color = mix(fg, colon_level.clamp(0., 1.), [0; 3]);
                for y in [44., 84.] {
                    c.ellipse(56., y - 8., 71., y + 7., color);
                }
            } else {
                dots::text(&mut c, &ch.to_string(), 26.5, 10.5, 16., 5.5, fg);
            }
            panel(
                format!("clock:{}", names[i]),
                c,
                json!({"value":ch.to_string(),"night":night}),
            )
        })
        .collect())
}

fn gate_scene<'a>(a: &'a Assets, view: &Value, name: &str, phase: f64) -> Canvas<'a> {
    let mut snapshot = view.clone();
    snapshot["_animation_seconds"] = json!(number(&view["_animation_seconds"], 12.));
    if view["_freeze_scene"] == true {
        snapshot["now"] = json!((num(&view["now"]) / 60.).floor() * 60.);
    }
    let c = scenes::scene(a, &snapshot, name, phase);
    Canvas::from(resize(&c.image, 128, 128, FilterType::Lanczos3), a)
}

fn dashboard(a: &Assets, view: &Value, settings: &Value, elapsed: f64, phase: f64) -> Vec<Panel> {
    let mut panels = vec![dashboard_task(a, view, settings, elapsed, phase)];
    let active: Vec<_> = pages(view)
        .into_iter()
        .filter(|p| {
            mode(view) != "offline" && (p["state"] == "working" || needs(string(&p["state"])))
        })
        .collect();
    let working = active.iter().filter(|p| p["state"] == "working").count();
    let need = active.iter().filter(|p| needs(string(&p["state"]))).count();
    let mut c = Canvas::new(128, a);
    c.text(&format!("{working} 工作中"), 7., 6., 12, WHITE, false);
    if need > 0 {
        c.right(&format!("{need} !"), 6., 12, ORANGE, false, 7.);
    }
    let color = active
        .first()
        .copied()
        .or_else(|| {
            if mode(view) == "work" {
                pages(view).first().copied()
            } else {
                None
            }
        })
        .map(|p| foreground(string(&p["source"]), settings))
        .unwrap_or(MUTED);
    let activity_state = if mode(view) == "offline" {
        "offline"
    } else {
        ["error", "approval", "question", "working", "done"]
            .into_iter()
            .find(|state| pages(view).iter().any(|page| page["state"] == *state))
            .unwrap_or("idle")
    };
    let tile = dot_animation(a, color, settings, activity_state, phase);
    image::imageops::overlay(&mut c.image, &tile, 32, 32);
    let mut sources = vec![];
    for p in &active {
        let source = string(&p["source"]);
        if !source.is_empty() && !sources.contains(&source) {
            sources.push(source);
        }
    }
    for (i, source) in sources.iter().take(6).enumerate() {
        let x = 7 + i as i32 * 19;
        if !c.icon(source, 16, x, 109) {
            c.circle((x + 8) as f64, 117., 4., identity(source).1);
        }
    }
    panels.push(panel(
        "activity:dots",
        c,
        json!({"theme":"dots","dot_pattern":crate::common::dot_pattern(string(&settings["dot_pattern"])),"working":working,"needs_you":need,"state":activity_state,"dot_scene":dots::scene(crate::common::dot_pattern(string(&settings["dot_pattern"])),activity_state)}),
    ));
    let now = when(view);
    let mut c = Canvas::new(128, a);
    dots::text(
        &mut c,
        &now.format("%H").to_string(),
        9.,
        32.,
        6.,
        2.,
        WHITE,
    );
    dots::text(
        &mut c,
        &now.format("%M").to_string(),
        9.,
        78.,
        6.,
        2.,
        GREEN,
    );
    c.right(
        &format!(
            "周{}",
            "一二三四五六日"
                .chars()
                .nth(now.weekday().num_days_from_monday() as usize)
                .unwrap()
        ),
        98.,
        12,
        MUTED,
        false,
        7.,
    );
    c.text(&now.format("%m.%d").to_string(), 9., 7., 12, MUTED, false);
    panels.push(panel("clock", c, json!({})));
    let mut c = gate_scene(a, view, "sky", phase);
    let weather = &view["weather"];
    let empty = json!({});
    let current = if weather["enabled"].as_bool() == Some(true)
        && weather["usable"].as_bool() == Some(true)
    {
        &weather["current"]
    } else {
        &empty
    };
    c.rect(0., 0., 127., 24., rgb("#141C2B"));
    let city = string(&weather["city"]["name"]);
    c.fit(
        if city.is_empty() { "天气" } else { city },
        7.,
        6.,
        12,
        WHITE,
        false,
        77.,
    );
    c.right(
        &current["temperature_c"]
            .as_f64()
            .map(|t| format!("{:.0}°", t))
            .unwrap_or("—".into()),
        5.,
        16,
        WHITE,
        false,
        7.,
    );
    c.rect(0., 97., 127., 127., BG);
    let condition =
        current["condition"]
            .as_str()
            .unwrap_or(if weather["enabled"].as_bool() == Some(true) {
                "暂无天气"
            } else {
                "天气未开启"
            });
    c.fit(condition, 7., 101., 12, WHITE, false, 114.);
    if weather["stale"].as_bool() == Some(true) {
        let suffix = if weather["updated_at"].is_number() {
            let mut v = view.clone();
            v["now"] = weather["updated_at"].clone();
            format!(" {}", when(&v).format("%H:%M"))
        } else {
            String::new()
        };
        c.text(&format!("上次{suffix}"), 7., 115., 11, ORANGE, false);
    } else if let Some(wind) = current["wind_speed_kmh"].as_f64() {
        c.text(&format!("风 {:.0} km/h", wind), 7., 115., 11, MUTED, false);
    }
    panels.push(panel("sky", c, json!({"weather_status":weather["status"]})));
    panels.push(panel(
        "ambient:system",
        scenes::system(a, view, phase, true),
        json!({"theme":"system"}),
    ));
    panels
}

fn dashboard_task<'a>(
    a: &'a Assets,
    view: &Value,
    settings: &Value,
    elapsed: f64,
    phase: f64,
) -> Panel {
    let mut c = Canvas::new(128, a);
    if matches!(mode(view), "away" | "recap") {
        c.text("while", 7., 24., 33, WHITE, true);
        c.text("away.", 7., 57., 33, PURPLE, true);
        c.text(
            &format!("{} 待处理", count(&view["summary"]["needs_you"])),
            7.,
            99.,
            12,
            ORANGE,
            false,
        );
        c.text(
            &format!("{} 已完成", count(&view["summary"]["done"])),
            7.,
            114.,
            12,
            GREEN,
            false,
        );
        return panel(
            format!("agent:{}", mode(view)),
            c,
            json!({"state":mode(view)}),
        );
    }
    let pages = if mode(view) == "work" {
        pages(view)
    } else {
        vec![]
    };
    let held = view["holding_request"].as_bool() == Some(true);
    let index = if held || pages.is_empty() {
        0
    } else {
        (elapsed / 12.) as usize % pages.len()
    };
    let empty = json!({});
    let page = pages.get(index).copied().unwrap_or(&empty);
    let source = string(&page["source"]);
    let state = match mode(view) {
        "idle" | "quiet" => "idle",
        "offline" => "offline",
        _ => page["state"].as_str().unwrap_or("unknown"),
    };
    let fg = foreground(source, settings);
    let (label, _) = identity(source);
    if !source.is_empty() {
        if !c.icon(source, 16, 7, 6) {
            c.outline(7., 6., 22., 21., fg, 1.);
            c.line(&[(11., 10.), (14., 13.), (11., 16.)], fg, 1.);
        }
        let label = if pages.len() < 2 {
            label
        } else {
            format!("{label}  {}/{}", index + 1, pages.len())
        };
        c.fit(&label, 28., 8., 12, WHITE, false, 93.);
    } else {
        c.text("Agent Screen", 7., 8., 12, MUTED, false);
    }
    let phrase = words(state);
    let mut size = 34;
    while size > 20
        && phrase
            .iter()
            .any(|w| a.bounds(w, size, true).advance > 114.)
    {
        size -= 1;
    }
    for (i, w) in phrase.iter().enumerate() {
        c.text(
            w,
            7.,
            32. + i as f64 * 33.,
            size,
            if i == 0 { WHITE } else { fg },
            true,
        );
    }
    if state == "working" {
        let tile = resize(
            &dot_animation(a, fg, settings, state, phase),
            30,
            30,
            FilterType::Lanczos3,
        );
        image::imageops::overlay(&mut c.image, &tile, 88, 58);
    }
    let titles = title_lines(a, title(page), 12, 114., false);
    let cycle = 12. * if held { 1 } else { pages.len().max(1) } as f64;
    let title_page = (elapsed / cycle) as usize % titles.len();
    if enabled(settings, "show_title") {
        for (i, l) in titles[title_page].iter().enumerate() {
            c.text(l, 7., 98. + i as f64 * 14., 12, WHITE, false);
        }
    }
    panel(
        format!("agent:{}/{}", canonical(source), state),
        c,
        json!({"state":state,"source":source,"session_id":page["session_id"],"title":title(page),"title_page":title_page,"title_page_count":titles.len()}),
    )
}

/// A host-rendered weather tile for the device's autonomous standby clock.
/// The firmware owns the clock above this tile; cached observations always
/// retain their actual update time, including when the network is unavailable.
pub fn render_standby_weather(root: &Path, weather: &Value) -> Result<RgbImage> {
    let a = assets(root)?;
    let mut c = Canvas::new(240, &a);
    if weather["enabled"] != true {
        return Ok(c.image);
    }
    let city = string(&weather["city"]["name"]);
    let zone = weather["timezone"]
        .as_str()
        .or_else(|| weather["city"]["timezone"].as_str())
        .and_then(|zone| zone.parse::<Tz>().ok())
        .unwrap_or(chrono_tz::UTC);
    let updated = weather["updated_at"]
        .as_f64()
        .filter(|at| at.is_finite() && *at > 0.)
        .and_then(|at| DateTime::from_timestamp(at as i64, 0))
        .map(|at| at.with_timezone(&zone));
    let temperature = |value: &Value| {
        value
            .as_f64()
            .filter(|t| t.is_finite() && (-100.0..=80.0).contains(t))
            .map(|t| format!("{}°", t.round() as i32))
    };
    let current = &weather["current"];
    let observed = current.is_object() && updated.is_some();
    let temp = observed
        .then(|| temperature(&current["temperature_c"]))
        .flatten()
        .unwrap_or_default();
    let temp_width = a.bounds(&temp, 24, false).advance;
    c.elide(
        city,
        16.,
        159.,
        16,
        WHITE,
        false,
        208. - if temp.is_empty() {
            0.
        } else {
            temp_width + 12.
        },
    );
    c.right(&temp, 157., 24, WHITE, false, 16.);
    if observed {
        let daily = &weather["daily"];
        let high = temperature(&daily["temp_max_c"]);
        let low = temperature(&daily["temp_min_c"]);
        let range = match (high, low) {
            (Some(high), Some(low)) => format!("{high} / {low}"),
            (Some(high), None) => format!("高 {high}"),
            (None, Some(low)) => format!("低 {low}"),
            _ => String::new(),
        };
        let range_width = a.bounds(&range, 14, false).advance;
        let condition = string(&current["condition"]);
        c.elide(
            if condition.is_empty() {
                "暂无天气"
            } else {
                condition
            },
            16.,
            187.,
            18,
            WHITE,
            false,
            208. - if range.is_empty() {
                0.
            } else {
                range_width + 12.
            },
        );
        c.right(&range, 190., 14, MUTED, false, 16.);
        c.text(
            &format!("{} 更新", updated.unwrap().format("%m/%d %H:%M")),
            16.,
            218.,
            12,
            MUTED,
            false,
        );
    } else {
        c.text("暂无天气", 16., 187., 18, MUTED, false);
    }
    // Eight coverage levels keep MiSans antialiasing while reducing the
    // number of RGB565 RLE runs held in the display's small RAM cache.
    for (x, y, pixel) in c.image.enumerate_pixels_mut() {
        if y < 152 || !(16..224).contains(&x) {
            *pixel = Rgb(BG);
        } else if pixel.0 != BG {
            let brightness = pixel.0.iter().map(|v| *v as u32).sum::<u32>() as f64 / 3.;
            let level = ((brightness - 15.) * 7. / 240.).round().clamp(0., 7.);
            *pixel = Rgb(mix(WHITE, level / 7., BG));
        }
    }
    Ok(c.image)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf()
    }
    fn view() -> Value {
        json!({"mode":"work","work_layout":"ribbon","now":1794137640.0,"timezone":"Asia/Shanghai","_animation_seconds":0,
        "pages":[{"source":"codex","session_id":"one","state":"working","title":"查询点音音箱设备信息","elapsed_seconds":123}],
        "metrics":{"cpu":43,"memory":81,"history":[{"at":1794137460.0,"cpu":23,"memory":80},{"at":1794137640.0,"cpu":43,"memory":81}]},
        "stats":{"today_seconds":3700,"completed_today":5,"per_source":{"codex":3200,"claude":500}},
        "weather":{"enabled":true,"usable":true,"city":{"name":"武汉"},"current":{"temperature_c":14,"weather_code":3,"condition":"多云","cloud_cover":90,"wind_speed_kmh":17,"wind_direction_deg":160}}})
    }
    #[test]
    fn native_panels_rasterize_each_destination_and_keep_old_renderer_isolated() {
        let root = root();
        let settings = json!({"animation":false,"show_title":true,"dot_pattern":"agent_status"});
        let source = view();
        let legacy = render_small(&root, &source, &settings, 0., 0.).unwrap();
        for size in [60, 180, 240, 360, 720] {
            let native = render_small_native(&root, &source, &settings, 0., 0., size).unwrap();
            assert_eq!(native.image.dimensions(), (size, size));
            assert_eq!(native.meta["session_id"], legacy.meta["session_id"]);
            assert!(native.image.pixels().any(|pixel| pixel.0 != BG));
            if size != 240 {
                assert_ne!(
                    native.image,
                    resize(&legacy.image, size, size, FilterType::Nearest),
                    "native text/shapes must not be an enlarged 240px frame"
                );
            }
        }
        assert_eq!(
            render_small(&root, &source, &settings, 0., 0.)
                .unwrap()
                .image,
            legacy.image
        );
        assert!(render_small_native(&root, &source, &settings, 0., 0., 59).is_err());
        assert!(render_small_native(&root, &source, &settings, 0., 0., 1441).is_err());
    }

    #[test]
    fn native_scenes_and_font_outlines_use_destination_pixels() {
        let root = root();
        let a = assets(&root).unwrap();
        let mut canvas = Canvas::scaled(240, 720, &a);
        canvas.text("原生字体", 12., 12., 24, WHITE, false);
        assert!(a
            .glyphs
            .lock()
            .unwrap()
            .items
            .contains_key(&(false, 72, '原')));
        let mut source = view();
        source["mode"] = json!("idle");
        for theme in ["clock", "system", "sky", "pet"] {
            let settings = json!({"idle_theme":theme,"animation":false});
            let old = render_small(&root, &source, &settings, 0., 0.).unwrap();
            let native = render_small_native(&root, &source, &settings, 0., 0., 720).unwrap();
            assert_eq!(native.image.dimensions(), (720, 720));
            assert_ne!(
                native.image,
                resize(&old.image, 720, 720, FilterType::Nearest),
                "{theme}"
            );
            assert_eq!(
                render_small(&root, &source, &settings, 0., 0.)
                    .unwrap()
                    .image,
                old.image
            );
        }
    }

    #[test]
    fn native_animation_accepts_subframes_without_changing_legacy_quantization() {
        let root = root();
        let settings = json!({"animation":true,"dot_pattern":"thinking"});
        let source = view();
        let phase = 0.201;
        let next = phase + 1. / 60. / dot_period_seconds();
        assert_eq!(
            render_small(&root, &source, &settings, 0., phase)
                .unwrap()
                .image,
            render_small(&root, &source, &settings, 0., next)
                .unwrap()
                .image
        );
        for size in [180, 240, 360, 720] {
            assert_ne!(
                render_small_native(&root, &source, &settings, 0., phase, size)
                    .unwrap()
                    .image,
                render_small_native(&root, &source, &settings, 0., next, size)
                    .unwrap()
                    .image,
                "{size}px native dots should animate between legacy cached frames"
            );
        }
    }
    #[test]
    fn idle_pet_keeps_task_priority_clock_and_stable_transition() {
        let tmp = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(root().join("fonts"), tmp.path().join("fonts")).unwrap();
        let dir = tmp.path().join("pets/standby");
        std::fs::create_dir_all(&dir).unwrap();
        let mut atlas = RgbaImage::new(320, 150);
        for y in 10..140 {
            for x in 10..150 {
                atlas.put_pixel(x, y, image::Rgba([110, 150, 190, 255]));
                atlas.put_pixel(x + 160, y, image::Rgba([130, 170, 210, 255]));
            }
        }
        atlas.save(dir.join("atlas.png")).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"frame_width":160,"frame_height":150,"columns":2,"frame_ms":100,"frames":2}"#,
        )
        .unwrap();
        let settings = json!({"idle_theme":"pet","animation":true});
        let mut v = view();
        v["mode"] = json!("idle");
        let a = render_small(tmp.path(), &v, &settings, 0., 0.).unwrap();
        let b = render_small(tmp.path(), &v, &settings, 0.1, 0.).unwrap();
        assert!(a.meta["pet_available"] == true);
        assert_ne!(a.image, b.image);
        assert_eq!(a.meta["transition_key"], b.meta["transition_key"]);
        for (x, y, pixel) in a.image.enumerate_pixels() {
            if x < 95 && y < 38 && pixel.0 == WHITE {
                assert_eq!(pixel, b.image.get_pixel(x, y));
            }
        }
        let off = json!({"idle_theme":"pet","animation":false});
        assert_eq!(
            render_small(tmp.path(), &v, &off, 0., 0.).unwrap().image,
            render_small(tmp.path(), &v, &off, 0.1, 0.).unwrap().image
        );
        v["mode"] = json!("work");
        v["work_theme"] = json!("classic");
        let sky = json!({"idle_theme":"sky","animation":true});
        assert_eq!(
            render_small(tmp.path(), &v, &settings, 0., 0.)
                .unwrap()
                .image,
            render_small(tmp.path(), &v, &sky, 0., 0.).unwrap().image
        );
        std::fs::remove_file(dir.join("atlas.png")).unwrap();
        v["mode"] = json!("idle");
        let missing = render_small(tmp.path(), &v, &settings, 0., 0.).unwrap();
        assert_eq!(missing.meta["pet_available"], false);
        assert_eq!(
            missing.image,
            render_small(tmp.path(), &v, &sky, 0., 0.).unwrap().image
        );
    }
    fn standby_weather() -> Value {
        json!({"enabled":true,"usable":true,"status":"fresh","timezone":"Asia/Shanghai",
            "city":{"name":"武汉"},"updated_at":1794403800,
            "current":{"temperature_c":18.4,"condition":"多云"},
            "daily":{"temp_max_c":23.2,"temp_min_c":13.8}})
    }
    #[test]
    fn standby_weather_stays_in_tile_and_within_firmware_budget() {
        let mut weather = standby_weather();
        for (city, condition, temperature) in [
            ("武汉", "多云", 18.4),
            ("呼和浩特", "强雷暴伴冰雹", -100.),
            ("San Francisco", "Partly cloudy", 80.),
            ("鄂尔多斯市鄂托克前旗", "强冻毛毛雨", -9.8),
        ] {
            weather["city"]["name"] = json!(city);
            weather["current"]["condition"] = json!(condition);
            weather["current"]["temperature_c"] = json!(temperature);
            let image = render_standby_weather(&root(), &weather).unwrap();
            assert_eq!(image.dimensions(), (240, 240));
            assert!(image
                .enumerate_pixels()
                .all(|(x, y, p)| { (y >= 152 && (16..224).contains(&x)) || p.0 == BG }));
            assert!(image.pixels().any(|p| p.0 != BG));
            let encoded = crate::transport::encode_patch(&image, Some((0, 152, 240, 240))).unwrap();
            assert!(
                encoded.len() <= 12288,
                "weather tile is {} bytes",
                encoded.len()
            );
        }
    }
    #[test]
    fn standby_weather_keeps_stale_timestamp_and_does_not_invent_observations() {
        let weather = standby_weather();
        let fresh = render_standby_weather(&root(), &weather).unwrap();
        let mut stale = weather.clone();
        stale["usable"] = json!(false);
        stale["stale"] = json!(true);
        stale["status"] = json!("stale");
        assert_eq!(fresh, render_standby_weather(&root(), &stale).unwrap());
        stale["updated_at"] = json!(1794317400);
        let older = render_standby_weather(&root(), &stale).unwrap();
        assert!(fresh
            .enumerate_pixels()
            .any(|(x, y, p)| y >= 218 && p != older.get_pixel(x, y)));
        stale["updated_at"] = Value::Null;
        let missing_time = render_standby_weather(&root(), &stale).unwrap();
        stale["current"] = Value::Null;
        stale["daily"] = Value::Null;
        assert_eq!(
            missing_time,
            render_standby_weather(&root(), &stale).unwrap()
        );
        assert!(missing_time
            .enumerate_pixels()
            .all(|(_, y, p)| y < 218 || p.0 == BG));
        stale["enabled"] = json!(false);
        assert!(render_standby_weather(&root(), &stale)
            .unwrap()
            .pixels()
            .all(|p| p.0 == BG));
    }
    #[test]
    #[ignore]
    fn export_standby_weather_review() {
        render_standby_weather(&root(), &standby_weather())
            .unwrap()
            .save("/tmp/agent-screen-standby-weather.png")
            .unwrap();
    }
    #[test]
    fn dot_sprites_repeat_by_phase_and_remain_bounded() {
        let a = assets(&root()).unwrap();
        let first = dot_sprite(&a, PURPLE, "thinking", "working", 0.01);
        assert_eq!(first, dot_sprite(&a, PURPLE, "thinking", "working", 0.02));
        assert_eq!(first, dot_sprite(&a, PURPLE, "thinking", "working", 1.01));
        assert_eq!(first, dot_sprite(&a, PURPLE, "thinking", "working", -0.99));
        assert_ne!(
            first,
            dot_sprite(
                &a,
                PURPLE,
                "thinking",
                "working",
                1. / dots::frame_count() as f64 + 0.01
            )
        );
        assert_ne!(first, dot_sprite(&a, ORANGE, "thinking", "working", 0.01));
        for frame in 0..dots::frame_count() {
            let phase = frame as f64 / dots::frame_count() as f64;
            assert_eq!(
                dot_sprite(&a, PURPLE, "agent_status", "working", phase),
                dot_sprite(&a, PURPLE, "thinking", "working", phase)
            );
        }
        for pattern in crate::common::DOT_PATTERNS {
            assert!(
                a.dots
                    .lock()
                    .unwrap()
                    .items
                    .contains_key(&(pattern, "metaballs", PURPLE, 0)),
                "cache retains separate mode identity for {pattern}"
            );
        }
        let mut detached = dot_sprite(&a, PURPLE, "thinking", "working", 0.01);
        detached.put_pixel(0, 0, Rgb(WHITE));
        assert_eq!(first, dot_sprite(&a, PURPLE, "thinking", "working", 0.01));
        for pattern in crate::common::DOT_PATTERNS {
            for value in 0..160u8 {
                let _ = dot_sprite(&a, [value, 80, 120], pattern, "working", 0.);
            }
        }
        let cache = a.dots.lock().unwrap();
        assert!(cache.items.len() <= 256);
        assert_eq!(cache.order.len(), cache.items.len());
        assert!(
            cache
                .items
                .values()
                .map(|image| image.as_raw().len())
                .sum::<usize>()
                <= 256 * 64 * 64 * 3
        );
    }
    #[test]
    fn dot_state_cache_and_dashboard_outcomes_follow_observed_state() {
        let root = root();
        let a = assets(&root).unwrap();
        let mut sprites = vec![];
        for state in ["working", "approval", "done", "error", "offline"] {
            let sprite = dot_sprite(&a, PURPLE, "agent_status", state, 0.25);
            assert!(!sprites.contains(&sprite), "distinct real state {state}");
            if matches!(state, "done" | "error" | "offline") {
                assert_eq!(sprite, dot_sprite(&a, PURPLE, "agent_status", state, 0.8));
            }
            sprites.push(sprite);
        }
        let mut v = view();
        v["work_layout"] = json!("dashboard");
        let settings = json!({"dot_pattern":"agent_status", "animation":true});
        for elapsed in [0., 3.2, 20., 100.] {
            let panels = render_gate(&root, &v, &settings, elapsed, 0.7).unwrap();
            assert_eq!(panels[1].meta["state"], "working");
            assert_eq!(panels[1].meta["dot_scene"], "metaballs");
        }
        v["pages"][0]["state"] = json!("done");
        let custom =
            json!({"dot_pattern":"agent_status", "color_mode":"custom", "custom_color":"#00FF00"});
        let completed = render_gate(&root, &v, &custom, 0., 0.).unwrap();
        assert!(completed[1]
            .image
            .enumerate_pixels()
            .any(|(x, y, pixel)| (32..96).contains(&x)
                && (32..96).contains(&y)
                && u16::from(pixel[1]) > u16::from(pixel[0]) + 30
                && u16::from(pixel[1]) > u16::from(pixel[2]) + 30));
        for (state, scene) in [
            ("approval", "breathe"),
            ("done", "check"),
            ("error", "cross"),
        ] {
            v["pages"][0]["state"] = json!(state);
            let panels = render_gate(&root, &v, &settings, 0., 0.).unwrap();
            assert_eq!(panels[1].meta["dot_scene"], scene);
            let frozen = json!({"dot_pattern":"agent_status", "animation":false});
            assert_eq!(
                render_gate(&root, &v, &frozen, 0., 0.).unwrap()[1].image,
                render_gate(&root, &v, &frozen, 0., 0.8).unwrap()[1].image
            );
            let thinking = json!({"dot_pattern":"thinking", "animation":true});
            assert_eq!(
                render_gate(&root, &v, &thinking, 0., 0.7).unwrap()[1].meta["dot_scene"],
                "inactive"
            );
        }
    }
    #[test]
    fn selected_examples_share_working_motion_and_freeze_when_disabled() {
        let root = root();
        let mut v = view();
        v["work_layout"] = json!("dashboard");
        v["pages"][0]["progress"] = json!({"completed":2,"total":5});
        let mut seen_small = vec![];
        let mut seen_gate = vec![];
        for pattern in crate::common::DOT_PATTERNS {
            let s = json!({"dot_pattern":pattern,"animation":false});
            let small = render_small(&root, &v, &s, 0., 0.).unwrap();
            assert_eq!(
                small.image,
                render_small(&root, &v, &s, 0., 0.7).unwrap().image
            );
            assert_eq!(small.meta["progress"], v["pages"][0]["progress"]);
            assert_eq!(small.meta["dot_pattern"], pattern);
            let gate = render_gate(&root, &v, &s, 0., 0.).unwrap();
            assert_eq!(
                gate[1].image,
                render_gate(&root, &v, &s, 0., 0.7).unwrap()[1].image
            );
            for previous in &seen_small {
                assert_eq!(
                    previous, &small.image,
                    "shared working motion for {pattern}"
                );
            }
            for previous in &seen_gate {
                assert_eq!(
                    previous, &gate[1].image,
                    "shared activity motion for {pattern}"
                );
            }
            let animated = json!({"dot_pattern":pattern,"animation":true});
            let moving = render_small(&root, &v, &animated, 0., 0.7).unwrap();
            for (x, y, pixel) in moving.image.enumerate_pixels() {
                if !(152..216).contains(&x) || !(104..168).contains(&y) {
                    assert_eq!(pixel, small.image.get_pixel(x, y));
                }
            }
            seen_small.push(small.image);
            seen_gate.push(gate[1].image.clone());
            let animated = json!({"dot_pattern":pattern,"animation":true});
            assert_eq!(
                seen_small.last().unwrap(),
                &render_small(&root, &v, &animated, 0., 0.25).unwrap().image
            );
        }
        v["pages"][0]["state"] = json!("approval");
        let first =
            render_small(&root, &v, &json!({"dot_pattern":"agent_status"}), 0., 0.).unwrap();
        for pattern in crate::common::DOT_PATTERNS {
            assert_eq!(
                first.image,
                render_small(&root, &v, &json!({"dot_pattern":pattern}), 0., 0.7)
                    .unwrap()
                    .image
            );
        }
    }

    #[test]
    #[ignore]
    fn export_dot_pattern_review() {
        let root = root();
        let a = assets(&root).unwrap();
        let out = Path::new("/tmp/agent-screen-agent-examples-review");
        std::fs::create_dir_all(out).unwrap();
        for pattern in crate::common::DOT_PATTERNS {
            for frame in 0..dots::frame_count() {
                dot_sprite(
                    &a,
                    PURPLE,
                    pattern,
                    "working",
                    frame as f64 / dots::frame_count() as f64,
                )
                .save(out.join(format!("{pattern}-{frame:02}.png")))
                .unwrap();
            }
            let settings = json!({"dot_pattern":pattern,"animation":false});
            render_small(&root, &view(), &settings, 0., 0.)
                .unwrap()
                .image
                .save(out.join(format!("classic-{pattern}.png")))
                .unwrap();
        }
        for state in [
            "working", "approval", "question", "done", "error", "offline",
        ] {
            let mut sample = view();
            sample["work_layout"] = json!("dashboard");
            sample["pages"][0]["state"] = json!(state);
            let settings = json!({"dot_pattern":"agent_status", "animation":false});
            let panels = render_gate(&root, &sample, &settings, 0., 0.).unwrap();
            panels[1]
                .image
                .save(out.join(format!("activity-{state}.png")))
                .unwrap();
        }
    }
    #[test]
    fn ribbon_keeps_unoccupied_screens_and_only_first_icon() {
        let root = root();
        let mut v = view();
        let s = json!({});
        for (state, word_count) in [
            ("working", 2),
            ("approval", 2),
            ("question", 3),
            ("error", 1),
            ("unknown", 2),
        ] {
            v["pages"][0]["state"] = json!(state);
            let ribbon = render_gate(&root, &v, &s, 0., 0.25).unwrap();
            v["work_layout"] = json!("dashboard");
            let dashboard = render_gate(&root, &v, &s, 0., 0.25).unwrap();
            v["work_layout"] = json!("ribbon");
            for i in word_count..5 {
                assert_eq!(
                    ribbon[i].image, dashboard[i].image,
                    "{state} trailing panel {i}"
                );
            }
            for (i, p) in ribbon.iter().take(word_count).enumerate() {
                assert_eq!(p.image.dimensions(), (128, 128));
                if i > 0 {
                    assert!(
                        p.image
                            .enumerate_pixels()
                            .filter(|(_, y, _)| *y < 26)
                            .all(|(_, _, p)| p.0 == BG),
                        "extra app icon in {state} panel {i}"
                    );
                }
                let pixels: Vec<_> = p
                    .image
                    .enumerate_pixels()
                    .filter(|(_, y, p)| (26..92).contains(y) && p.0 != BG)
                    .collect();
                assert!(!pixels.is_empty());
                assert!(
                    pixels.iter().all(|(x, _, _)| *x >= 8 && *x < 120),
                    "horizontal clipping {state}"
                );
            }
        }
    }
    #[test]
    fn title_chunks_preserve_text_and_combined_graphemes() {
        let a = assets(&root()).unwrap();
        let title="AgentScreen 混合标题 e\u{301} 与 👩\u{200d}💻 verylongunbreakable_identifier_0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let pages = ribbon_titles(&a, title, 2);
        assert_eq!(pages.iter().flatten().cloned().collect::<String>(), title);
        for p in &pages {
            assert!(p.len() <= 4);
            for line in p {
                assert!(a.bounds(line, 14, false).width() <= 112.);
                assert!(!line.starts_with('\u{301}'));
                assert!(!line.starts_with('\u{200d}'));
            }
        }
        assert!(pages.len() > 1);
    }
    #[test]
    fn ribbon_is_stable_when_unrelated_data_or_animation_changes() {
        let root = root();
        let v = view();
        let first = render_gate(&root, &v, &json!({}), 1., 0.).unwrap();
        let mut changed = v.clone();
        changed["now"] = json!(num(&v["now"]) + 5.);
        changed["metrics"]["cpu"] = json!(99);
        let after = render_gate(&root, &changed, &json!({}), 6., 0.8).unwrap();
        for i in 0..2 {
            assert_eq!(first[i].image, after[i].image);
        }
        assert_eq!(
            ribbon_content_key(&root, &v, &json!({}), 1.).unwrap(),
            ribbon_content_key(&root, &changed, &json!({}), 6.).unwrap()
        );
    }
    #[test]
    fn session_timer_keeps_seconds_and_freezes_completed_tasks() {
        for (seconds, expected) in [
            (0., "0s"),
            (59., "59s"),
            (60., "1m 00s"),
            (62., "1m 02s"),
            (3599., "59m 59s"),
            (3600., "1h 00m 00s"),
        ] {
            assert_eq!(session_duration(seconds), expected);
        }
        let mut page =
            json!({"source":"codex","state":"working","started_at":100.,"elapsed_seconds":2.});
        assert_eq!(session_label(&page, 123.9), "23s");
        assert_eq!(session_label(&page, 124.), "24s");
        page["state"] = json!("done");
        assert_eq!(session_label(&page, 300.), "took 2s");
        page["elapsed_seconds"] = Value::Null;
        assert_eq!(session_label(&page, 300.), "Codex");
        page["state"] = json!("working");
        page["started_at"] = json!(301.);
        assert_eq!(session_elapsed(&page, 300.), None);
        page["started_at"] = json!(-1.);
        page["elapsed_seconds"] = json!(-1.);
        assert_eq!(session_elapsed(&page, 300.), None);
        page["elapsed_seconds"] = json!(12.9);
        assert_eq!(session_label(&page, 300.), "12s");
    }
    #[test]
    fn second_ticks_only_change_header_without_triggering_page_wipes() {
        let root = root();
        let mut v = view();
        v["pages"][0]["started_at"] = json!(num(&v["now"]) - 23.);
        let settings = json!({"animation":false});
        let first = render_small(&root, &v, &settings, 0., 0.).unwrap();
        v["now"] = json!(num(&v["now"]) + 1.);
        let second = render_small(&root, &v, &settings, 1., 0.).unwrap();
        assert_ne!(first.image, second.image);
        assert_eq!(first.meta["transition_key"], second.meta["transition_key"]);
        for (x, y, p) in first.image.enumerate_pixels() {
            if *p != *second.image.get_pixel(x, y) {
                assert!((44..226).contains(&x) && (8..36).contains(&y));
            }
        }
        v["pages"][0]["state"] = json!("done");
        let done = render_small(&root, &v, &settings, 1., 0.).unwrap();
        assert_ne!(second.meta["transition_key"], done.meta["transition_key"]);
    }
    #[test]
    fn prepared_pages_skip_legacy_blend_and_hold_requests() {
        let root = root();
        let mut v = view();
        v["_device_transitions"] = json!(true);
        v["pages"].as_array_mut().unwrap().push(
            json!({"source":"claude","session_id":"two","state":"working","title":"第二个项目"}),
        );
        let settings = json!({"animation":false});
        let first = render_small(&root, &v, &settings, 0., 0.).unwrap();
        let waiting = render_small(&root, &v, &settings, 30.16, 0.).unwrap();
        assert_eq!(first.image, waiting.image);
        assert_eq!(first.meta["transition_key"], waiting.meta["transition_key"]);
        let next = render_small(&root, &v, &settings, 30.32, 0.).unwrap();
        assert_ne!(first.meta["transition_key"], next.meta["transition_key"]);
        v["holding_request"] = json!(true);
        let held = render_small(&root, &v, &settings, 31., 0.).unwrap();
        assert_eq!(held.meta["task_index"], 0);
        // A one-page title wrapping its page counter is the same visible page.
        v["pages"].as_array_mut().unwrap().truncate(1);
        let a = render_small(&root, &v, &settings, 0., 0.).unwrap();
        let b = render_small(&root, &v, &settings, 60.64, 0.).unwrap();
        assert_eq!(a.meta["transition_key"], b.meta["transition_key"]);
    }
    #[test]
    #[ignore]
    fn export_seconds_review() {
        let root = root();
        let mut v = view();
        v["pages"][0]["title"] = json!("准备下一页并平滑切换");
        let mut gallery = RgbImage::from_pixel(960, 240, Rgb(BG));
        for (i, (state, seconds)) in [
            ("working", 23),
            ("working", 62),
            ("done", 62),
            ("done", 3723),
        ]
        .iter()
        .enumerate()
        {
            v["pages"][0]["state"] = json!(state);
            v["pages"][0]["elapsed_seconds"] = json!(seconds);
            let p = render_small(&root, &v, &json!({"animation":false}), 0., 0.).unwrap();
            p.image
                .save(format!("/private/tmp/agent-screen-seconds-{i}.png"))
                .unwrap();
            image::imageops::overlay(&mut gallery, &p.image, (i * 240) as i64, 0);
        }
        gallery
            .save("/private/tmp/agent-screen-seconds-review.png")
            .unwrap();
        v["mode"] = json!("idle");
        render_small(
            &root,
            &v,
            &json!({"idle_theme":"sky","animation":true}),
            0.,
            0.,
        )
        .unwrap()
        .image
        .save("/private/tmp/agent-screen-sky-review.png")
        .unwrap();
    }
    #[test]
    fn title_pages_advance_after_complete_session_cycle() {
        let root = root();
        let mut v = view();
        v["pages"][0]["title"] =
            json!("这是必须完整保留而不能截断的很长很长项目标题用于跨屏分页验证ABCDEFGHIJK");
        let second =
            json!({"source":"claude","session_id":"two","state":"question","title":"第二个项目"});
        v["pages"].as_array_mut().unwrap().push(second);
        let settings = json!({"animation":false});
        let first = render_small(&root, &v, &settings, 0., 0.).unwrap();
        let other = render_small(&root, &v, &settings, 31., 0.).unwrap();
        let return_first = render_small(&root, &v, &settings, 60.64, 0.).unwrap();
        assert_eq!(first.meta["task_index"], 0);
        assert_eq!(first.meta["title_page"], 0);
        assert_eq!(other.meta["task_index"], 1);
        assert_eq!(return_first.meta["task_index"], 0);
        assert_eq!(return_first.meta["title_page"], 1);
        assert_ne!(first.image, return_first.image);
    }
    #[test]
    fn pager_waits_for_delivery_and_resets_changed_title() {
        let root = root();
        let mut pager = TitlePager::default();
        let mut v = view();
        v["pages"][0]["title"] = json!("必须完整保存这个足够长的项目名称并在成功显示以后继续翻页");
        pager.apply(&root, &mut v, 100., true).unwrap();
        pager.apply(&root, &mut v, 200., true).unwrap();
        assert_eq!(v["pages"][0]["title_page"], 0);
        pager.displayed(&v, 200.);
        pager.apply(&root, &mut v, 229., true).unwrap();
        assert_eq!(v["pages"][0]["title_page"], 0);
        pager.apply(&root, &mut v, 231., true).unwrap();
        assert_eq!(v["pages"][0]["title_page"], 1);
        v["pages"][0]["title"] = json!("新的项目名称必须从第一页开始");
        pager.apply(&root, &mut v, 300., true).unwrap();
        assert_eq!(v["pages"][0]["title_page"], 0);
    }
    #[test]
    fn gate_clock_pulse_changes_only_colon() {
        let root = root();
        let now = 1794137640.;
        let low = render_gate_clock(&root, now, true, 0.18).unwrap();
        let high = render_gate_clock(&root, now, true, 0.48).unwrap();
        for i in [0, 1, 3, 4] {
            assert_eq!(low[i].image, high[i].image);
            assert!(low[i].image.pixels().any(|p| p.0 != [0; 3]));
        }
        assert_ne!(low[2].image, high[2].image);
        for (x, y, p) in high[2].image.enumerate_pixels() {
            if p.0 != [0; 3] {
                assert!((56..=71).contains(&x));
                assert!((36..=51).contains(&y) || (76..=91).contains(&y));
            }
        }
    }
    #[test]
    fn animation_off_freezes_absolute_time_scenes() {
        let root = root();
        let mut v = view();
        v["mode"] = json!("idle");
        let s = json!({"animation":false,"idle_theme":"sky"});
        let first = render_small(&root, &v, &s, 0., 0.).unwrap();
        v["now"] = json!(num(&v["now"]) + 7.);
        let next = render_small(&root, &v, &s, 7., 0.5).unwrap();
        assert_eq!(first.image, next.image);
        let animated = render_small(
            &root,
            &v,
            &json!({"animation":true,"idle_theme":"sky"}),
            7.,
            0.5,
        )
        .unwrap();
        assert_ne!(first.image, animated.image);
    }
    #[test]
    fn retained_scenes_render_and_retired_settings_resolve_to_defaults() {
        let root = root();
        let mut v = view();
        let mut images = vec![];
        v["mode"] = json!("idle");
        for theme in ["clock", "system", "sky"] {
            let settings = json!({"animation":true,"idle_theme":theme});
            let p = render_small(&root, &v, &settings, 0., 0.2).unwrap();
            assert_eq!(p.image.dimensions(), (240, 240));
            assert!(p.image.pixels().any(|p| p.0 != BG));
            assert!(
                images.iter().all(|i| i != &p.image),
                "duplicate scene {theme}"
            );
            images.push(p.image);
        }
        let clock = render_small(&root, &v, &json!({"idle_theme":"clock"}), 0., 0.2).unwrap();
        for theme in ["lava", "matrix", "garden", "aquarium"] {
            let retired = render_small(&root, &v, &json!({"idle_theme":theme}), 0., 0.2).unwrap();
            assert_eq!(retired.image, clock.image);
            assert_eq!(retired.meta["theme"], "clock");
        }
        v["mode"] = json!("work");
        let classic = render_small(&root, &v, &json!({"work_theme":"classic"}), 0., 0.2).unwrap();
        for theme in ["fireflies", "weather", "sand", "pushbox"] {
            v["work_theme"] = json!(theme);
            let retired = render_small(&root, &v, &json!({}), 0., 0.2).unwrap();
            assert_eq!(retired.image, classic.image);
            assert_eq!(retired.meta["theme"], "classic");
        }
    }
    /// A review artifact, not a snapshot assertion: font rasterizers use
    /// different hinting, so visual review accompanies the geometry checks.
    #[test]
    #[ignore]
    fn export_review_gallery() {
        let root = root();
        let a = assets(&root).unwrap();
        let mut v = view();
        let mut image = RgbImage::from_pixel(1360, 1300, Rgb([37, 39, 43]));
        for (row, state) in ["working", "approval", "question", "error"]
            .iter()
            .enumerate()
        {
            v["pages"][0]["state"] = json!(state);
            let panels = render_gate(&root, &v, &json!({}), 0., 0.).unwrap();
            for (i, p) in panels.iter().enumerate() {
                let frame = resize(&p.image, 256, 256, FilterType::Nearest);
                image::imageops::overlay(&mut image, &frame, (i * 276) as i64, (row * 280) as i64);
            }
        }
        image
            .save("/private/tmp/agent-screen-rust-ribbon-review.png")
            .unwrap();
        let mut gallery = RgbImage::from_pixel(720, 240, Rgb([37, 39, 43]));
        for (i, name) in ["clock", "system", "sky"].iter().enumerate() {
            let c = scenes::scene(&a, &v, name, 0.2);
            image::imageops::overlay(
                &mut gallery,
                &c.image,
                (i % 5 * 240) as i64,
                (i / 5 * 240) as i64,
            );
        }
        gallery
            .save("/private/tmp/agent-screen-rust-scenes-review.png")
            .unwrap();
        let clock = render_gate_clock(&root, 1794137640., true, 0.28).unwrap();
        let mut strip = RgbImage::new(640, 128);
        for (i, p) in clock.iter().enumerate() {
            image::imageops::overlay(&mut strip, &p.image, (i * 128) as i64, 0);
        }
        strip
            .save("/private/tmp/agent-screen-rust-clock-review.png")
            .unwrap();
    }
}
