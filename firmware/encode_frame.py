"""Encode a 240x240 host image for the firmware's streaming ASR2 endpoint."""
from itertools import groupby
from pathlib import Path
import struct
import sys

from PIL import Image


def encode_frame(path: Path, rect=None) -> bytes:
    image = Image.open(path).convert("RGB")
    if image.size != (240, 240):
        raise ValueError("Frame must be exactly 240x240")
    x, y, width, height = rect or (0, 0, 240, 240)
    if x < 0 or y < 0 or width <= 0 or height <= 0 or x + width > 240 or y + height > 240:
        raise ValueError("Invalid patch rectangle")
    image = image.crop((x, y, x + width, y + height))
    colors = (((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)
              for r, g, b in image.getdata())
    out = bytearray(b"ASR2" + struct.pack(">HHHH", x, y, width, height))
    for color, values in groupby(colors):
        count = sum(1 for _ in values)
        out += struct.pack(">HH", count, color)
    return bytes(out)


if __name__ == "__main__":
    source, dest = map(Path, sys.argv[1:3])
    dest.write_bytes(encode_frame(source))
