//! Serial LAN transports. Device credentials never enter argv or diagnostics.
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{codecs::jpeg::JpegEncoder, RgbImage};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    io::Read,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub mod stock;
pub mod stock_gif;
pub use stock::{PhotoArchive, StockDevice};

fn agent(timeout: f64) -> ureq::Agent {
    // Explicitly disabling proxy discovery is essential for LAN devices.
    ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .timeout(Duration::from_secs_f64(timeout))
        .build()
}
pub(crate) fn response_bytes(response: ureq::Response, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        (200..300).contains(&response.status()),
        "Device request failed (HTTP {})",
        response.status()
    );
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow!("Device response interrupted"))?;
    ensure!(bytes.len() <= limit, "Device response is too large");
    Ok(bytes)
}
pub(crate) fn network_error(error: ureq::Error) -> anyhow::Error {
    match error {
        ureq::Error::Status(code, _) => anyhow!("Device request failed (HTTP {code})"),
        ureq::Error::Transport(transport) => {
            // Error Display may include URLs/headers from third-party code.
            // Only enum kinds and numeric OS errno cross the diagnostic boundary.
            let mut details = format!("{:?}", transport.kind());
            let mut source = std::error::Error::source(&transport);
            for _ in 0..8 {
                let Some(current) = source else { break };
                if let Some(io) = current.downcast_ref::<std::io::Error>() {
                    details.push_str(&format!(", io={:?}", io.kind()));
                    if let Some(errno) = io.raw_os_error() {
                        details.push_str(&format!(", errno={errno}"));
                    }
                    break;
                }
                source = current.source();
            }
            anyhow!("Device connection interrupted ({details})")
        }
    }
}
pub(crate) fn private_ip(ip: &str) -> Result<Ipv4Addr> {
    let ip: Ipv4Addr = ip
        .parse()
        .map_err(|_| anyhow!("Use the display's private IPv4 address"))?;
    ensure!(
        ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        "Use the display's private IPv4 address"
    );
    Ok(ip)
}

pub struct GateTransport {
    pub ip: String,
    url: String,
    token: u64,
    agent: ureq::Agent,
    pic_id: u64,
    ready: bool,
    requests: u64,
    request_bytes: u64,
    jpeg_bytes: u64,
}
impl GateTransport {
    pub fn new(root: &Path) -> Result<Self> {
        let data = fs::read(root.join("runtime/times-gate/config.json"))
            .map_err(|_| anyhow!("Times Gate configuration is unavailable"))?;
        let config: Value = serde_json::from_slice(&data)
            .map_err(|_| anyhow!("Times Gate configuration is invalid"))?;
        Self::from_config(&config)
    }
    pub fn from_config(config: &Value) -> Result<Self> {
        let ip: Ipv4Addr = config["ip"]
            .as_str()
            .unwrap_or("")
            .parse()
            .map_err(|_| anyhow!("Times Gate config needs a valid IPv4 address"))?;
        let token = config["local_token"]
            .as_u64()
            .filter(|x| (1..=2147483647).contains(x))
            .ok_or_else(|| anyhow!("Times Gate token is invalid"))?;
        ensure!(
            config
                .get("hardware")
                .map_or(true, |v| v.as_u64() == Some(400)),
            "Unsupported Times Gate hardware"
        );
        let timeout = config
            .get("timeout")
            .map(|v| v.as_f64().unwrap_or(0.))
            .unwrap_or(8.);
        ensure!(
            timeout.is_finite() && timeout > 0.,
            "Times Gate timeout must be positive"
        );
        Ok(Self {
            ip: ip.to_string(),
            url: format!("http://{ip}/post"),
            token,
            agent: agent(timeout),
            pic_id: 0,
            ready: false,
            requests: 0,
            request_bytes: 0,
            jpeg_bytes: 0,
        })
    }
    fn has_token(v: &Value) -> bool {
        match v {
            Value::Object(m) => m
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("localtoken") || Self::has_token(v)),
            Value::Array(a) => a.iter().any(Self::has_token),
            _ => false,
        }
    }
    fn redact(&self, v: Value) -> Value {
        match v {
            Value::Object(m) => Value::Object(
                m.into_iter()
                    .map(|(k, v)| {
                        let lower = k.to_lowercase();
                        let v = if ["token", "password", "secret"]
                            .iter()
                            .any(|w| lower.contains(w))
                        {
                            json!("[redacted]")
                        } else {
                            self.redact(v)
                        };
                        (k, v)
                    })
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.into_iter().map(|v| self.redact(v)).collect()),
            Value::String(s) => json!(s.replace(&self.token.to_string(), "[redacted]")),
            v => v,
        }
    }
    pub fn request(&mut self, mut command: Value) -> Result<Value> {
        ensure!(
            command["Command"].as_str().is_some_and(|s| !s.is_empty()),
            "A Times Gate command is required"
        );
        ensure!(
            !Self::has_token(&command),
            "LocalToken is supplied only by the transport"
        );
        command["LocalToken"] = json!(self.token);
        let body = serde_json::to_vec(&command)?;
        self.requests += 1;
        self.request_bytes += body.len() as u64;
        let response = self
            .agent
            .post(&self.url)
            .set("Content-Type", "application/json")
            .send_bytes(&body)
            .map_err(network_error)?;
        let bytes = response_bytes(response, 1024 * 1024)?;
        let result: Value = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow!("Times Gate returned invalid JSON"))?;
        ensure!(
            result.is_object() && result["error_code"].as_i64() == Some(0),
            "Times Gate rejected the command"
        );
        Ok(self.redact(result))
    }
    pub fn read_conf(&mut self) -> Result<Value> {
        self.request(json!({"Command":"Channel/GetAllConf"}))
    }
    pub fn read_channel_state(&mut self) -> Result<Value> {
        self.request(json!({"Command":"Channel/GetIndex"}))
    }
    pub fn snapshot(&mut self) -> Result<Value> {
        Ok(
            json!({"ip":self.ip,"hardware":400,"conf":self.read_conf()?,"channels":self.read_channel_state()?}),
        )
    }
    pub fn reset_pic_counter(&mut self) -> Result<Value> {
        let r = self.request(json!({"Command":"Draw/ResetHttpGifId"}))?;
        self.pic_id = 0;
        self.ready = true;
        Ok(r)
    }
    pub fn set_brightness(&mut self, value: u8) -> Result<Value> {
        ensure!(
            (1..=100).contains(&value),
            "Times Gate brightness must be 1–100"
        );
        self.request(json!({"Command":"Channel/SetBrightness","Brightness":value}))
    }
    pub fn push_frames(
        &mut self,
        frames: &BTreeMap<usize, Vec<RgbImage>>,
        speed_ms: u32,
    ) -> Result<Value> {
        ensure!(
            (50..=60000).contains(&speed_ms),
            "Frame speed must be 50–60000 ms"
        );
        let mut encoded: BTreeMap<usize, Vec<Vec<u8>>> = BTreeMap::new();
        for (&screen, frames) in frames {
            ensure!(
                screen < 5 && !frames.is_empty() && frames.len() <= 24,
                "Invalid Times Gate frame set"
            );
            let mut output = Vec::new();
            for frame in frames {
                ensure!(
                    frame.dimensions() == (128, 128),
                    "Times Gate frames must be 128×128 RGB"
                );
                let mut data = Vec::new();
                JpegEncoder::new_with_quality(&mut data, 92).encode_image(frame)?;
                output.push(data);
            }
            encoded.insert(screen, output);
        }
        ensure!(
            encoded.is_empty() || self.ready,
            "Reset picture counter before uploading frames"
        );
        let start = (self.requests, self.request_bytes);
        let mut order: Vec<usize> = encoded
            .iter()
            .filter(|(_, v)| v.len() == 1)
            .map(|(k, _)| *k)
            .collect();
        order.extend(encoded.iter().filter(|(_, v)| v.len() > 1).map(|(k, _)| *k));
        let mut commands: BTreeMap<usize, Vec<Value>> = BTreeMap::new();
        for &screen in &order {
            self.pic_id += 1;
            let mask: Vec<u8> = (0..5).map(|i| u8::from(i == screen)).collect();
            commands.insert(screen,encoded[&screen].iter().enumerate().map(|(offset,data)|json!({"Command":"Draw/SendHttpGif","LcdArray":mask,"PicNum":encoded[&screen].len(),"PicWidth":128,"PicOffset":offset,"PicID":self.pic_id,"PicSpeed":speed_ms,"PicData":STANDARD.encode(data)})).collect());
        }
        let statics: Vec<Value> = order
            .iter()
            .filter(|s| commands[s].len() == 1)
            .map(|s| commands[s][0].clone())
            .collect();
        if !statics.is_empty() {
            self.request(if statics.len() == 1 {
                statics[0].clone()
            } else {
                json!({"Command":"Draw/CommandList","CommandList":statics})
            })?;
            self.jpeg_bytes += encoded
                .values()
                .filter(|v| v.len() == 1)
                .map(|v| v[0].len() as u64)
                .sum::<u64>();
        }
        for screen in order {
            if commands[&screen].len() == 1 {
                continue;
            }
            for (offset, command) in commands[&screen].iter().enumerate() {
                self.request(command.clone()).map_err(|_| {
                    anyhow!(
                        "Times Gate screen {screen} frame {} upload failed",
                        offset + 1
                    )
                })?;
                self.jpeg_bytes += encoded[&screen][offset].len() as u64;
            }
        }
        let screens: BTreeMap<String, Value> = encoded
            .iter()
            .map(|(s, v)| {
                (
                    s.to_string(),
                    json!({"frames":v.len(),"jpeg_bytes":v.iter().map(Vec::len).sum::<usize>()}),
                )
            })
            .collect();
        Ok(
            json!({"screens":screens,"frames":encoded.values().map(Vec::len).sum::<usize>(),"jpeg_bytes":encoded.values().flatten().map(Vec::len).sum::<usize>(),"requests":self.requests-start.0,"request_bytes":self.request_bytes-start.1,"total_request_bytes":self.request_bytes,"total_jpeg_bytes":self.jpeg_bytes,"pic_id":self.pic_id}),
        )
    }
}

pub type Rect = (u32, u32, u32, u32);
fn rgb565(pixel: &image::Rgb<u8>) -> u16 {
    ((pixel[0] as u16 & 248) << 8) | ((pixel[1] as u16 & 252) << 3) | (pixel[2] as u16 >> 3)
}
fn area(b: Rect) -> u32 {
    (b.2 - b.0) * (b.3 - b.1)
}
fn tight(mask: &[bool], b: Rect) -> Option<Rect> {
    let mut x1 = b.2;
    let mut y1 = b.3;
    let mut x2 = b.0;
    let mut y2 = b.1;
    for y in b.1..b.3 {
        for x in b.0..b.2 {
            if mask[(y * 240 + x) as usize] {
                x1 = x1.min(x);
                y1 = y1.min(y);
                x2 = x2.max(x + 1);
                y2 = y2.max(y + 1)
            }
        }
    }
    if x1 < x2 && y1 < y2 {
        Some((x1, y1, x2, y2))
    } else {
        None
    }
}
fn best_split(mask: &[bool], b: Rect) -> (u32, Option<(Rect, Rect)>) {
    let mut best = (0, None);
    for axis in 0..2 {
        let length = if axis == 0 { b.2 - b.0 } else { b.3 - b.1 };
        let mut cuts = vec![length / 4, length / 2, length * 3 / 4];
        let mut gaps = Vec::new();
        let mut start = None;
        for i in 0..=length {
            let occupied = i == length
                || if axis == 0 {
                    (b.1..b.3).any(|y| mask[(y * 240 + b.0 + i) as usize])
                } else {
                    (b.0..b.2).any(|x| mask[((b.1 + i) * 240 + x) as usize])
                };
            if !occupied && start.is_none() {
                start = Some(i)
            } else if occupied {
                if let Some(s) = start.take() {
                    gaps.push((i - s, (i + s) / 2));
                }
            }
        }
        gaps.sort_unstable_by(|a, b| b.cmp(a));
        cuts.extend(gaps.iter().take(4).map(|x| x.1));
        for cut in cuts {
            if cut == 0 || cut >= length {
                continue;
            }
            let (a, c) = if axis == 0 {
                ((b.0, b.1, b.0 + cut, b.3), (b.0 + cut, b.1, b.2, b.3))
            } else {
                ((b.0, b.1, b.2, b.1 + cut), (b.0, b.1 + cut, b.2, b.3))
            };
            if let (Some(a), Some(c)) = (tight(mask, a), tight(mask, c)) {
                let saving = area(b) - area(a) - area(c);
                if saving > best.0 {
                    best = (saving, Some((a, c)));
                }
            }
        }
    }
    best
}
pub fn changed_rectangles(
    image: &RgbImage,
    previous: &RgbImage,
    max_rects: usize,
) -> Result<Vec<Rect>> {
    ensure!(
        image.dimensions() == (240, 240) && previous.dimensions() == (240, 240),
        "Frames must be 240×240"
    );
    ensure!(
        (1..=4).contains(&max_rects),
        "Use one to four patch rectangles"
    );
    let mask: Vec<bool> = image
        .pixels()
        .zip(previous.pixels())
        .map(|(a, b)| rgb565(a) != rgb565(b))
        .collect();
    let Some(full) = tight(&mask, (0, 0, 240, 240)) else {
        return Ok(vec![]);
    };
    if area(full) <= 4096 || max_rects == 1 {
        return Ok(vec![full]);
    }
    let mut boxes = vec![full];
    while boxes.len() < max_rects {
        let choice = boxes
            .iter()
            .enumerate()
            .map(|(i, b)| (i, best_split(&mask, *b)))
            .max_by_key(|x| x.1 .0)
            .unwrap();
        let (i, (saving, pieces)) = choice;
        if saving == 0 {
            break;
        }
        let (a, b) = pieces.unwrap();
        boxes.splice(i..=i, [a, b]);
    }
    let total: u32 = boxes.iter().copied().map(area).sum();
    if area(full) - total < 4096 || total as f64 > area(full) as f64 * 0.6 {
        return Ok(vec![full]);
    }
    boxes.sort_by_key(|b| (b.1, b.0));
    Ok(boxes)
}
pub fn encode_patch(image: &RgbImage, rect: Option<Rect>) -> Result<Vec<u8>> {
    ensure!(image.dimensions() == (240, 240), "Frame must be 240×240");
    let (x, y, right, bottom) = rect.unwrap_or((0, 0, 240, 240));
    ensure!(
        x < right && y < bottom && right <= 240 && bottom <= 240,
        "Frame rectangle is outside the display"
    );
    let mut result = b"ASR2".to_vec();
    for v in [x, y, right - x, bottom - y] {
        result.extend_from_slice(&(v as u16).to_be_bytes())
    }
    let (mut color, mut len) = (0u16, 0u16);
    for yy in y..bottom {
        for xx in x..right {
            let v = rgb565(image.get_pixel(xx, yy));
            if v == color && len > 0 && len < u16::MAX {
                len += 1
            } else {
                if len > 0 {
                    result.extend_from_slice(&len.to_be_bytes());
                    result.extend_from_slice(&color.to_be_bytes());
                }
                color = v;
                len = 1;
            }
        }
    }
    if len > 0 {
        result.extend_from_slice(&len.to_be_bytes());
        result.extend_from_slice(&color.to_be_bytes());
    }
    Ok(result)
}

pub fn encode_transition(image: &RgbImage) -> Result<Vec<u8>> {
    ensure!(image.dimensions() == (240, 240), "Frame must be 240×240");
    let mut result = b"ASW1\0\xf0\0\xf0".to_vec();
    for x in 0..240 {
        let length_offset = result.len();
        result.extend_from_slice(&[0, 0]);
        let (mut color, mut count) = (0u16, 0u8);
        for y in 0..240 {
            let pixel = rgb565(image.get_pixel(x, y));
            if count > 0 && color == pixel {
                count += 1;
            } else {
                if count > 0 {
                    result.push(count);
                    result.extend_from_slice(&color.to_be_bytes());
                }
                color = pixel;
                count = 1;
            }
        }
        result.push(count);
        result.extend_from_slice(&color.to_be_bytes());
        let length = (result.len() - length_offset - 2) as u16;
        result[length_offset..length_offset + 2].copy_from_slice(&length.to_be_bytes());
    }
    Ok(result)
}

fn transition_palette(image: &RgbImage) -> Result<(Vec<Vec<(u8, u16)>>, Vec<u16>)> {
    ensure!(image.dimensions() == (240, 240), "Frame must be 240×240");
    let mut columns = Vec::with_capacity(240);
    let mut frequencies = BTreeMap::<u16, usize>::new();
    for x in 0..240 {
        let mut runs = Vec::<(u8, u16)>::new();
        for y in 0..240 {
            let color = rgb565(image.get_pixel(x, y));
            if let Some((count, _)) = runs.last_mut().filter(|(_, previous)| *previous == color) {
                *count += 1;
            } else {
                runs.push((1, color));
                *frequencies.entry(color).or_default() += 1;
            }
        }
        columns.push(runs);
    }
    // Frequency is per run, not per pixel: each palette entry saves one raw
    // color for every occurrence. Rare colors stay lossless through index 255.
    let mut palette: Vec<_> = frequencies.into_iter().collect();
    palette.sort_by(|(color_a, count_a), (color_b, count_b)| {
        count_b.cmp(count_a).then(color_a.cmp(color_b))
    });
    palette.truncate(255);
    Ok((
        columns,
        palette.into_iter().map(|(color, _)| color).collect(),
    ))
}

pub fn encode_palette_transition(image: &RgbImage) -> Result<Vec<u8>> {
    let (columns, palette) = transition_palette(image)?;
    let indices: BTreeMap<_, _> = palette
        .iter()
        .enumerate()
        .map(|(index, color)| (*color, index as u8))
        .collect();
    let mut result = b"ASW2\0\xf0\0\xf0".to_vec();
    result.extend_from_slice(&(palette.len() as u16).to_be_bytes());
    for color in &palette {
        result.extend_from_slice(&color.to_be_bytes());
    }
    for runs in columns {
        let length_offset = result.len();
        result.extend_from_slice(&[0, 0]);
        for (count, color) in runs {
            result.push(count);
            if let Some(&index) = indices.get(&color) {
                result.push(index);
            } else {
                result.push(255);
                result.extend_from_slice(&color.to_be_bytes());
            }
        }
        let length = (result.len() - length_offset - 2) as u16;
        result[length_offset..length_offset + 2].copy_from_slice(&length.to_be_bytes());
    }
    Ok(result)
}

#[derive(Default)]
struct TransitionBits {
    bytes: Vec<u8>,
    used: u8,
}
impl TransitionBits {
    fn write(&mut self, value: u16, width: u8) {
        for shift in (0..width).rev() {
            if self.used == 0 {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().unwrap() |= (((value >> shift) & 1) as u8) << (7 - self.used);
            self.used = (self.used + 1) % 8;
        }
    }
}

pub fn encode_compact_transition(image: &RgbImage) -> Result<Vec<u8>> {
    let (columns, palette) = transition_palette(image)?;
    let indices: BTreeMap<_, _> = palette
        .iter()
        .enumerate()
        .map(|(index, color)| (*color, index as u16))
        .collect();
    let mut result = b"ASW3\0\xf0\0\xf0".to_vec();
    result.extend_from_slice(&(palette.len() as u16).to_be_bytes());
    for color in &palette {
        result.extend_from_slice(&color.to_be_bytes());
    }
    for column in columns {
        let mut bits = TransitionBits::default();
        for (count, color) in column {
            if count <= 15 {
                bits.write(u16::from(count - 1), 4);
            } else {
                bits.write(15, 4);
                bits.write(u16::from(count), 8);
            }
            let index = indices.get(&color).copied().unwrap_or(255);
            match index {
                0 => bits.write(0, 1),
                1..=16 => {
                    bits.write(2, 2);
                    bits.write(index - 1, 4);
                }
                _ => {
                    bits.write(3, 2);
                    bits.write(index, 8);
                    if index == 255 {
                        bits.write(color, 16);
                    }
                }
            }
        }
        // New bytes start at zero, so only the final byte's unused low bits
        // are padding. Each column starts a fresh MSB-first bit stream.
        result.extend_from_slice(&(bits.bytes.len() as u16).to_be_bytes());
        result.extend_from_slice(&bits.bytes);
    }
    Ok(result)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionDirection {
    FromRight,
    FromLeft,
}
impl TransitionDirection {
    fn header(self) -> &'static str {
        match self {
            Self::FromRight => "from-right",
            Self::FromLeft => "from-left",
        }
    }
}

#[derive(Clone, Copy)]
struct TransitionCapabilities {
    supported: bool,
    max_bytes: usize,
    plain: bool,
    palette: bool,
    compact: bool,
}
impl Default for TransitionCapabilities {
    fn default() -> Self {
        Self {
            supported: false,
            max_bytes: 0,
            plain: true,
            palette: false,
            compact: false,
        }
    }
}

/// Historical exit fixture only. Production SmallTV transitions never use it.
/// Copy exact source pixels without scaling, dimming, or interpolation.
#[cfg(test)]
fn translated_exit_frame(
    previous: &RgbImage,
    step: usize,
    direction: TransitionDirection,
) -> Result<RgbImage> {
    ensure!(previous.dimensions() == (240, 240), "Frame must be 240×240");
    ensure!((1..=3).contains(&step), "Invalid exit frame");
    let offset = [6, 11, 16][step - 1];
    let x = match direction {
        TransitionDirection::FromRight => -offset,
        TransitionDirection::FromLeft => offset,
    };
    let mut frame = RgbImage::from_pixel(240, 240, image::Rgb([14, 16, 15]));
    image::imageops::overlay(&mut frame, previous, x, 0);
    Ok(frame)
}

fn prepared_frame(
    image: &RgbImage,
    capabilities: TransitionCapabilities,
) -> Result<Option<Vec<u8>>> {
    let mut best: Option<Vec<u8>> = None;
    for (supported, encode) in [
        (
            capabilities.plain,
            encode_transition as fn(&RgbImage) -> Result<Vec<u8>>,
        ),
        (capabilities.palette, encode_palette_transition),
        (capabilities.compact, encode_compact_transition),
    ] {
        if supported {
            let data = encode(image)?;
            if data.len() <= capabilities.max_bytes
                && best.as_ref().is_none_or(|old| data.len() < old.len())
            {
                best = Some(data);
            }
        }
    }
    Ok(best)
}

fn quantized_exit_source(previous: &RgbImage, colors: usize) -> RgbImage {
    let sample: Vec<u8> = previous
        .pixels()
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    let quantizer = color_quant::NeuQuant::new(10, colors, &sample);
    let palette = quantizer.color_map_rgb();
    let mut cache = BTreeMap::new();
    RgbImage::from_fn(240, 240, |x, y| {
        let p = previous.get_pixel(x, y);
        *cache.entry(p.0).or_insert_with(|| {
            let index = quantizer.index_of(&[p[0], p[1], p[2], 255]) * 3;
            image::Rgb([palette[index], palette[index + 1], palette[index + 2]])
        })
    })
}

fn prepared_shrink_bundle(
    previous: &RgbImage,
    target: &[u8],
    capabilities: TransitionCapabilities,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>> {
    ensure!(previous.dimensions() == (240, 240), "Frame must be 240×240");
    let limit = max_bytes.min(24576);
    if target.len() > 16384 || limit < 8 + target.len() + 972 {
        return Ok(None);
    }
    let mut old_capabilities = capabilities;
    old_capabilities.max_bytes = (limit - 8 - target.len())
        .min(capabilities.max_bytes)
        .min(16384);
    let mut old = prepared_frame(previous, old_capabilities)?;
    if old.is_none() {
        // Only the transient old source may lose colors. The target bytes are
        // already encoded losslessly and are never passed to the quantizer.
        for colors in [128, 64, 32, 16] {
            old = prepared_frame(&quantized_exit_source(previous, colors), old_capabilities)?;
            if old.is_some() {
                break;
            }
        }
    }
    let Some(old) = old else {
        return Ok(None);
    };
    let mut bundle = Vec::with_capacity(8 + old.len() + target.len());
    bundle.extend_from_slice(b"ASB1");
    bundle.extend_from_slice(&(old.len() as u16).to_be_bytes());
    bundle.extend_from_slice(&(target.len() as u16).to_be_bytes());
    bundle.extend_from_slice(&old);
    bundle.extend_from_slice(target);
    Ok(Some(bundle))
}

/// Historical native-fixture encoder; production transitions use plain ASW only.
/// A single device-local shrink bundle: old source first, lossless target last.
/// Returns None when even the bounded old-only palette fallback cannot fit.
pub fn encode_shrink_transition(
    previous: &RgbImage,
    target: &RgbImage,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>> {
    ensure!(previous.dimensions() == (240, 240), "Frame must be 240×240");
    let capabilities = TransitionCapabilities {
        supported: true,
        max_bytes: 16384,
        plain: true,
        palette: true,
        compact: true,
        ..TransitionCapabilities::default()
    };
    let Some(target) = prepared_frame(target, capabilities)? else {
        return Ok(None);
    };
    prepared_shrink_bundle(previous, &target, capabilities, max_bytes)
}

pub struct StandbyWeatherFrame {
    data: Vec<u8>,
    id: u32,
}
impl StandbyWeatherFrame {
    pub fn new(image: &RgbImage) -> Result<Self> {
        let data = encode_patch(image, Some((0, 152, 240, 240)))?;
        ensure!(
            data.len() <= 12288,
            "Standby weather exceeds the 12 KB limit"
        );
        let digest = Sha256::digest(&data);
        let id = u32::from_be_bytes(digest[..4].try_into().unwrap());
        Ok(Self { data, id })
    }
}

#[derive(Clone, Copy, Default)]
struct StandbyWeatherCache {
    supported: bool,
    id: Option<u32>,
}

pub struct SmallTransport {
    pub base: String,
    root: PathBuf,
    agent: ureq::Agent,
    key: Option<String>,
    previous: Option<RgbImage>,
    next_ping: Instant,
    force_full: bool,
    standby_weather_cache: Cell<StandbyWeatherCache>,
    next_weather_retry: Instant,
    transitions: Cell<TransitionCapabilities>,
    prepared_static: Cell<bool>,
    needs_frame: Cell<bool>,
    next_transition_retry: Instant,
}
impl SmallTransport {
    pub fn new(root: &Path, ip: &str) -> Result<Self> {
        Ok(Self {
            base: format!("http://{}", private_ip(ip)?),
            root: root.into(),
            agent: agent(3.),
            key: None,
            previous: None,
            next_ping: Instant::now(),
            force_full: true,
            standby_weather_cache: Cell::new(StandbyWeatherCache::default()),
            next_weather_retry: Instant::now(),
            transitions: Cell::new(TransitionCapabilities::default()),
            prepared_static: Cell::new(false),
            needs_frame: Cell::new(true),
            next_transition_retry: Instant::now(),
        })
    }
    fn auth_key(&mut self) -> Result<&str> {
        if self.key.is_none() {
            let installed = self.root.join("runtime/native-credentials.json");
            let path = if installed.is_file() {
                installed
            } else {
                self.root.join("firmware/credentials.local.json")
            };
            let data = fs::read(path).map_err(|_| anyhow!("Device key is unavailable"))?;
            let config: Value =
                serde_json::from_slice(&data).map_err(|_| anyhow!("Device key is invalid"))?;
            let key = config["key"]
                .as_str()
                .or(config["api_key"].as_str())
                .unwrap_or("");
            ensure!(
                key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
                "Device key is invalid"
            );
            self.key = Some(key.into());
        }
        Ok(self.key.as_deref().unwrap())
    }
    fn send(&mut self, path: &str, body: &[u8], kind: &str) -> Result<Value> {
        self.send_with_headers(path, body, kind, &[], 2)
    }
    fn send_with_headers(
        &mut self,
        path: &str,
        body: &[u8],
        kind: &str,
        headers: &[(&str, &str)],
        attempts: usize,
    ) -> Result<Value> {
        let key = self.auth_key()?.to_owned();
        let mut output = None;
        // Transitions opt out of retries: an ambiguous ACK
        // must recover with a full target frame, never replay an animation.
        for attempt in 0..attempts {
            let mut request = self
                .agent
                .post(&format!("{}{path}", self.base))
                .set("X-AgentScreen-Key", &key)
                .set("Content-Type", kind);
            for &(name, value) in headers {
                request = request.set(name, value);
            }
            if path == "/api/heartbeat" {
                let now = chrono::Local::now();
                request = request
                    .set("X-AgentScreen-Time", &now.timestamp().to_string())
                    .set(
                        "X-AgentScreen-UTC-Offset",
                        &now.offset().local_minus_utc().to_string(),
                    );
            }
            let r = request.send_bytes(body);
            match r {
                Ok(r) => {
                    output = Some(r);
                    break;
                }
                Err(ureq::Error::Transport(_)) if attempt + 1 < attempts => continue,
                Err(e) => return Err(network_error(e)),
            }
        }
        let data = response_bytes(
            output.ok_or_else(|| anyhow!("Device connection interrupted"))?,
            4096,
        )?;
        let value: Value =
            serde_json::from_slice(&data).map_err(|_| anyhow!("Device returned invalid JSON"))?;
        ensure!(value.is_object(), "Device returned invalid JSON");
        Ok(value)
    }
    fn observe_standby_weather(&self, value: &Value, full_status: bool) {
        let mut cache = self.standby_weather_cache.get();
        if full_status || value["standby_weather_supported"].is_boolean() {
            cache.supported = value["standby_weather_supported"] == true;
        }
        if !cache.supported || value["standby_weather_cached"] == false {
            cache.id = None;
        } else if full_status
            || value["standby_weather_cached"].is_boolean()
            || value.get("standby_weather_id").is_some()
        {
            cache.id = value["standby_weather_id"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok());
        }
        self.standby_weather_cache.set(cache);
    }
    pub fn standby_weather_supported(&self) -> bool {
        self.standby_weather_cache.get().supported
    }
    fn observe_transitions(&self, value: &Value, full_status: bool) {
        let mut capabilities = self.transitions.get();
        if full_status || value.get("prepared_static_supported").is_some() {
            self.prepared_static
                .set(value["prepared_static_supported"] == true);
        }
        if full_status || value["transition_supported"].is_boolean() {
            capabilities.supported = value["transition_supported"] == true;
        }
        if full_status || value.get("transition_max_bytes").is_some() {
            capabilities.max_bytes = value["transition_max_bytes"]
                .as_u64()
                .unwrap_or(0)
                .min(16384) as usize;
        }
        if full_status || value.get("transition_formats").is_some() {
            let formats = value["transition_formats"].as_array();
            capabilities.plain =
                formats.is_none_or(|formats| formats.iter().any(|format| format == "ASW1"));
            capabilities.palette =
                formats.is_some_and(|formats| formats.iter().any(|format| format == "ASW2"));
            capabilities.compact =
                formats.is_some_and(|formats| formats.iter().any(|format| format == "ASW3"));
        }
        self.transitions.set(capabilities);
        if value["needs_frame"] == true {
            // Once recovery is requested, only our complete frame ACK makes
            // the previous pixels trustworthy again.
            self.needs_frame.set(true);
        }
    }
    pub fn transitions_supported(&self) -> bool {
        let capabilities = self.transitions.get();
        capabilities.supported
            && (capabilities.plain || capabilities.palette || capabilities.compact)
            && capabilities.max_bytes
                >= if capabilities.palette || capabilities.compact {
                    972
                } else {
                    1208
                }
    }
    pub fn state(&self) -> Result<Value> {
        let r = self
            .agent
            .get(&format!("{}/api/status", self.base))
            .call()
            .map_err(network_error)?;
        let v: Value = serde_json::from_slice(&response_bytes(r, 4096)?)
            .map_err(|_| anyhow!("Device returned invalid JSON"))?;
        ensure!(
            v["product"] == "AgentScreen" && v["v"].as_u64() == Some(1),
            "Not Agent Screen firmware"
        );
        self.observe_standby_weather(&v, true);
        self.observe_transitions(&v, true);
        Ok(v)
    }
    pub fn set_brightness(&mut self, value: u8) -> Result<Value> {
        ensure!(value > 0, "Brightness must be 1–255");
        let r = self.send(
            "/api/settings",
            &serde_json::to_vec(&json!({"brightness":value}))?,
            "application/json",
        )?;
        ensure!(
            r["ok"] != false && self.state()?["brightness"].as_u64() == Some(value as u64),
            "Device did not confirm brightness"
        );
        Ok(r)
    }
    pub fn heartbeat(&mut self) -> Result<Value> {
        let r = self.send("/api/heartbeat", b"{}", "application/json")?;
        self.observe_standby_weather(&r, false);
        self.observe_transitions(&r, false);
        if r["needs_frame"] == true {
            self.force_full = true
        }
        self.next_ping = Instant::now() + Duration::from_secs(4);
        Ok(r)
    }
    pub fn heartbeat_if_due(&mut self) -> Result<()> {
        if Instant::now() >= self.next_ping {
            self.heartbeat()?;
        }
        Ok(())
    }
    pub fn force_full(&mut self) {
        self.force_full = true
    }
    pub fn frame_patch(&mut self, image: &RgbImage, rect: Option<Rect>) -> Result<Value> {
        let data = encode_patch(image, rect)?;
        self.send_frame_data("/api/frame", &data, &[], 2)
    }
    fn send_frame_data(
        &mut self,
        path: &str,
        data: &[u8],
        headers: &[(&str, &str)],
        attempts: usize,
    ) -> Result<Value> {
        let boundary = "AgentScreenRustFrame";
        let mut body=format!("--{boundary}\r\nContent-Disposition: form-data; name=\"frame\"; filename=\"frame.rle\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let r = self.send_with_headers(
            path,
            &body,
            &format!("multipart/form-data; boundary={boundary}"),
            headers,
            attempts,
        )?;
        ensure!(r["ok"] == true, "Frame was not accepted");
        Ok(r)
    }
    pub fn standby_weather(&mut self, frame: &StandbyWeatherFrame) -> Result<bool> {
        let cache = self.standby_weather_cache.get();
        if !cache.supported
            || cache.id == Some(frame.id)
            || Instant::now() < self.next_weather_retry
        {
            return Ok(false);
        }
        // Cache failures must not turn a fast foreground animation into repeated uploads.
        self.next_weather_retry = Instant::now() + Duration::from_secs(30);
        let r = self.send_frame_data(
            "/api/standby-weather",
            &frame.data,
            &[("X-AgentScreen-Weather-Id", &frame.id.to_string())],
            2,
        )?;
        ensure!(
            r["standby_weather_id"].as_u64() == Some(frame.id as u64),
            "Standby weather cache was not confirmed"
        );
        self.standby_weather_cache.set(StandbyWeatherCache {
            supported: true,
            id: Some(frame.id),
        });
        self.next_weather_retry = Instant::now();
        Ok(true)
    }
    pub fn frame(&mut self, image: &RgbImage) -> Result<Value> {
        self.frame_with_transition(image, None)
    }
    /// Opt-in for continuous idle animation only. Page changes retain the usual
    /// wipe; an already confirmed page may use a smaller lossless static packet.
    pub fn frame_idle(
        &mut self,
        image: &RgbImage,
        direction: Option<TransitionDirection>,
    ) -> Result<Value> {
        if direction.is_some() {
            return self.frame_with_transition(image, direction);
        }
        let result = (|| {
            self.heartbeat_if_due()?;
            if !self.force_full
                && !self.needs_frame.get()
                && self.previous.is_some()
                && self.prepared_static.get()
                && self.transitions_supported()
                && Instant::now() >= self.next_transition_retry
            {
                let boxes = changed_rectangles(image, self.previous.as_ref().unwrap(), 4)?;
                if !boxes.is_empty() {
                    let mut patch_bytes = 0usize;
                    for rect in &boxes {
                        patch_bytes += encode_patch(image, Some(*rect))?.len();
                    }
                    if let Some(data) = prepared_frame(image, self.transitions.get())?
                        .filter(|data| data.len() < patch_bytes)
                    {
                        // Static playback has no animation delay, but a missing
                        // ACK still leaves the physical pixels uncertain. Never
                        // replay it; recover with a full ASR2 frame and cooldown.
                        self.next_transition_retry = Instant::now() + Duration::from_secs(30);
                        let ack = self.send_frame_data(
                            "/api/transition",
                            &data,
                            &[("X-AgentScreen-Transition", "static")],
                            1,
                        )?;
                        ensure!(
                            ack["frame_id"].as_u64().is_some(),
                            "Static frame was not confirmed"
                        );
                        self.previous = Some(image.clone());
                        self.force_full = false;
                        self.needs_frame.set(false);
                        self.next_transition_retry = Instant::now();
                        return Ok(json!({"ok":true,"patches":1,"transition":false,
                            "prepared_static":true,"frame_id":ack["frame_id"]}));
                    }
                }
            }
            self.frame_with_transition(image, None)
        })();
        if result.is_err() {
            self.force_full = true;
        }
        result
    }
    pub fn frame_with_transition(
        &mut self,
        image: &RgbImage,
        direction: Option<TransitionDirection>,
    ) -> Result<Value> {
        let result = (|| {
            self.heartbeat_if_due()?;
            let full = self.force_full || self.needs_frame.get() || self.previous.is_none();
            let boxes = if full {
                vec![(0, 0, 240, 240)]
            } else {
                changed_rectangles(image, self.previous.as_ref().unwrap(), 4)?
            };
            if let Some(direction) = direction.filter(|_| {
                !full
                    && !boxes.is_empty()
                    && self.transitions_supported()
                    && Instant::now() >= self.next_transition_retry
            }) {
                let capabilities = self.transitions.get();
                if let Some(data) = prepared_frame(image, capabilities)? {
                    // Validate the complete lossless target before changing the
                    // page. Every firmware uses one plain wipe request; exit
                    // capabilities never add shrink or host animation frames.
                    self.next_transition_retry = Instant::now() + Duration::from_secs(30);
                    let result = self.send_frame_data(
                        "/api/transition",
                        &data,
                        &[("X-AgentScreen-Transition", direction.header())],
                        1,
                    )?;
                    ensure!(
                        result["frame_id"].as_u64().is_some(),
                        "Transition frame was not confirmed"
                    );
                    self.previous = Some(image.clone());
                    self.force_full = false;
                    self.needs_frame.set(false);
                    self.next_transition_retry = Instant::now();
                    return Ok(
                        json!({"ok":true,"patches":1,"transition":true,"frame_id":result["frame_id"]}),
                    );
                }
            }
            for rect in &boxes {
                self.frame_patch(image, Some(*rect))?;
            }
            self.previous = Some(image.clone());
            self.force_full = false;
            self.needs_frame.set(false);
            Ok(json!({"ok":true,"patches":boxes.len(),"transition":false}))
        })();
        if result.is_err() {
            self.force_full = true;
        }
        result
    }
    pub fn configure_wifi(&mut self, ssid: &str, password: &str) -> Result<Value> {
        ensure!(
            !ssid.contains('\0') && (1..=32).contains(&ssid.len()),
            "Wi-Fi 名称需要 1–32 字节"
        );
        ensure!(
            !password.contains('\0') && password.len() <= 64,
            "Wi-Fi 密码格式无效"
        );
        let body = format!(
            "ssid={}&password={}",
            stock::percent_encode(ssid, false),
            stock::percent_encode(password, false)
        );
        let key = self.auth_key()?.to_owned();
        let r = self
            .agent
            .post(&format!("{}/wifi", self.base))
            .set("X-AgentScreen-Key", &key)
            .set("Content-Type", "application/x-www-form-urlencoded")
            .send_bytes(body.as_bytes())
            .map_err(network_error)?;
        ensure!(
            response_bytes(r, 4096)? == "连接中。成功后设备会显示网络地址。".as_bytes(),
            "无法确认小屏是否收到 Wi-Fi 配置"
        );
        Ok(json!({"ok":true,"status":"submitted","connected":false}))
    }
    pub fn restore(&mut self) -> Result<Value> {
        self.previous = None;
        self.force_full = true;
        Ok(json!({"ok":true,"stopped":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};

    struct HttpRequest {
        path: String,
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
    }

    fn read_request(stream: &mut TcpStream) -> HttpRequest {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
        }
        let header = String::from_utf8(header).unwrap();
        let mut lines = header.lines();
        let path = lines.next().unwrap().split_whitespace().nth(1).unwrap();
        let headers: BTreeMap<String, String> = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        let mut body = vec![
            0;
            headers
                .get("content-length")
                .map(|length| length.parse::<usize>().unwrap())
                .unwrap_or(0)
        ];
        stream.read_exact(&mut body).unwrap();
        HttpRequest {
            path: path.to_owned(),
            headers,
            body,
        }
    }

    fn reply_json(stream: &mut TcpStream, reply: &Value) {
        let bytes = serde_json::to_vec(reply).unwrap();
        write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
        stream.write_all(&bytes).unwrap();
    }

    enum SmallReply {
        Json(Value),
        HttpError(u16, Vec<u8>),
        DisconnectAfter(Duration),
    }

    fn mock_small(
        replies: Vec<SmallReply>,
    ) -> (SmallTransport, std::thread::JoinHandle<Vec<HttpRequest>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                seen.push(read_request(&mut stream));
                match reply {
                    SmallReply::Json(value) => reply_json(&mut stream, &value),
                    SmallReply::HttpError(code, bytes) => {
                        write!(stream,"HTTP/1.1 {code} Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).unwrap();
                        stream.write_all(&bytes).unwrap();
                    }
                    SmallReply::DisconnectAfter(delay) => std::thread::sleep(delay),
                }
            }
            seen
        });
        let mut device = SmallTransport::new(Path::new("unused-test-root"), "127.0.0.1").unwrap();
        device.base = format!("http://{address}");
        device.key = Some("ab".repeat(32));
        (device, server)
    }

    fn transition_status(needs_frame: bool) -> Value {
        json!({"product":"AgentScreen","v":1,"transition_supported":true,
            "transition_max_bytes":16384,"transition_duration_ms":320,"needs_frame":needs_frame})
    }

    fn host_exit_status() -> Value {
        let mut status = transition_status(false);
        status["transition_exit"] = json!("host-scale");
        status["prepared_static_supported"] = json!(true);
        status
    }

    fn shrink_status(max_bytes: usize) -> Value {
        let mut status = host_exit_status();
        status["transition_formats"] = json!(["ASW1", "ASW2", "ASW3"]);
        status["transition_exit"] = json!("device-shrink");
        status["device_shrink_supported"] = json!(true);
        status["device_shrink_max_bytes"] = json!(max_bytes);
        status
    }
    fn all_transition_formats() -> TransitionCapabilities {
        TransitionCapabilities {
            supported: true,
            max_bytes: 16384,
            plain: true,
            palette: true,
            compact: true,
            ..TransitionCapabilities::default()
        }
    }
    fn idle_static_status() -> Value {
        let mut status = transition_status(false);
        status["transition_formats"] = json!(["ASW1", "ASW2", "ASW3"]);
        status["prepared_static_supported"] = json!(true);
        status
    }

    fn idle_static_stripes(phase: u32) -> RgbImage {
        // Every pixel differs from black. Column encoding is compact while a
        // row-major ASR2 frame changes color thirty times on each of 240 rows.
        RgbImage::from_fn(240, 240, |x, _| {
            if (x / 8 + phase) % 2 == 0 {
                Rgb([248, 32, 16])
            } else {
                Rgb([16, 64, 248])
            }
        })
    }

    #[test]
    fn idle_static_uses_the_smallest_lossless_packet_after_heartbeat_and_then_deduplicates() {
        let old = RgbImage::new(240, 240);
        let target = idle_static_stripes(0);
        let expected = prepared_frame(&target, all_transition_formats())
            .unwrap()
            .unwrap();
        let patches = changed_rectangles(&target, &old, 4).unwrap();
        let patch_bytes: usize = patches
            .iter()
            .map(|rect| encode_patch(&target, Some(*rect)).unwrap().len())
            .sum();
        assert!(expected.len() <= 16384 && expected.len() < patch_bytes);
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(idle_static_status()),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true})), // Partial heartbeat keeps capabilities.
            SmallReply::Json(json!({"ok":true,"frame_id":2})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        device.state().unwrap();
        device.frame(&old).unwrap();
        device.next_ping = Instant::now();
        let result = device.frame_idle(&target, None).unwrap();
        assert_eq!(result["transition"], false);
        assert_eq!(result["prepared_static"], true);
        assert_eq!(result["frame_id"], 2);
        assert_eq!(device.previous.as_ref(), Some(&target));
        assert!(!device.force_full && !device.needs_frame.get());
        assert!(device.next_transition_retry <= Instant::now());
        let repeated = device.frame_idle(&target, None).unwrap();
        assert_eq!(repeated["patches"], 0);
        assert_ne!(repeated["prepared_static"], true);
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[2].path, "/api/heartbeat");
        assert_eq!(seen[3].path, "/api/transition");
        assert_eq!(seen[3].headers["x-agentscreen-transition"], "static");
        assert_eq!(frame_payload(&seen[3]), expected);
    }

    #[test]
    fn idle_static_keeps_tiny_patches_ordinary_frames_and_explicit_wipe_directions() {
        for mode in ["tiny", "ordinary-frame", "left", "right"] {
            let old = RgbImage::new(240, 240);
            let mut target = idle_static_stripes(0);
            if mode == "tiny" {
                target = old.clone();
                target.put_pixel(12, 17, Rgb([248, 32, 16]));
                assert!(
                    encode_patch(&target, Some((12, 17, 13, 18))).unwrap().len()
                        < prepared_frame(&target, all_transition_formats())
                            .unwrap()
                            .unwrap()
                            .len()
                );
            }
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(idle_static_status()),
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true,"frame_id":2})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            device.frame(&old).unwrap();
            let result = match mode {
                "ordinary-frame" => device.frame(&target).unwrap(),
                "left" => device
                    .frame_idle(&target, Some(TransitionDirection::FromLeft))
                    .unwrap(),
                "right" => device
                    .frame_idle(&target, Some(TransitionDirection::FromRight))
                    .unwrap(),
                _ => device.frame_idle(&target, None).unwrap(),
            };
            assert_ne!(result["prepared_static"], true, "mode={mode}");
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 3, "mode={mode}");
            if matches!(mode, "left" | "right") {
                assert_eq!(result["transition"], true);
                assert_eq!(seen[2].path, "/api/transition");
                assert_eq!(
                    seen[2].headers["x-agentscreen-transition"],
                    if mode == "left" {
                        "from-left"
                    } else {
                        "from-right"
                    }
                );
                assert_eq!(
                    frame_payload(&seen[2]),
                    prepared_frame(&target, all_transition_formats())
                        .unwrap()
                        .unwrap()
                );
            } else {
                assert_eq!(result["transition"], false);
                assert_eq!(seen[2].path, "/api/frame");
                assert!(!seen[2].headers.contains_key("x-agentscreen-transition"));
                let expected = encode_patch(
                    &target,
                    if mode == "tiny" {
                        Some((12, 17, 13, 18))
                    } else {
                        None
                    },
                )
                .unwrap();
                assert_eq!(frame_payload(&seen[2]), expected);
            }
        }
    }

    #[test]
    fn idle_static_unknown_capability_oversize_recovery_and_cooldown_use_asr2() {
        let old = RgbImage::new(240, 240);
        let target = idle_static_stripes(0);
        let encoded_size = prepared_frame(&target, all_transition_formats())
            .unwrap()
            .unwrap()
            .len();
        for condition in [
            "unknown",
            "false",
            "malformed",
            "unsupported",
            "oversize",
            "force-full",
            "needs-frame",
            "no-previous",
            "cooldown",
        ] {
            let mut status = idle_static_status();
            match condition {
                "unknown" => {
                    status
                        .as_object_mut()
                        .unwrap()
                        .remove("prepared_static_supported");
                }
                "false" => status["prepared_static_supported"] = json!(false),
                "malformed" => status["prepared_static_supported"] = json!("true"),
                "unsupported" => status["transition_supported"] = json!(false),
                "oversize" => status["transition_max_bytes"] = json!(encoded_size - 1),
                _ => {}
            }
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(status),
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            device.frame(&old).unwrap();
            match condition {
                "force-full" => device.force_full(),
                "needs-frame" => device.needs_frame.set(true),
                "no-previous" => device.previous = None,
                "cooldown" => {
                    device.next_transition_retry = Instant::now() + Duration::from_secs(30)
                }
                _ => {}
            }
            let result = device.frame_idle(&target, None).unwrap();
            assert_eq!(result["transition"], false, "condition={condition}");
            assert_ne!(result["prepared_static"], true, "condition={condition}");
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 3, "condition={condition}");
            assert_eq!(seen[2].path, "/api/frame", "condition={condition}");
            assert!(!seen[2].headers.contains_key("x-agentscreen-transition"));
            assert_eq!(
                frame_payload(&seen[2]),
                encode_patch(&target, None).unwrap()
            );
        }
    }

    #[test]
    fn idle_static_uncertain_ack_never_replays_and_keeps_full_recovery_and_cooldown() {
        for failure in [
            "missing-id",
            "false-ok",
            "string-id",
            "fraction-id",
            "http503",
            "disconnect",
        ] {
            let rejection = match failure {
                "missing-id" => SmallReply::Json(json!({"ok":true})),
                "false-ok" => SmallReply::Json(json!({"ok":false,"frame_id":2})),
                "string-id" => SmallReply::Json(json!({"ok":true,"frame_id":"2"})),
                "fraction-id" => SmallReply::Json(json!({"ok":true,"frame_id":2.5})),
                "http503" => {
                    SmallReply::HttpError(503, br#"{"error":"transition_memory"}"#.to_vec())
                }
                _ => SmallReply::DisconnectAfter(Duration::ZERO),
            };
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(idle_static_status()),
                SmallReply::Json(json!({"ok":true})),
                rejection,
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            let old = RgbImage::new(240, 240);
            let target = idle_static_stripes(0);
            let later = idle_static_stripes(1);
            device.frame(&old).unwrap();
            assert!(
                device.frame_idle(&target, None).is_err(),
                "failure={failure}"
            );
            assert_eq!(device.previous.as_ref(), Some(&old), "failure={failure}");
            assert!(device.force_full && device.next_transition_retry > Instant::now());
            let recovered = device.frame_idle(&target, None).unwrap();
            assert_ne!(recovered["prepared_static"], true);
            assert_eq!(device.previous.as_ref(), Some(&target));
            assert!(!device.force_full && !device.needs_frame.get());
            assert!(device.next_transition_retry > Instant::now());
            let cooled_down = device.frame_idle(&later, None).unwrap();
            assert_ne!(cooled_down["prepared_static"], true);
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 5, "failure={failure}");
            assert_eq!(seen[2].path, "/api/transition");
            assert_eq!(seen[2].headers["x-agentscreen-transition"], "static");
            assert!(seen[3..].iter().all(|request| request.path == "/api/frame"
                && !request.headers.contains_key("x-agentscreen-transition")));
            assert_eq!(
                frame_payload(&seen[3]),
                encode_patch(&target, None).unwrap()
            );
            assert_eq!(frame_payload(&seen[4]), encode_patch(&later, None).unwrap());
        }
    }

    #[test]
    fn idle_static_capability_survives_partial_heartbeat_but_full_missing_status_resets_it() {
        let mut missing = idle_static_status();
        missing
            .as_object_mut()
            .unwrap()
            .remove("prepared_static_supported");
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(idle_static_status()),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true,"frame_id":2})),
            SmallReply::Json(missing),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true,"prepared_static_supported":true})),
            SmallReply::Json(json!({"ok":true,"frame_id":4})),
            SmallReply::Json(json!({"ok":true,"prepared_static_supported":false})),
            SmallReply::Json(json!({"ok":true})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        device.state().unwrap();
        device.frame(&RgbImage::new(240, 240)).unwrap();
        let first = idle_static_stripes(0);
        let second = idle_static_stripes(1);
        device.heartbeat().unwrap();
        assert_eq!(
            device.frame_idle(&first, None).unwrap()["prepared_static"],
            true
        );
        device.state().unwrap();
        assert_ne!(
            device.frame_idle(&second, None).unwrap()["prepared_static"],
            true
        );
        device.heartbeat().unwrap();
        assert_eq!(
            device.frame_idle(&first, None).unwrap()["prepared_static"],
            true
        );
        device.heartbeat().unwrap();
        assert_ne!(
            device.frame_idle(&second, None).unwrap()["prepared_static"],
            true
        );
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 10);
        assert_eq!(seen[3].path, "/api/transition");
        assert_eq!(seen[7].path, "/api/transition");
        assert_eq!(seen[3].headers["x-agentscreen-transition"], "static");
        assert_eq!(seen[7].headers["x-agentscreen-transition"], "static");
        assert_eq!(seen[5].path, "/api/frame");
        assert_eq!(seen[9].path, "/api/frame");
    }

    #[test]
    fn idle_static_due_heartbeat_recovery_request_preempts_the_compressed_candidate() {
        let mut recovery = idle_static_status();
        recovery["needs_frame"] = json!(true);
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(idle_static_status()),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(recovery),
            SmallReply::Json(json!({"ok":true})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        device.state().unwrap();
        device.frame(&RgbImage::new(240, 240)).unwrap();
        device.next_ping = Instant::now();
        let target = idle_static_stripes(0);
        let result = device.frame_idle(&target, None).unwrap();
        assert_eq!(result["transition"], false);
        assert_ne!(result["prepared_static"], true);
        assert_eq!(device.previous.as_ref(), Some(&target));
        assert!(!device.force_full && !device.needs_frame.get());
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[2].path, "/api/heartbeat");
        assert_eq!(seen[3].path, "/api/frame");
        assert!(!seen[3].headers.contains_key("x-agentscreen-transition"));
        assert_eq!(
            frame_payload(&seen[3]),
            encode_patch(&target, None).unwrap()
        );
    }

    fn bundle_parts(bundle: &[u8]) -> (&[u8], &[u8]) {
        assert_eq!(&bundle[..4], b"ASB1");
        let old = u16::from_be_bytes(bundle[4..6].try_into().unwrap()) as usize;
        let target = u16::from_be_bytes(bundle[6..8].try_into().unwrap()) as usize;
        assert!(old <= 16384 && target <= 16384);
        assert_eq!(8 + old + target, bundle.len());
        (&bundle[8..8 + old], &bundle[8 + old..])
    }
    fn frame_payload(request: &HttpRequest) -> &[u8] {
        let start = request
            .body
            .windows(4)
            .position(|s| s == b"\r\n\r\n")
            .unwrap()
            + 4;
        let suffix = b"\r\n--AgentScreenRustFrame--\r\n";
        assert!(request.body.ends_with(suffix));
        &request.body[start..request.body.len() - suffix.len()]
    }
    #[test]
    fn plain_transition_http_rejections_never_replay_even_with_memory_feedback() {
        let old = RgbImage::new(240, 240);
        let target = RgbImage::from_pixel(240, 240, Rgb([0, 0, 255]));
        let attempted = encode_shrink_transition(&old, &target, 24576)
            .unwrap()
            .unwrap()
            .len();
        let mut failures: Vec<_> = [
            json!({"error":"transition_memory", "device_shrink_max_bytes":0}),
            json!({"error":"transition_memory"}),
            json!({"error":"other", "device_shrink_max_bytes":0}),
            json!({"error":"transition_memory", "device_shrink_max_bytes":"0"}),
            json!({"error":"transition_memory", "device_shrink_max_bytes":0.5}),
            json!({"error":"transition_memory", "device_shrink_max_bytes":-1}),
            json!({"error":"transition_memory", "device_shrink_max_bytes":24577}),
            json!({"error":"transition_memory", "device_shrink_max_bytes":attempted}),
            json!({"error":"transition_memory", "device_shrink_max_bytes":attempted+1}),
        ]
        .iter()
        .map(|value| SmallReply::HttpError(503, serde_json::to_vec(value).unwrap()))
        .collect();
        failures.push(SmallReply::HttpError(
            503,
            b"{\"error\":\"transition_memory\"".to_vec(),
        ));
        let mut oversized =
            serde_json::to_vec(&json!({"error":"transition_memory", "device_shrink_max_bytes":0}))
                .unwrap();
        oversized.resize(4097, b' ');
        failures.push(SmallReply::HttpError(503, oversized));
        for status in [409, 500] {
            failures.push(SmallReply::HttpError(
                status,
                serde_json::to_vec(
                    &json!({"error":"transition_memory", "device_shrink_max_bytes":0}),
                )
                .unwrap(),
            ));
        }
        for failure in failures {
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(shrink_status(24576)),
                SmallReply::Json(json!({"ok":true})),
                failure,
                SmallReply::Json(json!({"ok":true})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            device.frame(&old).unwrap();
            assert!(device
                .frame_with_transition(&target, Some(TransitionDirection::FromLeft))
                .is_err());
            assert_eq!(device.previous.as_ref(), Some(&old));
            assert!(device.force_full);
            assert!(device.next_transition_retry > Instant::now());
            assert_eq!(
                device
                    .frame_with_transition(&target, Some(TransitionDirection::FromLeft))
                    .unwrap()["transition"],
                false
            );
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 4);
            assert_eq!(seen[3].path, "/api/frame");
            assert_eq!(
                frame_payload(&seen[3]),
                encode_patch(&target, None).unwrap()
            );
        }
    }
    #[test]
    fn shrink_bundle_has_exact_lengths_and_a_lossless_target() {
        let old = RgbImage::new(240, 240);
        let target = RgbImage::from_fn(240, 240, |x, y| {
            Rgb([((x / 60) * 80) as u8, ((y / 10) * 10) as u8, 200])
        });
        let bundle = encode_shrink_transition(&old, &target, usize::MAX)
            .unwrap()
            .unwrap();
        assert!(bundle.len() <= 24576);
        let (source, data) = bundle_parts(&bundle);
        assert_eq!(
            source,
            prepared_frame(&old, all_transition_formats())
                .unwrap()
                .unwrap()
        );
        assert_eq!(
            data,
            prepared_frame(&target, all_transition_formats())
                .unwrap()
                .unwrap()
        );
        assert_eq!(&data[..4], b"ASW3");
        assert!(decode_compact_transition(data)
            .unwrap()
            .iter()
            .zip(target.pixels())
            .all(|(a, b)| *a == rgb565(b)));
        assert!(encode_shrink_transition(&old, &target, bundle.len() - 1)
            .unwrap()
            .is_none());
        assert!(encode_shrink_transition(&RgbImage::new(239, 240), &target, 24576).is_err());
    }
    #[test]
    fn shrink_budget_quantizes_only_old_pixels_and_never_changes_the_target() {
        let old = RgbImage::from_fn(240, 240, |x, y| {
            Rgb([x as u8, ((y / 30) * 31) as u8, (x / 2 + y / 30) as u8])
        });
        let target = RgbImage::from_pixel(240, 240, Rgb([17, 91, 203]));
        let cap = all_transition_formats();
        let old_full = prepared_frame(&old, cap).unwrap().unwrap();
        let target_data = prepared_frame(&target, cap).unwrap().unwrap();
        let alternatives: Vec<_> = [128, 64]
            .iter()
            .map(|n| {
                prepared_frame(&quantized_exit_source(&old, *n), cap)
                    .unwrap()
                    .unwrap()
            })
            .collect();
        let smallest = alternatives.iter().map(Vec::len).min().unwrap();
        assert!(smallest < old_full.len());
        let limit = 8 + target_data.len() + smallest;
        let bundle = encode_shrink_transition(&old, &target, limit)
            .unwrap()
            .unwrap();
        assert!(bundle.len() <= limit);
        let (source, target_encoded) = bundle_parts(&bundle);
        assert_ne!(source, old_full);
        assert!(alternatives.iter().any(|candidate| candidate == source));
        assert_eq!(target_encoded, target_data);
        assert!(
            encode_shrink_transition(&old, &target, 8 + target_data.len() + 971)
                .unwrap()
                .is_none()
        );
        let noisy = RgbImage::from_fn(240, 240, |x, y| {
            Rgb([
                (x * 17 + y * 3) as u8,
                (x + y * 23) as u8,
                (x * 11 + y) as u8,
            ])
        });
        assert!(encode_shrink_transition(&old, &noisy, 24576)
            .unwrap()
            .is_none());
    }
    #[test]
    fn shrink_20920_admission_uses_32_or_16_colors_only_when_larger_palettes_cannot_fit() {
        let pattern = |period| {
            RgbImage::from_fn(240, 240, |x, y| {
                Rgb([
                    x as u8,
                    ((y / period) * 31) as u8,
                    (x / 2 + y / period) as u8,
                ])
            })
        };
        let old = pattern(15);
        let cap = all_transition_formats();
        let old_lossless = prepared_frame(&old, cap).unwrap().unwrap();
        for (target_period, needed_colors) in [(12, 32), (11, 16)] {
            let target = pattern(target_period);
            let exact_target = prepared_frame(&target, cap).unwrap().unwrap();
            let limit = 20920;
            assert!(8 + old_lossless.len() + exact_target.len() > limit);
            for larger in [128, 64, 32].into_iter().filter(|n| *n > needed_colors) {
                let encoded = prepared_frame(&quantized_exit_source(&old, larger), cap)
                    .unwrap()
                    .unwrap();
                assert!(8 + encoded.len() + exact_target.len() > limit);
            }
            let expected_old = prepared_frame(&quantized_exit_source(&old, needed_colors), cap)
                .unwrap()
                .unwrap();
            let bundle = encode_shrink_transition(&old, &target, limit)
                .unwrap()
                .unwrap();
            let (source, encoded_target) = bundle_parts(&bundle);
            assert!(bundle.len() <= limit);
            assert_eq!(source, expected_old);
            assert_eq!(encoded_target, exact_target);
        }
    }
    #[test]
    fn transition_sends_one_plain_target_in_both_directions_despite_all_exit_capabilities() {
        for status in [host_exit_status(), shrink_status(24576), shrink_status(0)] {
            for direction in [
                TransitionDirection::FromLeft,
                TransitionDirection::FromRight,
            ] {
                let (mut device, server) = mock_small(vec![
                    SmallReply::Json(status.clone()),
                    SmallReply::Json(json!({"ok":true})),
                    SmallReply::Json(json!({"ok":true,"frame_id":2})),
                ]);
                device.next_ping = Instant::now() + Duration::from_secs(60);
                device.state().unwrap();
                let old = RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]));
                let target = RgbImage::from_pixel(240, 240, Rgb([0, 0, 255]));
                device.frame(&old).unwrap();
                let exact_target = prepared_frame(&target, device.transitions.get())
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    device
                        .frame_with_transition(&target, Some(direction))
                        .unwrap()["transition"],
                    true
                );
                assert_eq!(device.previous.as_ref(), Some(&target));
                let seen = server.join().unwrap();
                assert_eq!(seen.len(), 3);
                assert_eq!(seen[1].path, "/api/frame");
                assert_eq!(seen[2].path, "/api/transition");
                assert_eq!(
                    seen[2].headers["x-agentscreen-transition"],
                    direction.header()
                );
                assert_eq!(frame_payload(&seen[2]), exact_target);
                assert!(frame_payload(&seen[2]).starts_with(b"ASW"));
            }
        }
    }
    #[test]
    fn shrink_memory_limits_cannot_block_a_plain_transition() {
        let mut status = shrink_status(1900);
        // An old exit hint in a partial capability cache must not re-enable
        // three host requests once device-local shrinking is advertised.
        status["transition_exit"] = json!("host-scale");
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(status),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true,"frame_id":2})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        device.state().unwrap();
        device.frame(&RgbImage::new(240, 240)).unwrap();
        let target = RgbImage::from_pixel(240, 240, Rgb([0, 0, 255]));
        assert_eq!(
            device
                .frame_with_transition(&target, Some(TransitionDirection::FromRight))
                .unwrap()["transition"],
            true
        );
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[2].headers["x-agentscreen-transition"], "from-right");
        assert!(!seen[2].body.windows(4).any(|s| s == b"ASB1"));
        let expected = prepared_frame(&target, all_transition_formats())
            .unwrap()
            .unwrap();
        let start = seen[2]
            .body
            .windows(4)
            .position(|s| s == &expected[..4])
            .unwrap();
        assert_eq!(&seen[2].body[start..start + expected.len()], expected);
    }
    #[test]
    fn plain_transition_uncertain_ack_preserves_previous_and_requires_full_recovery() {
        for lost in [true, false] {
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(shrink_status(24576)),
                SmallReply::Json(json!({"ok":true})),
                if lost {
                    SmallReply::DisconnectAfter(Duration::ZERO)
                } else {
                    SmallReply::Json(json!({"ok":true}))
                },
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            let old = RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]));
            let target = RgbImage::from_pixel(240, 240, Rgb([0, 0, 255]));
            device.frame(&old).unwrap();
            assert!(device
                .frame_with_transition(&target, Some(TransitionDirection::FromLeft))
                .is_err());
            assert_eq!(device.previous.as_ref(), Some(&old));
            assert!(device.force_full);
            assert_eq!(
                device
                    .frame_with_transition(&target, Some(TransitionDirection::FromLeft))
                    .unwrap()["transition"],
                false
            );
            assert_eq!(
                device
                    .frame_with_transition(&old, Some(TransitionDirection::FromRight))
                    .unwrap()["transition"],
                false
            );
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 5);
            assert_eq!(seen[2].headers["x-agentscreen-transition"], "from-left");
            assert!(seen[3..].iter().all(|r| r.path == "/api/frame"));
            let expected = encode_patch(&target, None).unwrap();
            let start = seen[3].body.windows(4).position(|s| s == b"ASR2").unwrap();
            assert_eq!(&seen[3].body[start..start + expected.len()], expected);
        }
    }
    #[test]
    #[ignore = "exports public device-local shrink fixtures and actual production budgets"]
    fn export_device_shrink_review() {
        let dir = Path::new("/private/tmp/agent-screen-local-shrink-review");
        fs::create_dir_all(dir).unwrap();
        let public = Path::new("/private/tmp/agent-screen-details-review");
        let sky = image::open("/private/tmp/agent-screen-sky-review.png")
            .unwrap()
            .into_rgb8();
        let blank = image::open(public.join("0000.png")).unwrap().into_rgb8();
        let work = image::open(public.join("0049.png")).unwrap().into_rgb8();
        let error = image::open(public.join("0348.png")).unwrap().into_rgb8();
        let approval = image::open(public.join("0211.png")).unwrap().into_rgb8();
        let cap = all_transition_formats();
        let mut budget = Vec::new();
        for (name, old, target) in [
            ("sky-to-blank-work", &sky, &blank),
            ("full-work-to-sky", &work, &sky),
            ("error-to-sky", &error, &sky),
            ("approval-to-sky", &approval, &sky),
        ] {
            let old_data = prepared_frame(old, cap).unwrap().unwrap();
            let target_data = prepared_frame(target, cap).unwrap().unwrap();
            let alternatives: Vec<_> = [128, 64, 32, 16]
                .into_iter()
                .map(|colors| {
                    (
                        colors,
                        prepared_frame(&quantized_exit_source(old, colors), cap)
                            .unwrap()
                            .unwrap(),
                    )
                })
                .collect();
            fs::write(dir.join(format!("{name}.target.asw")), &target_data).unwrap();
            let mut row = json!({"name":name,"old_lossless":old_data.len(),"target_lossless":target_data.len(),"lossless_total":8+old_data.len()+target_data.len()});
            for (colors, encoded) in &alternatives {
                row[format!("old_{colors}")] = json!(encoded.len());
            }
            if let Some(bundle) = encode_shrink_transition(old, target, 24576).unwrap() {
                let (source, encoded_target) = bundle_parts(&bundle);
                assert_eq!(encoded_target, target_data);
                row["bundle_bytes"] = json!(bundle.len());
                row["old_palette"] = if source == old_data {
                    json!("lossless")
                } else {
                    json!(
                        alternatives
                            .iter()
                            .find(|(_, data)| data == source)
                            .unwrap()
                            .0
                    )
                };
                fs::write(dir.join(format!("{name}.asb1")), bundle).unwrap();
            } else {
                row["fallback"] = json!("plain-wipe");
            }
            println!("{}", row);
            budget.push(row);
        }
        fs::write(
            dir.join("budget.json"),
            serde_json::to_vec_pretty(&budget).unwrap(),
        )
        .unwrap();

        let demo_work = image::open(public.join("0423.png")).unwrap().into_rgb8();
        for (name, original) in [("reference-work", &work), ("demo-work", &demo_work)] {
            // Left to right: original, 32 colors, 16 colors. These are public
            // synthetic fixtures; no installed state or photos are accessed.
            let mut comparison = RgbImage::new(720, 240);
            image::imageops::replace(&mut comparison, original, 0, 0);
            for (x, colors) in [(240, 32), (480, 16)] {
                image::imageops::replace(
                    &mut comparison,
                    &quantized_exit_source(original, colors),
                    x,
                    0,
                );
            }
            comparison
                .save(dir.join(format!("{name}-palette-comparison.png")))
                .unwrap();
        }
        let mut admission_budget = Vec::new();
        for (old_index, target_index) in [(49, 50), (74, 374), (423, 50)] {
            let old = image::open(public.join(format!("{old_index:04}.png")))
                .unwrap()
                .into_rgb8();
            let target = image::open(public.join(format!("{target_index:04}.png")))
                .unwrap()
                .into_rgb8();
            let name = format!("demo-{old_index:04}-to-{target_index:04}");
            let mut row = json!({"name":name,"max_bytes":20920});
            if let Some(bundle) = encode_shrink_transition(&old, &target, 20920).unwrap() {
                assert_eq!(
                    bundle_parts(&bundle).1,
                    prepared_frame(&target, cap).unwrap().unwrap()
                );
                row["bundle_bytes"] = json!(bundle.len());
                fs::write(dir.join(format!("{name}.asb1")), bundle).unwrap();
            } else {
                row["fallback"] = json!("plain-wipe");
            }
            println!("{row}");
            admission_budget.push(row);
        }
        fs::write(
            dir.join("budget-20920.json"),
            serde_json::to_vec_pretty(&admission_budget).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn exit_translates_exact_pixels_in_both_wipe_directions_without_scaling() {
        let previous = RgbImage::from_fn(240, 240, |x, y| Rgb([x as u8, y as u8, 100]));
        for direction in [
            TransitionDirection::FromRight,
            TransitionDirection::FromLeft,
        ] {
            for (step, offset) in [(1, 6), (2, 11), (3, 16)] {
                let frame = translated_exit_frame(&previous, step, direction).unwrap();
                assert_eq!(frame.dimensions(), (240, 240));
                for (x, y, pixel) in frame.enumerate_pixels() {
                    let source_x = if direction == TransitionDirection::FromRight {
                        x as i32 + offset
                    } else {
                        x as i32 - offset
                    };
                    let expected = if (0..240).contains(&source_x) {
                        *previous.get_pixel(source_x as u32, y)
                    } else {
                        Rgb([14, 16, 15])
                    };
                    assert_eq!(*pixel, expected);
                }
            }
        }
        assert_eq!(previous.get_pixel(120, 120).0, [120, 120, 100]);
        assert!(
            translated_exit_frame(&RgbImage::new(239, 240), 1, TransitionDirection::FromRight)
                .is_err()
        );
        assert!(translated_exit_frame(&previous, 0, TransitionDirection::FromLeft).is_err());
    }

    #[test]
    fn exit_translation_preserves_the_source_palette_without_dimming() {
        let previous = RgbImage::from_fn(240, 240, |x, _| {
            if x % 2 == 0 {
                Rgb([255, 0, 0])
            } else {
                Rgb([0, 0, 255])
            }
        });
        let frame = translated_exit_frame(&previous, 3, TransitionDirection::FromRight).unwrap();
        assert!(frame
            .pixels()
            .all(|p| matches!(p.0, [14, 16, 15] | [255, 0, 0] | [0, 0, 255])));
    }

    #[test]
    #[ignore = "exports historical horizontal exits using the public work fixture"]
    fn export_translation_exit_review() {
        let previous = image::open("/private/tmp/agent-screen-seconds-0.png")
            .unwrap()
            .to_rgb8();
        let mut strip = RgbImage::from_pixel(240 * 4, 240 * 2, Rgb([14, 16, 15]));
        for (row, direction) in [
            TransitionDirection::FromRight,
            TransitionDirection::FromLeft,
        ]
        .into_iter()
        .enumerate()
        {
            image::imageops::overlay(&mut strip, &previous, 0, (row * 240) as i64);
            for step in 1..=3 {
                let frame = translated_exit_frame(&previous, step, direction).unwrap();
                image::imageops::overlay(
                    &mut strip,
                    &frame,
                    (step * 240) as i64,
                    (row * 240) as i64,
                );
            }
        }
        strip
            .save("/private/tmp/agent-screen-translation-review.png")
            .unwrap();
    }

    #[test]
    fn transition_is_skipped_without_direction_during_recovery_cooldown_or_oversize() {
        for condition in [
            "disabled",
            "recovery",
            "cooldown",
            "oversized",
            "unsupported",
        ] {
            let mut status = host_exit_status();
            if condition == "unsupported" {
                status["transition_supported"] = json!(false);
            }
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(status),
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            device
                .frame_with_transition(
                    &RgbImage::new(240, 240),
                    Some(TransitionDirection::FromRight),
                )
                .unwrap();
            if condition == "recovery" {
                device.force_full();
            }
            if condition == "cooldown" {
                device.next_transition_retry = Instant::now() + Duration::from_secs(30);
            }
            let target = if condition == "oversized" {
                RgbImage::from_fn(240, 240, |_, y| Rgb([if y % 2 == 0 { 0 } else { 255 }; 3]))
            } else {
                RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]))
            };
            let direction = if condition == "disabled" {
                None
            } else {
                Some(TransitionDirection::FromRight)
            };
            assert_eq!(
                device.frame_with_transition(&target, direction).unwrap()["transition"],
                false
            );
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 3, "{condition}");
            assert!(seen[1..].iter().all(|r| r.path == "/api/frame"));
        }
    }

    #[test]
    fn old_frame_complexity_and_legacy_exit_flags_do_not_change_plain_wipes() {
        for condition in ["legacy-static", "missing-exit", "oversized-exit"] {
            let mut status = host_exit_status();
            status["transition_formats"] = json!(["ASW1", "ASW2", "ASW3"]);
            if condition == "legacy-static" {
                status
                    .as_object_mut()
                    .unwrap()
                    .remove("prepared_static_supported");
            }
            if condition == "missing-exit" {
                status.as_object_mut().unwrap().remove("transition_exit");
            }
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(status),
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true,"frame_id":2})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            let old = if condition == "oversized-exit" {
                RgbImage::from_fn(240, 240, |x, y| {
                    Rgb([
                        (x * 17 + y * 3) as u8,
                        (x + y * 23) as u8,
                        (x * 11 + y) as u8,
                    ])
                })
            } else {
                RgbImage::new(240, 240)
            };
            device.frame(&old).unwrap();
            let target = RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]));
            assert_eq!(
                device
                    .frame_with_transition(&target, Some(TransitionDirection::FromRight))
                    .unwrap()["transition"],
                true
            );
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 3, "{condition}");
            assert_eq!(seen[2].path, "/api/transition");
            assert_eq!(seen[2].headers["x-agentscreen-transition"], "from-right");
            assert!(!seen[2].body.windows(4).any(|b| b == b"ASR2"));
        }
    }

    #[test]
    fn transition_encoding_preserves_rgb565_columns_and_exact_run_lengths() {
        let mut image = RgbImage::new(240, 240);
        assert_eq!(encode_transition(&image).unwrap().len(), 1208);
        image.put_pixel(0, 0, Rgb([255, 0, 0]));
        image.put_pixel(0, 239, Rgb([0, 0, 255]));
        let data = encode_transition(&image).unwrap();
        assert_eq!(&data[..8], b"ASW1\0\xf0\0\xf0");
        assert_eq!(&data[8..19], &[0, 9, 1, 248, 0, 238, 0, 0, 1, 0, 31]);
        assert_eq!(&data[19..24], &[0, 3, 240, 0, 0]);
        let patterned = RgbImage::from_fn(240, 240, |x, y| {
            Rgb([
                (x * 17 + y * 3) as u8,
                (x + y * 23) as u8,
                (x * 11 + y) as u8,
            ])
        });
        let data = encode_transition(&patterned).unwrap();
        let mut cursor = 8;
        for x in 0..240 {
            let bytes = u16::from_be_bytes([data[cursor], data[cursor + 1]]) as usize;
            cursor += 2;
            let end = cursor + bytes;
            let mut y = 0;
            while cursor < end {
                let count = data[cursor] as u32;
                assert!((1..=240).contains(&count));
                let color = u16::from_be_bytes([data[cursor + 1], data[cursor + 2]]);
                for row in y..y + count {
                    assert_eq!(color, rgb565(patterned.get_pixel(x, row)));
                }
                y += count;
                cursor += 3;
            }
            assert_eq!(y, 240);
            assert_eq!(cursor, end);
        }
        assert_eq!(cursor, data.len());
        assert!(encode_transition(&RgbImage::new(240, 239)).is_err());
    }

    #[test]
    fn transition_palette_roundtrips_more_than_255_colors_without_quantization() {
        let image = RgbImage::from_fn(240, 240, |x, y| {
            Rgb([
                (x * 17 + y * 3) as u8,
                (x + y * 23) as u8,
                (x * 11 + y) as u8,
            ])
        });
        let data = encode_palette_transition(&image).unwrap();
        assert_eq!(&data[..8], b"ASW2\0\xf0\0\xf0");
        let count = u16::from_be_bytes([data[8], data[9]]) as usize;
        assert_eq!(count, 255);
        let palette: Vec<_> = data[10..10 + count * 2]
            .chunks_exact(2)
            .map(|color| u16::from_be_bytes([color[0], color[1]]))
            .collect();
        let mut cursor = 10 + count * 2;
        let mut escapes = 0;
        for x in 0..240 {
            let bytes = u16::from_be_bytes([data[cursor], data[cursor + 1]]) as usize;
            cursor += 2;
            let end = cursor + bytes;
            let mut y = 0;
            while cursor < end {
                let run = data[cursor] as u32;
                let index = data[cursor + 1] as usize;
                cursor += 2;
                let color = if index == 255 {
                    escapes += 1;
                    let color = u16::from_be_bytes([data[cursor], data[cursor + 1]]);
                    cursor += 2;
                    color
                } else {
                    palette[index]
                };
                assert!((1..=240).contains(&run));
                for row in y..y + run {
                    assert_eq!(color, rgb565(image.get_pixel(x, row)));
                }
                y += run;
            }
            assert_eq!(y, 240);
            assert_eq!(cursor, end);
        }
        assert_eq!(cursor, data.len());
        assert!(escapes > 0);
        assert_eq!(
            encode_palette_transition(&RgbImage::new(240, 240))
                .unwrap()
                .len(),
            972
        );
        assert!(encode_palette_transition(&RgbImage::new(239, 240)).is_err());
    }

    #[test]
    fn transition_selects_smallest_negotiated_lossless_format() {
        let striped = RgbImage::from_fn(240, 240, |_, y| {
            if y / 10 % 2 == 0 {
                Rgb([0; 3])
            } else {
                Rgb([255; 3])
            }
        });
        assert!(encode_transition(&striped).unwrap().len() > 16384);
        assert!(encode_palette_transition(&striped).unwrap().len() <= 16384);
        let sparse_colors = RgbImage::from_fn(240, 240, |x, y| {
            let color = if y == 0 {
                x + 1
            } else if y == 239 {
                x + 241
            } else {
                0
            };
            Rgb([
                ((color >> 11) & 31) as u8 * 8,
                ((color >> 5) & 63) as u8 * 4,
                (color & 31) as u8 * 8,
            ])
        });
        assert!(
            encode_transition(&sparse_colors).unwrap().len()
                < encode_palette_transition(&sparse_colors).unwrap().len()
        );
        for (palette_supported, image, magic) in [
            (true, &striped, b"ASW2"),
            (false, &striped, b"ASR2"),
            (true, &sparse_colors, b"ASW1"),
        ] {
            let mut status = transition_status(false);
            status["transition_formats"] = if palette_supported {
                json!(["ASW1", "ASW2"])
            } else {
                json!(["ASW1"])
            };
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(status),
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true,"frame_id":2})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            device.frame(&RgbImage::new(240, 240)).unwrap();
            let result = device
                .frame_with_transition(image, Some(TransitionDirection::FromRight))
                .unwrap();
            assert_eq!(result["transition"], magic != b"ASR2");
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 3);
            assert!(seen[2].body.windows(4).any(|bytes| bytes == magic));
            assert_eq!(
                seen[2].path,
                if magic == b"ASR2" {
                    "/api/frame"
                } else {
                    "/api/transition"
                }
            );
        }
    }

    fn decode_compact_transition(data: &[u8]) -> Result<Vec<u16>> {
        fn word(data: &[u8], at: usize) -> Result<usize> {
            let bytes = data
                .get(at..at + 2)
                .ok_or_else(|| anyhow!("truncated word"))?;
            Ok(u16::from_be_bytes([bytes[0], bytes[1]]) as usize)
        }
        fn bits(data: &[u8], at: &mut usize, count: usize) -> Result<usize> {
            ensure!(*at + count <= data.len() * 8, "truncated bits");
            let mut value = 0;
            for _ in 0..count {
                value = (value << 1) | ((data[*at / 8] >> (7 - *at % 8)) & 1) as usize;
                *at += 1;
            }
            Ok(value)
        }
        ensure!(data.get(..8) == Some(b"ASW3\0\xf0\0\xf0"), "invalid header");
        let palette_count = word(data, 8)?;
        ensure!((1..=255).contains(&palette_count), "invalid palette");
        let palette = (0..palette_count)
            .map(|i| word(data, 10 + i * 2).map(|color| color as u16))
            .collect::<Result<Vec<_>>>()?;
        let mut at = 10 + palette_count * 2;
        let mut pixels = vec![0; 240 * 240];
        for x in 0..240 {
            let length = word(data, at)?;
            at += 2;
            let column = data
                .get(at..at + length)
                .ok_or_else(|| anyhow!("truncated column"))?;
            let (mut offset, mut y) = (0, 0);
            while y < 240 {
                let short = bits(column, &mut offset, 4)?;
                let run = if short == 15 {
                    let count = bits(column, &mut offset, 8)?;
                    ensure!((16..=240).contains(&count), "invalid extended run");
                    count
                } else {
                    short + 1
                };
                ensure!(y + run <= 240, "column overflow");
                let index = if bits(column, &mut offset, 1)? == 0 {
                    0
                } else if bits(column, &mut offset, 1)? == 0 {
                    bits(column, &mut offset, 4)? + 1
                } else {
                    let index = bits(column, &mut offset, 8)?;
                    ensure!(index >= 17, "noncanonical index");
                    index
                };
                let color = if index == 255 {
                    bits(column, &mut offset, 16)? as u16
                } else {
                    *palette
                        .get(index)
                        .ok_or_else(|| anyhow!("palette index overflow"))?
                };
                for row in y..y + run {
                    pixels[row * 240 + x] = color;
                }
                y += run;
            }
            let remaining = column.len() * 8 - offset;
            ensure!(remaining < 8, "extra column bytes");
            ensure!(
                bits(column, &mut offset, remaining)? == 0,
                "nonzero padding"
            );
            at += length;
        }
        ensure!(at == data.len(), "trailing data");
        Ok(pixels)
    }

    #[test]
    fn transition_compact_roundtrips_prefixes_runs_and_raw_colors() {
        for image in [
            RgbImage::new(240, 240),
            RgbImage::from_fn(240, 240, |_, y| {
                if y < 15 {
                    Rgb([255, 0, 0])
                } else if y < 31 {
                    Rgb([0, 255, 0])
                } else {
                    Rgb([0, 0, 255])
                }
            }),
            RgbImage::from_fn(240, 240, |x, y| {
                Rgb([
                    (x * 17 + y * 3) as u8,
                    (x + y * 23) as u8,
                    (x * 11 + y) as u8,
                ])
            }),
        ] {
            let encoded = encode_compact_transition(&image).unwrap();
            let decoded = decode_compact_transition(&encoded).unwrap();
            assert!(decoded
                .iter()
                .zip(image.pixels())
                .all(|(color, pixel)| *color == rgb565(pixel)));
        }
        assert!(encode_compact_transition(&RgbImage::new(239, 240)).is_err());
    }

    #[test]
    fn transition_compact_decoder_rejects_malformed_fields_and_padding() {
        let good = encode_compact_transition(&RgbImage::new(240, 240)).unwrap();
        assert_eq!(&good[8..16], &[0, 1, 0, 0, 0, 2, 255, 0]);
        let mut corrupt = good.clone();
        corrupt[15] |= 1;
        assert!(decode_compact_transition(&corrupt).is_err());
        let mut corrupt = good.clone();
        corrupt[13] = 3;
        corrupt.insert(16, 0);
        assert!(decode_compact_transition(&corrupt).is_err());
        let mut corrupt = good.clone();
        corrupt[9] = 0;
        assert!(decode_compact_transition(&corrupt).is_err());
        assert!(decode_compact_transition(&good[..good.len() - 1]).is_err());
        let mut corrupt = good.clone();
        corrupt.push(0);
        assert!(decode_compact_transition(&corrupt).is_err());
        for (run, prefix, index) in [
            (15, 0, 0),
            (241, 0, 0),
            (240, 2, 0),
            (240, 3, 0),
            (240, 3, 255),
        ] {
            let mut bits = TransitionBits::default();
            bits.write(15, 4);
            bits.write(run, 8);
            if prefix == 0 {
                bits.write(0, 1);
            } else {
                bits.write(prefix, 2);
                bits.write(index, if prefix == 2 { 4 } else { 8 });
            }
            let mut corrupt = good.clone();
            corrupt[12..14].copy_from_slice(&(bits.bytes.len() as u16).to_be_bytes());
            corrupt.splice(14..16, bits.bytes);
            assert!(decode_compact_transition(&corrupt).is_err());
        }
    }

    #[test]
    fn transition_compact_is_used_only_when_negotiated() {
        let image = RgbImage::from_fn(240, 240, |_, y| {
            if y / 10 % 2 == 0 {
                Rgb([0; 3])
            } else {
                Rgb([255; 3])
            }
        });
        assert!(
            encode_compact_transition(&image).unwrap().len()
                < encode_palette_transition(&image).unwrap().len()
        );
        for (formats, magic) in [
            (json!(["ASW1", "ASW2", "ASW3"]), b"ASW3"),
            (json!(["ASW3"]), b"ASW3"),
            (json!(["ASW1", "ASW2"]), b"ASW2"),
        ] {
            let mut status = transition_status(false);
            status["transition_formats"] = formats;
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(status),
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true,"frame_id":2})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            device.frame(&RgbImage::new(240, 240)).unwrap();
            assert_eq!(
                device
                    .frame_with_transition(&image, Some(TransitionDirection::FromLeft))
                    .unwrap()["transition"],
                true
            );
            let seen = server.join().unwrap();
            assert_eq!(seen[2].path, "/api/transition");
            assert!(seen[2].body.windows(4).any(|bytes| bytes == magic));
        }
    }

    #[test]
    #[ignore = "exports local review fixtures using the production encoders"]
    fn export_transition_review_payloads() {
        let folder = Path::new("/private/tmp/agent-screen-transition-review");
        fs::create_dir_all(folder).unwrap();
        for second in [0, 2] {
            let image = image::open(format!("/private/tmp/agent-screen-seconds-{second}.png"))
                .unwrap()
                .to_rgb8();
            let palette = encode_palette_transition(&image).unwrap();
            assert!(palette.len() <= 16384);
            fs::write(folder.join(format!("seconds-{second}.asw2")), &palette).unwrap();
            if second == 0 {
                fs::write(folder.join("base.rle"), encode_patch(&image, None).unwrap()).unwrap();
            }
            println!(
                "seconds-{second}: ASW1={} ASW2={}",
                encode_transition(&image).unwrap().len(),
                palette.len()
            );
        }
        let sky = image::open("/private/tmp/agent-screen-sky-review.png")
            .unwrap()
            .to_rgb8();
        let compact = encode_compact_transition(&sky).unwrap();
        assert!(compact.len() <= 16384);
        assert!(decode_compact_transition(&compact)
            .unwrap()
            .iter()
            .zip(sky.pixels())
            .all(|(color, pixel)| *color == rgb565(pixel)));
        fs::write(folder.join("sky.asw3"), &compact).unwrap();
        println!(
            "sky: ASW1={} ASW2={} ASW3={}",
            encode_transition(&sky).unwrap().len(),
            encode_palette_transition(&sky).unwrap().len(),
            compact.len()
        );
        // Opt-in measurement emits only aggregate sizes, never screen content.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut samples = 0;
        let (mut plain_covered, mut best_covered, mut largest) = (0, 0, 0);
        for entry in walkdir::WalkDir::new(root.join("previews"))
            .follow_links(true)
            .max_depth(3)
            .into_iter()
            .filter_map(std::result::Result::ok)
        {
            if !entry.file_type().is_file()
                || entry.path().extension().is_none_or(|ext| ext != "png")
            {
                continue;
            }
            let Ok(image) = image::open(entry.path()) else {
                continue;
            };
            if image.width() != 240 || image.height() != 240 {
                continue;
            }
            let image = image.to_rgb8();
            let plain = encode_transition(&image).unwrap().len();
            let palette = encode_palette_transition(&image).unwrap().len();
            let compact = encode_compact_transition(&image).unwrap().len();
            samples += 1;
            plain_covered += usize::from(plain <= 16384);
            best_covered += usize::from(plain.min(palette).min(compact) <= 16384);
            largest = largest.max(plain.min(palette).min(compact));
        }
        println!("preview aggregate: samples={samples}, ASW1-fits={plain_covered}, best-fits={best_covered}, largest-best={largest}");
    }

    #[test]
    fn transition_protocol_uses_both_directions_only_after_confirmed_full_frame() {
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(transition_status(false)),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true,"frame_id":2})),
            SmallReply::Json(json!({"ok":true,"frame_id":3})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        device.state().unwrap();
        assert!(device.transitions_supported());
        let black = RgbImage::new(240, 240);
        let red = RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]));
        let blue = RgbImage::from_pixel(240, 240, Rgb([0, 0, 255]));
        assert_eq!(
            device
                .frame_with_transition(&black, Some(TransitionDirection::FromRight))
                .unwrap()["transition"],
            false
        );
        assert_eq!(
            device
                .frame_with_transition(&red, Some(TransitionDirection::FromRight))
                .unwrap()["transition"],
            true
        );
        assert_eq!(
            device
                .frame_with_transition(&blue, Some(TransitionDirection::FromLeft))
                .unwrap()["transition"],
            true
        );
        assert_eq!(
            device
                .frame_with_transition(&blue, Some(TransitionDirection::FromRight))
                .unwrap()["patches"],
            0
        );
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[1].path, "/api/frame");
        for (index, direction, expected) in [(2, "from-right", &red), (3, "from-left", &blue)] {
            let request = &seen[index];
            assert_eq!(request.path, "/api/transition");
            assert_eq!(request.headers["x-agentscreen-transition"], direction);
            assert!(request.headers["x-agentscreen-key"] == "ab".repeat(32));
            assert_eq!(
                request.headers["content-type"],
                "multipart/form-data; boundary=AgentScreenRustFrame"
            );
            let start = request
                .body
                .windows(4)
                .position(|bytes| bytes == b"ASW1")
                .unwrap();
            assert!(String::from_utf8_lossy(&request.body[..start]).contains("name=\"frame\""));
            let data = encode_transition(expected).unwrap();
            assert_eq!(&request.body[start..start + data.len()], data);
            assert_eq!(
                &request.body[start + data.len()..],
                b"\r\n--AgentScreenRustFrame--\r\n"
            );
        }
    }

    #[test]
    fn transition_unsupported_or_oversized_falls_back_without_repeated_uploads() {
        for supported in [false, true] {
            let status = if supported {
                transition_status(false)
            } else {
                json!({"product":"AgentScreen","v":1})
            };
            let (mut device, server) = mock_small(vec![
                SmallReply::Json(status),
                SmallReply::Json(json!({"ok":true})),
                SmallReply::Json(json!({"ok":true})),
            ]);
            device.next_ping = Instant::now() + Duration::from_secs(60);
            device.state().unwrap();
            device.frame(&RgbImage::new(240, 240)).unwrap();
            let image = RgbImage::from_fn(240, 240, |_, y| {
                if y % 2 == 0 {
                    Rgb([0; 3])
                } else {
                    Rgb([255; 3])
                }
            });
            assert!(encode_transition(&image).unwrap().len() > 16384);
            assert_eq!(
                device
                    .frame_with_transition(&image, Some(TransitionDirection::FromRight))
                    .unwrap()["transition"],
                false
            );
            assert_eq!(
                device
                    .frame_with_transition(&image, Some(TransitionDirection::FromRight))
                    .unwrap()["patches"],
                0
            );
            let seen = server.join().unwrap();
            assert_eq!(seen.len(), 3);
            assert!(seen[1..].iter().all(|request| request.path == "/api/frame"
                && !request.headers.contains_key("x-agentscreen-transition")));
        }
    }

    #[test]
    fn transition_capability_and_recovery_follow_heartbeat_and_status() {
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(transition_status(false)),
            SmallReply::Json(json!({"ok":true,"frame_id":2})),
            SmallReply::Json(transition_status(true)),
            SmallReply::Json(transition_status(false)),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(transition_status(true)),
            SmallReply::Json(json!({"ok":true})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        device.frame(&RgbImage::new(240, 240)).unwrap();
        assert!(!device.transitions_supported());
        device.heartbeat().unwrap();
        assert!(device.transitions_supported());
        let red = RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]));
        assert_eq!(
            device
                .frame_with_transition(&red, Some(TransitionDirection::FromRight))
                .unwrap()["transition"],
            true
        );
        device.state().unwrap();
        device.heartbeat().unwrap();
        assert_eq!(
            device
                .frame_with_transition(&red, Some(TransitionDirection::FromLeft))
                .unwrap()["transition"],
            false
        );
        device.heartbeat().unwrap();
        assert_eq!(
            device
                .frame_with_transition(&red, Some(TransitionDirection::FromRight))
                .unwrap()["transition"],
            false
        );
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 8);
        for index in [5, 7] {
            assert_eq!(seen[index].path, "/api/frame");
            let start = seen[index]
                .body
                .windows(4)
                .position(|bytes| bytes == b"ASR2")
                .unwrap();
            assert_eq!(
                &seen[index].body[start..start + 12],
                b"ASR2\0\0\0\0\0\xf0\0\xf0"
            );
        }
    }

    #[test]
    fn transition_bad_ack_preserves_previous_then_recovers_and_cools_down() {
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(transition_status(false)),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        device.state().unwrap();
        let black = RgbImage::new(240, 240);
        let red = RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]));
        let blue = RgbImage::from_pixel(240, 240, Rgb([0, 0, 255]));
        device.frame(&black).unwrap();
        assert!(device
            .frame_with_transition(&red, Some(TransitionDirection::FromRight))
            .is_err());
        assert_eq!(device.previous.as_ref().unwrap(), &black);
        assert!(device.force_full);
        assert_eq!(
            device
                .frame_with_transition(&red, Some(TransitionDirection::FromRight))
                .unwrap()["transition"],
            false
        );
        assert_eq!(device.previous.as_ref().unwrap(), &red);
        assert_eq!(
            device
                .frame_with_transition(&blue, Some(TransitionDirection::FromLeft))
                .unwrap()["transition"],
            false
        );
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 5);
        assert_eq!(seen[2].path, "/api/transition");
        assert!(seen[3..].iter().all(|request| request.path == "/api/frame"));
    }

    #[test]
    fn transition_lost_ack_is_not_replayed_and_requires_full_recovery() {
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(transition_status(false)),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::DisconnectAfter(Duration::ZERO),
            SmallReply::Json(json!({"ok":true})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        device.state().unwrap();
        let black = RgbImage::new(240, 240);
        let red = RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]));
        device.frame(&black).unwrap();
        assert!(device
            .frame_with_transition(&red, Some(TransitionDirection::FromRight))
            .is_err());
        assert_eq!(device.previous.as_ref().unwrap(), &black);
        assert!(device.force_full);
        device
            .frame_with_transition(&red, Some(TransitionDirection::FromRight))
            .unwrap();
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[2].path, "/api/transition");
        assert_eq!(seen[3].path, "/api/frame");
    }

    #[test]
    fn small_heartbeat_sends_host_time_with_legacy_body_and_ack() {
        let ack = json!({"ok":true});
        let (mut device, server) = mock_small(vec![SmallReply::Json(ack.clone())]);
        device.force_full = false;
        let before = chrono::Local::now();
        assert_eq!(device.heartbeat().unwrap(), ack);
        let after = chrono::Local::now();
        assert!(!device.force_full);
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 1);
        let request = &seen[0];
        assert_eq!(request.path, "/api/heartbeat");
        assert_eq!(request.body, b"{}");
        assert_eq!(request.headers["content-type"], "application/json");
        assert!(request.headers["x-agentscreen-key"] == "ab".repeat(32));
        let timestamp = request.headers["x-agentscreen-time"]
            .parse::<i64>()
            .unwrap();
        assert!((before.timestamp()..=after.timestamp()).contains(&timestamp));
        let offset = request.headers["x-agentscreen-utc-offset"]
            .parse::<i32>()
            .unwrap();
        assert!(
            offset == before.offset().local_minus_utc()
                || offset == after.offset().local_minus_utc()
        );
    }

    #[test]
    fn small_heartbeat_refreshes_host_time_on_retry() {
        let (mut device, server) = mock_small(vec![
            SmallReply::DisconnectAfter(Duration::from_millis(1100)),
            SmallReply::Json(json!({"ok":true})),
        ]);
        assert_eq!(device.heartbeat().unwrap()["ok"], true);
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 2);
        let first = seen[0].headers["x-agentscreen-time"]
            .parse::<i64>()
            .unwrap();
        let retry = seen[1].headers["x-agentscreen-time"]
            .parse::<i64>()
            .unwrap();
        assert!(retry > first);
        for request in &seen {
            assert_eq!(request.path, "/api/heartbeat");
            assert_eq!(request.body, b"{}");
            assert_eq!(request.headers["content-type"], "application/json");
            assert!(request.headers["x-agentscreen-key"] == "ab".repeat(32));
            assert!(request.headers["x-agentscreen-utc-offset"]
                .parse::<i32>()
                .is_ok());
        }
    }

    #[test]
    fn small_heartbeat_needs_frame_restores_unchanged_image_in_full() {
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(json!({"ok":true,"needs_frame":true})),
            SmallReply::Json(json!({"ok":true})),
        ]);
        device.next_ping = Instant::now() + Duration::from_secs(60);
        let mut frame = RgbImage::new(240, 240);
        assert_eq!(device.frame(&frame).unwrap()["patches"], 1);
        frame.put_pixel(3, 4, Rgb([255, 0, 0]));
        assert_eq!(device.frame(&frame).unwrap()["patches"], 1);
        device.heartbeat().unwrap();
        assert!(device.force_full);
        assert_eq!(device.frame(&frame).unwrap()["patches"], 1);
        assert!(!device.force_full);
        assert_eq!(device.frame(&frame).unwrap()["patches"], 0);
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[2].path, "/api/heartbeat");
        for (index, rect) in [(1, Some((3, 4, 4, 5))), (3, None)] {
            let request = &seen[index];
            assert_eq!(request.path, "/api/frame");
            assert!(!request.headers.contains_key("x-agentscreen-time"));
            assert!(!request.headers.contains_key("x-agentscreen-utc-offset"));
            let start = request
                .body
                .windows(4)
                .position(|bytes| bytes == b"ASR2")
                .unwrap();
            let expected = encode_patch(&frame, rect).unwrap();
            assert_eq!(&request.body[start..start + expected.len()], expected);
            assert_eq!(
                &request.body[start + expected.len()..],
                b"\r\n--AgentScreenRustFrame--\r\n"
            );
        }
    }

    fn weather_status(cached: bool, id: u32) -> Value {
        json!({"product":"AgentScreen","v":1,"standby_weather_supported":true,
            "standby_weather_cached":cached,"standby_weather_id":id})
    }

    #[test]
    fn standby_weather_skips_legacy_firmware() {
        let (mut device, server) = mock_small(vec![SmallReply::Json(
            json!({"product":"AgentScreen","v":1}),
        )]);
        let frame = StandbyWeatherFrame::new(&RgbImage::new(240, 240)).unwrap();
        assert!(!device.standby_weather(&frame).unwrap());
        device.state().unwrap();
        assert!(!device.standby_weather_supported());
        assert!(!device.standby_weather(&frame).unwrap());
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].path, "/api/status");
    }

    #[test]
    fn standby_weather_upload_deduplicates_and_recovers_lost_or_changed_cache() {
        let image = RgbImage::from_pixel(240, 240, Rgb([14, 16, 15]));
        let frame = StandbyWeatherFrame::new(&image).unwrap();
        let ack = json!({"ok":true,"standby_weather_id":frame.id});
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(weather_status(false, 0)),
            SmallReply::Json(ack.clone()),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(
                json!({"ok":true,"standby_weather_cached":true,"standby_weather_id":frame.id}),
            ),
            SmallReply::Json(weather_status(false, 0)),
            SmallReply::Json(ack.clone()),
            SmallReply::Json(
                json!({"ok":true,"standby_weather_cached":true,"standby_weather_id":frame.id.wrapping_add(1)}),
            ),
            SmallReply::Json(ack),
        ]);
        device.state().unwrap();
        assert!(device.standby_weather_supported());
        assert!(device.standby_weather(&frame).unwrap());
        assert!(!device.standby_weather(&frame).unwrap());
        device.frame_patch(&image, Some((1, 2, 3, 4))).unwrap();
        assert!(!device.standby_weather(&frame).unwrap());
        device.heartbeat().unwrap();
        assert!(!device.standby_weather(&frame).unwrap());
        device.state().unwrap();
        assert!(device.standby_weather(&frame).unwrap());
        device.heartbeat().unwrap();
        assert!(device.standby_weather(&frame).unwrap());
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 8);
        for index in [1, 5, 7] {
            let request = &seen[index];
            assert_eq!(request.path, "/api/standby-weather");
            assert_eq!(
                request.headers["x-agentscreen-weather-id"],
                frame.id.to_string()
            );
            assert!(request.headers["x-agentscreen-key"] == "ab".repeat(32));
            assert!(!request.headers.contains_key("x-agentscreen-time"));
            assert_eq!(
                request.headers["content-type"],
                "multipart/form-data; boundary=AgentScreenRustFrame"
            );
            let start = request
                .body
                .windows(4)
                .position(|bytes| bytes == b"ASR2")
                .unwrap();
            assert!(String::from_utf8_lossy(&request.body[..start]).contains("name=\"frame\""));
            assert_eq!(
                &request.body[start..start + 12],
                b"ASR2\0\0\0\x98\0\xf0\0\x58"
            );
            assert_eq!(&request.body[start..start + frame.data.len()], frame.data);
            assert!(frame.data.len() <= 12288);
        }
    }

    #[test]
    fn standby_weather_failure_is_throttled_without_blocking_normal_frames() {
        let image = RgbImage::new(240, 240);
        let frame = StandbyWeatherFrame::new(&image).unwrap();
        let (mut device, server) = mock_small(vec![
            SmallReply::Json(weather_status(false, 0)),
            SmallReply::Json(json!({"ok":true,"standby_weather_id":frame.id.wrapping_add(1)})),
            SmallReply::Json(json!({"ok":true})),
            SmallReply::Json(weather_status(false, 0)),
            SmallReply::Json(json!({"ok":true,"standby_weather_id":frame.id})),
        ]);
        device.state().unwrap();
        assert!(device.standby_weather(&frame).is_err());
        assert!(!device.standby_weather(&frame).unwrap());
        device.frame_patch(&image, None).unwrap();
        device.state().unwrap();
        assert!(!device.standby_weather(&frame).unwrap());
        device.next_weather_retry = Instant::now();
        assert!(device.standby_weather(&frame).unwrap());
        let seen = server.join().unwrap();
        assert_eq!(seen.len(), 5);
        assert_eq!(seen[2].path, "/api/frame");
        assert!(!seen[2].headers.contains_key("x-agentscreen-weather-id"));
    }

    #[test]
    fn standby_weather_rejects_oversized_payload_before_upload() {
        let image = RgbImage::from_fn(240, 240, |x, _| {
            if x % 2 == 0 {
                Rgb([0; 3])
            } else {
                Rgb([255; 3])
            }
        });
        assert!(StandbyWeatherFrame::new(&image).is_err());
    }

    #[test]
    fn patch_encodes_rgb565_and_rectangle() {
        let i = RgbImage::from_pixel(240, 240, Rgb([255, 0, 0]));
        assert_eq!(
            encode_patch(&i, Some((1, 2, 3, 4))).unwrap(),
            [b"ASR2".as_slice(), &[0, 1, 0, 2, 0, 2, 0, 2, 0, 4, 248, 0]].concat()
        );
    }
    #[test]
    fn subquantization_changes_do_not_refresh() {
        let a = RgbImage::from_pixel(240, 240, Rgb([0, 0, 0]));
        let b = RgbImage::from_pixel(240, 240, Rgb([7, 3, 7]));
        assert!(changed_rectangles(&a, &b, 4).unwrap().is_empty());
    }
    #[test]
    fn installed_credentials_take_priority_without_network_access() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("runtime")).unwrap();
        fs::create_dir_all(root.path().join("firmware")).unwrap();
        let installed = "ab".repeat(32);
        let legacy = "cd".repeat(32);
        fs::write(
            root.path().join("runtime/native-credentials.json"),
            serde_json::to_vec(&json!({"key":installed})).unwrap(),
        )
        .unwrap();
        fs::write(
            root.path().join("firmware/credentials.local.json"),
            serde_json::to_vec(&json!({"api_key":legacy})).unwrap(),
        )
        .unwrap();
        let mut device = SmallTransport::new(root.path(), "127.0.0.1").unwrap();
        assert!(device.auth_key().unwrap() == installed);
        fs::remove_file(root.path().join("runtime/native-credentials.json")).unwrap();
        let mut device = SmallTransport::new(root.path(), "127.0.0.1").unwrap();
        assert!(device.auth_key().unwrap() == legacy);
    }
    #[test]
    fn distant_changes_are_split() {
        let a = RgbImage::new(240, 240);
        let mut b = a.clone();
        b.put_pixel(0, 0, Rgb([255; 3]));
        b.put_pixel(239, 239, Rgb([255; 3]));
        let boxes = changed_rectangles(&a, &b, 4).unwrap();
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes.iter().copied().map(area).sum::<u32>(), 2);
    }
    #[test]
    fn gate_rejects_bad_config_and_nested_token() {
        assert!(GateTransport::from_config(&json!({"ip":"127.0.0.1","local_token":true})).is_err());
        let mut t =
            GateTransport::from_config(&json!({"ip":"127.0.0.1","local_token":123})).unwrap();
        assert!(t
            .request(json!({"Command":"X","CommandList":[{"LocalToken":42}]}))
            .is_err());
        assert!(t
            .push_frames(&BTreeMap::from([(5, vec![RgbImage::new(128, 128)])]), 500)
            .is_err());
    }
    fn mock_gate(replies: Vec<Value>) -> (GateTransport, std::thread::JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let request = read_request(&mut stream);
                seen.push(serde_json::from_slice(&request.body).unwrap());
                reply_json(&mut stream, &reply);
            }
            seen
        });
        let mut gate =
            GateTransport::from_config(&json!({"ip":"127.0.0.1","local_token":123})).unwrap();
        gate.url = format!("http://{address}/post");
        (gate, server)
    }
    #[test]
    fn gate_batches_static_then_serial_animation_with_global_ids() {
        let (mut gate, server) = mock_gate(vec![json!({"error_code":0}); 4]);
        gate.reset_pic_counter().unwrap();
        let image = RgbImage::new(128, 128);
        let frames = BTreeMap::from([
            (0, vec![image.clone(), image.clone()]),
            (1, vec![image.clone()]),
            (4, vec![image]),
        ]);
        let result = gate.push_frames(&frames, 500).unwrap();
        assert_eq!(result["requests"], 3);
        let seen = server.join().unwrap();
        assert_eq!(seen[1]["Command"], "Draw/CommandList");
        let commands = seen[1]["CommandList"].as_array().unwrap();
        assert_eq!(commands[0]["LcdArray"], json!([0, 1, 0, 0, 0]));
        assert_eq!(commands[0]["PicID"], 1);
        assert_eq!(commands[1]["PicID"], 2);
        assert!(commands.iter().all(|c| c.get("LocalToken").is_none()));
        assert_eq!(seen[2]["PicID"], 3);
        assert_eq!(seen[3]["PicID"], 3);
        assert_eq!(seen[3]["PicOffset"], 1);
        // Assert SOF sampling factors: each component is 1×1 (no chroma subsampling).
        let jpeg = STANDARD
            .decode(commands[0]["PicData"].as_str().unwrap())
            .unwrap();
        let marker = jpeg.windows(2).position(|b| b == [255, 192]).unwrap();
        let sof = &jpeg[marker + 4..];
        assert_eq!([sof[7], sof[10], sof[13]], [0x11; 3]);
    }
    #[test]
    fn gate_failed_write_does_not_reuse_pic_id() {
        let (mut gate, server) = mock_gate(vec![
            json!({"error_code":0}),
            json!({"error_code":7}),
            json!({"error_code":0}),
        ]);
        gate.reset_pic_counter().unwrap();
        let frames = BTreeMap::from([(0, vec![RgbImage::new(128, 128)])]);
        assert!(gate.push_frames(&frames, 500).is_err());
        gate.push_frames(&frames, 500).unwrap();
        let seen = server.join().unwrap();
        assert_eq!(seen[1]["PicID"], 1);
        assert_eq!(seen[2]["PicID"], 2);
    }
}
