"""Five 128px Times Gate panels from an already collected Agent Screen view.

No observers, statistics writers, network requests, or settings changes live
here. Only font and icon assets are read. Important text is laid out at the
display's native resolution; the established decorative scenes keep their art.
"""
from datetime import datetime
from functools import lru_cache
import math
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

from PIL import Image, ImageColor, ImageDraw

from identities import canonical_source, identity
from render import BACKGROUND, FIRST_LINE, ICON_DIR, STATE_WORDS, _flower_tile, font
from themes import SCENES, GREEN, GRID, MUTED, ORANGE, PURPLE

SIZE = 128
PADDING = 7
TITLE_SIZE = 12
TASK_SECONDS = 12
THEME_SECONDS = 45
ACTIVITY_THEMES = ("fireflies", "weather", "sand", "pushbox")
AMBIENT_THEMES = ("system", "system", "lava", "matrix", "garden", "aquarium")


def _number(value, default=0.0):
    return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value) else default


def _phase(view, elapsed, animated):
    if not animated:
        return 0.0
    supplied = _number(view.get("_phase"), None)
    return supplied % 1 if supplied is not None else elapsed / 18 % 1


def _text(image, value, xy, size=12, color=FIRST_LINE, *, width=None, weight="medium"):
    text = str(value)
    face = font(size, weight)
    if width is not None:
        while face.getlength(text) > width and size > 8:
            size -= 1
            face = font(size, weight)
    ImageDraw.Draw(image).text(xy, text, font=face, fill=color, anchor="lt")


def _right(image, value, y, size=12, color=FIRST_LINE, *, weight="medium"):
    text = str(value)
    face = font(size, weight)
    _text(image, text, (SIZE - PADDING - face.getlength(text), y), size, color, weight=weight)


def _center(image, value, y, size=12, color=FIRST_LINE, *, weight="medium"):
    text = str(value)
    face = font(size, weight)
    while face.getlength(text) > SIZE - 2 * PADDING and size > 8:
        size -= 1
        face = font(size, weight)
    _text(image, text, ((SIZE - face.getlength(text)) / 2, y), size, color, weight=weight)


def _blank():
    return Image.new("RGB", (SIZE, SIZE), BACKGROUND)


def _when(view):
    weather = view.get("weather") or {}
    name = view.get("timezone") or weather.get("timezone") or "Asia/Shanghai"
    try:
        timezone = ZoneInfo(str(name))
    except (ZoneInfoNotFoundError, ValueError):
        timezone = ZoneInfo("Asia/Shanghai")
    return datetime.fromtimestamp(_number(view.get("now")), timezone)


def _duration(value):
    seconds = max(0, _number(value))
    minutes = int(seconds) // 60
    if minutes < 1:
        return "<1m" if seconds else "0m"
    return "{}h {}m".format(minutes // 60, minutes % 60) if minutes >= 60 else "{}m".format(minutes)


@lru_cache(maxsize=64)
def _icon(source, size=16):
    try:
        with Image.open(ICON_DIR / (canonical_source(source) + ".png")) as asset:
            image = asset.convert("RGBA")
        image.thumbnail((size, size), Image.Resampling.LANCZOS)
        return image
    except (OSError, ValueError):
        return None


def _title_pages(title):
    """Preserve every title character, in two measured 12px lines per page."""
    face = font(TITLE_SIZE, "medium")
    lines, line = [], ""
    for character in str(title or ""):
        if character == "\n":
            lines.append(line)
            line = ""
            continue
        if line and face.getlength(line + character) > SIZE - 2 * PADDING:
            lines.append(line)
            line = ""
        line += character
    if line or not lines:
        lines.append(line)
    return [lines[index:index + 2] for index in range(0, len(lines), 2)]


def _task(view, settings, elapsed):
    image = _blank()
    draw = ImageDraw.Draw(image)
    pages = [page for page in (view.get("pages") or []) if isinstance(page, dict)]
    mode = view.get("mode", "work")
    held = bool(view.get("holding_request"))
    selectable = pages if mode == "work" else []
    task_index = 0 if held or not selectable else int(elapsed // TASK_SECONDS) % len(selectable)
    page = selectable[task_index] if selectable else {}
    state = page.get("state", "unknown")
    if mode in ("quiet", "idle"):
        state = "idle"
    elif mode == "offline":
        state = "offline"
    source = str(page.get("source", ""))
    label, foreground = identity(source)
    if settings.get("color_mode") == "custom":
        try:
            foreground = ImageColor.getrgb(settings.get("custom_color", FIRST_LINE))
        except (TypeError, ValueError):
            pass
    if mode in ("away", "recap"):
        summary = view.get("summary") or {}
        _text(image, "while", (7, 24), 33, weight="bold")
        _text(image, "away.", (7, 57), 33, PURPLE, weight="bold")
        _text(image, "{} 待处理".format(max(0, int(_number(summary.get("needs_you"))))), (7, 99), 12, ORANGE)
        _text(image, "{} 已完成".format(max(0, int(_number(summary.get("done"))))), (7, 114), 12, GREEN)
        return {"name": "agent:" + mode, "image": image, "state": mode, "session_id": ""}
    icon = _icon(source)
    if icon:
        image.paste(icon, (7, 6 + (16 - icon.height) // 2), icon)
    elif source:
        draw.rounded_rectangle((7, 6, 22, 21), radius=3, outline=foreground)
        draw.line((11, 10, 14, 13, 11, 16), fill=foreground)
    if source:
        header = label if len(selectable) < 2 else "{}  {}/{}".format(label, task_index + 1, len(selectable))
        _text(image, header, (28, 8), 12, width=93)
    else:
        _text(image, "Agent Screen", (7, 8), 12, color=MUTED)
    words = STATE_WORDS.get(state, STATE_WORDS["unknown"])
    size = 34
    while max(font(size).getlength(word) for word in words) > 114 and size > 20:
        size -= 1
    for index, word in enumerate(words):
        _text(image, word, (7, 32 + index * 33), size, FIRST_LINE if index == 0 else foreground, weight="bold")
    if state == "working":
        phase = _phase(view, elapsed, settings.get("animation", True))
        tile = _flower_tile(foreground, phase * 12).resize((30, 30), Image.Resampling.LANCZOS)
        image.paste(tile, (88, 58))
    title = str(page.get("title") or page.get("project") or "")
    title_pages = _title_pages(title)
    cycle = TASK_SECONDS * (1 if held else max(1, len(selectable)))
    title_index = int(elapsed // cycle) % len(title_pages)
    if settings.get("show_title", True):
        for index, line in enumerate(title_pages[title_index]):
            _text(image, line, (7, 98 + index * 14), TITLE_SIZE)
    return {"name": "agent:{}/{}".format(canonical_source(source) or "screen", state), "image": image, "state": state, "source": source,
            "session_id": str(page.get("session_id", "")), "title": title,
            "title_page": title_index, "title_page_count": len(title_pages)}


def _scene(view, name, elapsed, animated):
    explicit_phase = _number(view.get("_phase"), None) is not None
    snapshot = dict(view, _native_scene=not explicit_phase,
                    _animation_seconds=_number(view.get("_animation_seconds"), 12) if explicit_phase else 0)
    # The wall-clock snapshot drives sky motion, avoiding a reset on each fetch.
    # Existing agent scenes use phase directly. Frozen scenes remain fixed.
    if not animated:
        snapshot["now"] = math.floor(_number(view.get("now")) / 60) * 60
    phase = _phase(view, elapsed, animated)
    return SCENES[name](snapshot, phase).convert("RGB").resize((SIZE, SIZE), Image.Resampling.LANCZOS)


def _activity(view, elapsed, animated):
    theme = ACTIVITY_THEMES[int(elapsed // THEME_SECONDS) % len(ACTIVITY_THEMES)]
    image = _scene(view, theme, elapsed, animated)
    draw = ImageDraw.Draw(image)
    draw.rectangle((0, 0, 127, 19), fill=BACKGROUND)
    pages = [page for page in view.get("pages", []) if isinstance(page, dict)]
    if view.get("mode") == "offline":
        pages = []
    active = [page for page in pages if page.get("state") in ("working", "approval", "question", "error")]
    needs = sum(page.get("state") in ("approval", "question", "error") for page in active)
    if theme == "sand":
        _text(image, "今日", (7, 6), 12, MUTED)
        _right(image, _duration((view.get("stats") or {}).get("today_seconds")), 6, 12)
    else:
        _text(image, "{} 工作中".format(sum(page.get("state") == "working" for page in active)), (7, 6), 12)
        if needs:
            _right(image, "{} !".format(needs), 6, 12, ORANGE)
    # Replace tiny duplicated source labels with the original icons. State and
    # titles remain on panel 0; this panel is the at-a-glance activity picture.
    if theme in ("fireflies", "weather"):
        draw.rectangle((0, 103, 127, 127), fill=BACKGROUND)
        sources = list(dict.fromkeys(str(page.get("source", "")) for page in active if page.get("source")))[:6]
        for index, source in enumerate(sources):
            icon = _icon(source, 16)
            x = 7 + index * 19
            if icon:
                image.paste(icon, (x, 109), icon)
            else:
                draw.ellipse((x + 3, 112, x + 12, 121), fill=identity(source)[1])
    return {"name": "activity:" + theme, "image": image, "theme": theme}


def _clock(view):
    image = _blank()
    now = _when(view)
    _text(image, now.strftime("%H"), (9, 20), 43, FIRST_LINE, weight="bold")
    _text(image, now.strftime("%M"), (9, 66), 43, GREEN, weight="bold")
    _right(image, "周" + "一二三四五六日"[now.weekday()], 86, 12, MUTED)
    _text(image, now.strftime("%m.%d"), (9, 7), 12, MUTED)
    return {"name": "clock", "image": image}


def _sky(view, elapsed, animated):
    image = _scene(view, "sky", elapsed, animated)
    draw = ImageDraw.Draw(image)
    weather = view.get("weather") or {}
    current = weather.get("current") if weather.get("enabled") and weather.get("usable") else {}
    current = current if isinstance(current, dict) else {}
    # Use the same sky art but native-resolution labels. The separate clock
    # panel means no tiny duplicate clock is needed over the landscape.
    draw.rectangle((0, 0, 127, 24), fill="#141C2B")
    city = (weather.get("city") or {}).get("name", "")
    _text(image, city or "天气", (7, 6), 12, width=77)
    temperature = _number(current.get("temperature_c"), None)
    _right(image, "—" if temperature is None else "{}°".format(round(temperature)), 5, 16)
    draw.rectangle((0, 97, 127, 127), fill=BACKGROUND)
    condition = current.get("condition") or ("天气未开启" if not weather.get("enabled") else "暂无天气")
    _text(image, condition, (7, 101), 12, width=114)
    if weather.get("stale"):
        updated = _number(weather.get("updated_at"), None)
        suffix = ""
        if updated is not None:
            suffix = " " + _when(dict(view, now=updated)).strftime("%H:%M")
        _text(image, "上次" + suffix, (7, 115), 11, ORANGE)
    elif current:
        wind = _number(current.get("wind_speed_kmh"), None)
        if wind is not None:
            _text(image, "风 {} km/h".format(round(wind)), (7, 115), 11, MUTED)
    return {"name": "sky", "image": image, "weather_status": weather.get("status", "unavailable")}


def _system(view):
    image = _blank()
    draw = ImageDraw.Draw(image)
    metrics = view.get("metrics") or {}
    cpu, memory = (_number(metrics.get(key), None) for key in ("cpu", "memory"))
    _text(image, "CPU", (7, 6), 12, MUTED)
    _right(image, "内存", 6, 12, PURPLE)
    _text(image, "—" if cpu is None else str(round(cpu)), (7, 27), 33, FIRST_LINE, weight="bold")
    _right(image, "—" if memory is None else str(round(memory)), 32, 26, PURPLE, weight="bold")
    _text(image, "%", (7, 63), 12, MUTED)
    _right(image, "%", 63, 12, MUTED)
    for y in (82, 101, 121):
        draw.line((7, y, 120, y), fill=GRID)
    now = _number(view.get("now"))
    history = metrics.get("history") or []
    if isinstance(history, list):
        for key, color in (("memory", PURPLE), ("cpu", GREEN)):
            points = []
            for entry in history:
                if not isinstance(entry, dict):
                    continue
                at, value = _number(entry.get("at"), None), _number(entry.get(key), None)
                if at is not None and value is not None and now - 180 <= at <= now:
                    points.append((7 + (at - now + 180) / 180 * 113, 121 - min(100, max(0, value)) / 100 * 42))
            if len(points) > 1:
                draw.line(points, fill=color, width=1)
    return image


def _ambient(view, elapsed, animated):
    theme = AMBIENT_THEMES[int(elapsed // THEME_SECONDS) % len(AMBIENT_THEMES)]
    if theme == "system":
        image = _system(view)
    else:
        image = _scene(view, theme, elapsed, animated)
        draw = ImageDraw.Draw(image)
        draw.rectangle((0, 0, 127, 20), fill=BACKGROUND)
        if theme == "lava":
            cpu = _number((view.get("metrics") or {}).get("cpu"), None)
            _text(image, "CPU", (7, 6), 12, MUTED)
            _right(image, "—" if cpu is None else "{}%".format(round(cpu)), 6, 12)
        elif theme in ("garden", "aquarium"):
            total = max(0, int(_number((view.get("stats") or {}).get("completed_today"))))
            _text(image, "今日完成", (7, 6), 12, MUTED)
            _right(image, total, 6, 12, GREEN)
        else:
            _text(image, _duration((view.get("stats") or {}).get("today_seconds")), (7, 6), 12, GREEN)
    return {"name": "ambient:" + theme, "image": image, "theme": theme}


def render_panels(view, settings, elapsed=0):
    """Return five images; elapsed schedules pages, optional _phase animates.

    For a device-side animation loop, keep ``now`` and ``elapsed`` fixed and
    vary ``view['_phase']`` over [0, 1). ``_animation_seconds`` defaults to 12
    for sky motion. The clock deliberately never claims a looping real second.
    """
    if not isinstance(view, dict) or not isinstance(settings, dict):
        raise TypeError("view and settings must be dictionaries")
    elapsed = max(0, _number(elapsed))
    animated = settings.get("animation", True) is not False and view.get("mode") != "away"
    activity_view = dict(view, pages=[]) if view.get("mode") == "offline" else view
    return [_task(view, settings, elapsed), _activity(activity_view, elapsed, animated),
            _clock(view), _sky(view, elapsed, animated), _ambient(view, elapsed, animated)]


def render_strip(panels):
    """Five actual-size screens with neutral gaps, suitable for local preview."""
    if len(panels) != 5:
        raise ValueError("Times Gate requires exactly five panels")
    gap = 10
    image = Image.new("RGB", (SIZE * 5 + gap * 4, SIZE), "#25272B")
    for index, panel in enumerate(panels):
        frame = panel["image"]
        if frame.size != (SIZE, SIZE):
            raise ValueError("Every panel must be 128 by 128")
        image.paste(frame.convert("RGB"), (index * (SIZE + gap), 0))
    return image
