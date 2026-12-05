"""Authenticated, serial uploads to the five LCDs of a Times Gate HW 400.

The caller owns rendering and refresh cadence. Images are complete 128x128
frames; there is no pixel readback and a successful ACK is not visual proof.
This transport never changes brightness, power, or the native clock preset.
"""
import base64
from io import BytesIO
import ipaddress
import json
import math
import threading
import urllib.error
import urllib.request

from PIL import Image


class TimesGateError(RuntimeError):
    """A rejected command or failed transfer, without credentials/payload data."""


class TimesGate:
    SCREEN_COUNT = 5
    SCREEN_SIZE = (128, 128)
    MAX_FRAMES = 24
    JPEG_QUALITY = 92

    def __init__(self, config):
        try:
            self.ip = str(ipaddress.IPv4Address(config["ip"]))
        except (KeyError, ValueError, TypeError):
            raise ValueError("Times Gate config needs a valid IPv4 address") from None
        token = config.get("local_token")
        if type(token) is not int or not 1 <= token <= 2147483647:
            raise ValueError("Times Gate local_token must be a positive integer")
        if config.get("hardware", 400) != 400:
            raise ValueError("This transport supports Times Gate hardware 400 only")
        timeout = config.get("timeout", 8)
        if isinstance(timeout, bool) or not isinstance(timeout, (int, float)) or not math.isfinite(timeout) or timeout <= 0:
            raise ValueError("Times Gate timeout must be a positive number")
        self._token = token
        self._timeout = timeout
        self._url = "http://{}/post".format(self.ip)
        self._opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        self._lock = threading.RLock()
        self._pic_id = 0
        self._counter_ready = False
        self._request_count = 0
        self._request_bytes = 0
        self._jpeg_bytes = 0

    def _redact(self, value):
        if isinstance(value, dict):
            return {
                key: "[redacted]" if any(word in str(key).lower() for word in ("token", "password", "secret"))
                else self._redact(item)
                for key, item in value.items()
            }
        if isinstance(value, list):
            return [self._redact(item) for item in value]
        if isinstance(value, str):
            return value.replace(str(self._token), "[redacted]")
        return value

    @staticmethod
    def _has_token(value):
        if isinstance(value, dict):
            return any(str(key).lower() == "localtoken" or TimesGate._has_token(item)
                       for key, item in value.items())
        if isinstance(value, list):
            return any(TimesGate._has_token(item) for item in value)
        return False

    def request(self, command):
        """Send one command, inject the configured token, and require a valid ACK.

        No retries: an interrupted write may have reached the display already.
        The returned response is redacted so callers can safely log it.
        """
        if not isinstance(command, dict) or not isinstance(command.get("Command"), str) or not command["Command"]:
            raise ValueError("A Times Gate request needs a Command string")
        if self._has_token(command):
            raise ValueError("LocalToken is supplied by the transport, not command payloads")
        name = self._redact(command["Command"])
        with self._lock:
            try:
                body = json.dumps({**command, "LocalToken": self._token},
                                  ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")
            except (TypeError, ValueError):
                raise ValueError("Times Gate command must contain valid JSON values") from None
            req = urllib.request.Request(self._url, data=body,
                                         headers={"Content-Type": "application/json"}, method="POST")
            self._request_count += 1
            self._request_bytes += len(body)
            try:
                with self._opener.open(req, timeout=self._timeout) as response:
                    status = response.status
                    raw = response.read()
            except urllib.error.HTTPError as error:
                raise TimesGateError("{}: HTTP {}".format(name, error.code)) from None
            except (urllib.error.URLError, TimeoutError, OSError) as error:
                # Network exceptions can contain request data; expose only type.
                raise TimesGateError("{}: network failure ({})".format(name, type(error).__name__)) from None
            if not 200 <= status < 300:
                raise TimesGateError("{}: HTTP {}".format(name, status))
            try:
                result = json.loads(raw)
            except (ValueError, UnicodeError):
                raise TimesGateError("{}: response is not valid JSON".format(name)) from None
            if not isinstance(result, dict):
                raise TimesGateError("{}: expected a JSON object response".format(name))
            code = result.get("error_code")
            if type(code) is not int or code != 0:
                reason = self._redact(str(code)) if "error_code" in result else "missing error_code"
                raise TimesGateError("{}: device rejected request ({})".format(name, reason))
            return self._redact(result)

    def read_conf(self):
        return self.request({"Command": "Channel/GetAllConf"})

    def read_channel_state(self):
        """Channel indices only; these do not prove which overlay is visible."""
        return self.request({"Command": "Channel/GetIndex"})

    def snapshot(self):
        """Saveable settings, without claiming enough data to restore clock IDs."""
        return {"ip": self.ip, "hardware": 400, "conf": self.read_conf(),
                "channels": self.read_channel_state()}

    def reset_pic_counter(self):
        """Call once when taking over uploads; never reset automatically on error."""
        with self._lock:
            response = self.request({"Command": "Draw/ResetHttpGifId"})
            self._pic_id = 0
            self._counter_ready = True
            return response

    @classmethod
    def _encode_frame(cls, image):
        if not isinstance(image, Image.Image) or image.size != cls.SCREEN_SIZE:
            raise ValueError("Each Times Gate frame must be a 128x128 PIL image")
        if image.mode != "RGB":
            raise ValueError("Times Gate frames must be RGB images")
        output = BytesIO()
        image.save(output, "JPEG", quality=cls.JPEG_QUALITY, subsampling=0)
        return output.getvalue()

    def push_frames(self, frames_by_screen, speed_ms=500):
        """Upload static panels in one batch, then each animation in frame order.

        All frames are validated before writing. Each animation uses one shared
        PicID; IDs are allocated globally in actual send order and never reused
        after a partial failure. Keep rendered animations around 12 frames; the
        hard limit is 24 per screen to bound memory and transfer size.
        """
        if not isinstance(frames_by_screen, dict):
            raise ValueError("frames_by_screen must map screen indices to frame lists")
        if type(speed_ms) is not int or not 50 <= speed_ms <= 60000:
            raise ValueError("speed_ms must be an integer from 50 to 60000")
        encoded = {}
        for screen, frames in frames_by_screen.items():
            if type(screen) is not int or screen not in range(self.SCREEN_COUNT):
                raise ValueError("Times Gate screen indices must be integers from 0 to 4")
            if not isinstance(frames, (list, tuple)) or not 1 <= len(frames) <= self.MAX_FRAMES:
                raise ValueError("Each screen needs between 1 and 24 frames")
            encoded[screen] = [self._encode_frame(frame) for frame in frames]

        with self._lock:
            if encoded and not self._counter_ready:
                raise TimesGateError("Reset the picture counter before uploading frames")
            start_requests, start_bytes = self._request_count, self._request_bytes
            # Static panels must be allocated first because they are sent first.
            # Reserving IDs in LCD order would send a lower animation ID later.
            screen_order = sorted(s for s, frames in encoded.items() if len(frames) == 1)
            screen_order += sorted(s for s, frames in encoded.items() if len(frames) > 1)
            commands = {}
            for screen in screen_order:
                self._pic_id += 1
                mask = [int(index == screen) for index in range(self.SCREEN_COUNT)]
                commands[screen] = [{
                    "Command": "Draw/SendHttpGif", "LcdArray": mask,
                    "PicNum": len(encoded[screen]), "PicWidth": 128,
                    "PicOffset": offset, "PicID": self._pic_id,
                    "PicSpeed": speed_ms,
                    "PicData": base64.b64encode(frame).decode("ascii"),
                } for offset, frame in enumerate(encoded[screen])]

            static_screens = [s for s in screen_order if len(commands[s]) == 1]
            if static_screens:
                payloads = [commands[s][0] for s in static_screens]
                self.request(payloads[0] if len(payloads) == 1 else
                             {"Command": "Draw/CommandList", "CommandList": payloads})
                self._jpeg_bytes += sum(len(encoded[s][0]) for s in static_screens)
            for screen in screen_order:
                if len(commands[screen]) == 1:
                    continue
                for offset, command in enumerate(commands[screen]):
                    try:
                        self.request(command)
                    except TimesGateError as error:
                        raise TimesGateError("Screen {} frame {}/{}: {}".format(
                            screen, offset + 1, len(commands[screen]), error)) from None
                    self._jpeg_bytes += len(encoded[screen][offset])

            return {
                "screens": {str(s): {"frames": len(encoded[s]),
                                      "jpeg_bytes": sum(map(len, encoded[s]))} for s in sorted(encoded)},
                "frames": sum(map(len, encoded.values())),
                "jpeg_bytes": sum(len(frame) for frames in encoded.values() for frame in frames),
                "request_bytes": self._request_bytes - start_bytes,
                "requests": self._request_count - start_requests,
                "total_request_bytes": self._request_bytes,
                "total_jpeg_bytes": self._jpeg_bytes,
                "pic_id": self._pic_id,
            }
