"""A quiet, five-screen HH:MM clock with a device-side blinking colon.

The four numerals use one baseline and font size. Only the two small dots
change between animation frames; brightness belongs to the device controller.
"""
from datetime import datetime
from functools import lru_cache
from zoneinfo import ZoneInfo

from PIL import Image, ImageColor, ImageDraw

from render import font


SIZE = 128
FONT_SIZE = 150
NIGHT_COLOR = "#C58B50"
DAY_COLOR = "#F5DFC3"
COLON_LEVELS = (0.18, 0.24, 0.36, 0.48, 0.40, 0.28, 0.20, 0.18)
PANEL_NAMES = ("clock:hour-tens", "clock:hour-ones", "clock:colon",
               "clock:minute-tens", "clock:minute-ones")
TIMEZONE = ZoneInfo("Asia/Shanghai")


@lru_cache(maxsize=1)
def _digit_geometry():
    face = font(FONT_SIZE, "bold")
    bounds = [face.getbbox(digit, anchor="ls") for digit in "0123456789"]
    top = min(box[1] for box in bounds)
    bottom = max(box[3] for box in bounds)
    # The same baseline prevents the numbers from jumping at minute changes.
    baseline = round((SIZE - (bottom - top)) / 2 - top)
    return face, baseline


def _digit_image(digit, color):
    image = Image.new("RGB", (SIZE, SIZE), "black")
    face, baseline = _digit_geometry()
    left, _, right, _ = face.getbbox(digit, anchor="ls")
    x = round((SIZE - (right - left)) / 2 - left)
    ImageDraw.Draw(image).text((x, baseline), digit, font=face, fill=color, anchor="ls")
    return image


def render_clock_panels(now, night=True, colon_on=True, colon_level=0.4):
    """Render local Shanghai time across five independent native-size LCDs.

    Render each ``COLON_LEVELS`` value at 125 ms for a gentle one-second
    pulse. Only the center screen changes; the four digit screens stay still.
    ``colon_on=False`` remains available for an entirely dark center screen.
    """
    when = datetime.fromtimestamp(now, TIMEZONE)
    text = when.strftime("%H:%M")
    color = NIGHT_COLOR if night else DAY_COLOR
    dot_color = tuple(round(channel * max(0.0, min(1.0, float(colon_level))))
                      for channel in ImageColor.getrgb(color))
    panels = []
    for name, character in zip(PANEL_NAMES, text):
        if character == ":":
            image = Image.new("RGB", (SIZE, SIZE), "black")
            if colon_on:
                draw = ImageDraw.Draw(image)
                for center_y in (44, 84):
                    draw.ellipse((56, center_y - 8, 71, center_y + 7), fill=dot_color)
        else:
            image = _digit_image(character, color)
        panels.append({"name": name, "value": character, "image": image})
    return panels
