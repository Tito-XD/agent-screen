"""Native dot rendering from the shared Dots Engine visual data.

The 5x7 glyphs and five scenes are adapted from Dots Engine. Their terms are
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


def _coverage(distance, pitch):
    return max(0.0, min(1.0, 0.75 - distance / pitch))


def _light(pattern, u, v, phase):
    """Sample the shared normalized field; all cycles join at phase 0/1."""
    config = specification()[pattern]
    pitch = 2 / (specification()["animation"]["grid"] - 1)
    radial = math.hypot(u, v)
    if pattern == "breathe":
        pulse = (1 - math.cos(math.tau * phase)) / 2
        radius = config["min_radius"] + config["radius_range"] * pulse
        return _coverage(radial - radius, pitch) * (config["min_light"] + config["light_range"] * pulse)
    if pattern == "ripple":
        wave = max(0.0, math.sin(radial * config["frequency"] - math.tau * phase * config["cycles"]))
        return min(1.0, wave ** 2 * math.exp(-radial * config["decay"]) * config["gain"])
    if pattern == "wave":
        center = config["amplitude"] * math.sin(u * config["frequency"] - math.tau * phase)
        return _coverage(abs(v - center) - config["half_width"], pitch)
    if pattern == "weave":
        q = math.tau * phase + v * config["frequency"]
        center = config["amplitude"] * math.sin(q)
        depth = config["depth_range"] * math.cos(q)
        return max(_coverage(abs(u - center) - config["half_width"], pitch) * (config["depth_base"] + depth),
                   _coverage(abs(u + center) - config["half_width"], pitch) * (config["depth_base"] - depth))
    field = 0.0
    for spot in range(config["spots"]):
        for sample in range(config["trail_samples"] + 1):
            position = phase - config["trail_length"] * sample / config["trail_samples"]
            angle = position * math.tau + spot * math.tau / config["spots"] - math.pi / 2
            sx = math.cos(angle) * config["orbit_radius"]
            sy = math.sin(angle) * config["orbit_radius"]
            intensity = _coverage(math.hypot(u - sx, v - sy) - config["spot_radius"], pitch)
            decay = (1 - sample / (config["trail_samples"] + 1)) ** config["trail_decay"]
            field = max(field, intensity * decay)
    return field


@lru_cache(maxsize=512)
def _cached_tile(foreground, background, size, pattern, phase, active):
    config = specification()["animation"]
    image = Image.new("RGB", (size, size), background)
    pen = ImageDraw.Draw(image)
    grid = config["grid"]
    center = (grid - 1) / 2
    extent = config["extent"] * size / 64
    radius = config["dot_radius"] * size / 64
    for row in range(grid):
        for column in range(grid):
            u, v = (column - center) / center, (row - center) / center
            if math.hypot(u, v) > 1.125:
                continue
            field = _light(pattern, u, v, phase) if active else 0.0
            level = config["base_light"] + (1 - config["base_light"]) * max(0.0, min(1.0, field))
            x, y = size / 2 + u * extent, size / 2 + v * extent
            pen.ellipse((x - radius, y - radius, x + radius, y + radius),
                        fill=_mix(foreground, background, level))
    return image


def animation_tile(foreground, phase=0.0, size=64, background="#0e100f", active=True, pattern="breathe"):
    """Render one cycle sample, returning an independent image from a bounded cache."""
    if pattern not in DOT_PATTERNS:
        raise ValueError("点阵动画无效")
    if not math.isfinite(phase):
        raise ValueError("Animation phase must be finite")
    phase = round(phase % 1.0, 6) % 1.0
    foreground = ImageColor.getrgb(foreground) if isinstance(foreground, str) else tuple(foreground)
    background = ImageColor.getrgb(background) if isinstance(background, str) else tuple(background)
    return _cached_tile(foreground, background, size, pattern, phase, bool(active)).copy()


def orbit_tile(foreground, phase=0.0, size=64, background="#0e100f", active=True):
    """Compatibility helper for callers explicitly requesting the Orbit scene."""
    return animation_tile(foreground, phase, size, background, active, pattern="orbit")
