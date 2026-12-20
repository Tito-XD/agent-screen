"""Local-only Agent Screen adapter for a Toursline 32×16 panel. No Bluetooth writes."""
import argparse
from functools import lru_cache
from io import BytesIO
import json
import math
import os
from pathlib import Path
import sys
import tempfile
import time

from PIL import Image, ImageColor

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
import dot_matrix as dots
from identities import AGENTS, NEUTRAL, canonical_source
from lettering import STATUS, label

CACHE = Path.home() / "Library/Application Support/Agent Screen/runtime/rust-collector.json"
OUT = ROOT / "artifacts/toursline"
ORDER = ("approval", "question", "waiting", "error", "working", "done")


def select(cache, now):
    """Use only the current shared, public-facing view. Never copy session data."""
    if not isinstance(cache, dict) or cache.get("version") != 1:
        return None
    view = cache.get("view")
    if not isinstance(view, dict):
        return None
    stamp = view.get("now")
    presence = view.get("presence")
    if (type(stamp) not in (int, float) or not -2 <= now - stamp <= 15
            or view.get("source_fresh") is not True or view.get("display_hold")
            or view.get("paused") or view.get("mode") != "work"
            or not isinstance(presence, dict) or presence.get("available") is not True
            or presence.get("away") is not False or presence.get("locked") is not False):
        return None
    pages = view.get("pages")
    if isinstance(pages, list):
        for state in ORDER:
            for row in pages:
                if isinstance(row, dict) and row.get("state") == state:
                    agent = canonical_source(row.get("source"))
                    return state, agent if agent in AGENTS else "default"
    return None


@lru_cache(maxsize=24)
def encode(state, agent):
    scene = dots.specification()["agent_status"]["states"][state]
    color = AGENTS.get(agent, ("", NEUTRAL))[1]
    spec = dots.specification()
    anim = spec["animation"]
    size = spec["agent_status"]["grid"]
    center = (size - 1) / 2
    pitch = 1 / center
    rgb = ImageColor.getrgb(color)
    palette = bytes(round(channel * level / 63) for level in range(64) for channel in rgb)
    palette += bytes((204, 217, 242)) + bytes(STATUS[state][1])
    duration = round(anim["period_seconds"] * 1000 / anim["frames"])
    count = {"metaballs": anim["frames"], "breathe": round(spec["waiting"]["upstream_duration_ms"] / duration),
             "check": 1, "cross": 1}[scene]
    frames = []
    for index in range(count):
        frame = Image.new("P", (32, 16))
        frame.putpalette(palette)
        for row in range(size):
            for col in range(size):
                u, v = (col - center) * pitch, (row - center) * pitch
                if math.hypot(u, v) > 1 + pitch / 2:
                    continue
                field = dots._light(scene, u, v, index / count, pitch)
                light = anim["base_light"] + (1 - anim["base_light"]) * min(1, max(0, field))
                frame.putpixel((col, row + 2), round(light * 63))
        label(frame, agent, state, index, count)
        frames.append(frame)
    data = BytesIO()
    if count == 1:
        frames[0].convert("RGB").save(data, format="BMP")
        return "bmp", data.getvalue()
    frames[0].save(data, format="GIF", save_all=True, append_images=frames[1:], duration=duration,
                   loop=0, optimize=False, disposal=2, palette=palette)
    return "gif", data.getvalue()


def update(cache_file=CACHE, output=OUT):
    try:
        current = select(json.loads(cache_file.read_bytes()), time.time())
    except (OSError, ValueError, RecursionError):
        current = None
    if current is None:
        for ext in ("bmp", "gif"):
            (output / ("current." + ext)).unlink(missing_ok=True)
        return "No active preview"
    ext, data = encode(*current)
    output.mkdir(parents=True, exist_ok=True)
    target = output / ("current." + ext)
    if not target.exists() or target.read_bytes() != data:
        with tempfile.NamedTemporaryFile(dir=output, delete=False) as temp:
            temp.write(data)
        os.replace(temp.name, target)
    target.with_suffix(".bmp" if ext == "gif" else ".gif").unlink(missing_ok=True)
    return f"{target.name} · {len(data)} bytes"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--watch", action="store_true")
    previous = None
    watch = parser.parse_args().watch
    try:
        while True:
            message = update()
            if message != previous:
                print(message, flush=True)
                previous = message
            if not watch:
                break
            time.sleep(2)
    except KeyboardInterrupt:
        pass
