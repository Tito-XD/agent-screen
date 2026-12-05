"""Opt-in wire adapter for Grok Bot 0.78.4's private status RPC.

No credential reader, Keychain access, network implementation, or default auth.
An authorized integrator must explicitly inject both providers and a transport.
The protobuf decoder never traverses client previews or activity text.
"""

from collections.abc import Mapping
from urllib.parse import urlsplit


DEFAULT_BASE_URL = "https://api2.cursor.sh"
ALLOWED_ORIGINS = frozenset({DEFAULT_BASE_URL})
METHOD_PATH = "/aiserver.v1.GrokBotService/ListGrokBotAgentStatuses"
MAX_RESPONSE_BYTES = 1024 * 1024
MAX_AGENTS = 100
_MAX_FIELDS = 10000
_HEADER_NAMES = frozenset({
    "x-cursor-team-id", "x-cursor-checksum", "x-ghost-mode",
    "x-cursor-client-type", "x-cursor-client-version", "x-cursor-client-os",
    "x-cursor-client-source", "x-sand-box-namespace", "x-request-id", "user-agent",
})


class GrokAuthorizationRequired(Exception):
    """No authorized access-token provider has been configured."""


class GrokProtocolError(Exception):
    """Invalid or unsupported status protocol; never contains response data."""


class GrokTransportError(Exception):
    """A status request failed; never contains headers or a response body."""


def validate_origin(base_url):
    """Only the installed app's independently confirmed service origin is allowed."""
    if not isinstance(base_url, str):
        raise ValueError("A confirmed Grok service origin is required")
    url = urlsplit(base_url)
    origin = base_url.rstrip("/")
    if (origin not in ALLOWED_ORIGINS or url.scheme != "https" or url.username
            or url.password or url.query or url.fragment or url.path not in ("", "/")):
        raise ValueError("Grok service origin is not allowlisted")
    return origin


def _varint(number):
    result = bytearray()
    while number > 127:
        result.append((number & 127) | 128)
        number >>= 7
    result.append(number)
    return bytes(result)


def encode_request(agent_ids):
    """Encode field 1 only. Empty IDs never mean 'list all accounts'."""
    if isinstance(agent_ids, (str, bytes)):
        raise ValueError("agent_ids must be a collection")
    result, seen = bytearray(), set()
    for agent_id in agent_ids:
        if not isinstance(agent_id, str) or not agent_id or len(agent_id) > 256:
            raise ValueError("invalid agent ID")
        if any(ord(c) < 33 or ord(c) > 126 for c in agent_id):
            raise ValueError("invalid agent ID")
        if agent_id in seen:
            continue
        seen.add(agent_id)
        if len(seen) > MAX_AGENTS:
            raise ValueError("too many agent IDs")
        encoded = agent_id.encode("ascii")
        result.extend(b"\x0a" + _varint(len(encoded)) + encoded)
    if not seen:
        raise ValueError("at least one agent ID is required")
    return bytes(result)


def _read_varint(data, offset):
    value = 0
    for index in range(10):
        if offset >= len(data):
            raise GrokProtocolError("Truncated status protobuf")
        byte = data[offset]
        offset += 1
        if index == 9 and byte > 1:
            raise GrokProtocolError("Invalid status integer")
        value |= (byte & 127) << (7 * index)
        if byte < 128:
            return value, offset
    raise GrokProtocolError("Invalid status integer")


def _fields(data):
    offset, count = 0, 0
    while offset < len(data):
        count += 1
        if count > _MAX_FIELDS:
            raise GrokProtocolError("Too many status fields")
        tag, offset = _read_varint(data, offset)
        number, wire = tag >> 3, tag & 7
        if not 0 < number < (1 << 29):
            raise GrokProtocolError("Invalid status field")
        if wire == 0:
            value, offset = _read_varint(data, offset)
        elif wire in (1, 2, 5):
            if wire == 2:
                size, offset = _read_varint(data, offset)
            else:
                size = 8 if wire == 1 else 4
            end = offset + size
            if end > len(data):
                raise GrokProtocolError("Truncated status field")
            value, offset = data[offset:end], end
        else:
            raise GrokProtocolError("Unsupported status wire type")
        yield number, wire, value


def _wire(actual, expected):
    if actual != expected:
        raise GrokProtocolError("Unexpected status field type")


def _text(value, limit=256):
    if len(value) > limit:
        raise GrokProtocolError("Status identifier exceeds limit")
    try:
        return bytes(value).decode("utf-8")
    except UnicodeDecodeError:
        raise GrokProtocolError("Invalid status identifier") from None


def _timestamp(value):
    if value > (1 << 63) - 1:
        raise GrokProtocolError("Invalid status timestamp")
    return value


def _awaiting(data):
    # reason is an unrestricted string; do not decode it as display text.
    result = {}
    for number, wire, value in _fields(data):
        if number == 3:
            _wire(wire, 0)
            result["since_ms"] = _timestamp(value)
    return result


def _settlement(data):
    result = {}
    for number, wire, value in _fields(data):
        if number in (1, 2):
            _wire(wire, 2)
            text = _text(value)
            if number == 1:
                result["turn_id"] = text
            elif text in {"success", "error", "cancelled"}:
                result["outcome"] = text
            else:
                result["outcome"] = "unknown"
        elif number == 3:
            _wire(wire, 0)
            result["settled_at_ms"] = _timestamp(value)
    return result


def _live(data):
    result = {}
    booleans = {2: "is_running", 3: "is_composing_message", 4: "is_retrying",
                13: "has_running_subagents"}
    timestamps = {7: "updated_at_ms", 8: "stale_after_ms"}
    for number, wire, value in _fields(data):
        if number in booleans:
            _wire(wire, 0)
            result[booleans[number]] = bool(value)
        elif number in timestamps:
            _wire(wire, 0)
            result[timestamps[number]] = _timestamp(value)
        elif number == 11:
            _wire(wire, 2)
            result["session_id"] = _text(value)
        elif number == 6:
            _wire(wire, 2)
            result.setdefault("awaiting", {}).update(_awaiting(value))
        elif number == 16:
            _wire(wire, 2)
            result.setdefault("last_turn_settlement", {}).update(_settlement(value))
        # Entire activity / handoff / task fields are intentionally skipped.
    return result


def _status(data):
    result = {"is_running": False}
    for number, wire, value in _fields(data):
        if number == 1:
            _wire(wire, 2)
            result["agent_id"] = _text(value)
        elif number == 2:
            _wire(wire, 2)
            result.setdefault("live", {}).update(_live(value))
        elif number == 4:
            _wire(wire, 0)
            result["is_running"] = bool(value)
        # Field 3 (client) is never recursively parsed or converted to text.
    if not result.get("agent_id"):
        raise GrokProtocolError("Status has no agent ID")
    if "live" in result:
        result["live"].setdefault("is_running", False)
        result["live"].setdefault("has_running_subagents", False)
    return result


def decode_response(payload):
    """Return sanitized protocol fields only; no inferred working/done state."""
    if not isinstance(payload, bytes) or len(payload) > MAX_RESPONSE_BYTES:
        raise GrokProtocolError("Invalid status response size")
    rows = []
    for number, wire, value in _fields(memoryview(payload)):
        if number == 1:
            _wire(wire, 2)
            if len(rows) >= MAX_AGENTS:
                raise GrokProtocolError("Too many status records")
            rows.append(_status(value))
    return rows


class StatusClient:
    """Inject token_provider(), header_provider(), and transport explicitly.

    transport(url, headers, protobuf_body, timeout) ->
        (HTTP status, response headers, bytes).
    The future transport must bound response size, refuse redirects, and never
    log Authorization/body. This module deliberately has no network transport.
    """

    def __init__(self, *, token_provider=None, header_provider=None, transport=None,
                 base_url=DEFAULT_BASE_URL, timeout=5):
        self.url = validate_origin(base_url) + METHOD_PATH
        self.token_provider = token_provider
        self.header_provider = header_provider
        self.transport = transport
        self.timeout = max(0.1, min(float(timeout), 15))

    def list_statuses(self, agent_ids):
        ids = list(agent_ids) if not isinstance(agent_ids, (str, bytes)) else agent_ids
        body = encode_request(ids)
        if self.token_provider is None or self.header_provider is None:
            raise GrokAuthorizationRequired("Grok 登录访问尚未授权")
        if self.transport is None:
            raise GrokTransportError("Grok 状态网络读取尚未启用")
        try:
            token = self.token_provider()
            extra = self.header_provider()
        except Exception:
            raise GrokAuthorizationRequired("无法读取已授权的 Grok 登录身份") from None
        if (not isinstance(token, str) or not token or len(token) > 32768
                or any(ord(c) < 33 or ord(c) > 126 for c in token)):
            raise GrokAuthorizationRequired("Grok 登录身份不可用")
        if not isinstance(extra, Mapping):
            raise GrokAuthorizationRequired("Grok 请求身份配置不可用")
        headers = {"content-type": "application/proto", "accept": "application/proto",
                   "connect-protocol-version": "1", "x-ghost-mode": "true"}
        for key, value in extra.items():
            if (not isinstance(key, str) or key.lower() not in _HEADER_NAMES
                    or not isinstance(value, str) or len(value) > 4096
                    or any(ord(c) < 32 or ord(c) > 126 for c in value)):
                raise GrokAuthorizationRequired("Grok 请求身份配置无效")
            headers[key.lower()] = value
        headers["authorization"] = "Bearer " + token
        try:
            status, response_headers, payload = self.transport(
                self.url, headers, body, self.timeout)
        except Exception:
            raise GrokTransportError("Grok 状态请求失败") from None
        finally:
            # Avoid retaining bearer values in this client's object state.
            headers.clear()
            token = None
        if status in (401, 403):
            raise GrokAuthorizationRequired("Grok 登录已失效或无权读取状态")
        if status != 200:
            raise GrokTransportError("Grok 状态服务不可用")
        if not isinstance(response_headers, Mapping):
            raise GrokProtocolError("Invalid status response headers")
        content_type = next((v for k, v in response_headers.items()
                             if str(k).lower() == "content-type"), "")
        if not isinstance(content_type, str) or content_type.split(";", 1)[0].strip().lower() != "application/proto":
            raise GrokProtocolError("Unexpected status response format")
        wanted = set(ids)
        return [row for row in decode_response(payload) if row["agent_id"] in wanted]
