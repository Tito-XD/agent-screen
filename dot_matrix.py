"""Native dot rendering from the shared Dots Engine visual data.

The 5x7 glyphs and Agent Status / Thinking scenes are adapted from Dots Engine.
Their terms are
in licenses/LICENSE-DotsEngine.txt; these assets are not plain-MIT project code.
No session reads, files written, or device communication occur here.
"""
from functools import lru_cache
import json
import math
from pathlib import Path

from PIL import Image, ImageColor, ImageDraw
from settings import DOT_PATTERNS


@lru_cache(maxsize=1)
def specification():
    return json.loads((Path(__file__).parent / "visuals" / "dot-matrix.json").read_text())


def draw_text(image, text, xy, pitch, radius, color):
    """Draw fixed-cell numerals; xy is the visible top-left glyph boundary."""
    glyphs = specification()["font"]["glyphs"]
    pen = ImageDraw.Draw(image)
    origin_x, origin_y = xy
    for index, character in enumerate(str(text)):
        rows = glyphs.get(character)
        if rows is None:
            continue
        for row, cells in enumerate(rows):
            for column, lit in enumerate(cells):
                if lit == "1":
                    x = origin_x + index * 6 * pitch + column * pitch + radius
                    y = origin_y + row * pitch + radius
                    pen.ellipse((x - radius, y - radius, x + radius, y + radius), fill=color)


def _mix(foreground, background, level):
    return tuple(round(b + (f - b) * max(0.0, min(1.0, level)))
                 for f, b in zip(foreground, background))


def static_phase():
    return specification()["animation"]["static_phase"]


def _paint(distance, pitch, config):
    d = distance / pitch - config["bold"]
    fill = max(0.0, min(1.0, 0.5 - d))
    halo = math.exp(-d / config["glow"]) * 0.45 if d > 0 and config["glow"] > 0 else 0.0
    return max(fill, halo)


def _segment_distance(u, v, start, end):
    dx, dy = end[0] - start[0], end[1] - start[1]
    denominator = dx * dx + dy * dy
    ratio = max(0.0, min(1.0, ((u - start[0]) * dx + (v - start[1]) * dy) / denominator)) if denominator else 0.0
    return math.hypot(u - start[0] - ratio * dx, v - start[1] - ratio * dy)


def _light(scene, u, v, phase, pitch):
    """Sample only the scene selected by observed state, never a demo sequence."""
    if scene == "metaballs":
        config = specification()["metaballs"]
        angle = math.tau * phase
        distance = None
        for ball in config["balls"]:
            x = ball["x_amplitude"] * (math.cos if ball["x_cos"] else math.sin)(angle * ball["x_frequency"])
            y = ball["y_amplitude"] * (math.cos if ball["y_cos"] else math.sin)(angle * ball["y_frequency"])
            current = math.hypot(u - x, v - y) - ball["radius"]
            if distance is None:
                distance = current
            else:
                blend = config["blend"]
                weight = max(0.0, min(1.0, 0.5 + 0.5 * (current - distance) / blend))
                distance = current + (distance - current) * weight - blend * weight * (1 - weight)
        return _paint(distance, pitch, config)
    if scene == "breathe":
        config = specification()["waiting"]
        pulse = (1 - math.cos(math.tau * phase)) / 2
        radius = config["min_radius"] + config["radius_range"] * pulse
        return _paint(math.hypot(u, v) - radius, pitch, config) * (config["min_light"] + config["light_range"] * pulse)
    if scene in ("check", "cross"):
        config = specification()["results"]
        points = config["check"]
        segments = zip(points, points[1:]) if scene == "check" else config["cross"]
        distance = min(_segment_distance(u, v, start, end) for start, end in segments) - config["width"] / 2
        return _paint(distance, pitch, config) * (config["check_light"] if scene == "check" else 1.0)
    return 0.0


@lru_cache(maxsize=512)
def _cached_tile(foreground, background, size, pattern, phase, state):
    config = specification()["animation"]
    mode = specification()[pattern]
    scene = mode["states"].get(state) if pattern == "agent_status" else (mode["pattern"] if state == "working" else None)
    image = Image.new("RGB", (size, size), background)
    pen = ImageDraw.Draw(image)
    grid = mode["grid"]
    center = (grid - 1) / 2
    unit = 1 / center
    pitch = size / grid
    radius = config["dot_fill"] * pitch / 2
    for row in range(grid):
        for column in range(grid):
            u, v = (column - center) / center, (row - center) / center
            if math.hypot(u, v) > 1 + unit / 2:
                continue
            field = _light(scene, u, v, phase, unit)
            level = config["base_light"] + (1 - config["base_light"]) * max(0.0, min(1.0, field))
            x, y = (column + 0.5) * pitch, (row + 0.5) * pitch
            # Match the native round-dot rasterizer instead of Pillow's
            # integer ellipse bounds, which merge adjacent dots at grid 13.
            color = _mix(foreground, background, level)
            for py in range(max(0, math.floor(y - radius - 1)), min(size, math.ceil(y + radius + 1) + 1)):
                for px in range(max(0, math.floor(x - radius - 1)), min(size, math.ceil(x + radius + 1) + 1)):
                    coverage = max(0.0, min(1.0, radius + 0.5 - math.hypot(px - x, py - y)))
                    if coverage:
                        pen.point((px, py), fill=_mix(color, background, coverage))
    return image


def animation_tile(foreground, phase=0.0, size=64, background="#0e100f", active=True, pattern="agent_status", state=None):
    """Render an observed state, returning an independent image from a bounded cache.

    ``active`` remains a compatibility shorthand when no state is provided.
    Unknown states stay dark; completion/error marks never play on a timer.
    """
    if pattern not in DOT_PATTERNS:
        raise ValueError("点阵动画无效")
    if not math.isfinite(phase):
        raise ValueError("Animation phase must be finite")
    phase = round(phase % 1.0, 6) % 1.0
    state = state if state is not None else ("working" if active else "idle")
    known = specification()["agent_status"]["states"]
    if state not in known or (pattern == "thinking" and state != "working"):
        state = "idle"
    if state in ("done", "error", "idle"):
        phase = 0.0
    foreground = ImageColor.getrgb(foreground) if isinstance(foreground, str) else tuple(foreground)
    background = ImageColor.getrgb(background) if isinstance(background, str) else tuple(background)
    return _cached_tile(foreground, background, size, pattern, phase, state).copy()
