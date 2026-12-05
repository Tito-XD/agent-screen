//! Allowlisted status scalars only. Preview and transcript fields are skipped.
use anyhow::{anyhow, bail, ensure, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
pub const MAX_AGENTS: usize = 100;
pub const MAX_STREAM_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_CHUNK_BYTES: usize = 64 * 1024;

fn varint(mut v: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    while v > 127 {
        bytes.push(v as u8 | 128);
        v >>= 7
    }
    bytes.push(v as u8);
    bytes
}
fn message(number: u64, body: &[u8]) -> Vec<u8> {
    [
        varint(number << 3 | 2),
        varint(body.len() as u64),
        body.to_vec(),
    ]
    .concat()
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && id.bytes().all(|b| (33..=126).contains(&b))
}
pub fn encode_request(ids: &[String]) -> Result<Vec<u8>> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for id in ids {
        ensure!(valid_id(id), "Invalid Grok agent ID");
        if !seen.insert(id) {
            continue;
        }
        ensure!(seen.len() <= MAX_AGENTS, "Too many Grok agent IDs");
        out.extend(message(1, id.as_bytes()));
    }
    ensure!(!seen.is_empty(), "At least one Grok agent ID is required");
    Ok(out)
}
fn partial_varint(
    bytes: &[u8],
    mut offset: usize,
    available: usize,
) -> Result<Option<(u64, usize)>> {
    let mut value = 0;
    for index in 0..10 {
        if offset >= available {
            return Ok(None);
        }
        let b = bytes[offset];
        offset += 1;
        ensure!(index != 9 || b <= 1, "Invalid Grok integer");
        value |= ((b & 127) as u64) << (index * 7);
        if b < 128 {
            return Ok(Some((value, offset)));
        }
    }
    bail!("Invalid Grok integer")
}
fn read_varint(bytes: &[u8], offset: usize) -> Result<(u64, usize)> {
    partial_varint(bytes, offset, bytes.len())?.ok_or_else(|| anyhow!("Truncated Grok protobuf"))
}
#[derive(Clone, Copy)]
enum Scalar<'a> {
    Integer(u64),
    Bytes(&'a [u8]),
}
impl<'a> Scalar<'a> {
    fn integer(self) -> Result<u64> {
        match self {
            Self::Integer(v) => Ok(v),
            _ => bail!("Unexpected Grok field type"),
        }
    }
    fn bytes(self) -> Result<&'a [u8]> {
        match self {
            Self::Bytes(v) => Ok(v),
            _ => bail!("Unexpected Grok field type"),
        }
    }
}
fn fields(bytes: &[u8]) -> Result<Vec<(u64, u8, Scalar<'_>)>> {
    let (mut at, mut out) = (0, Vec::new());
    while at < bytes.len() {
        ensure!(out.len() < 10000, "Too many Grok fields");
        let (tag, next) = read_varint(bytes, at)?;
        at = next;
        let (number, wire) = (tag >> 3, (tag & 7) as u8);
        ensure!(number > 0 && number < 1 << 29, "Invalid Grok field");
        let scalar = match wire {
            0 => {
                let (v, next) = read_varint(bytes, at)?;
                at = next;
                Scalar::Integer(v)
            }
            1 | 2 | 5 => {
                let size = if wire == 2 {
                    let (v, next) = read_varint(bytes, at)?;
                    at = next;
                    usize::try_from(v).map_err(|_| anyhow!("Invalid Grok field size"))?
                } else if wire == 1 {
                    8
                } else {
                    4
                };
                let end = at
                    .checked_add(size)
                    .filter(|n| *n <= bytes.len())
                    .ok_or_else(|| anyhow!("Truncated Grok field"))?;
                let s = Scalar::Bytes(&bytes[at..end]);
                at = end;
                s
            }
            _ => bail!("Unsupported Grok wire type"),
        };
        out.push((number, wire, scalar));
    }
    Ok(out)
}
fn bytes(wire: u8, value: Scalar<'_>) -> Result<&[u8]> {
    ensure!(wire == 2, "Unexpected Grok field type");
    value.bytes()
}
fn integer(wire: u8, value: Scalar<'_>) -> Result<u64> {
    ensure!(wire == 0, "Unexpected Grok field type");
    value.integer()
}
fn timestamp(wire: u8, value: Scalar<'_>) -> Result<u64> {
    let v = integer(wire, value)?;
    ensure!(v <= i64::MAX as u64, "Invalid Grok timestamp");
    Ok(v)
}
fn text(value: &[u8]) -> Result<&str> {
    ensure!(value.len() <= 256, "Grok identifier exceeds limit");
    std::str::from_utf8(value).map_err(|_| anyhow!("Invalid Grok identifier"))
}
fn merge(target: &mut Value, source: Value) {
    if !target.is_object() {
        *target = json!({})
    }
    for (k, v) in source.as_object().unwrap() {
        target[k] = v.clone();
    }
}
fn awaiting(payload: &[u8]) -> Result<Value> {
    let mut v = json!({});
    for (n, w, s) in fields(payload)? {
        if n == 3 {
            v["since_ms"] = json!(timestamp(w, s)?);
        }
    }
    Ok(v)
}
fn settlement(payload: &[u8]) -> Result<Value> {
    let mut v = json!({});
    for (n, w, s) in fields(payload)? {
        match n {
            1 => v["turn_id"] = json!(text(bytes(w, s)?)?),
            2 => {
                let outcome = text(bytes(w, s)?)?;
                v["outcome"] = json!(if matches!(outcome, "success" | "error" | "cancelled") {
                    outcome
                } else {
                    "unknown"
                });
            }
            3 => v["settled_at_ms"] = json!(timestamp(w, s)?),
            _ => {}
        }
    }
    Ok(v)
}
fn live(payload: &[u8]) -> Result<Value> {
    let mut v = json!({});
    for (n, w, s) in fields(payload)? {
        match n {
            2 | 3 | 4 | 13 => {
                let key = match n {
                    2 => "is_running",
                    3 => "is_composing_message",
                    4 => "is_retrying",
                    _ => "has_running_subagents",
                };
                v[key] = json!(integer(w, s)? != 0);
            }
            7 | 8 => {
                v[if n == 7 {
                    "updated_at_ms"
                } else {
                    "stale_after_ms"
                }] = json!(timestamp(w, s)?)
            }
            11 => v["session_id"] = json!(text(bytes(w, s)?)?),
            6 => merge(&mut v["awaiting"], awaiting(bytes(w, s)?)?),
            16 => merge(&mut v["last_turn_settlement"], settlement(bytes(w, s)?)?),
            _ => {}
        }
    }
    Ok(v)
}
fn status(payload: &[u8]) -> Result<Value> {
    let mut v = json!({"is_running":false});
    for (n, w, s) in fields(payload)? {
        match n {
            1 => v["agent_id"] = json!(text(bytes(w, s)?)?),
            2 => merge(&mut v["live"], live(bytes(w, s)?)?),
            4 => v["is_running"] = json!(integer(w, s)? != 0),
            _ => {}
        }
    }
    ensure!(
        v["agent_id"].as_str().is_some_and(|s| !s.is_empty()),
        "Grok status has no agent ID"
    );
    if let Some(live) = v.get_mut("live").and_then(Value::as_object_mut) {
        live.entry("is_running").or_insert(json!(false));
        live.entry("has_running_subagents").or_insert(json!(false));
    }
    Ok(v)
}
pub fn decode_response(payload: &[u8]) -> Result<Vec<Value>> {
    ensure!(
        payload.len() <= MAX_RESPONSE_BYTES,
        "Grok status response exceeds limit"
    );
    let mut out = Vec::new();
    for (n, w, s) in fields(payload)? {
        if n == 1 {
            ensure!(out.len() < MAX_AGENTS, "Too many Grok status records");
            out.push(status(bytes(w, s)?)?);
        }
    }
    Ok(out)
}

pub fn encode_watch_request(cursors: &[Value]) -> Result<Vec<u8>> {
    ensure!(cursors.len() <= MAX_AGENTS, "Too many Grok cursors");
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for c in cursors {
        let id = c["agent_id"].as_str().unwrap_or("");
        ensure!(valid_id(id), "Invalid Grok cursor ID");
        let session = c.get("session_id").and_then(Value::as_str).unwrap_or("");
        ensure!(
            session.is_empty() || valid_id(session),
            "Invalid Grok cursor session"
        );
        let generation = c["generation"]
            .as_u64()
            .filter(|v| *v < 1 << 32)
            .ok_or_else(|| anyhow!("Invalid Grok cursor generation"))?;
        let sequence = c["after_updated_seq"]
            .as_u64()
            .ok_or_else(|| anyhow!("Invalid Grok cursor sequence"))?;
        ensure!(
            generation > 0 || !session.is_empty(),
            "Grok resume cursor needs a known generation or session"
        );
        ensure!(seen.insert((id, session)), "Duplicate Grok cursor");
        let mut body = message(1, id.as_bytes());
        body.push(16);
        body.extend(varint(generation));
        body.push(24);
        body.extend(varint(sequence));
        if !session.is_empty() {
            body.extend(message(4, session.as_bytes()))
        }
        out.extend(message(1, &body));
    }
    out.extend([16, 1, 24, 1]);
    Ok(out)
}
pub fn envelope(payload: &[u8], flags: u8) -> Result<Vec<u8>> {
    ensure!(
        payload.len() <= MAX_RESPONSE_BYTES && matches!(flags, 0 | 2),
        "Invalid Connect envelope"
    );
    let mut out = vec![flags];
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}
fn guard_inline_bodies(
    data: &[u8],
    start: usize,
    end: usize,
    available: usize,
    level: usize,
    budget: &mut usize,
) -> Result<()> {
    let mut offset = start;
    while offset < end {
        let Some((tag, next)) = partial_varint(data, offset, available)? else {
            ensure!(available != end, "Truncated watch field");
            return Ok(());
        };
        offset = next;
        let (number, wire) = (tag >> 3, tag & 7);
        ensure!(
            *budget > 0 && number > 0 && number < 1 << 29,
            "Invalid watch field"
        );
        *budget -= 1;
        let container = (level == 0 && number == 2) || (level == 1 && number == 3);
        let body = level == 2 && number == 3;
        ensure!(
            !(container || body) || wire == 2,
            "Invalid transcript wire type"
        );
        let field_end = match wire {
            0 => {
                let Some((_, next)) = partial_varint(data, offset, available)? else {
                    ensure!(available != end, "Truncated watch integer");
                    return Ok(());
                };
                next
            }
            1 | 2 | 5 => {
                let size = if wire == 2 {
                    let Some((size, next)) = partial_varint(data, offset, available)? else {
                        ensure!(available != end, "Truncated watch size");
                        return Ok(());
                    };
                    offset = next;
                    usize::try_from(size).map_err(|_| anyhow!("Invalid watch field size"))?
                } else if wire == 1 {
                    8
                } else {
                    4
                };
                if body {
                    ensure!(size <= 1, "Grok exceeded the requested inline body limit");
                }
                let end_field = offset
                    .checked_add(size)
                    .filter(|n| *n <= end)
                    .ok_or_else(|| anyhow!("Watch field exceeds its message"))?;
                if container {
                    guard_inline_bodies(
                        data,
                        offset,
                        end_field,
                        available.min(end_field),
                        level + 1,
                        budget,
                    )?;
                }
                end_field
            }
            _ => bail!("Unsupported watch wire type"),
        };
        ensure!(field_end <= end, "Watch field exceeds its message");
        if field_end > available {
            return Ok(());
        }
        offset = field_end;
    }
    Ok(())
}
fn agent_state(payload: &[u8]) -> Result<Value> {
    let mut rows = Vec::new();
    let mut snapshot = false;
    for (n, w, s) in fields(payload)? {
        if n == 1 {
            let data = bytes(w, s)?;
            ensure!(rows.len() < MAX_AGENTS, "Too many Grok live states");
            let mut id = None;
            for (n, w, s) in fields(data)? {
                if n == 1 {
                    id = Some(text(bytes(w, s)?)?.to_owned())
                }
            }
            let id = id
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("Grok live state has no agent ID"))?;
            let mut live = live(data)?;
            let obj = live.as_object_mut().unwrap();
            obj.entry("is_running").or_insert(json!(false));
            obj.entry("has_running_subagents").or_insert(json!(false));
            rows.push(json!({"agent_id":id,"is_running":live["is_running"],"live":live}));
        } else if n == 2 {
            snapshot = integer(w, s)? != 0;
        }
    }
    Ok(json!({"kind":"agent_state","snapshot":snapshot,"statuses":rows}))
}
pub fn decode_watch_frame(payload: &[u8]) -> Result<Option<Value>> {
    ensure!(
        payload.len() <= MAX_RESPONSE_BYTES,
        "Watch frame exceeds limit"
    );
    guard_inline_bodies(payload, 0, payload.len(), payload.len(), 0, &mut 10000)?;
    let mut event = None;
    let names = [
        "",
        "connected",
        "rows_skipped",
        "cleared",
        "cursor_too_old",
        "heartbeat",
        "agent_state",
        "actions_skipped",
        "state_changed",
        "turn_failed_skipped",
        "roster_changed",
        "box_state_skipped",
        "page_title_skipped",
    ];
    for (n, w, s) in fields(payload)? {
        if !(1..names.len() as u64).contains(&n) {
            continue;
        }
        let data = bytes(w, s)?;
        ensure!(event.is_none(), "Ambiguous Grok watch frame");
        let mut item = if n == 6 {
            agent_state(data)?
        } else {
            json!({"kind":names[n as usize]})
        };
        if n == 1 || n == 5 {
            for (child, w, s) in fields(data)? {
                let key = match (n, child) {
                    (1, 2) | (5, 1) => Some("server_time_ms"),
                    (1, 3) => Some("absolute_lifetime_ms"),
                    _ => None,
                };
                if let Some(key) = key {
                    item[key] = json!(timestamp(w, s)?);
                }
            }
        }
        event = Some(item);
    }
    Ok(event)
}
#[derive(Default)]
pub struct ConnectStreamParser {
    buffer: Vec<u8>,
    size: Option<usize>,
    flags: u8,
    pub total_bytes: usize,
    pub frame_count: usize,
    pub ended: bool,
    pub closed: bool,
}
impl ConnectStreamParser {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn close(&mut self) {
        self.closed = true;
        self.buffer.clear();
    }
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<Value>> {
        let result = self.feed_inner(chunk);
        if result.is_err() {
            self.close()
        }
        result
    }
    fn feed_inner(&mut self, chunk: &[u8]) -> Result<Vec<Value>> {
        ensure!(!self.closed, "Grok watch parser is closed");
        ensure!(chunk.len() <= MAX_CHUNK_BYTES, "Invalid Grok watch chunk");
        ensure!(!self.ended || chunk.is_empty(), "Data after Grok EndStream");
        self.total_bytes += chunk.len();
        ensure!(
            self.total_bytes <= MAX_STREAM_BYTES,
            "Grok watch reached byte limit"
        );
        self.buffer.extend_from_slice(chunk);
        let mut out = Vec::new();
        loop {
            if self.size.is_none() {
                if self.buffer.len() < 5 {
                    break;
                }
                self.flags = self.buffer[0];
                ensure!(
                    matches!(self.flags, 0 | 2),
                    "Compressed or reserved Grok envelope unsupported"
                );
                let size = u32::from_be_bytes(self.buffer[1..5].try_into().unwrap()) as usize;
                ensure!(
                    size <= if self.flags == 2 {
                        16384
                    } else {
                        MAX_RESPONSE_BYTES
                    },
                    "Grok envelope exceeds limit"
                );
                self.size = Some(size);
                self.buffer.drain(..5);
            }
            let size = self.size.unwrap();
            if self.flags == 0 {
                guard_inline_bodies(
                    &self.buffer,
                    0,
                    size,
                    self.buffer.len().min(size),
                    0,
                    &mut 10000,
                )?;
            }
            if self.buffer.len() < size {
                break;
            }
            self.frame_count += 1;
            ensure!(self.frame_count <= 2048, "Too many Grok watch frames");
            if self.flags == 2 {
                let ending: Value = serde_json::from_slice(&self.buffer[..size])
                    .map_err(|_| anyhow!("Invalid Grok EndStream"))?;
                ensure!(ending.is_object(), "Invalid Grok EndStream");
                ensure!(
                    ending.get("error").is_none(),
                    "Grok watch ended with service error"
                );
                self.ended = true;
                out.push(json!({"kind":"end"}));
            } else if let Some(e) = decode_watch_frame(&self.buffer[..size])? {
                out.push(e);
            }
            self.buffer.drain(..size);
            self.size = None;
            if self.ended {
                ensure!(self.buffer.is_empty(), "Data after Grok EndStream");
                break;
            }
        }
        Ok(out)
    }
    pub fn finish(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        let complete = self.ended && self.buffer.is_empty() && self.size.is_none();
        self.close();
        ensure!(complete, "Truncated Grok watch stream");
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoder_skips_malformed_preview_without_decoding_it() {
        let mut s = message(1, b"agent-1");
        s.extend(message(3, &[255, 255, 255]));
        s.extend([32, 1]);
        let decoded = decode_response(&message(1, &s)).unwrap();
        assert_eq!(decoded[0], json!({"agent_id":"agent-1","is_running":true}));
    }
    #[test]
    fn early_body_guard_rejects_length_before_body_arrives() {
        let entry = message(3, &[1, 2]);
        let rows = message(3, &entry);
        let frame = message(2, &rows);
        let framed = envelope(&frame, 0).unwrap();
        let mut parser = ConnectStreamParser::new();
        assert!(parser.feed(&framed[..framed.len() - 2]).is_err());
        assert!(parser.closed);
        assert!(parser.buffer.is_empty());
    }
    #[test]
    fn watch_body_is_not_returned() {
        let entry = message(3, &[255]);
        let rows = message(3, &entry);
        assert_eq!(
            decode_watch_frame(&message(2, &rows)).unwrap(),
            Some(json!({"kind":"rows_skipped"}))
        );
    }
    #[test]
    fn watch_stream_requires_end_and_bounds_chunks() {
        let mut p = ConnectStreamParser::new();
        assert!(p.feed(&vec![0; MAX_CHUNK_BYTES + 1]).is_err());
        let mut p = ConnectStreamParser::new();
        assert!(p.finish().is_err());
        let mut p = ConnectStreamParser::new();
        let bytes = envelope(b"{}", 2).unwrap();
        for b in bytes {
            p.feed(&[b]).unwrap();
        }
        assert!(p.ended);
        p.finish().unwrap();
    }
    #[test]
    fn cold_watch_request_has_positive_body_limit() {
        assert_eq!(encode_watch_request(&[]).unwrap(), [16, 1, 24, 1]);
        assert!(encode_watch_request(&[
            json!({"agent_id":"a","generation":0,"after_updated_seq":0})
        ])
        .is_err());
    }
}
