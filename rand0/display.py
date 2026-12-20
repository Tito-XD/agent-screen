# /// script
# requires-python = ">=3.10"
# dependencies = ["pillow==12.2.0", "websockets==17.4"]
# ///
"""Single-client Agent Screen display for the stock Rand/0 LAN protocol."""
from __future__ import annotations

import argparse
import fcntl
import ipaddress
import json
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import socket
import time

from websockets import WebSocketException
from websockets.sync.client import connect

from panel import render
from sources import read_snapshot

CHORD = 0.100
POLL = 2.5
MIN_REFRESH = 1.25
DETAIL_TIME = 30
STATE = Path(__file__).resolve().parents[1] / "state" / "rand0"


class Buttons:
    """The board reports two ordinary short presses, in either order, for a chord."""
    def __init__(self):
        self.pending = None
        self.deadline = 0.

    def push(self, key, now):
        if self.pending and self.pending != key and now <= self.deadline:
            self.pending = None
            return "both"
        previous = self.pending
        self.pending, self.deadline = key, now + CHORD
        return previous

    def flush(self, now):
        if self.pending and now >= self.deadline:
            previous, self.pending = self.pending, None
            return previous


class Reader:
    def __init__(self):
        self.view = {"status": "offline", "pages": []}
        self.index = 0
        self.detail_until = 0.

    def replace(self, view):
        old = self.view["pages"]
        current = old[self.index] if old else {}
        known = {p["request"] for p in old if p["request"]}
        pages = view["pages"]
        self.view = view
        # Keep the selected session across reordering. A new request takes priority once.
        selected = next((i for i, p in enumerate(pages) if p["key"] == current.get("key")), 0)
        self.index = next((i for i, p in enumerate(pages)
                           if p["request"] and p["request"] not in known), selected)
        if not pages or any(current.get(k) != pages[self.index][k] for k in ("key", "state", "request")):
            self.detail_until = 0.

    def press(self, key, now):
        pages = self.view["pages"]
        if not pages:
            return
        if key == "both":
            self.detail_until = 0. if self.detail_until > now else now + DETAIL_TIME
        elif key in ("up", "down"):
            self.index = (self.index + (1 if key == "down" else -1)) % len(pages)
            self.detail_until = 0.

    def frame(self, now):
        return render(self.view, self.index, now < self.detail_until).tobytes()


def drive(ws, redact, stop):
    buttons = Buttons()
    reader = Reader()
    last_sent = future = None
    next_poll = next_send = 0.
    dirty = False
    # Never block the 100 ms button window on a snapshot subprocess.
    with ThreadPoolExecutor(max_workers=1) as pool:
        while not stop.exists():
            now = time.monotonic()
            if future is not None and future.done():
                reader.replace(future.result())
                future = None
                dirty = True
            if future is None and now >= next_poll:
                future = pool.submit(read_snapshot, private_text=not redact)
                next_poll = now + POLL
            if key := buttons.flush(now):
                reader.press(key, now)
                dirty = True
                print("按键", key, flush=True)
            if reader.detail_until and now >= reader.detail_until:
                reader.detail_until = 0.
                dirty = True
            # Coalesce inputs during e-ink refresh and only transmit changed pixels.
            if dirty and now >= next_send:
                frame = reader.frame(now)
                dirty = False
                if frame != last_sent:
                    if len(frame) != 5000:
                        raise ValueError("黑白帧长度错误")
                    ws.send(frame)
                    last_sent = frame  # A send does not imply physical refresh acknowledgement.
                    next_send = now + MIN_REFRESH
                    print("已发送", reader.view["status"], len(frame), flush=True)
            try:
                raw = ws.recv(timeout=0.05)
            except TimeoutError:
                continue
            if not isinstance(raw, str):
                continue
            try:
                message = json.loads(raw)
            except (ValueError, RecursionError):
                continue
            if not isinstance(message, dict):
                continue
            if message.get("type") == "error":
                if message.get("error") in ("queue_busy", "no_memory"):
                    last_sent = None
                    dirty = True
                    next_send = time.monotonic() + 3
                    continue
                raise RuntimeError("设备拒绝画面或已有其他客户端接管")
            key = message.get("key")
            if message.get("type") == "key" and message.get("action") == "short" and key in ("up", "down"):
                now = time.monotonic()
                if action := buttons.push(key, now):
                    reader.press(action, now)
                    dirty = True
                    print("按键", action, flush=True)
        # Clear the last title when stopped from this Mac while the display is reachable.
        ws.send(render({"status": "private"}).tobytes())


def private_ip(text):
    addr = ipaddress.IPv4Address(text)
    if not any(addr in ipaddress.ip_network(net) for net in ("192.168.0.0/16", "10.0.0.0/8", "172.16.0.0/12")):
        raise argparse.ArgumentTypeError("请填写 Rand/0 显示的局域网 IPv4 地址")
    return str(addr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ip", type=private_ip, nargs="?")
    parser.add_argument("--redact", action="store_true", help="隐藏标题与步骤原文")
    parser.add_argument("--stop", action="store_true", help="停止本机的 Rand/0 投送")
    args = parser.parse_args()
    STATE.mkdir(parents=True, exist_ok=True, mode=0o700)
    stop = STATE / "stop"
    if args.stop:
        stop.touch(mode=0o600)
        return
    if not args.ip:
        parser.error("请填写 Rand/0 屏幕上的 IP")
    with (STATE / "display.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit("Rand/0 投送已在运行。")
        stop.unlink(missing_ok=True)
        try:
            # A pre-connected socket restricts the destination to the selected LAN peer.
            with socket.create_connection((args.ip, 80), timeout=6) as peer, connect(
                f"ws://{args.ip}/display/bw", sock=peer, proxy=None, compression=None,
                open_timeout=6, close_timeout=2, max_size=2048, ping_interval=30, ping_timeout=15
            ) as ws:
                (STATE / "ip").write_text(args.ip + "\n")
                print("已连接 Rand/0", flush=True)
                drive(ws, args.redact, stop)
        except KeyboardInterrupt:
            pass
        except (OSError, WebSocketException, RuntimeError) as error:
            raise SystemExit(f"连接结束（{type(error).__name__}）。请检查显示屏模式与 IP 地址。")


if __name__ == "__main__":
    main()
