"""Authenticated RAM-frame transport for Agent Screen firmware (no flash writes)."""
import hashlib
import http.client
import io
import ipaddress
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile
import threading
import time
import uuid
from urllib.parse import urlencode

from PIL import Image, ImageChops

ROOT = Path(__file__).resolve().parent
KEY_FILE = ROOT / "firmware" / "credentials.local.json"
_RGB565_LEVELS = [value & 248 for value in range(256)] + [value & 252 for value in range(256)] + [value & 248 for value in range(256)]


def _area(box):
    return (box[2] - box[0]) * (box[3] - box[1])


def _tight_box(mask, box):
    inside = mask.crop(box).getbbox()
    return (box[0] + inside[0], box[1] + inside[1], box[0] + inside[2], box[1] + inside[3]) if inside else None


def _best_split(mask, box):
    """Find a useful two-way split without scanning individual pixels in Python."""
    x, y, right, bottom = box
    projections = mask.crop(box).getprojection()
    best, saving = None, 0
    for axis, projection in enumerate(projections):
        length = len(projection)
        cuts = {length // 4, length // 2, length * 3 // 4}
        gaps, start = [], None
        for index, occupied in enumerate(projection + [1]):
            if not occupied and start is None:
                start = index
            elif occupied and start is not None:
                gaps.append((index - start, (index + start) // 2))
                start = None
        cuts.update(at for _, at in sorted(gaps, reverse=True)[:4])
        for cut in cuts:
            if not 0 < cut < length:
                continue
            halves = ((x, y, x + cut, bottom), (x + cut, y, right, bottom)) if axis == 0 else (
                (x, y, right, y + cut), (x, y + cut, right, bottom))
            pieces = [_tight_box(mask, half) for half in halves]
            if any(piece is None for piece in pieces):
                continue
            saved = _area(box) - sum(_area(piece) for piece in pieces)
            if saved > saving:
                best, saving = pieces, saved
    return saving, best


def changed_rectangles(image, previous, max_rects=4):
    """Cover all visible RGB565 changes with at most a few small rectangles.

    ASR2 draws while receiving. Avoid repainting the large unchanged region
    between distant stars/objects, but keep compact dot animations and dense motion in
    one request. This is a serial group of patches, not an atomic transaction.
    """
    if image.size != (240, 240) or previous.size != (240, 240):
        raise ValueError("Frames must be 240x240")
    if type(max_rects) is not int or not 1 <= max_rects <= 4:
        raise ValueError("Use one to four patch rectangles")
    current565 = image.convert("RGB").point(_RGB565_LEVELS)
    previous565 = previous.convert("RGB").point(_RGB565_LEVELS)
    red, green, blue = ImageChops.difference(current565, previous565).split()
    mask = ImageChops.lighter(ImageChops.lighter(red, green), blue)
    box = mask.getbbox()
    if box is None:
        return []
    # The normal working dot animation is roughly 60x60; preserve its single-request
    # cadence and avoid spending more HTTP round trips on already small changes.
    if _area(box) <= 4096 or max_rects == 1:
        return [box]
    boxes = [box]
    while len(boxes) < max_rects:
        choices = [(_best_split(mask, candidate), index) for index, candidate in enumerate(boxes)]
        (saving, pieces), index = max(choices, key=lambda value: value[0][0])
        if not pieces or saving <= 0:
            break
        boxes[index:index + 1] = pieces
    total = sum(_area(piece) for piece in boxes)
    if _area(box) - total < 4096 or total > _area(box) * 0.6:
        return [box]
    return sorted(boxes, key=lambda piece: (piece[1], piece[0]))


def encode_patch(image, box=None):
    """ASR2: x,y,w,h then big-endian (run length, RGB565) pairs."""
    if image.size != (240, 240):
        raise ValueError("Frame must be 240x240")
    box = (0, 0, image.width, image.height) if box is None else box
    if len(box) != 4 or any(type(value) is not int for value in box):
        raise ValueError("Invalid frame rectangle")
    x, y, right, bottom = box
    if not (0 <= x < right <= 240 and 0 <= y < bottom <= 240):
        raise ValueError("Frame rectangle is outside the display")
    data = image.crop(box).convert("RGB").tobytes()
    output = bytearray(b"ASR2" + struct.pack(">HHHH", x, y, right - x, bottom - y))
    color, length = None, 0
    for at in range(0, len(data), 3):
        value = ((data[at] & 248) << 8) | ((data[at + 1] & 252) << 3) | (data[at + 2] >> 3)
        if value == color and length < 65535:
            length += 1
        else:
            if length:
                output.extend(struct.pack(">HH", length, color))
            color, length = value, 1
    if length:
        output.extend(struct.pack(">HH", length, color))
    return bytes(output)


class NativeDevice:
    def __init__(self, ip, runtime):
        address = ipaddress.ip_address(ip)
        if address.version != 4 or not address.is_private:
            raise ValueError("Use the display's private IPv4 address")
        self.base, self.runtime = "http://" + str(address), Path(runtime)
        self.key = None

    def auth_key(self):
        if self.key is None:
            installed_key = self.runtime / "native-credentials.json"
            config_data = json.loads((installed_key if installed_key.is_file() else KEY_FILE).read_text())
            self.key = config_data.get("key") or config_data.get("api_key")
        if not isinstance(self.key, str) or not re.fullmatch(r"[a-fA-F0-9]{64}", self.key):
            raise RuntimeError("Device key is missing or invalid")
        return self.key

    def _request(self, endpoint, method="GET", body=None, frame=None, form_file=None, raw=False):
        args = ["/usr/bin/curl", "--silent", "--show-error", "--fail", "--noproxy", "*",
                "--connect-timeout", "1", "--max-time", "3", "--request", method]
        config = b""
        if method != "GET":
            config = ('header = "X-AgentScreen-Key: ' + self.auth_key() + '"\n').encode()
            args.extend(["--config", "-"])
        if frame is not None:
            args.extend(["--form", "frame=@" + str(frame) + ";filename=frame.rle;type=application/octet-stream"])
        elif form_file is not None:
            args.extend(["--header", "Content-Type: application/x-www-form-urlencoded",
                         "--data-binary", "@" + str(form_file)])
        elif body is not None:
            args.extend(["--header", "Content-Type: application/json", "--data-binary", json.dumps(body)])
        args.append(self.base + endpoint)
        result = subprocess.run(args, input=config, capture_output=True)
        if result.returncode:
            # Do not put authenticated command lines or headers into logs.
            raise RuntimeError("Device request failed (curl {})".format(result.returncode))
        if raw:
            return result.stdout
        try:
            return json.loads(result.stdout)
        except (ValueError, UnicodeDecodeError) as exc:
            raise RuntimeError("Device returned invalid JSON") from exc

    def state(self):
        value = self._request("/api/status")
        if value.get("product") != "AgentScreen" or value.get("v") != 1:
            raise RuntimeError("Not Agent Screen firmware")
        return value

    def set_brightness(self, value):
        response = self._request("/api/settings", "POST", {"brightness": value})
        if response.get("ok") is False:
            raise RuntimeError("Brightness was not accepted")
        if self.state().get("brightness") != value:
            raise RuntimeError("Device did not confirm brightness")

    def heartbeat(self):
        return self._request("/api/heartbeat", "POST", {})

    def configure_wifi(self, ssid, password):
        if not isinstance(ssid, str) or "\0" in ssid:
            raise ValueError("Wi-Fi 名称需要 1–32 字节")
        if not isinstance(password, str) or "\0" in password:
            raise ValueError("Wi-Fi 密码格式无效")
        try:
            ssid_bytes, password_bytes = ssid.encode("utf-8"), password.encode("utf-8")
        except UnicodeEncodeError:
            # Encoding exceptions may include part of the supplied credential.
            raise ValueError("Wi-Fi 设置包含无效字符") from None
        if not 1 <= len(ssid_bytes) <= 32:
            raise ValueError("Wi-Fi 名称需要 1–32 字节")
        if len(password_bytes) > 64:
            raise ValueError("Wi-Fi 密码格式无效")
        # Both the authorization key and network password stay out of argv.
        with tempfile.NamedTemporaryFile(prefix="agent-wifi-", suffix=".form") as stream:
            stream.write(urlencode({"ssid": ssid, "password": password}).encode())
            stream.flush()
            response = self._request("/wifi", "POST", form_file=Path(stream.name), raw=True)
        if response.strip() != "连接中。成功后设备会显示网络地址。".encode("utf-8"):
            raise RuntimeError("无法确认小屏是否收到 Wi-Fi 配置")
        # The firmware acknowledges before association. Only a later status read
        # over the intended LAN can confirm that the display joined it.
        return {"ok": True, "status": "submitted", "connected": False}

    def frame(self, image, box=None):
        self.runtime.mkdir(exist_ok=True)
        with tempfile.NamedTemporaryFile(prefix="native-frame-", suffix=".rle", dir=self.runtime) as stream:
            stream.write(encode_patch(image, box))
            stream.flush()
            reply = self._request("/api/frame", "POST", frame=Path(stream.name))
        if reply.get("ok") is not True:
            raise RuntimeError("Frame was not accepted")
        return reply


def probe_native(ip, runtime):
    client = NativeDevice(ip, runtime)
    try:
        client.state()
    except (OSError, RuntimeError, ValueError):
        return None
    return client


class FrameConnection:
    """One serial HTTP connection for RAM frames and their heartbeat.

    The ESP closes it when another client needs service or after two idle
    seconds. Respect that response and reconnect without a process per frame.
    """
    def __init__(self, device):
        self.device, self.runtime = device, device.runtime
        self.host = device.base.removeprefix("http://")
        self.connection = None

    def close(self):
        if self.connection is not None:
            self.connection.close()
            self.connection = None

    def _send(self, endpoint, body, content_type):
        headers = {"X-AgentScreen-Key": self.device.auth_key(), "Connection": "keep-alive",
                   "Content-Type": content_type}
        for attempt in range(2):
            try:
                if self.connection is None:
                    self.connection = http.client.HTTPConnection(self.host, timeout=3)
                self.connection.request("POST", endpoint, body, headers)
                response = self.connection.getresponse()
                data = response.read(4097)
                status = response.status
                if response.will_close or len(data) > 4096:
                    self.close()
                if not 200 <= status < 300:
                    raise RuntimeError("Device request failed (HTTP {})".format(status))
                if len(data) > 4096:
                    raise RuntimeError("Device response is too large")
                value = json.loads(data)
                if not isinstance(value, dict):
                    raise ValueError("Invalid device response")
                return value
            except (OSError, http.client.HTTPException):
                self.close()
                if attempt:
                    raise RuntimeError("Device connection interrupted") from None
            except (ValueError, RuntimeError):
                self.close()
                raise

    def heartbeat(self):
        return self._send("/api/heartbeat", b"{}", "application/json")

    def frame(self, image, box=None):
        boundary = "AgentScreen" + uuid.uuid4().hex
        data = encode_patch(image, box)
        body = ("--" + boundary + '\r\nContent-Disposition: form-data; name="frame"; filename="frame.rle"'
                '\r\nContent-Type: application/octet-stream\r\n\r\n').encode()
        body += data + ("\r\n--" + boundary + "--\r\n").encode()
        response = self._send("/api/frame", body, "multipart/form-data; boundary=" + boundary)
        if response.get("ok") is not True:
            raise RuntimeError("Frame was not accepted")
        return response


class FramePlayer:
    """Play the real preview frames into device RAM; recover with a full frame."""
    def __init__(self, device, path):
        self.device = FrameConnection(device) if isinstance(device, NativeDevice) else device
        self.path = Path(path)
        self.device.runtime.mkdir(parents=True, exist_ok=True)
        self._stop = threading.Event()
        self._lock = threading.Lock()
        self._state = {"revision": "", "last_success": 0, "error": None}
        self._thread = threading.Thread(target=self._run, name="AgentScreenFrames", daemon=True)

    def start(self):
        self._thread.start()

    def stop(self):
        self._stop.set()
        self._thread.join(timeout=4)
        if isinstance(self.device, FrameConnection):
            self.device.close()

    def state(self):
        with self._lock:
            return dict(self._state)

    def wait_revision(self, revision, timeout=5):
        until = time.monotonic() + timeout
        while time.monotonic() < until:
            state = self.state()
            if state["revision"] == revision and state["error"] is None:
                return True
            self._stop.wait(0.05)
        return False

    def _report(self, **fields):
        with self._lock:
            self._state.update(fields)
            value = dict(self._state)
        path = self.device.runtime / "player-status.json"
        temporary = path.with_suffix(".tmp")
        try:
            temporary.write_text(json.dumps(value))
            temporary.replace(path)
        except OSError:
            pass  # A diagnostic-file failure must not stop the heartbeat.

    @staticmethod
    def _playlist(image):
        comment = image.info.get("comment", b"")
        prefix = b"agent-screen-carousel:"
        try:
            value = json.loads(comment[len(prefix):]) if comment.startswith(prefix) else {}
            counts = value.get("page_frame_counts", [])
            keys = value.get("session_keys", [])
            if (value.get("transport") == "native" and len(counts) == len(keys) > 0
                    and all(type(n) is int and n > 0 for n in counts)
                    and sum(counts) == image.n_frames):
                return keys, counts
        except (ValueError, TypeError, AttributeError):
            pass
        return None

    @staticmethod
    def _retained_index(index, previous, current):
        if previous is None or current is None or previous[0] != current[0]:
            return 0
        offset = 0
        for page, count in enumerate(previous[1]):
            if index < offset + count:
                phase = (index - offset) / count
                return sum(current[1][:page]) + min(current[1][page] - 1, int(phase * current[1][page]))
            offset += count
        return 0

    def _run(self):
        stamp, image, revision, previous, force_full = None, None, "", None, True
        next_frame, next_ping, report_at, index = 0, 0, 0, 0
        playlist, dropped, presented = None, 0, 0
        started = time.monotonic()
        while not self._stop.is_set():
            try:
                current = self.path.stat().st_mtime_ns
                now = time.monotonic()
                if current != stamp:
                    data = self.path.read_bytes()
                    candidate = Image.open(io.BytesIO(data))
                    candidate.load()
                    new_playlist = self._playlist(candidate)
                    retained = self._retained_index(index, playlist, new_playlist)
                    playlist = new_playlist
                    image, stamp = candidate, current
                    revision = hashlib.sha256(data).hexdigest()
                    # The previous RAM frame is still valid after a local
                    # preview rewrite. Diff against it; only connection loss,
                    # needs_frame or initial startup requires a full repaint.
                    index, next_frame = retained, now
                if now >= next_ping:
                    status = self.device.heartbeat()
                    if status.get("needs_frame", False):
                        force_full = True
                        self._report(revision="", error="WaitingForFullFrame")
                    next_ping = now + 4
                if image is not None and (now >= next_frame or force_full):
                    if force_full:
                        next_frame = now
                    began = time.monotonic()
                    image.seek(index)
                    frame = image.convert("RGB")
                    boxes = [None] if previous is None or force_full else changed_rectangles(frame, previous)
                    for box in boxes:
                        self.device.frame(frame, box)
                    # Do not advance this baseline until every patch has been
                    # acknowledged. A failed partial group goes through the
                    # existing full-frame recovery path on the next iteration.
                    previous, force_full = frame, False
                    duration = max(0.08, image.info.get("duration", 1000) / 1000)
                    # Upload/drawing time is part of a frame, not an additional
                    # delay. Skip expired images so a 30s page remains 30s even
                    # when the network cannot present every dot animation phase.
                    next_frame += duration
                    index = (index + 1) % getattr(image, "n_frames", 1)
                    finished = time.monotonic()
                    frame_ms = (finished - began) * 1000
                    presented += 1
                    for _ in range(getattr(image, "n_frames", 1)):
                        if finished <= next_frame:
                            break
                        image.seek(index)
                        following = max(0.08, image.info.get("duration", 1000) / 1000)
                        if next_frame + following > finished:
                            break
                        next_frame += following
                        index = (index + 1) % getattr(image, "n_frames", 1)
                        dropped += 1
                    state = self.state()
                    if now >= report_at or state["revision"] != revision or state["error"] is not None:
                        self._report(revision=revision, last_success=time.time(), error=None,
                                     frame_ms=round(frame_ms, 1), frame_index=index,
                                     frames=getattr(image, "n_frames", 1), dropped_frames=dropped,
                                     fps=round(presented / max(0.001, finished - started), 1))
                        report_at = now + 2
                self._stop.wait(max(0.001, min(0.02, next_frame - time.monotonic())))
            except Exception as exc:
                force_full = True
                self._report(error=type(exc).__name__)
                self._stop.wait(1)
