"""One original English status word per LCD, clear of the physical seams.

One app icon identifies the word group; unused LCDs keep their scenes.
This module only renders supplied snapshots. It has no observers or device I/O.
"""
import math
import re
import unicodedata

from PIL import Image, ImageColor, ImageDraw

from identities import identity
from render import BACKGROUND, FIRST_LINE, STATE_WORDS, font
from times_gate_render import _icon, render_panels as render_dashboard_panels


SIZE = 128
PADDING = 8
CONTENT_WIDTH = SIZE - 2 * PADDING
STATUS_SIZE = 72
TITLE_SIZE = 14
TASK_SECONDS = 30
TITLE_COLOR = "#D8D8D2"


def _elapsed(value):
    return max(0, float(value)) if isinstance(value, (int, float)) and math.isfinite(value) else 0.0


def _graphemes(text):
    """Keep combining marks and common joined emoji with their base glyph."""
    clusters = []
    for character in text:
        join = (unicodedata.combining(character) or character in ("\ufe0e", "\ufe0f", "\u200d")
                or "\U0001f3fb" <= character <= "\U0001f3ff"
                or (clusters and clusters[-1].endswith("\u200d")))
        if clusters and join:
            clusters[-1] += character
        else:
            clusters.append(character)
    return clusters


def _width(text, face):
    if not text:
        return 0
    left, _, right, _ = face.getbbox(text, anchor="ls")
    return max(right, face.getlength(text)) - min(0, left)


def title_pages(title, panel_count=2):
    """Two measured rows across the word LCDs, without dropping characters.

    Latin words stay together when they fit one screen. Longer words fall back
    to whole graphemes; CJK naturally wraps between characters. Newlines are
    explicit chunk breaks rather than visible characters.
    """
    face = font(TITLE_SIZE, "medium")
    chunks, chunk = [], ""
    tokens = re.findall(r"[A-Za-z0-9_]+|[^A-Za-z0-9_]", str(title or ""))
    # Rejoin combining marks before measuring individual non-Latin tokens.
    units = []
    for token in tokens:
        if units and (unicodedata.combining(token[0]) or token[0] in ("\ufe0e", "\ufe0f", "\u200d")
                      or "\U0001f3fb" <= token[0] <= "\U0001f3ff" or units[-1].endswith("\u200d")):
            units[-1] += token
        else:
            units.append(token)
    for unit in units:
        if unit in ("\n", "\r"):
            if chunk:
                chunks.append(chunk)
                chunk = ""
            continue
        pieces = [unit] if _width(unit, face) <= CONTENT_WIDTH else _graphemes(unit)
        for piece in pieces:
            if chunk and _width(chunk + piece, face) > CONTENT_WIDTH:
                chunks.append(chunk)
                chunk = ""
            chunk += piece
    if chunk or not chunks:
        chunks.append(chunk)
    chunks_per_page = max(1, min(5, int(panel_count))) * 2
    return [chunks[index:index + chunks_per_page] for index in range(0, len(chunks), chunks_per_page)]


def _selection(view, settings, elapsed):
    elapsed = _elapsed(elapsed)
    pages = [page for page in (view.get("pages") or []) if isinstance(page, dict)]
    mode = view.get("mode", "work")
    held = bool(view.get("holding_request"))
    if mode == "offline":
        pages = []
    index = 0 if held or not pages else int(elapsed // TASK_SECONDS) % len(pages)
    page = pages[index] if pages else {}
    state = page.get("state", "unknown")
    if mode == "offline":
        state = "offline"
    elif mode in ("quiet", "idle"):
        state = "idle"
    if state not in STATE_WORDS:
        state = "unknown"
    source = str(page.get("source") or "")
    title = str(page.get("title") or page.get("project") or "")
    words = [word for phrase in STATE_WORDS[state] for word in phrase.split()][:5]
    title_choices = title_pages(title, len(words))
    cycle = TASK_SECONDS * (1 if held else max(1, len(pages)))
    title_index = int(elapsed // cycle) % len(title_choices)
    label, source_color = identity(source)
    if not source:
        label = ""
    color = source_color
    if settings.get("color_mode") == "custom":
        try:
            color = ImageColor.getrgb(settings.get("custom_color", FIRST_LINE))
        except (TypeError, ValueError):
            color = source_color
    return {"source": source, "label": label, "state": state,
            "session_id": str(page.get("session_id") or ""), "title": title,
            "task_index": index, "task_count": len(pages),
            "words": words, "word_count": len(words),
            "title_page": title_index, "title_page_count": len(title_choices),
            "title_chunks": title_choices[title_index] if settings.get("show_title", True) else [],
            "status_color": color, "source_color": source_color}


def ribbon_content_key(view, settings, elapsed=0):
    """Visible semantics only: an unchanged snapshot never ticks by itself."""
    selection = _selection(view, settings, elapsed)
    return {"layout": "ribbon-words-v2", **{key: selection[key] for key in
            ("source", "label", "state", "session_id", "words", "word_count", "title_chunks", "status_color")}}


def _blank():
    return Image.new("RGB", (SIZE, SIZE), BACKGROUND)


def _header(image, selection):
    icon = _icon(selection["source"], 18) if selection["source"] else None
    if icon:
        image.paste(icon, (PADDING, 5 + (18 - icon.height) // 2), icon)


def _word_geometry(words):
    size = STATUS_SIZE
    while size > 1:
        face = font(size, "bold")
        bounds = [face.getbbox(word, anchor="ls") for word in words]
        top, bottom = min(b[1] for b in bounds), max(b[3] for b in bounds)
        if max(_width(word, face) for word in words) <= CONTENT_WIDTH and bottom - top <= 62:
            return face, round(27 + (62 - (bottom - top)) / 2 - top), size
        size -= 1
    return font(1, "bold"), 59, 1


def _word_panel(word, word_index, title_lines, selection):
    image = _blank()
    draw = ImageDraw.Draw(image)
    if word_index == 0:
        _header(image, selection)
    face, baseline, size = _word_geometry(selection["words"])
    left, _, _, _ = face.getbbox(word, anchor="ls")
    draw.text((PADDING - left, baseline), word,
              font=face, fill=FIRST_LINE if word_index == 0 else selection["status_color"], anchor="ls")
    for line_index, title in enumerate(title_lines):
        if not title:
            continue
        title_size = TITLE_SIZE
        while title_size > 1 and _width(title, font(title_size, "medium")) > CONTENT_WIDTH:
            # An exceptionally wide joined grapheme cannot be split at a seam.
            title_size -= 1
        title_face = font(title_size, "medium")
        left, _, _, _ = title_face.getbbox(title, anchor="ls")
        draw.text((PADDING - min(0, left), 106 + 17 * line_index), title,
                  font=title_face, fill=TITLE_COLOR, anchor="ls")
    return image, size


def render_ribbon_panels(view, settings, elapsed=0):
    """Replace only the first N dashboard panels with N English status words."""
    if not isinstance(view, dict) or not isinstance(settings, dict):
        raise TypeError("view and settings must be dictionaries")
    selection = _selection(view, settings, elapsed)
    metadata = {key: selection[key] for key in ("source", "state", "session_id", "title",
                "task_index", "task_count", "title_page", "title_page_count", "word_count")}
    panels = render_dashboard_panels(view, settings, elapsed)
    chunks = selection["title_chunks"] + [""] * (2 * selection["word_count"])
    for index, word in enumerate(selection["words"]):
        lines = [chunks[index], chunks[index + selection["word_count"]]]
        image, size = _word_panel(word, index, lines, selection)
        panels[index] = {"name": "ribbon:word-{}".format(index + 1), "image": image,
                         "word": word, "title_lines": lines, "word_size": size, **metadata}
    return panels
