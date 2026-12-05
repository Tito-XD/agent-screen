"""Render a legible 240px status frame; no network or device writes."""
from pathlib import Path
from functools import lru_cache
import io
import math
import re
from PIL import Image, ImageChops, ImageColor, ImageDraw, ImageFont
from identities import canonical_source, identity

STATE_WORDS = {
    "working": ("on", "it."),
    "approval": ("your", "turn."),
    "question": ("over", "to you."),
    "error": ("check.",),
    "done": ("all", "set."),
    "idle": ("all", "quiet."),
    "unknown": ("still", "there?"),
    "offline": ("link", "lost."),
}
BACKGROUND = "#0e100f"
FIRST_LINE = "#FFFFFF"
DEFAULT_SETTINGS = {
    "font_size": 76,
    "show_title": True,
    "animation": True,
    "color_mode": "agent",
    "custom_color": "#FFFFFF",
}
FONT_DIR = Path(__file__).parent / "fonts"
ICON_DIR = Path(__file__).parent / "icons"
FONTS = {"bold": FONT_DIR / "MiSans-Bold.ttf", "medium": FONT_DIR / "MiSans-Medium.ttf"}


@lru_cache(maxsize=32)
def font(size, weight="bold"):
    return ImageFont.truetype(str(FONTS[weight]), size)


def wrap(text, face, width=210, lines=2):
    """Wrap by measured glyph width, preserving CJK and ellipsizing overflow."""
    result, line = [], ""
    for ch in " ".join(str(text).split()):
        if face.getlength(line + ch) > width:
            result.append(line.rstrip())
            line = ""
        line += ch
    if line:
        result.append(line.rstrip())
    if len(result) > lines:
        result = result[:lines]
        while result[-1] and face.getlength(result[-1] + "…") > width:
            result[-1] = result[-1][:-1]
        result[-1] += "…"
    return result


def title_pages(text):
    """Keep every title character at 24px, two lines per page."""
    face = font(24, "medium")
    lines, line = [], ""
    for ch in str(text or ""):
        if ch == "\n":
            lines.append(line)
            line = ""
            continue
        if line and face.getlength(line + ch) > 212:
            split = line.rfind(" ")
            if split > 0 and face.getlength(line[:split]) >= 70:
                lines.append(line[:split])
                line = line[split + 1:]
            else:
                lines.append(line)
                line = ""
        line += ch
    if line or not lines:
        lines.append(line)
    return [lines[n:n + 2] for n in range(0, len(lines), 2)]


def _settings(settings):
    supplied = settings if isinstance(settings, dict) else {}
    options = dict(DEFAULT_SETTINGS)
    size = supplied.get("font_size", options["font_size"])
    if isinstance(size, (int, float)) and not isinstance(size, bool) and math.isfinite(size):
        options["font_size"] = min(82, max(60, int(size)))
    for key in ("show_title", "animation"):
        if isinstance(supplied.get(key), bool):
            options[key] = supplied[key]
    if supplied.get("color_mode") in ("agent", "custom"):
        options["color_mode"] = supplied["color_mode"]
    color = supplied.get("custom_color")
    if isinstance(color, str) and re.fullmatch(r"#[0-9a-fA-F]{6}", color):
        options["custom_color"] = color
    return options


def _phrase_layout(words, requested_size):
    """Fit actual painted glyph bounds, sharing one size across both lines."""
    size = requested_size
    while size > 1:
        face = font(size)
        bounds = [face.getbbox(word, anchor="lt") for word in words]
        heights = [bottom - top for left, top, right, bottom in bounds]
        widths_fit = all(right - left <= 212 for left, top, right, bottom in bounds)
        height = sum(heights) + (4 if len(words) == 2 else 0)
        if widths_fit and height <= 130:
            break
        size -= 1
    if len(words) == 2:
        tops = (44, 44 + heights[0] + 4)
    else:
        tops = (min(76, 174 - heights[0]),)
    # MiSans 'your' has a negative left bearing. Align actual glyph edges.
    positions = [(11 - box[0], top - box[1]) for box, top in zip(bounds, tops)]
    return face, positions


def _flower_mask(frame=0):
    """Rotate the connected six-petal silhouette inside a fixed 64px tile."""
    scale, side = 4, 64
    mask = Image.new("L", (side * scale, side * scale), 0)
    pen = ImageDraw.Draw(mask)
    center = side * scale / 2
    rotation = (frame % 12) * math.tau / 72
    # Every petal contributes to the same mask. Color is applied only once,
    # so overlapping roots cannot produce seams or a separate center disc.
    for arm in range(6):
        angle = -math.pi / 2 + rotation + arm * math.tau / 6
        end = (center + 22 * scale * math.cos(angle),
               center + 22 * scale * math.sin(angle))
        pen.line([(center, center), end], fill=255, width=16 * scale)
        radius = 8 * scale
        pen.ellipse((end[0] - radius, end[1] - radius, end[0] + radius, end[1] + radius), fill=255)
    return mask.resize((side, side), Image.Resampling.LANCZOS)


@lru_cache(maxsize=32)
def _flower_tint(foreground):
    """A stationary gradient in tile coordinates, independent of petal phase."""
    side = 64
    background = ImageColor.getrgb(BACKGROUND)
    color = ImageColor.getrgb(foreground)
    pixels = []
    for y in range(side):
        for x in range(side):
            dx, dy = x - side / 2, y - side / 2
            radius = math.hypot(dx, dy)
            # Angular contrast vanishes smoothly at the center, rather than
            # painting a circular hub over independently colored petals.
            flow = -radius * dy / (30 * 30)
            level = max(0.54, min(1.0, 0.77 + 0.23 * flow))
            pixels.append(tuple(round(b + (c - b) * level) for b, c in zip(background, color)))
    tint = Image.new("RGB", (side, side))
    tint.putdata(pixels)
    return tint


def _flower_tile(foreground, frame=0):
    tile = Image.new("RGB", (64, 64), BACKGROUND)
    tile.paste(_flower_tint(foreground), (0, 0), _flower_mask(frame))
    return tile


def _snowflake(image, foreground, frame=0):
    tile = _flower_tile(foreground, frame)
    image.paste(tile, (152, 104))


def _header(image, source, label, elapsed):
    draw = ImageDraw.Draw(image)
    center_y = 24
    try:
        with Image.open(ICON_DIR / (canonical_source(source) + ".png")) as asset:
            icon = asset.convert("RGBA")
        icon.thumbnail((24, 24), Image.Resampling.LANCZOS)
        alpha = icon.getchannel("A")
        backing = Image.new("RGB", icon.size, BACKGROUND)
        painted = backing.copy()
        painted.paste(icon, (0, 0), alpha)
        visible = ImageChops.difference(painted, backing).point(lambda value: 255 if value >= 32 else 0).getbbox()
        top, bottom = (visible[1], visible[3]) if visible else (0, icon.height)
        image.paste(icon, (12 + (24 - icon.width) // 2, round(center_y - (top + bottom) / 2)), alpha)
    except (OSError, ValueError):
        # A neutral terminal symbol is a fallback, never an invented Agent logo.
        draw.rounded_rectangle((12, 12, 35, 35), radius=4, outline="#D8D8D2", width=2)
        draw.line([(17, 19), (21, 23), (17, 27)], fill="#D8D8D2", width=2)
        draw.line([(24, 28), (29, 28)], fill="#D8D8D2", width=2)
    if isinstance(elapsed, (int, float)) and not isinstance(elapsed, bool) and math.isfinite(elapsed) and elapsed >= 0:
        minutes = int(elapsed) // 60
        label = "<1m" if minutes == 0 else ("{}h {}m".format(minutes // 60, minutes % 60) if minutes >= 60 else "{}m".format(minutes))
    face = font(18, "medium")
    text = wrap(label, face, width=182, lines=1)[0]
    _, top, _, bottom = draw.textbbox((0, 0), text, font=face, anchor="lt")
    draw.text((44, round(center_y - (top + bottom) / 2)), text,
              font=face, fill=FIRST_LINE, anchor="lt")


@lru_cache(maxsize=32)
def _gif_palette(foreground, icon_colors=()):
    # Fixed ramps retain the exact background, white, and Agent color while
    # keeping antialiasing and the palette stable throughout the animation.
    background = ImageColor.getrgb(BACKGROUND)
    colors = []
    for target in (ImageColor.getrgb(FIRST_LINE), ImageColor.getrgb(foreground)):
        for step in range(32):
            colors.extend(round(b + (t - b) * step / 31) for b, t in zip(background, target))
    colors.extend(icon_colors)
    colors.extend(background * (256 - len(colors) // 3))
    palette = Image.new("P", (1, 1))
    palette.putpalette(colors)
    return palette


def _quantized(image, palette, foreground):
    result = image.quantize(palette=palette, dither=Image.Dither.NONE)
    # The quantizer's coarse lookup can pick a nearby icon shade for exact
    # background/white/brand pixels. Preserve these three intentional colors.
    for color, index in ((BACKGROUND, 0), (FIRST_LINE, 31), (foreground, 63)):
        diff = ImageChops.difference(image, Image.new("RGB", image.size, color))
        r, g, b = diff.split()
        mask = ImageChops.lighter(r, ImageChops.lighter(g, b)).point(lambda value: 255 if value == 0 else 0)
        result.paste(index, (0, 0), mask)
    return result


@lru_cache(maxsize=32)
def _flower_palette(foreground):
    background = ImageColor.getrgb(BACKGROUND)
    target = ImageColor.getrgb(foreground)
    colors = []
    for level in range(8):
        step = round(level * 31 / 7)
        colors.extend(round(b + (c - b) * step / 31) for b, c in zip(background, target))
    colors.extend(background * (256 - 8))
    palette = Image.new("P", (1, 1))
    palette.putpalette(colors)
    return palette


def _animated_flower(image, foreground, phase):
    animated = image.copy()
    tile = _flower_tile(foreground, phase).quantize(
        palette=_flower_palette(foreground), dither=Image.Dither.NONE).convert("RGB")
    animated.paste(tile, (152, 104))
    return animated


def render(screen, path, settings=None):
    options = _settings(settings)
    state = screen.get("state", "unknown")
    words = STATE_WORDS.get(state, STATE_WORDS["unknown"])
    source, foreground = identity(screen.get("source"))
    if options["color_mode"] == "custom":
        foreground = options["custom_color"]
    img = Image.new("RGB", (240, 240), BACKGROUND)
    draw = ImageDraw.Draw(img)
    _header(img, screen.get("source"), source, screen.get("elapsed_seconds"))
    big, positions = _phrase_layout(words, options["font_size"])
    for n, (word, position) in enumerate(zip(words, positions)):
        draw.text(position, word, font=big, fill=FIRST_LINE if n == 0 else foreground, anchor="lt")
    if options["show_title"]:
        title = screen.get("title") or screen.get("project") or ""
        parts = title_pages(title)
        lines = parts[int(screen.get("title_page", 0)) % len(parts)]
        top = 184 if len(lines) > 1 else 210
        for n, line in enumerate(lines):
            draw.text((12, top + n * 26), line, font=font(24, "medium"), fill=FIRST_LINE, anchor="lt")
    icon_colors = tuple(img.crop((12, 12, 36, 36)).quantize(colors=32).getpalette()[:96])
    palette = _gif_palette(foreground, icon_colors)
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.suffix.lower() == ".gif" and state == "working" and options["animation"]:
        # The stock GIF player needs enough time to decode and draw each frame.
        # Keep the same turn speed while leaving room for its rendering loop.
        for count, duration in ((36, 80), (24, 120)):
            frames = [_quantized(_animated_flower(img, foreground, frame * 12 / count), palette, foreground)
                      for frame in range(count)]
            output = io.BytesIO()
            # Explicit global palette avoids repeating a color table for every
            # delta frame. Only the flower's shades are reduced; type stays sharp.
            frames[0].save(output, format="GIF", save_all=True, append_images=frames[1:],
                           duration=duration, loop=0, optimize=True, disposal=1,
                           palette=bytes(palette.getpalette()))
            if output.tell() <= 50000:
                path.write_bytes(output.getvalue())
                break
        else:
            raise ValueError("Animated status exceeds the display's 50 KB limit")
    else:
        if state == "working":
            _snowflake(img, foreground)
        if path.suffix.lower() == ".gif":
            _quantized(img, palette, foreground).save(path, format="GIF")
        else:
            img.save(path)
    return path


if __name__ == "__main__":
    output = Path(__file__).parent / "previews"
    samples = []
    for state in STATE_WORDS:
        screen = {"state": state, "source": "codex", "title": "整理项目依赖"}
        render(screen, output / (state + ".png"))
        render(screen, output / (state + ".gif"))
        samples.append(Image.open(output / (state + ".png")).copy())
    contact = Image.new("RGB", (960, 480), BACKGROUND)
    for index, sample in enumerate(samples):
        contact.paste(sample, (index % 4 * 240, index // 4 * 240))
    contact.save(output / "states.png")
    agents = ("codex", "claude", "gemini", "kiro", "qwen", "qoder", "kimi", "openclaw")
    for index, agent in enumerate(agents):
        path = render({"state": "working", "source": agent, "title": "整理项目依赖"},
                      output / (agent + "-misans.png"))
        contact.paste(Image.open(path), (index % 4 * 240, index // 4 * 240))
    contact.save(output / "agents-misans.png")
