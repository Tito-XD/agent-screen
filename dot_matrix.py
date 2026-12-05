"""Native dot rendering from the shared Dots Engine visual data.

The 5x7 glyphs and Orbit scene are adapted from Dots Engine. Their terms are
in licenses/LICENSE-DotsEngine.txt; these assets are not plain-MIT project code.
No session reads, files written, or device communication occur here.
"""
from functools import lru_cache
import json
import math
from pathlib import Path

from PIL import Image, ImageColor, ImageDraw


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


def orbit_tile(foreground, phase=0.0, size=64, background="#0e100f", active=True):
    """One restrained Orbit cycle on a circular 9x9 lattice of solid dots."""
    config = specification()["orbit"]
    foreground = ImageColor.getrgb(foreground) if isinstance(foreground, str) else tuple(foreground)
    background = ImageColor.getrgb(background) if isinstance(background, str) else tuple(background)
    image = Image.new("RGB", (size, size), background)
    pen = ImageDraw.Draw(image)
    grid = config["grid"]
    center = (grid - 1) / 2
    margin = size * 0.0625
    radius = size * 0.032
    spot_radius = config["spot_radius"]
    for row in range(grid):
        for column in range(grid):
            u, v = (column - center) / center, (row - center) / center
            if math.hypot(u, v) > 1.125:
                continue
            field = 0.0
            if active:
                for spot in range(config["spots"]):
                    for sample in range(config["trail_samples"] + 1):
                        position = phase - config["trail_length"] * sample / config["trail_samples"]
                        angle = position * math.tau + spot * math.tau / config["spots"] - math.pi / 2
                        sx = math.cos(angle) * config["orbit_radius"]
                        sy = math.sin(angle) * config["orbit_radius"]
                        signed_distance = math.hypot(u - sx, v - sy) - spot_radius
                        intensity = max(0.0, min(1.0, 0.75 - signed_distance / (2 / (grid - 1))))
                        decay = (1 - sample / (config["trail_samples"] + 1)) ** config["trail_decay"]
                        field = max(field, intensity * decay)
            level = 0.13 + 0.87 * min(1.0, field)
            x = margin + column / (grid - 1) * (size - 2 * margin)
            y = margin + row / (grid - 1) * (size - 2 * margin)
            pen.ellipse((x - radius, y - radius, x + radius, y + radius),
                        fill=_mix(foreground, background, level))
    return image
