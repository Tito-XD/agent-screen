"""Bounded, opt-in Grok watch wire adapter. No network or credential reader.

The installed App has no status-only watch. Its transcript watch accepts an
inline-body byte limit; we request 1 and abort if any body exceeds that limit.
Server enforcement of this positive value remains unverified until a bounded
authorized trial. Transcript bodies, client previews and blob references are
never decoded, returned, persisted, or followed by this module.
"""

from collections.abc import Mapping
import json

from grok_status import (DEFAULT_BASE_URL, MAX_AGENTS, GrokAuthorizationRequired,
                         GrokProtocolError, GrokTransportError, _HEADER_NAMES,
                         _fields, _live, _text, _timestamp, _varint, _wire,
                         encode_request as _validate_ids, validate_origin)


METHOD_PATH = "/aiserver.v1.GrokBotService/WatchGrokBotTranscripts"
INLINE_BODY_MAX_BYTES = 1
MAX_FRAME_BYTES = 1024 * 1024
MAX_STREAM_BYTES = 4 * 1024 * 1024
MAX_CHUNK_BYTES = 64 * 1024
MAX_FRAMES = 2048
MAX_END_BYTES = 16 * 1024


class GrokBodyLimitError(GrokProtocolError):
    """The server sent an inline body exceeding the explicitly requested cap."""


def _message(number, value):
    return _varint(number << 3 | 2) + _varint(len(value)) + value


def encode_request(cursors=None):
    """Cold start uses no cursors, as in the App; supplied resumes must be real.

    include_unlisted_agents=True is account-wide discovery, not an ID filter.
    A cursor is {agent_id, generation, after_updated_seq, session_id?}. This
    adapter does not inspect transcript files to obtain or manufacture cursors.
    """
    cursors = [] if cursors is None else list(cursors)
    if len(cursors) > MAX_AGENTS:
        raise ValueError("Too many Grok cursors")
    result, seen = bytearray(), set()
    for cursor in cursors:
        if not isinstance(cursor, Mapping):
            raise ValueError("Invalid Grok cursor")
        identifier = cursor.get("agent_id")
        _validate_ids([identifier])
        session = cursor.get("session_id", "")
        if (not isinstance(session, str) or len(session) > 256
                or any(ord(c) < 33 or ord(c) > 126 for c in session)):
            raise ValueError("Invalid Grok cursor session")
        generation = cursor.get("generation")
        sequence = cursor.get("after_updated_seq")
        if (type(generation) is not int or not 0 <= generation < 1 << 32
                or type(sequence) is not int or not 0 <= sequence < 1 << 64
                or generation == 0 and not session):
            raise ValueError("Grok resume cursor requires a known generation or session")
        key = identifier, session
        if key in seen:
            raise ValueError("Duplicate Grok cursor")
        seen.add(key)
        body = _message(1, identifier.encode())
        body += b"\x10" + _varint(generation) + b"\x18" + _varint(sequence)
        if session:
            body += _message(4, session.encode())
        result.extend(_message(1, body))
    result.extend(b"\x10\x01\x18\x01")  # include_unlisted=true, inline_body_max_bytes=1
    return bytes(result)


def envelope(payload, flags=0):
    if not isinstance(payload, bytes) or len(payload) > MAX_FRAME_BYTES or flags not in (0, 2):
        raise ValueError("Invalid Connect envelope")
    return bytes((flags,)) + len(payload).to_bytes(4, "big") + payload


def _partial_integer(data, offset, available):
    value = 0
    for index in range(10):
        if offset == available:
            return None
        byte = data[offset]
        offset += 1
        if index == 9 and byte > 1:
            raise GrokProtocolError("Invalid watch integer")
        value |= (byte & 127) << (index * 7)
        if byte < 128:
            return value, offset
    raise GrokProtocolError("Invalid watch integer")


def _guard_inline_bodies(data, start, end, available, level=0, budget=None):
    """Inspect wire lengths only, including partial frames, before buffering more.

    Descend exactly Frame.rows(2) -> Rows.entries(3) -> Entry.body(3).
    No body bytes or other transcript scalars are sliced or converted to text.
    """
    budget = [10000] if budget is None else budget
    offset = start
    while offset < end:
        parsed = _partial_integer(data, offset, available)
        if parsed is None:
            if available == end:
                raise GrokProtocolError("Truncated watch field")
            return
        tag, offset = parsed
        number, wire = tag >> 3, tag & 7
        budget[0] -= 1
        if budget[0] < 0 or not 0 < number < 1 << 29:
            raise GrokProtocolError("Invalid watch field")
        container = level == 0 and number == 2 or level == 1 and number == 3
        body_field = level == 2 and number == 3
        if (container or body_field) and wire != 2:
            raise GrokProtocolError("Invalid transcript wire type")
        if wire == 0:
            parsed = _partial_integer(data, offset, available)
            if parsed is None:
                if available == end:
                    raise GrokProtocolError("Truncated watch integer")
                return
            _, field_end = parsed
        elif wire in (1, 2, 5):
            if wire == 2:
                parsed = _partial_integer(data, offset, available)
                if parsed is None:
                    if available == end:
                        raise GrokProtocolError("Truncated watch size")
                    return
                size, offset = parsed
            else:
                size = 8 if wire == 1 else 4
            field_end = offset + size
            if level == 2 and number == 3:
                if wire != 2:
                    raise GrokProtocolError("Invalid inline body wire type")
                if size > INLINE_BODY_MAX_BYTES:
                    raise GrokBodyLimitError("Grok exceeded the requested inline body limit")
            if field_end > end:
                raise GrokProtocolError("Watch field exceeds its message")
            if container:
                if wire != 2:
                    raise GrokProtocolError("Invalid transcript container")
                _guard_inline_bodies(data, offset, field_end, min(available, field_end), level + 1, budget)
        else:
            raise GrokProtocolError("Unsupported watch wire type")
        if field_end > end:
            raise GrokProtocolError("Watch field exceeds its message")
        if field_end > available:
            return
        offset = field_end


def _agent_state(data):
    rows, snapshot = [], False
    for number, wire, value in _fields(data):
        if number == 1:
            _wire(wire, 2)
            if len(rows) >= MAX_AGENTS:
                raise GrokProtocolError("Too many Grok live states")
            identifier = None
            for child, kind, scalar in _fields(value):
                if child == 1:
                    _wire(kind, 2)
                    identifier = _text(scalar)
            if not identifier:
                raise GrokProtocolError("Grok live state has no agent ID")
            live = _live(value)
            live.setdefault("is_running", False)
            live.setdefault("has_running_subagents", False)
            rows.append({"agent_id": identifier, "is_running": live["is_running"], "live": live})
        elif number == 2:
            _wire(wire, 0)
            snapshot = bool(value)
        # client(3) includes previews: deliberately never traverse it.
    return {"kind": "agent_state", "snapshot": snapshot, "statuses": rows}


def decode_frame(payload):
    """Decode only state and connection timestamps; rows produce no user data."""
    if len(payload) > MAX_FRAME_BYTES:
        raise GrokProtocolError("Watch frame exceeds limit")
    _guard_inline_bodies(payload, 0, len(payload), len(payload))
    event, known = None, 0
    names = {1: "connected", 2: "rows_skipped", 3: "cleared", 4: "cursor_too_old",
             5: "heartbeat", 6: "agent_state", 7: "actions_skipped",
             8: "state_changed", 9: "turn_failed_skipped", 10: "roster_changed",
             11: "box_state_skipped", 12: "page_title_skipped"}
    for number, wire, value in _fields(payload):
        if number not in names:
            continue
        _wire(wire, 2)
        known += 1
        if known > 1:
            raise GrokProtocolError("Ambiguous Grok watch frame")
        if number == 6:
            event = _agent_state(value)
        else:
            event = {"kind": names[number]}
            if number in (1, 5):
                timestamps = {2: "server_time_ms", 3: "absolute_lifetime_ms"} if number == 1 else {1: "server_time_ms"}
                for child, kind, scalar in _fields(value):
                    if child in timestamps:
                        _wire(kind, 0)
                        event[timestamps[child]] = _timestamp(scalar)
    return event


class ConnectStreamParser:
    """Incremental bounded parser. close() cancels; finish() requires EndStream."""

    def __init__(self):
        self._buffer = bytearray()
        self._size = None
        self._flags = 0
        self.total_bytes = 0
        self.frame_count = 0
        self.ended = False
        self.closed = False

    def close(self):
        self.closed = True
        self._buffer = bytearray()

    def feed(self, chunk):
        if self.closed:
            raise GrokProtocolError("Grok watch parser is closed")
        try:
            return self._feed(chunk)
        except Exception:
            self.close()
            raise

    def _feed(self, chunk):
        if not isinstance(chunk, bytes) or len(chunk) > MAX_CHUNK_BYTES:
            raise GrokProtocolError("Invalid Grok watch chunk")
        if self.ended and chunk:
            raise GrokProtocolError("Data after Grok EndStream")
        self.total_bytes += len(chunk)
        if self.total_bytes > MAX_STREAM_BYTES:
            raise GrokProtocolError("Grok watch trial reached its byte limit")
        self._buffer.extend(chunk)
        events = []
        while True:
            if self._size is None:
                if len(self._buffer) < 5:
                    break
                self._flags = self._buffer[0]
                self._size = int.from_bytes(self._buffer[1:5], "big")
                if self._flags not in (0, 2):
                    raise GrokProtocolError("Compressed or reserved Grok envelope is unsupported")
                maximum = MAX_END_BYTES if self._flags == 2 else MAX_FRAME_BYTES
                if self._size > maximum:
                    raise GrokProtocolError("Grok envelope exceeds limit")
                del self._buffer[:5]
            available = min(len(self._buffer), self._size)
            if self._flags == 0:
                _guard_inline_bodies(self._buffer, 0, self._size, available)
            if len(self._buffer) < self._size:
                break
            self.frame_count += 1
            if self.frame_count > MAX_FRAMES:
                raise GrokProtocolError("Too many Grok watch frames")
            payload = memoryview(self._buffer)[:self._size]
            try:
                if self._flags == 2:
                    try:
                        ending = json.loads(bytes(payload))
                    except (ValueError, UnicodeError):
                        raise GrokProtocolError("Invalid Grok EndStream") from None
                    if not isinstance(ending, dict):
                        raise GrokProtocolError("Invalid Grok EndStream")
                    if "error" in ending:
                        raise GrokTransportError("Grok watch ended with a service error")
                    self.ended = True
                    events.append({"kind": "end"})
                else:
                    event = decode_frame(payload)
                    if event is not None:
                        events.append(event)
            finally:
                payload.release()
            del self._buffer[:self._size]
            self._size = None
            if self.ended:
                if self._buffer:
                    raise GrokProtocolError("Data after Grok EndStream")
                break
        return events

    def finish(self):
        if self.closed:
            return
        if not self.ended or self._buffer or self._size is not None:
            self.close()
            raise GrokProtocolError("Truncated Grok watch stream")
        self.close()


class WatchSubscription:
    def __init__(self, chunks, wanted_ids=None):
        self._chunks = chunks
        self._wanted = wanted_ids
        self.parser = ConnectStreamParser()
        self.closed = False

    def close(self):
        if self.closed:
            return
        self.closed = True
        self.parser.close()
        try:
            self._chunks.close()
        except Exception:
            pass

    def __iter__(self):
        if self.closed:
            return
        try:
            for chunk in self._chunks:
                if self.closed:
                    return
                for event in self.parser.feed(chunk):
                    if self.closed:
                        return
                    if event["kind"] == "agent_state" and self._wanted is not None:
                        event["statuses"] = [row for row in event["statuses"] if row["agent_id"] in self._wanted]
                    yield event
                if self.parser.ended:
                    break
            if not self.closed:
                self.parser.finish()
        except (GrokProtocolError, GrokTransportError):
            if not self.closed:
                raise
        except Exception:
            if not self.closed:
                raise GrokTransportError("Grok watch transport failed") from None
        finally:
            self.close()

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()


class WatchClient:
    """Explicit providers and transport; never opens a network connection itself.

    transport(url, headers, framed_request, timeout) returns
    (http_status, response_headers, closeable_iterable_of_bytes).
    The transport must refuse redirects, HTTP decompression and logging, bound
    each chunk to 64 KiB and total wall time, and let close() interrupt reading.
    """

    def __init__(self, *, token_provider=None, header_provider=None, transport=None,
                 base_url=DEFAULT_BASE_URL, timeout=10):
        self.url = validate_origin(base_url) + METHOD_PATH
        self.token_provider = token_provider
        self.header_provider = header_provider
        self.transport = transport
        self.timeout = max(0.1, min(float(timeout), 30))

    def open(self, agent_ids=None, *, cursors=None):
        """Open account-wide discovery; agent_ids filters sanitized output only."""
        wanted = None
        if agent_ids is not None:
            identifiers = list(agent_ids) if not isinstance(agent_ids, (str, bytes)) else agent_ids
            _validate_ids(identifiers)
            wanted = set(identifiers)
        body = envelope(encode_request(cursors))
        if self.token_provider is None or self.header_provider is None:
            raise GrokAuthorizationRequired("Grok 登录访问尚未授权")
        if self.transport is None:
            raise GrokTransportError("Grok 状态订阅网络读取尚未启用")
        try:
            token, extra = self.token_provider(), self.header_provider()
        except Exception:
            raise GrokAuthorizationRequired("无法读取已授权的 Grok 登录身份") from None
        if (not isinstance(token, str) or not token or len(token) > 32768
                or any(ord(c) < 33 or ord(c) > 126 for c in token) or not isinstance(extra, Mapping)):
            raise GrokAuthorizationRequired("Grok 请求身份配置不可用")
        headers = {"content-type": "application/connect+proto", "accept": "application/connect+proto",
                   "connect-protocol-version": "1", "connect-accept-encoding": "identity",
                   "accept-encoding": "identity", "x-ghost-mode": "true"}
        for key, value in extra.items():
            if (not isinstance(key, str) or key.lower() not in _HEADER_NAMES
                    or not isinstance(value, str) or len(value) > 4096
                    or any(ord(c) < 32 or ord(c) > 126 for c in value)):
                raise GrokAuthorizationRequired("Grok 请求身份配置无效")
            headers[key.lower()] = value
        headers["authorization"] = "Bearer " + token
        chunks = None
        try:
            try:
                status, response_headers, chunks = self.transport(self.url, headers, body, self.timeout)
            except Exception:
                raise GrokTransportError("Grok 状态订阅请求失败") from None
            if status in (401, 403):
                raise GrokAuthorizationRequired("Grok 登录已失效或无权读取状态")
            if status != 200:
                raise GrokTransportError("Grok 状态订阅服务不可用")
            if not isinstance(response_headers, Mapping):
                raise GrokProtocolError("Invalid Grok watch headers")
            response_headers = {str(k).lower(): v for k, v in response_headers.items()}
            content_type = response_headers.get("content-type", "")
            if not isinstance(content_type, str) or content_type.split(";", 1)[0].strip().lower() != "application/connect+proto":
                raise GrokProtocolError("Unexpected Grok watch format")
            for name in ("content-encoding", "connect-content-encoding"):
                if response_headers.get(name, "identity") not in ("identity", ""):
                    raise GrokProtocolError("Compressed Grok watch is unsupported")
            if not callable(getattr(chunks, "close", None)) or not hasattr(chunks, "__iter__"):
                raise GrokProtocolError("Grok watch transport is not cancelable")
            return WatchSubscription(chunks, wanted)
        except Exception:
            if chunks is not None:
                try:
                    chunks.close()
                except Exception:
                    pass
            raise
        finally:
            headers.clear()
            token = None
