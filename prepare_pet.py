#!/usr/bin/env python3
"""Prepare a bounded SmallTV atlas from officially exported transparent PNG frames.

This offline developer tool never opens applications, decrypts character files,
installs assets, or writes runtime state. Source images remain untouched.
"""
import argparse
import hashlib
import io
import json
import math
from pathlib import Path
import re
import sys

from PIL import Image


FRAME_WIDTH = 160
FRAME_HEIGHT = 150
MAX_FRAMES = 50
MAX_SOURCE_PIXELS = 16 * 1024 * 1024
MAX_SOURCE_BYTES = 16 * 1024 * 1024
MAX_ATLAS_BYTES = 8 * 1024 * 1024
MAX_PIXEL_BYTES = 6 * 1024 * 1024
MAX_ATLAS_AXIS = 2048
PADDING = 2


def natural_key(path):
    return tuple(
        (0, int(part)) if part.isdigit() else (1, part.casefold())
        for part in re.split(r"(\d+)", path.name)
    )


def read_frame(path):
    if path.stat().st_size > MAX_SOURCE_BYTES:
        raise ValueError("A source PNG exceeds 16 MiB")
    with Image.open(path) as image:
        if image.format != "PNG" or getattr(image, "n_frames", 1) != 1:
            raise ValueError("Each source must be a single PNG frame")
        if image.width * image.height > MAX_SOURCE_PIXELS:
            raise ValueError("A source PNG exceeds 16 million pixels")
        return image.convert("RGBA")


def atlas_layout(width, height, count):
    preferred = min(10, count) if width <= FRAME_WIDTH and height <= FRAME_HEIGHT else math.ceil(math.sqrt(count))
    for columns in sorted(range(1, min(10, count) + 1), key=lambda n: (abs(n - preferred), -n)):
        rows = (count + columns - 1) // columns
        if (
            columns * width <= MAX_ATLAS_AXIS
            and rows * height <= MAX_ATLAS_AXIS
            and columns * rows * width * height * 4 <= MAX_PIXEL_BYTES
        ):
            return columns, rows
    raise ValueError("Atlas exceeds the 6 MiB/2048px decode budget; increase --stride or reduce --frame-size")


def prepare(source, output, frame_ms=100, colors=None, frame_size=(FRAME_WIDTH, FRAME_HEIGHT), stride=1):
    source = Path(source).expanduser().resolve()
    output = Path(output).expanduser().resolve()
    if not source.is_dir():
        raise ValueError("Source must be the exported PNG-frame directory")
    if output == source or output.is_relative_to(source):
        raise ValueError("Output must be outside the source directory")
    if any(part.casefold() == "runtime" for part in output.parts):
        raise ValueError("Choose an asset output directory outside runtime")
    if not isinstance(frame_ms, int) or isinstance(frame_ms, bool) or not 20 <= frame_ms <= 10000:
        raise ValueError("Frame duration must be 20–10000 ms")
    if not isinstance(stride, int) or isinstance(stride, bool) or not 1 <= stride <= MAX_FRAMES:
        raise ValueError("Stride must be 1–50")
    if frame_ms * stride > 10000:
        raise ValueError("Frame duration multiplied by stride must not exceed 10000 ms")
    if (
        not isinstance(frame_size, (tuple, list)) or len(frame_size) != 2
        or any(not isinstance(n, int) or isinstance(n, bool) or not 1 <= n <= 240 for n in frame_size)
    ):
        raise ValueError("Frame size must contain two dimensions from 1 to 240 pixels")
    frame_width, frame_height = frame_size
    if colors is not None and (
        not isinstance(colors, int) or isinstance(colors, bool) or not 16 <= colors <= 256
    ):
        raise ValueError("Colors must be 16–256, or omitted to preserve RGBA")
    targets = [output / "atlas.png", output / "manifest.json"]
    if any(path.exists() or path.is_symlink() for path in targets):
        raise ValueError("Output files already exist; choose a new output directory")

    paths = sorted(
        (path for path in source.iterdir() if path.is_file() and path.suffix.lower() == ".png"),
        key=natural_key,
    )
    if not 1 <= len(paths) <= MAX_FRAMES:
        raise ValueError("Use 1–50 exported PNG frames; frames are never silently dropped")
    selected_paths = paths[::stride]
    columns, rows = atlas_layout(frame_width, frame_height, len(selected_paths))

    size = None
    union = None
    for path in paths:
        frame = read_frame(path)
        if size is None:
            size = frame.size
        elif frame.size != size:
            raise ValueError("All source frames must have the same dimensions")
        bounds = frame.getchannel("A").getbbox()
        if bounds is None:
            continue
        if bounds[0] == 0 or bounds[1] == 0 or bounds[2] == size[0] or bounds[3] == size[1]:
            raise ValueError("Visible pixels touch the source edge; export the full character again")
        if union is None:
            union = bounds
        else:
            union = (
                min(union[0], bounds[0]), min(union[1], bounds[1]),
                max(union[2], bounds[2]), max(union[3], bounds[3]),
            )
    if union is None:
        raise ValueError("All source frames are fully transparent")
    crop = (
        max(0, union[0] - PADDING), max(0, union[1] - PADDING),
        min(size[0], union[2] + PADDING), min(size[1], union[3] + PADDING),
    )
    crop_width, crop_height = crop[2] - crop[0], crop[3] - crop[1]
    scale = min(frame_width / crop_width, frame_height / crop_height)
    resized_size = (
        max(1, min(frame_width, round(crop_width * scale))),
        max(1, min(frame_height, round(crop_height * scale))),
    )
    offset = ((frame_width - resized_size[0]) // 2, (frame_height - resized_size[1]) // 2)
    atlas = Image.new("RGBA", (columns * frame_width, rows * frame_height), (0, 0, 0, 0))
    for index, path in enumerate(selected_paths):
        # One union crop and transform for the whole sequence preserve motion;
        # a per-frame bounding box would shift the character's anchor.
        frame = read_frame(path).crop(crop).resize(resized_size, Image.Resampling.LANCZOS)
        atlas.paste(frame, (
            (index % columns) * frame_width + offset[0],
            (index // columns) * frame_height + offset[1],
        ))
    if colors is not None:
        # A shared palette avoids per-frame color changes; no dithering adds
        # noise to the small display's RGB565 run-length stream.
        atlas = atlas.quantize(
            colors=colors, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE,
        ).convert("RGBA")
    encoded = io.BytesIO()
    atlas.save(encoded, format="PNG")
    png = encoded.getvalue()
    if len(png) > MAX_ATLAS_BYTES:
        raise ValueError("Encoded atlas exceeds 8 MiB")
    manifest = {
        "frame_width": frame_width, "frame_height": frame_height,
        "columns": columns, "frame_ms": frame_ms * stride, "frames": len(selected_paths),
    }
    manifest_bytes = (json.dumps(manifest, indent=2) + "\n").encode()
    output.mkdir(parents=True, exist_ok=True)
    created = []
    try:
        for path, contents in zip(targets, (png, manifest_bytes)):
            # Exclusive creation protects earlier exports, including a second
            # preparer that started after the initial destination check.
            with path.open("xb") as stream:
                created.append(path)
                stream.write(contents)
    except Exception:
        for path in created:
            path.unlink(missing_ok=True)
        raise
    return {
        "frames": len(selected_paths), "source_frames": len(paths), "stride": stride,
        "frame_ms": frame_ms * stride, "frame_size": [frame_width, frame_height],
        "source_size": list(size), "alpha_bbox": list(union), "crop": list(crop),
        "resized_size": list(resized_size), "atlas_size": list(atlas.size), "colors": colors,
        "atlas_bytes": len(png), "sha256": hashlib.sha256(png).hexdigest(),
        "decoded_bytes": atlas.width * atlas.height * 4,
        "manifest_sha256": hashlib.sha256(manifest_bytes).hexdigest(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Official PNG-frame export directory")
    parser.add_argument("output", type=Path, help="New asset directory; existing files are preserved")
    parser.add_argument("--frame-ms", type=int, default=100)
    parser.add_argument("--frame-size", type=int, nargs=2, default=(FRAME_WIDTH, FRAME_HEIGHT), metavar=("WIDTH", "HEIGHT"))
    parser.add_argument("--stride", type=int, default=1, help="Take every Nth frame and multiply its duration by N")
    parser.add_argument("--colors", type=int, help="Optional shared atlas palette, 16–256 colors")
    args = parser.parse_args()
    try:
        result = prepare(args.source, args.output, args.frame_ms, args.colors, args.frame_size, args.stride)
    except (OSError, ValueError, Image.DecompressionBombError) as error:
        print(json.dumps({"ok": False, "error": str(error)}, ensure_ascii=False), file=sys.stderr)
        return 1
    print(json.dumps(result, ensure_ascii=False, separators=(",", ":")))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
