"""Stock-safe carousel and native carousel with continuous dot animation."""
import io
import json
import math
import os
import tempfile
from pathlib import Path

from PIL import GifImagePlugin, Image, ImageChops, ImageColor, ImageDraw

from identities import identity
from dot_matrix import specification
from render import BACKGROUND, FIRST_LINE, _animated_dots, _dot_palette, _settings, render


MAX_BYTES = 50000
HOLD_MS = 5000
WIPE_MS = 300
DOT_GRAY = "#505452"
HOLD_FRAME_MS = 250
BLEND_WIDTH = 48
NATIVE_HOLD_MS = 30000
NATIVE_DOT_FRAMES = specification()["animation"]["frames"]
NATIVE_FRAME_MS = round(specification()["animation"]["period_seconds"] * 1000 / NATIVE_DOT_FRAMES)
NATIVE_WIPE_STEPS = 4
NATIVE_BLEND_WIDTH = 16
_COMMENT = b"agent-screen-carousel:"


class CarouselTooLarge(RuntimeError):
    """The complete carousel cannot fit the stock display's upload budget."""


def _dots(image, count, current):
    draw = ImageDraw.Draw(image)
    indexed = image.mode == "P"
    # Reserve a fixed strip: dots never slide along with a page.
    draw.rectangle((180, 8, 235, 35), fill=0 if indexed else BACKGROUND)
    left = 226 - (count - 1) * 7
    for index in range(count):
        x = left + index * 7
        fill = (1 if index == current else 2) if indexed else (FIRST_LINE if index == current else DOT_GRAY)
        draw.ellipse((x - 2, 21, x + 2, 25), fill=fill)


def _palette(pages, foregrounds, count, extra_colors=()):
    fixed = list(dict.fromkeys([BACKGROUND, FIRST_LINE, DOT_GRAY] + foregrounds + list(extra_colors)))
    strip = Image.new("RGB", (240 * len(pages), 240), BACKGROUND)
    for index, page in enumerate(pages):
        strip.paste(page, (240 * index, 0))
    raw = strip.quantize(colors=max(2, count - len(fixed))).getpalette()
    colors = [ImageColor.getrgb(color) for color in fixed]
    for offset in range(0, len(raw), 3):
        color = tuple(raw[offset:offset + 3])
        if color not in colors:
            colors.append(color)
        if len(colors) >= max(count, len(fixed)):
            break
    colors += [colors[0]] * (256 - len(colors))
    result = Image.new("P", (1, 1))
    result.putpalette([channel for color in colors for channel in color])
    return result, fixed


def _quantize(image, palette, fixed):
    result = image.quantize(palette=palette, dither=Image.Dither.NONE)
    # Keep deliberate flat colors exact even next to a multicolor Agent icon.
    for index, color in enumerate(fixed):
        r, g, b = ImageChops.difference(image, Image.new("RGB", image.size, color)).split()
        mask = ImageChops.lighter(r, ImageChops.lighter(g, b)).point(lambda value: 255 if value == 0 else 0)
        result.paste(index, (0, 0), mask)
    return result


def _soft_frame(source, target, source_indexed, target_indexed, palette, fixed, progress, width=BLEND_WIDTH):
    """One continuous feathered reveal band; no hard divider or strip seams."""
    center = -width / 2 + (240 + width) * progress
    left = max(0, min(240, int(center - width / 2)))
    right = max(0, min(240, int(center + width / 2 + 1)))
    frame = source_indexed.copy()
    if left:
        frame.paste(target_indexed.crop((0, 0, left, 240)), (0, 0))
    if right > left:
        row = bytes(max(0, min(255, round((center + width / 2 - x) * 255 / width)))
                    for x in range(left, right))
        mask = Image.frombytes("L", (right - left, 240), row * 240)
        area = (left, 0, right, 240)
        blend = Image.composite(target.crop(area), source.crop(area), mask)
        frame.paste(_quantize(blend, palette, fixed), (left, 0))
    return frame


def _light_frame(source, indexed, palette, fixed, progress):
    """A narrow soft light band; the page itself stays in place until its key."""
    width = 10
    center = -width / 2 + (240 + width) * progress
    left, right = max(0, int(center - width / 2)), min(240, int(center + width / 2 + 1))
    frame = indexed.copy()
    if right <= left:
        return frame
    row = bytes(round(30 * max(0, math.cos((x - center) * math.pi / width)) ** 2)
                for x in range(left, right))
    mask = Image.frombytes("L", (right - left, 240), row * 240)
    area = (left, 0, right, 240)
    blend = Image.composite(Image.new("RGB", (right - left, 240), FIRST_LINE), source.crop(area), mask)
    frame.paste(_quantize(blend, palette, fixed), (left, 0))
    return frame


def _encode(pages, indexed, palette, fixed, steps, info):
    """Mux exact GIF descriptors so keys/short holds cannot be optimized away."""
    output = io.BytesIO()
    first = indexed[0].copy()
    _dots(first, len(pages), 0)
    header, _ = GifImagePlugin.getheader(first.copy(), palette=bytes(palette.getpalette()), info={
        "loop": 0, "background": 0, "optimize": False,
        "comment": _COMMENT + json.dumps(info, separators=(",", ":")).encode(),
    })
    for chunk in header:
        output.write(chunk)
    noop = Image.new("P", (1, 1), 0)
    noop.putpalette(palette.getpalette())

    def write(image, offset=(0, 0), duration=HOLD_FRAME_MS, transparent=False):
        encoding = {"transparency": 255} if transparent else {}
        for chunk in GifImagePlugin.getdata(image, offset=offset, duration=duration,
                                            disposal=1, include_color_table=False, optimize=False, **encoding):
            output.write(chunk)

    ticks, extra = divmod(WIPE_MS // 10, steps)
    for index, page in enumerate(indexed):
        key = page.copy()
        _dots(key, len(pages), index)
        # Always transmit the entire new page before its five-second hold.
        # This is independent of whether preceding wipe deltas were decoded.
        write(key)
        # Identical 1px background writes are deliberately kept by the muxer:
        # no visible blinking is needed to stop Pillow merging frame delays.
        for _ in range(HOLD_MS // HOLD_FRAME_MS - 1):
            write(noop)
        target_index = (index + 1) % len(pages)
        previous = key
        for step in range(1, steps + 1):
            progress = step / (steps + 1)
            if info["effect"] == "soft_light_sweep":
                frame = _light_frame(pages[index], indexed[index], palette, fixed, progress)
            else:
                frame = _soft_frame(pages[index], pages[target_index], indexed[index], indexed[target_index],
                                    palette, fixed, progress)
            _dots(frame, len(pages), index)
            difference = ImageChops.difference(frame, previous)
            box = difference.getbbox()
            duration = 10 * (ticks + (1 if step <= extra else 0))
            if box:
                delta = frame.crop(box)
                changed = difference.crop(box)
                unchanged = Image.frombytes("L", changed.size, changed.tobytes()).point(
                    lambda value: 255 if value == 0 else 0)
                # A moving light band changes two narrow areas. Transparent
                # unchanged pixels avoid re-encoding all the text between them.
                # Palette index 255 is reserved; full-page keys stay opaque.
                delta.paste(255, (0, 0), unchanged)
                write(delta, (box[0], box[1]), duration, transparent=True)
            else:
                write(noop, duration=duration)
            previous = frame
    output.write(b";")
    return output.getvalue()


def _native_encode(pages, screens, foregrounds, options):
    """Reuse one cycle of encoded dot deltas per brand throughout each 30-second hold."""
    animated = [options["animation"] and screen.get("state") == "working" for screen in screens]
    active_colors = list(dict.fromkeys(color for color, moving in zip(foregrounds, animated) if moving))
    ramps = []
    for color in active_colors:
        raw = _dot_palette(color).getpalette()[:24]
        ramps.extend("#{:02x}{:02x}{:02x}".format(*raw[i:i + 3]) for i in range(0, len(raw), 3))
    # Index 255 is reserved for transparent delta pixels.
    palette, fixed = _palette(pages, foregrounds, 255, ramps)
    indexed = [_quantize(page, palette, fixed) for page in pages]
    tiles = {}
    blank = Image.new("RGB", (240, 240), BACKGROUND)
    for color in active_colors:
        tiles[color] = [_quantize(_animated_dots(blank, color, phase * 12 / NATIVE_DOT_FRAMES, options["dot_pattern"])
                                  .crop((152, 104, 216, 168)), palette, fixed)
                        for phase in range(NATIVE_DOT_FRAMES)]

    def encode(image, offset=(0, 0), duration=NATIVE_FRAME_MS, transparent=False):
        flags = {"transparency": 255} if transparent else {}
        return b"".join(GifImagePlugin.getdata(image, offset=offset, duration=duration,
                       disposal=1, include_color_table=False, optimize=False, **flags))

    noop = Image.new("P", (1, 1), 0)
    noop.putpalette(palette.getpalette())

    def delta(before, after, origin=(0, 0)):
        difference = ImageChops.difference(after, before)
        box = difference.getbbox()
        if not box:
            return encode(noop)
        changed = difference.crop(box)
        unchanged = Image.frombytes("L", changed.size, changed.tobytes()).point(lambda v: 255 if v == 0 else 0)
        patch = after.crop(box)
        patch.paste(255, (0, 0), unchanged)
        return encode(patch, (origin[0] + box[0], origin[1] + box[1]), transparent=True)

    # Keep one tiny GIF block for each transition in the shared animation cycle.
    # Repeating a cycle copies bytes, rather than rendering/quantizing again.
    cycles = {color: [delta(frames[(phase - 1) % NATIVE_DOT_FRAMES], frames[phase], (152, 104))
                      for phase in range(NATIVE_DOT_FRAMES)] for color, frames in tiles.items()}
    keys = []
    for index, page in enumerate(indexed):
        key = page.copy()
        if animated[index]:
            key.paste(tiles[foregrounds[index]][0], (152, 104))
        _dots(key, len(pages), index)
        keys.append(key)
    info = {"pages": len(pages), "hold_ms": NATIVE_HOLD_MS, "transport": "native",
            "session_keys": [[screen.get("source", ""), screen.get("session_id", ""),
                              screen.get("state", "unknown")] for screen in screens],
            "page_frame_counts": [NATIVE_HOLD_MS // (NATIVE_FRAME_MS if moving else HOLD_FRAME_MS)
                                  + NATIVE_WIPE_STEPS for moving in animated],
            "transition_ms": NATIVE_WIPE_STEPS * NATIVE_FRAME_MS,
            "transition_frames": NATIVE_WIPE_STEPS, "colors": 255,
            "effect": "native_soft_horizontal_wipe", "dot_animated": any(animated),
            "dot_pattern": options["dot_pattern"],
            "animated_pages": animated, "dot_cycle_ms": NATIVE_DOT_FRAMES * NATIVE_FRAME_MS,
            "keyframes": "full_screen", "hold_frame_ms": NATIVE_FRAME_MS if any(animated) else HOLD_FRAME_MS}
    output = io.BytesIO()
    header, _ = GifImagePlugin.getheader(keys[0].copy(), palette=bytes(palette.getpalette()), info={
        "loop": 0, "background": 0, "optimize": False,
        "comment": _COMMENT + json.dumps(info, separators=(",", ":")).encode()})
    for block in header:
        output.write(block)
    still = encode(noop, duration=HOLD_FRAME_MS)
    for index, key in enumerate(keys):
        current = key.copy()
        if animated[index]:
            output.write(encode(key))
            count, remaining = divmod(NATIVE_HOLD_MS, NATIVE_FRAME_MS)
            for tick in range(1, count):
                output.write(cycles[foregrounds[index]][tick % NATIVE_DOT_FRAMES])
            current.paste(tiles[foregrounds[index]][(count - 1) % NATIVE_DOT_FRAMES], (152, 104))
            if remaining:
                output.write(encode(noop, duration=remaining))
        else:
            output.write(encode(key, duration=HOLD_FRAME_MS))
            for _ in range(NATIVE_HOLD_MS // HOLD_FRAME_MS - 1):
                output.write(still)
        target = keys[(index + 1) % len(keys)].copy()
        # Keep the previous page's dots throughout the reveal. Updating the
        # indicator with the target key avoids widening every moving strip.
        _dots(target, len(pages), index)
        source_rgb, target_rgb = current.convert("RGB"), target.convert("RGB")
        previous = current
        for step in range(1, NATIVE_WIPE_STEPS + 1):
            frame = _soft_frame(source_rgb, target_rgb, current, target, palette, fixed,
                                step / (NATIVE_WIPE_STEPS + 1), NATIVE_BLEND_WIDTH)
            output.write(delta(previous, frame))
            previous = frame
    output.write(b";")
    return output.getvalue()


def _write_destination(path, data):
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


def render_carousel(screens, path, settings=None, max_bytes=MAX_BYTES):
    """Write 2–6 readable pages with a looping wipe.

    Return Path on success and leave an existing destination untouched on
    failure. Every hold starts with an explicit 240x240 keyframe, followed by
    short no-change frames during the original five-second stock hold. With
    max_bytes=None, pages hold for thirty seconds and working dots animate
    at 12.5 fps throughout, using reusable dot deltas.
    Encoding details are readable with carousel_info(path).
    """
    if not isinstance(screens, (list, tuple)) or not 2 <= len(screens) <= 6:
        raise ValueError("A carousel requires 2 to 6 sessions")
    if any(not isinstance(screen, dict) for screen in screens):
        raise ValueError("Every carousel session must be a screen dictionary")
    options = _settings(settings)
    foregrounds = [options["custom_color"] if options["color_mode"] == "custom"
                   else identity(screen.get("source"))[1] for screen in screens]
    pages = []
    with tempfile.TemporaryDirectory(prefix="agent-carousel-pages-") as directory:
        for index, screen in enumerate(screens):
            temporary = Path(directory) / (str(index) + ".png")
            render(screen, temporary, settings)
            with Image.open(temporary) as image:
                pages.append(image.convert("RGB"))
    if max_bytes is None:
        return _write_destination(path, _native_encode(pages, screens, foregrounds, options))
    # Preserve smooth reveals on small sets; under pressure use a narrow light
    # sweep rather than reducing to one transitional flash or dropping a page.
    candidates = [("soft_horizontal_wipe", steps, colors) for steps, colors in
                  [(10, 128), (10, 96), (8, 64), (8, 32), (6, 24), (4, 16)]]
    candidates += [("soft_light_sweep", steps, colors) for steps, colors in
                   [(8, 32), (8, 24), (6, 20), (6, 16), (4, 14), (4, 10)]]
    smallest = None
    for effect, steps, colors in candidates:
        glow_colors = ("#151716", "#1d1f1e", "#2a2c2b") if effect == "soft_light_sweep" else ()
        palette, fixed = _palette(pages, foregrounds, colors, glow_colors)
        # Quantize each page once; only the soft moving band needs new colors.
        encoded_pages = [_quantize(page, palette, fixed) for page in pages]
        info = {"pages": len(pages), "hold_ms": HOLD_MS, "transition_ms": WIPE_MS,
                "transition_frames": steps, "colors": max(colors, len(fixed)),
                "effect": effect, "dot_animated": False, "dot_pattern": options["dot_pattern"],
                "keyframes": "full_screen", "hold_frame_ms": HOLD_FRAME_MS}
        data = _encode(pages, encoded_pages, palette, fixed, steps, info)
        smallest = len(data) if smallest is None else min(smallest, len(data))
        if max_bytes is not None and len(data) > max_bytes:
            continue
        return _write_destination(path, data)
    raise CarouselTooLarge("Carousel needs {} bytes; the display accepts at most {}".format(smallest, max_bytes))


def carousel_info(path):
    """Report the actual encoding choices without guessing from a filename."""
    path = Path(path)
    with Image.open(path) as image:
        comment = image.info.get("comment", b"")
        if not comment.startswith(_COMMENT):
            raise ValueError("Not an Agent Screen carousel")
        result = json.loads(comment[len(_COMMENT):])
        result.update(bytes=path.stat().st_size, frames=image.n_frames, loop=image.info.get("loop"))
        return result
