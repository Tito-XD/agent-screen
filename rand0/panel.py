"""200×200 monochrome layouts. Every pixel is either black or white on the wire."""
from __future__ import annotations

from datetime import datetime
from functools import lru_cache
import json
from pathlib import Path
import sys

from PIL import Image, ImageDraw, ImageFont, ImageOps

PROJECT = Path(__file__).resolve().parent.parent
LABELS = {"working": "工作中", "approval": "等待审批", "question": "等待回答",
          "error": "遇到错误", "done": "已完成"}
DETAILS = {"working": "当前步骤", "approval": "审批请求", "question": "待回答",
           "error": "错误详情", "done": "完成情况"}
NAMES = {"codex": "Codex", "claude": "Claude Code", "kimi": "Kimi Code",
         "opencode": "OpenCode", "workbuddy": "WorkBuddy", "zcode": "ZCode",
         "mimo": "MiMo", "nowledge": "Nowledge", "gemini": "Gemini CLI"}

# Only the existing offline drawing functions are shared. The collector is the Rust binary.
if (PROJECT / "dot_matrix.py").is_file():
    sys.path.insert(0, str(PROJECT))
    try:
        import dot_matrix
    finally:
        sys.path.pop(0)
else:
    dot_matrix = None


def asset(name):
    path = PROJECT / name
    return path if path.is_file() else None


@lru_cache(maxsize=32)
def font(size, bold=True):
    path = asset(f"fonts/MiSans-{'Bold' if bold else 'Medium'}.ttf")
    return ImageFont.truetype(str(path or "/System/Library/Fonts/STHeiti Medium.ttc"), size)


def label(draw, x, y, text, size, align="left", bold=True, limit=180):
    """Place by ink bounds so Latin and CJK share an optical center."""
    face = font(size, bold)
    while face.getlength(text) > limit and size > 12:
        size -= 1
        face = font(size, bold)
    if face.getlength(text) > limit:
        text = fit(text, face, limit, 1)[0]
    l, t, r, b = face.getbbox(text)
    offset = {"left": l, "center": (l+r)/2, "right": r}[align]
    draw.text((round(x-offset), round(y-(t+b)/2)), text, font=face, fill=0)


def fit(text, face, width, count):
    """Wrap CJK and code by measured advance, with a hard cap for unbroken strings."""
    lines, rest = [], text.strip()
    while rest and len(lines) < count:
        n = 1
        while n < len(rest) and face.getlength(rest[:n+1]) <= width:
            n += 1
        if n < len(rest) and len(lines) == count - 1:
            while n and face.getlength(rest[:n] + "…") > width:
                n -= 1
            lines.append(rest[:n].rstrip() + "…")
            break
        if n < len(rest) and rest[n] in "，。！？、：；）》」" and n > 1:
            n -= 1
        elif n < len(rest) and rest[n].isascii() and rest[n].isalnum():
            space = rest.rfind(" ", n//2, n)
            if space > 0:
                n = space
        lines.append(rest[:n].rstrip())
        rest = rest[n:].lstrip()
    return lines


@lru_cache(maxsize=20)
def icon(source):
    path = asset(f"icons/{source}.png")
    if not path:
        return None
    with Image.open(path) as original:
        im = original.convert("RGBA")
    im = im.crop(im.getbbox())
    bg = Image.new("RGB", im.size, "white")
    bg.paste(im, mask=im.getchannel("A"))
    # Preserve the white terminal prompt against the blue cloud on monochrome ink.
    gray = bg.getchannel("R") if source in ("codex", "workbuddy") else bg.convert("L")
    gray = ImageOps.autocontrast(gray)
    ink = gray.point(lambda v: 255 if v < 205 else 0).getbbox()
    if ink:
        gray = gray.crop(ink)
    return ImageOps.contain(gray, (25, 25), Image.Resampling.LANCZOS)


@lru_cache(maxsize=8)
def mark(state):
    tile = Image.new("L", (49, 49), 255)
    if dot_matrix:
        # Preserve the fixed phase and circular mask. Encode luminance as dot size for 1-bit ink.
        raw = dot_matrix.animation_tile("#000000", dot_matrix.static_phase(), 130,
                                        "#ffffff", state=state).convert("L")
        d = ImageDraw.Draw(tile)
        for y in range(13):
            for x in range(13):
                sample = raw.getpixel((x*10+5, y*10+5))
                if sample == 255:
                    continue
                px, py = x*4, y*4
                if sample < 155:
                    d.ellipse((px-1, py-1, px+1, py+1), fill=0)
                else:
                    d.point((px, py), 0)
    else:
        d = ImageDraw.Draw(tile)
        glyph = {"working": "…", "approval": "!", "question": "?", "error": "×", "done": "✓"}
        d.ellipse((3, 3, 45, 45), outline=0, width=3)
        label(d, 24, 24, glyph[state], 25, "center")
    return tile


def duration(minutes):
    if minutes < 1:
        return "不足 1 分钟"
    if minutes < 60:
        return f"{minutes} 分钟"
    return f"{minutes//60} 时 {minutes%60} 分"


def task(im, page, index, count, expanded):
    d = ImageDraw.Draw(im)
    source, state = page["source"], page["state"]
    logo = icon(source)
    if logo:
        im.paste(logo, (10, 21-logo.height//2))
    left = 42 if logo else 10
    name = NAMES.get(source, source.capitalize())
    label(d, left, 21, name, 19, limit=145-left if count > 1 else 190-left)
    if count > 1:
        label(d, 190, 21, f"{index+1}/{count}", 17, "right", False)
    d.line((10, 40, 189, 40), fill=0, width=2)
    if expanded:
        label(d, 10, 60, DETAILS[state], 16)
        content = page["detail"] or ("任务已结束" if state == "done" else "暂无步骤信息")
        lines = fit(content, font(18, False), 180, 5)
        for i, line in enumerate(lines):
            label(d, 10, 89 + 23*i, line, 18, bold=False)
        return
    for size in (26, 24, 22, 20):
        lines = fit(page["title"], font(size), 180, 3)
        if not lines[-1].endswith("…"):
            break
    for i, line in enumerate(lines):
        label(d, 10, 91 + (i - (len(lines)-1)/2) * (size+4), line, size)
    im.paste(mark(state), (10, 142))
    label(d, 70, 155 if page["minutes"] is not None else 167, LABELS[state], 21)
    if page["minutes"] is not None:
        label(d, 70, 181, duration(page["minutes"]), 16, bold=False, limit=121)


@lru_cache(maxsize=1)
def clock_glyphs():
    path = asset("visuals/dot-matrix.json")
    return json.loads(path.read_text())["font"]["glyphs"] if path else None


def clock(im, view, now):
    d = ImageDraw.Draw(im)
    weekday = "一二三四五六日"[now.weekday()]
    label(d, 100, 36, f"{now.month}月{now.day}日  周{weekday}", 18, "center")
    digits = now.strftime("%H:%M")
    glyphs = clock_glyphs()
    if glyphs:
        for i, value in enumerate(digits):
            for y, row in enumerate(glyphs[value]):
                for x, bit in enumerate(row):
                    if bit == "1":
                        px, py = 13 + i*36 + x*6, 78 + y*6
                        d.ellipse((px, py, px+4, py+4), fill=0)
    else:
        label(d, 100, 99, digits, 57, "center")
    if view["status"] == "offline":
        label(d, 100, 161, "状态不可用", 16, "center", False)
    elif view["status"] == "idle" and view.get("completed") is not None:
        summary = f"完成 {view['completed']} 项"
        if view.get("today_seconds") is not None:
            summary += "  ·  " + duration(int(view["today_seconds"])//60)
        label(d, 100, 161, summary, 16, "center", False)


def render(view, index=0, expanded=False, now=None):
    im = Image.new("L", (200, 200), 255)
    if view["status"] == "live" and view["pages"]:
        task(im, view["pages"][index], index, len(view["pages"]), expanded)
    else:
        clock(im, view, now or datetime.now())
    # PIL's mode 1 uses Rand/0's row-major, white=1, MSB-first encoding.
    return im.point(lambda value: 255 if value >= 155 else 0, "1")
