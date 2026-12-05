"""Small, deterministic display scenes; no observers, device I/O, or fake stats.

Clock labels use view['now'] in local time; the clock's second hand advances
once per real second. Task counts, totals, and system metrics stay truthful.
"""
import io
import json
import math
import os
import tempfile
import time
from datetime import datetime
from functools import lru_cache
from pathlib import Path

from PIL import GifImagePlugin, Image, ImageChops, ImageColor, ImageDraw

from identities import canonical_source, identity
from render import BACKGROUND, FIRST_LINE, ICON_DIR, font, render, wrap


SIZE = 240
MAX_BYTES = 50000
WORK_THEMES = ("classic", "fireflies", "weather", "sand", "pushbox")
IDLE_THEMES = ("clock", "system", "sky", "lava", "matrix", "garden", "aquarium")
MUTED = "#8C918A"
GRID = "#242A26"
GREEN = "#A7D985"
PURPLE = "#978FF8"
ORANGE = "#F5A14B"
NEEDS = frozenset(("approval", "question", "error"))


class SceneTooLarge(RuntimeError):
    """The complete scene could not fit the stock display's GIF budget."""


def _number(value, default=0.0):
    if isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value):
        return float(value)
    return default


def _count(value):
    return max(0, int(_number(value)))


def _mix(color, amount, background=BACKGROUND):
    a = ImageColor.getrgb(background) if isinstance(background, str) else background
    b = ImageColor.getrgb(color) if isinstance(color, str) else color
    return tuple(round(x + (y - x) * max(0, min(1, amount))) for x, y in zip(a, b))


def _duration(seconds):
    seconds = max(0, _number(seconds))
    minutes = int(seconds) // 60
    if minutes < 1:
        return "<1m" if seconds else "0m"
    return "{}h {}m".format(minutes // 60, minutes % 60) if minutes >= 60 else "{}m".format(minutes)


def _text(image, text, xy, size=16, color=FIRST_LINE, width=216, weight="medium"):
    text = " ".join(str(text).split())
    lines = wrap(text, font(size, weight), width=width, lines=1)
    if lines:
        ImageDraw.Draw(image).text(xy, lines[0], font=font(size, weight), fill=color, anchor="lt")


def _center(image, text, y, size=16, color=FIRST_LINE, weight="medium"):
    face = font(size, weight)
    while face.getlength(str(text)) > 216 and size > 8:
        size -= 1
        face = font(size, weight)
    _text(image, text, ((240 - face.getlength(str(text))) / 2, y), size, color, weight=weight)


def _right(image, text, y=12, size=14, color=MUTED):
    _text(image, text, (228 - font(size, "medium").getlength(str(text)), y), size, color)


def _when(view):
    value = _number(view.get("now"), time.time())
    return datetime.fromtimestamp(math.floor(value / 60) * 60)


def _time(view):
    return _when(view).strftime("%H:%M")


def _date(view):
    now = _when(view)
    return "{}  周{}".format(now.strftime("%m月%d日"), "一二三四五六日"[now.weekday()])


def _pages(view):
    return [page for page in (view.get("pages") or []) if isinstance(page, dict)]


def _agents(view):
    found = {}
    for page in _pages(view):
        if page.get("state") not in ("working", "approval", "question", "error"):
            continue
        key = canonical_source(page.get("source"))
        if key and key not in found:
            found[key] = (key, identity(key)[0], identity(key)[1], page.get("state"))
    return list(found.values())[:6]


def _stats(view):
    return view.get("stats") if isinstance(view.get("stats"), dict) else {}


def _per_source(view):
    data = _stats(view).get("per_source") or {}
    records = []
    if isinstance(data, dict):
        for source, value in data.items():
            if isinstance(value, dict):
                value = value.get("seconds", value.get("today_seconds", value.get("work_seconds", 0)))
            seconds = max(0, _number(value))
            if seconds:
                records.append((canonical_source(source), seconds))
    return sorted(records, key=lambda item: (-item[1], item[0]))[:6]


@lru_cache(maxsize=64)
def _icon(source, size):
    try:
        with Image.open(ICON_DIR / (canonical_source(source) + ".png")) as asset:
            icon = asset.convert("RGBA")
        icon.thumbnail((size, size), Image.Resampling.LANCZOS)
        return icon
    except (OSError, ValueError):
        return None


def _legend(image, agents):
    draw = ImageDraw.Draw(image)
    for index, (source, label, color, state) in enumerate(agents[:6]):
        x, y = 12 + (index % 3) * 76, 196 + (index // 3) * 22
        icon = _icon(source, 14)
        if icon:
            image.paste(icon, (x, y), icon)
        else:
            draw.rounded_rectangle((x + 2, y + 2, x + 11, y + 11), radius=2, fill=color)
        _text(image, label, (x + 18, y + 1), 10, color, width=55)


def _base(view, right=None):
    image = Image.new("RGB", (240, 240), BACKGROUND)
    _text(image, _time(view), (12, 12), 18)
    if right is not None:
        _right(image, right)
    return image


def _grid(draw, area, spacing=6, color=GRID):
    left, top, right, bottom = area
    for y in range(top, bottom + 1, spacing):
        for x in range(left, right + 1, spacing):
            draw.ellipse((x, y, x + 1, y + 1), fill=color)


def _fireflies(view, phase):
    agents = _agents(view)
    image = _base(view, "{} Agent".format(len(agents)))
    draw = ImageDraw.Draw(image)
    # The grass and stars are fixed; only actual Agent fireflies move.
    for i in range(34):
        x = 9 + i * 7
        height = 4 + (i * 13) % 17
        draw.line((x, 185, x + (i % 3) - 1, 185 - height), fill="#466440", width=1)
    for x, y in ((31, 58), (104, 48), (197, 57), (157, 88), (64, 108)):
        draw.point((x, y), fill="#53594D")
    draw.ellipse((199, 45, 211, 57), fill="#D6DEC1")
    draw.ellipse((204, 42, 214, 53), fill=BACKGROUND)
    for index, (_, _, color, state) in enumerate(agents):
        angle = phase * math.tau + index * 2.2
        x = 40 + (index % 3) * 78 + math.sin(angle) * 11
        y = 80 + (index // 3) * 58 + math.cos(angle * 2 + index) * 9
        if state in NEEDS:
            y = 166
        pulse = (1 + math.sin(angle)) / 2
        draw.ellipse((x - 13, y - 13, x + 13, y + 13), fill=_mix(color, 0.13 + pulse * 0.08))
        draw.ellipse((x - 6, y - 6, x + 6, y + 6), fill=_mix(color, 0.55 + pulse * 0.45))
        draw.ellipse((x - 7, y - 11, x - 1, y - 7), fill="#9DA38B")
        draw.ellipse((x + 1, y - 11, x + 7, y - 7), fill="#9DA38B")
        draw.rectangle((x - 1, y - 10, x + 1, y - 6), fill="#D6DEC1")
    _legend(image, agents)
    return image


def _weather(view, phase):
    agents = _agents(view)
    working = sum(page.get("state") == "working" for page in _pages(view))
    attention = sum(page.get("state") in NEEDS for page in _pages(view))
    image = _base(view, "{} 工作中".format(working))
    draw = ImageDraw.Draw(image)
    _grid(draw, (13, 46, 225, 180))
    colors = [agent[2] for agent in agents] or ["#90B5EA"]
    for i in range(min(72, working * 10)):
        x = 18 + (i * 37) % 204
        y = 48 + ((i * 23 + phase * 136) % 136)
        color = colors[i % len(colors)]
        draw.rectangle((x, y, x + 2, y + 4), fill=_mix(color, 0.5 + (i % 3) * 0.2))
    if attention and phase < 0.18:
        draw.line((150, 51, 139, 76, 151, 73, 139, 100), fill="#F4D774", width=3)
    if not working:
        draw.ellipse((100, 83, 140, 123), fill="#DBCE8D")
        for i in range(8):
            a = i * math.tau / 8
            draw.line((120 + 27 * math.cos(a), 103 + 27 * math.sin(a),
                       120 + 33 * math.cos(a), 103 + 33 * math.sin(a)), fill="#DBCE8D", width=2)
    _legend(image, agents)
    return image


def _sand(view, phase):
    records = _per_source(view)
    image = _base(view, _duration(_stats(view).get("today_seconds", 0)))
    draw = ImageDraw.Draw(image)
    _grid(draw, (12, 48, 228, 224))
    total = sum(seconds for _, seconds in records)
    if total:
        # Each horizontal layer's area follows actual accumulated source time.
        for y in range(98, 225, 5):
            width = (y - 90) * 0.80
            fraction = 1 - ((y - 98) / 127) ** 2
            cumulative = 0
            selected = records[-1][0]
            for source, seconds in records:
                cumulative += seconds / total
                if fraction <= cumulative:
                    selected = source
                    break
            color = identity(selected)[1]
            for x in range(12, 229, 5):
                if abs(x - 120) < width:
                    draw.ellipse((x, y, x + 2, y + 2), fill=color)
        for i, (source, _) in enumerate(records):
            y = 51 + ((phase * 66 + i * 13) % 66)
            x = 117 + ((i * 7) % 9)
            draw.rectangle((x, y, x + 2, y + 2), fill=identity(source)[1])
    for index, (source, seconds) in enumerate(records):
        x, y = 12 + (index // 3) * 110, 42 + (index % 3) * 18
        color = identity(source)[1]
        icon = _icon(source, 12)
        if icon:
            image.paste(icon, (x, y), icon)
        else:
            draw.ellipse((x + 2, y + 2, x + 9, y + 9), fill=color)
        _text(image, identity(source)[0], (x + 16, y), 10, color, width=47)
        _text(image, _duration(seconds), (x + 66, y), 10, color, width=40)
    return image


def _pushbox(view, phase):
    agents = _agents(view)
    image = _base(view, "{} Agent".format(len(agents)))
    draw = ImageDraw.Draw(image)
    for index, (source, name, color, state) in enumerate(agents):
        y = 53 + index * 27
        draw.line((42, y + 16, 226, y + 16), fill="#3D433B", width=1)
        icon = _icon(source, 17)
        if icon:
            image.paste(icon, (13, y - 1), icon)
        else:
            draw.ellipse((17, y + 3, 26, y + 12), fill=color)
        # A repeating toy movement, deliberately unrelated to task progress.
        x = 55 + (1 + math.sin(phase * math.tau + index * 0.9)) * 63
        if state in NEEDS:
            x = 65 + index * 9
        draw.ellipse((x - 7, y, x + 5, y + 12), fill=color)
        draw.point((x + (0 if state in NEEDS else 2), y + 4), fill=BACKGROUND)
        draw.rectangle((x + 8, y - 1, x + 23, y + 14), outline=color, width=2)
        draw.line((x + 10, y + 12, x + 21, y + 1), fill=_mix(color, 0.65), width=1)
        draw.ellipse((215, y + 4, 225, y + 14), outline="#5B7B48", width=1)
    attention = sum(agent[3] in NEEDS for agent in agents)
    if attention:
        _text(image, "{} 待你处理".format(attention), (12, 219), 12, ORANGE)
    return image


def _clock(view, phase):
    image = Image.new("RGB", (240, 240), BACKGROUND)
    now = _when(view)
    _text(image, now.strftime("%H"), (12, 27), 76, weight="bold")
    _text(image, now.strftime("%M"), (12, 105), 76, weight="bold")
    draw = ImageDraw.Draw(image)
    # The pointer is an actual second hand, starting at the snapshot's local
    # second. Clock GIFs use 60 one-second frames; phase never speeds it up.
    cx, cy = 188, 126
    for i in range(12):
        angle = i * math.tau / 12
        x, y = cx + 27 * math.sin(angle), cy - 27 * math.cos(angle)
        draw.ellipse((x - 1, y - 1, x + 1, y + 1), fill=_mix(GREEN, 0.3))
    second = (int(_number(view.get("now"), time.time())) % 60 + round(phase * 60)) % 60
    angle = second * math.tau / 60
    x, y = cx + 23 * math.sin(angle), cy - 23 * math.cos(angle)
    draw.line((cx, cy, x, y), fill=GREEN, width=2)
    draw.ellipse((cx - 2, cy - 2, cx + 2, cy + 2), fill=GREEN)
    _text(image, _date(view), (13, 211), 17, GREEN)
    return image


def _metric(view, key):
    metrics = view.get("metrics") if isinstance(view.get("metrics"), dict) else {}
    value = _number(metrics.get(key), None)
    return None if value is None else min(100, max(0, value))


def _history(view, key):
    metrics = view.get("metrics") if isinstance(view.get("metrics"), dict) else {}
    history = metrics.get("history") or []
    now = _number(view.get("now"), time.time())
    result = []
    if isinstance(history, dict):
        history = history.get(key, [])
    if isinstance(history, list):
        for i, point in enumerate(history):
            if isinstance(point, dict):
                at = _number(point.get("at", point.get("timestamp", point.get("time"))), None)
                value = _number(point.get(key), None)
            else:
                at, value = None, _number(point, None)
            if value is None or (at is not None and not now - 180 <= at <= now):
                continue
            x = 12 + (at - (now - 180)) / 180 * 216 if at is not None else 12 + i / max(1, len(history) - 1) * 216
            result.append((x, 199 - min(100, max(0, value)) * 0.87))
    return result


def _system(view, phase):
    image = _base(view)
    draw = ImageDraw.Draw(image)
    cpu, memory = _metric(view, "cpu"), _metric(view, "memory")
    _text(image, "—" if cpu is None else str(round(cpu)), (12, 47), 49, weight="bold")
    _text(image, "% CPU" if cpu is not None else "CPU", (111, 67), 15, MUTED)
    _right(image, "内存 —" if memory is None else "内存 {}%".format(round(memory)), 98, 14, PURPLE)
    for y in (113, 142, 171, 200):
        draw.line((12, y, 228, y), fill=GRID)
    for key, color in (("memory", PURPLE), ("cpu", GREEN)):
        points = _history(view, key)
        if len(points) > 1:
            draw.line(points, fill=color, width=2)
        if points:
            x, y = points[-1]
            radius = 2 if phase < 0.5 else 3
            draw.ellipse((x - radius, y - radius, x + radius, y + radius), fill=color)
    _text(image, "3分钟前", (12, 216), 11, MUTED)
    _right(image, "现在", 216, 11, MUTED)
    return image


def _sky(view, phase):
    weather = view.get("weather") if isinstance(view.get("weather"), dict) else {}
    astro = weather.get("astronomy") if isinstance(weather.get("astronomy"), dict) else {}
    sun = astro.get("sun") if isinstance(astro.get("sun"), dict) else {}
    altitude = _number(sun.get("geometric_altitude_deg"), None)
    hour = _when(view).hour
    night = altitude < -6 if altitude is not None else hour < 6 or hour >= 20
    dusk = -6 <= altitude < 6 if altitude is not None else 6 <= hour < 8 or 17 <= hour < 20
    seconds = _animation_time(view, phase)
    current = weather.get("current") if weather.get("enabled") and weather.get("usable") else {}
    current = current if isinstance(current, dict) else {}
    code = _number(current.get("weather_code"), -1)
    kind = _weather_kind(code)
    cover = min(100, max(0, _number(current.get("cloud_cover"),
                                  {0: 0, 1: 20, 2: 55, 3: 95}.get(code, 85 if current else 30))))
    image = _sky_background("night" if night else "dusk" if dusk else "day",
                            round(cover / 10) if current else 0).copy()
    draw = ImageDraw.Draw(image)
    clear = max(0.05, 1 - cover / 105) if current else 1
    stars = max(0, min(1, (-altitude - 5) / 9)) if altitude is not None else 1
    if night and clear * stars > .08:
        # Each star has its own slow envelope; the sky and moon remain still.
        for i, (x, y) in enumerate(_STARS):
            if weather.get("enabled") and y < 35:
                continue
            shimmer = (0.5 + 0.5 * math.sin(seconds * math.tau / (6 + i % 7) + i * 2.3)) ** 3
            level = 0.5 + 0.5 * shimmer if i % 3 == 0 else 0.33 + 0.18 * shimmer
            color = _mix("#E1E6F6", level * clear * stars, "#172036")
            draw.point((x, y), fill=color)
            if i % 3 == 0:
                draw.ellipse((x - 1, y - 1, x + 1, y + 1), fill=color)
                if shimmer > 0.75:
                    glow = _mix(color, 0.3, "#172036")
                    for point in ((x - 2, y), (x + 2, y), (x, y - 2), (x, y + 2)):
                        draw.point(point, fill=glow)
        # One restrained shooting star per two minutes, visible for 1.8s.
        flight = (seconds - 43) % 120
        if flight < 1.8 and clear > 0.5:
            progress = flight / 1.8
            strength = math.sin(progress * math.pi)
            head_x, head_y = 190 - progress * 94, 29 + progress * 58
            for tail in range(13, -1, -1):
                x, y = head_x + tail * 1.5, head_y - tail * 0.92
                color = _mix("#D6E2FF", strength * (1 - tail / 15), "#172036")
                draw.point((round(x), round(y)), fill=color)
    _sky_bodies(image, astro, night, max(0, 1 - (cover / 100) ** 2) if current else 1)
    # Wind modulates an otherwise gentle lateral drift. Each layer has its own
    # height and offset; cloud cover controls density, not a whole-screen fade.
    clouds = 0 if night else 3
    if current:
        clouds = 0 if cover < 12 else 1 if cover < 35 else 2 if cover < 65 else 4 if cover < 90 else 5
        if kind in ("rain", "snow", "storm", "fog"):
            clouds = max(3, clouds)
    wind = max(0, min(80, _number(current.get("wind_speed_kmh"), 8)))
    wind_x = math.sin(math.radians(_number(current.get("wind_direction_deg"), 90)))
    velocity = (0.25 + wind / 50) * (1 if wind_x >= 0 else -1) * max(.35, abs(wind_x))
    layers = ((75, 76, 1.1, 33), (54, 111, .65, 171), (88, 139, .86, 95),
              (82, 48, .7, 136), (100, 91, .9, 221))
    for i, (width, y, speed, offset) in enumerate(layers[:clouds]):
        sprite = _cloud(width, dusk, i, night)
        x = round((seconds * velocity * speed + offset) % (240 + width) - width)
        image.paste(sprite, (x, y), sprite)
    _sky_precipitation(image, kind, seconds, wind_x * min(4, wind / 10))
    draw = ImageDraw.Draw(image)
    _sky_landscape(draw)
    if weather.get("enabled"):
        city = weather.get("city") or {}
        label = city.get("name", "")
        if current:
            label += " · " + ("上次" if weather.get("stale") else current.get("condition", ""))
        _text(image, label, (12, 12), 14, FIRST_LINE, width=146)
        temperature = _number(current.get("temperature_c"), None)
        _right(image, "—" if temperature is None else "{}°".format(round(temperature)), 10, 20, FIRST_LINE)
    _text(image, _time(view), (12, 184), 42, weight="bold")
    _right(image, _when(view).strftime("%m.%d"), 212, 16, MUTED)
    return image


def _weather_kind(code):
    if code in (45, 48):
        return "fog"
    if code in (71, 73, 75, 77, 85, 86):
        return "snow"
    if code in (95, 96, 99):
        return "storm"
    if code in (51, 53, 55, 56, 57, 61, 63, 65, 66, 67, 80, 81, 82):
        return "rain"
    return "cloud" if code in (2, 3) else "clear"


def _sky_position(body):
    altitude, azimuth = _number(body.get("altitude_deg"), None), _number(body.get("azimuth_deg"), None)
    if altitude is None or azimuth is None or not body.get("above_horizon"):
        return None
    # A schematic eastern/ western horizon, not a compass-calibrated camera.
    return (round(120 - 86 * math.sin(math.radians(azimuth))),
            round(174 - min(90, max(0, altitude)) / 90 * 124))


def _sky_bodies(image, astro, night, visibility=1):
    if visibility < .02:
        return
    draw = ImageDraw.Draw(image)
    if not astro:
        if night:
            draw.ellipse((174, 34, 196, 56), fill="#E0E4D5")
            draw.ellipse((181, 30, 200, 49), fill="#172036")
        else:
            draw.ellipse((172, 33, 198, 59), fill="#E9E7BC")
        return
    sun, moon = astro.get("sun", {}), astro.get("moon", {})
    position = _sky_position(sun)
    if position:
        x, y = position
        disc = Image.new("RGBA", (26, 26))
        ImageDraw.Draw(disc).ellipse((1, 1, 25, 25), fill=(233, 223, 172, round(255 * visibility)))
        image.paste(disc, (x - 13, y - 13), disc)
    position = _sky_position(moon)
    fraction = _number(moon.get("illuminated_fraction"), 0)
    if position and fraction > .005:
        x, y = position
        disc = _moon_disc(round(max(0, min(1, fraction)), 3),
                          round(_number(moon.get("bright_limb_tilt_deg"), 0) / 3) * 3, night)
        if visibility < 1:
            disc = disc.copy()
            disc.putalpha(disc.getchannel("A").point([round(value * visibility) for value in range(256)]))
        image.paste(disc, (x - 13, y - 13), disc)


@lru_cache(maxsize=128)
def _moon_disc(fraction, tilt, night):
    radius, scale = 13, 3
    size = radius * 2 * scale
    disc = Image.new("RGBA", (size, size))
    pixels = disc.load()
    z = 2 * fraction - 1
    plane = math.sqrt(max(0, 1 - z * z))
    angle = math.radians(tilt)
    light_x, light_y = -math.sin(angle) * plane, math.cos(angle) * plane
    for py in range(size):
        v = 1 - (py + .5) / (radius * scale)
        for px in range(size):
            u = (px + .5) / (radius * scale) - 1
            distance = u * u + v * v
            if distance > 1:
                continue
            lit = u * light_x + v * light_y + math.sqrt(1 - distance) * z > 0
            pixels[px, py] = (224, 229, 216, 255 if night else 210) if lit else (30, 41, 58, 210 if night else 30)
    return disc.resize((radius * 2, radius * 2), Image.Resampling.LANCZOS)


def _sky_precipitation(image, kind, seconds, wind):
    draw = ImageDraw.Draw(image)
    if kind in ("rain", "storm"):
        for i in range(7 if kind == "storm" else 5):
            y = 47 + (seconds * (20 + i % 3 * 10) + i * 23) % 119
            x = 30 + i * 29 + wind * math.sin(seconds / 12 + i)
            draw.line((x, y, x - wind, y - 5), fill="#A7BBD2", width=1)
        if kind == "storm" and seconds % 45 < .35:
            draw.line(((158, 89), (150, 104), (160, 103), (150, 121)), fill="#D8D1A4", width=2)
    elif kind == "snow":
        for i in range(7):
            x = 25 + i * 30 + math.sin(seconds / 5 + i) * 4
            y = 44 + (seconds * (6 + i % 3 * 2) + i * 19) % 120
            draw.line((x - 1, y, x + 1, y), fill="#CCD9DF")
            draw.line((x, y - 1, x, y + 1), fill="#CCD9DF")
    elif kind == "fog":
        for i in range(3):
            x = 10 + math.sin(seconds / 60 * math.tau + i) * 10
            y = 96 + i * 22
            draw.rounded_rectangle((x, y, x + 204, y + 3), radius=2, fill="#657381")


def _sky_landscape(draw):
    draw.polygon([(0, 186), (48, 165), (94, 180), (145, 159), (202, 174), (240, 166), (240, 240), (0, 240)], fill=BACKGROUND)


_STARS = ((29, 34), (54, 65), (91, 52), (131, 28), (151, 70), (211, 94),
          (24, 119), (77, 103), (117, 87), (194, 128), (157, 117), (49, 145),
          (104, 143), (218, 48), (69, 22), (202, 155), (139, 151), (17, 81))


def _animation_time(view, phase):
    return _number(view.get("now"), 0) + phase * _number(view.get("_animation_seconds"), 60)


def _idle_phase(view, phase, seconds):
    return (_animation_time(view, phase) / seconds) % 1 if view.get("_native_scene") else phase


@lru_cache(maxsize=36)
def _sky_background(period, cloud_bucket=0):
    image = Image.new("RGB", (240, 240), BACKGROUND)
    draw = ImageDraw.Draw(image)
    top, bottom = {"night": ("#111929", "#26344B"),
                   "dusk": ("#554569", "#B68E70"),
                   "day": ("#41638A", "#91B5BE")}[period]
    if cloud_bucket:
        shade = "#252D39" if period == "night" else "#717B81"
        top = _mix(shade, cloud_bucket / 10 * .65, top)
        bottom = _mix(shade, cloud_bucket / 10 * .8, bottom)
    for y in range(8, 183, 5):
        color = _mix(bottom, (y - 8) / 175, top)
        for x in range(8, 232, 5):
            draw.ellipse((x, y, x + 2, y + 2), fill=color)
    _sky_landscape(draw)
    return image


@lru_cache(maxsize=24)
def _cloud(width, dusk, layer, night=False):
    scale, height = 3, 24
    sprite = Image.new("RGBA", (width * scale, height * scale), (0, 0, 0, 0))
    draw = ImageDraw.Draw(sprite)
    color = (111, 128, 151, 150 + layer * 15) if night else (
        (216, 190, 182, 155) if dusk else (216, 231, 230, 150 + layer * 15))
    for box in ((2, 12, width - 2, 23), (width * .13, 6, width * .48, 23),
                (width * .35, 1, width * .70, 23), (width * .58, 8, width * .89, 23)):
        draw.ellipse(tuple(round(n * scale) for n in box), fill=color)
    return sprite.resize((width, height), Image.Resampling.LANCZOS)


def _lava(view, phase):
    phase = _idle_phase(view, phase, 24)
    cpu = _metric(view, "cpu")
    image = _base(view, "CPU —" if cpu is None else "CPU {}%".format(round(cpu)))
    draw = ImageDraw.Draw(image)
    load = (cpu or 0) / 100
    warm = _mix("#F16C3B", load, "#D6B359")
    blobs = []
    for i in range(4):
        angle = phase * math.tau * (2 if i == 2 else 1) + i * 1.7
        blobs.append((50 + i * 47 + math.sin(angle) * 15,
                      135 + math.cos(angle + i) * 57, 23 + (i % 2) * 10))
    for y in range(48, 228, 5):
        for x in range(12, 230, 5):
            field = sum(radius * radius / (25 + (x - bx) ** 2 + (y - by) ** 2) for bx, by, radius in blobs)
            if field > 0.68:
                # A stationary heat gradient under the moving silhouette keeps
                # quiet interior dots still instead of recoloring every blob.
                level = 0.42 + 0.48 * (1 - (y - 48) / 180)
                color = _mix(warm, level)
            else:
                color = GRID
            draw.ellipse((x, y, x + 2, y + 2), fill=color)
    return image


def _matrix(view, phase):
    phase = _idle_phase(view, phase, 18)
    image = _base(view, _date(view))
    draw = ImageDraw.Draw(image)
    _grid(draw, (12, 46, 228, 228))
    rows = 31
    for column in range(18):
        x = 14 + column * 12
        head = int(phase * rows * (2 if column % 5 == 0 else 1) + column * 13) % rows
        length = 3 + column % 5
        for trail in range(length):
            y = 47 + ((head - trail) % rows) * 6
            color = "#E7F4CB" if trail == 0 else _mix(GREEN, 0.8 * (1 - trail / length))
            draw.rectangle((x, y, x + 2, y + 2), fill=color)
            if (column + trail) % 3 == 0:
                draw.point((x + 4, y + 1), fill=color)
    return image


def _garden(view, phase):
    phase = _idle_phase(view, phase, 24)
    total = _count(_stats(view).get("completed_today"))
    image = _base(view, _date(view))
    draw = ImageDraw.Draw(image)
    _text(image, str(total), (12, 43), 48, weight="bold", width=135)
    _text(image, "朵", (164, 68), 17, MUTED)
    for x in range(12, 229, 5):
        draw.ellipse((x, 221, x + 2, 223), fill="#596345")
    visible = min(total, 24)
    colors = [identity(source)[1] for source, _ in _per_source(view)] or [GREEN, PURPLE, ORANGE, "#E2EBC8"]
    for index in range(visible):
        x = 23 + (index % 12) * 17
        top = 136 + ((index * 29) % 58) - (index // 12) * 21
        sway = math.sin(phase * math.tau * (2 if index % 3 else 3) + index) * 1.6
        draw.line((x, 219, x + sway, top), fill="#687B4E", width=1)
        color = colors[index % len(colors)]
        for petal in range(5):
            angle = petal * math.tau / 5
            px, py = x + sway + 4 * math.sin(angle), top + 4 * math.cos(angle)
            draw.ellipse((px - 3, py - 3, px + 3, py + 3), fill=color)
        draw.ellipse((x + sway - 2, top - 2, x + sway + 2, top + 2), fill="#EBE7BD")
    if total > visible:
        _right(image, "+{}".format(total - visible), 106, 12, MUTED)
    return image


def _aquarium(view, phase):
    phase = _idle_phase(view, phase, 24)
    total = _count(_stats(view).get("completed_today"))
    image = _base(view, "{} 条鱼".format(total))
    draw = ImageDraw.Draw(image)
    draw.line((12, 44, 228, 44), fill="#333F3A")
    for x in range(12, 229, 5):
        draw.rectangle((x, 225, x + 2, 227), fill="#5A614E")
    for i in range(5):
        x = 22 + i * 45
        for j in range(7 + i % 4):
            px = x + math.sin(j * 0.8 + phase * math.tau * 4) * 2
            y = 219 - j * 5
            draw.ellipse((px, y, px + 2, y + 2), fill="#526F42")
    colors = ["#F3A44B", "#E6EBCF", "#A3ADEA", "#9BC9BF"]
    for index in range(min(total, 16)):
        x = ((index * 61 + phase * 264) % 264) - 12
        y = 68 + (index * 31) % 112 + math.sin(phase * math.tau * 2 + index) * 2
        color = colors[index % len(colors)]
        draw.ellipse((x - 7, y - 4, x + 7, y + 4), fill=color)
        draw.polygon([(x - 6, y), (x - 11, y - 4), (x - 11, y + 4)], fill=color)
        draw.point((x + 4, y - 1), fill=BACKGROUND)
    for i in range(3):
        y = 205 - ((phase * 292 + i * 47) % 146)
        draw.ellipse((207 + i * 4, y, 211 + i * 4, y + 4), outline="#647572")
    if total > 16:
        _text(image, "+{}".format(total - 16), (12, 49), 11, MUTED)
    return image


def _card(view, phase):
    mode = view.get("mode", "idle")
    summary = view.get("summary") if isinstance(view.get("summary"), dict) else {}
    image = _base(view)
    if mode in ("away", "recap"):
        _right(image, _duration(summary.get("away_seconds", 0)))
        _text(image, "while", (12, 52), 58, weight="bold")
        _text(image, "away.", (12, 111), 58, PURPLE, weight="bold")
        _text(image, "{} 待你处理".format(_count(summary.get("needs_you"))), (12, 192), 17, ORANGE)
        _text(image, "{} 已完成".format(_count(summary.get("done"))), (12, 216), 14, GREEN)
    elif mode == "offline":
        _text(image, "link", (12, 51), 64, weight="bold")
        _text(image, "lost.", (12, 116), 64, ORANGE, weight="bold")
    else:
        _text(image, "all", (12, 51), 64, weight="bold")
        _text(image, "quiet.", (12, 116), 64, GREEN, weight="bold")
    return image


SCENES = {"fireflies": _fireflies, "weather": _weather, "sand": _sand, "pushbox": _pushbox,
          "clock": _clock, "system": _system, "sky": _sky, "lava": _lava,
          "matrix": _matrix, "garden": _garden, "aquarium": _aquarium}


def _encode(frames, colors, duration, info):
    # One shared table avoids color pumping and repeated local palette overhead.
    sample = Image.new("RGB", (240 * min(4, len(frames)), 240))
    for index in range(min(4, len(frames))):
        sample.paste(frames[index * len(frames) // min(4, len(frames))], (index * 240, 0))
    palette = sample.quantize(colors=colors, dither=Image.Dither.NONE)
    indexed = [frame.quantize(palette=palette, dither=Image.Dither.NONE) for frame in frames]
    output = io.BytesIO()
    header, _ = GifImagePlugin.getheader(indexed[0].copy(), palette=bytes(palette.getpalette()), info={
        "loop": 0, "background": indexed[0].getpixel((0, 0)), "optimize": False,
        "comment": b"agent-screen-scene:" + json.dumps(info, separators=(",", ":")).encode()})
    for chunk in header:
        output.write(chunk)
    previous = None
    for frame in indexed:
        box = ImageChops.difference(frame, previous).getbbox() if previous is not None else (0, 0, 240, 240)
        # Preserve repeated short frames rather than letting Pillow merge a
        # static graph into multi-second delays that stall the stock player.
        if box is None:
            box = (0, 0, 1, 1)
        for chunk in GifImagePlugin.getdata(frame.crop(box), offset=(box[0], box[1]), duration=duration,
                                            disposal=1, include_color_table=False, optimize=False):
            output.write(chunk)
        previous = frame
    output.write(b";")
    return output.getvalue()


def _write(path, data):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(prefix=path.name + ".", suffix=".tmp", dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        stream.write(data)
    try:
        os.replace(str(temporary), str(path))
    finally:
        if temporary.exists():
            temporary.unlink()
    return path


def render_scene(view, path, settings=None, *, native=False):
    """Render a supplied snapshot. Never read live metrics or mutate settings.

    per_source accepts {source: seconds} or {source: {seconds: number}}.
    history accepts [{at: unix, cpu: percent, memory: percent}, ...] or a
    dictionary of cpu/memory sample lists already spanning the last 180 sec.
    GIF metadata records the actual theme/frame budget. The stock album path
    enforces 50KB; native RAM playback keeps its longer scene timeline.
    Oversized stock output leaves an existing destination intact.
    """
    if not isinstance(view, dict):
        raise TypeError("view must be a dictionary")
    settings = settings if isinstance(settings, dict) else {}
    mode = view.get("mode", "idle")
    if mode not in ("work", "idle", "quiet", "away", "recap", "offline"):
        raise ValueError("Unknown scene mode: {}".format(mode))
    theme = settings.get("work_theme", "classic") if mode == "work" else settings.get("idle_theme", "clock")
    if mode == "work" and theme == "classic":
        pages = _pages(view)
        return render(pages[0] if pages else {"state": "idle", "source": ""}, path, settings)
    if mode in ("quiet", "away", "recap", "offline"):
        scene, theme = _card, mode
    else:
        allowed = WORK_THEMES if mode == "work" else IDLE_THEMES
        if theme not in allowed:
            raise ValueError("Invalid {} theme: {}".format(mode, theme))
        scene = SCENES[theme]
    # Keep all frames on one minute even if rendering crosses a wall-clock tick.
    snapshot = dict(view)
    snapshot["now"] = _number(view.get("now"), time.time())
    snapshot["_native_scene"] = bool(native)
    if Path(path).suffix.lower() != ".gif":
        output = io.BytesIO()
        scene(snapshot, 0).save(output, format="PNG")
        return _write(path, output.getvalue())
    animated = settings.get("animation", True) is not False and scene is not _card
    if native and animated and theme in IDLE_THEMES and theme != "clock":
        # Native RAM playback has no stock album's 50KB limit. Give slow scenes
        # real time to breathe instead of squeezing every motion into 3 seconds.
        candidates = ({"sky": (300, 200, 128), "lava": (150, 160, 96),
                       "matrix": (120, 150, 64), "garden": (120, 200, 64),
                       "aquarium": (150, 160, 96), "system": (20, 500, 64)}[theme],)
    elif animated and theme == "clock":
        candidates = ((60, 1000, 64), (60, 1000, 32), (60, 1000, 16))
    else:
        candidates = ((24, 140, 64), (20, 160, 48), (16, 160, 32), (12, 160, 24), (8, 200, 16)) if animated else ((1, 160, 64),)
    smallest = None
    for count, delay, colors in candidates:
        snapshot["_animation_seconds"] = count * delay / 1000
        frames = [scene(snapshot, frame / count) for frame in range(count)]
        info = {"mode": mode, "theme": theme, "frames": count, "frame_ms": delay, "colors": colors,
                "transport": "native" if native else "stock"}
        data = _encode(frames, colors, delay, info)
        smallest = len(data) if smallest is None else min(smallest, len(data))
        if native or len(data) <= MAX_BYTES:
            return _write(path, data)
    raise SceneTooLarge("{} scene needs {} bytes; limit is {}".format(theme, smallest, MAX_BYTES))
