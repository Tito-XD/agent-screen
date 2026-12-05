"""Check localized dot motion through the actual single and carousel GIFs."""
from pathlib import Path
import tempfile
import unittest

from PIL import Image, ImageChops, ImageFilter

import carousel
import dot_matrix
import render
from settings import DOT_PATTERNS


class DotAnimationTests(unittest.TestCase):
    def assert_fixed_lattice(self, tiles):
        background = Image.new("RGB", (64, 64), render.BACKGROUND)
        masks = []
        for tile in tiles:
            difference = ImageChops.difference(tile, background)
            channels = difference.split()
            mask = ImageChops.lighter(channels[0], ImageChops.lighter(channels[1], channels[2]))
            masks.append(mask.point(lambda value: 255 if value else 0))
        self.assertGreater(sum(bool(value) for value in masks[0].getdata()), 400)
        # Antialias edge pixels can disappear into the GIF's dark color ramp.
        # Core pixels and the outside of each dot must remain in place.
        core = masks[0].filter(ImageFilter.MinFilter(3))
        edge = masks[0].filter(ImageFilter.MaxFilter(3))
        for mask in masks[1:]:
            self.assertIsNone(ImageChops.subtract(mask, edge).getbbox(),
                              "Animation moved outside the fixed dot edge")
            self.assertIsNone(ImageChops.subtract(core, mask).getbbox(),
                              "Animation removed a fixed dot core")
        self.assertGreater(len({tile.tobytes() for tile in tiles}), 1)

    def test_every_pattern_moves_on_a_fixed_dot_grid_and_loops(self):
        for pattern in DOT_PATTERNS:
            with self.subTest(pattern=pattern):
                tiles = [render._dot_tile("#978FF8", phase, pattern) for phase in (0, 1, 2, 3)]
                self.assert_fixed_lattice(tiles)
                self.assertIsNone(ImageChops.difference(tiles[0], render._dot_tile("#978FF8", 12, pattern)).getbbox())
                self.assertEqual(tiles[0].getpixel((0, 0)), Image.new("RGB", (1, 1), render.BACKGROUND).getpixel((0, 0)))

    def test_cached_modes_share_working_motion_without_leaking_images_or_states(self):
        tiles = [render._dot_tile("#978FF8", 0, pattern) for pattern in DOT_PATTERNS]
        self.assertEqual(tiles[0].tobytes(), tiles[1].tobytes())
        original = tiles[0].tobytes()
        tiles[0].paste("#FF0000", (0, 0, 64, 64))
        for pattern in DOT_PATTERNS:
            self.assertEqual(render._dot_tile("#978FF8", 0, pattern).tobytes(), original)
        for state in ("waiting", "done", "error"):
            status = dot_matrix.animation_tile("#978FF8", .25, pattern="agent_status", state=state)
            thinking = dot_matrix.animation_tile("#978FF8", .25, pattern="thinking", state=state)
            self.assertNotEqual(status.tobytes(), thinking.tobytes())
            unchanged = thinking.tobytes()
            status.paste("#FF0000", (0, 0, 64, 64))
            self.assertEqual(dot_matrix.animation_tile("#978FF8", .25, pattern="thinking", state=state).tobytes(), unchanged)
        self.assertIsNotNone(dot_matrix._cached_tile.cache_info().maxsize)

    def test_agent_status_uses_observed_outcomes_and_thinking_does_not_invent_them(self):
        phases = (0, .25, .5, .75, 1)
        outcomes = {}
        for state in ("done", "error"):
            frames = [dot_matrix.animation_tile("#978FF8", phase, state=state) for phase in phases]
            self.assertEqual(len({frame.tobytes() for frame in frames}), 1)
            outcomes[state] = frames[0].tobytes()
        self.assertNotEqual(outcomes["done"], outcomes["error"])
        working = {dot_matrix.animation_tile("#978FF8", phase, state="working").tobytes() for phase in phases}
        self.assertTrue(working.isdisjoint(outcomes.values()))
        for phase in phases:
            waiting = dot_matrix.animation_tile("#978FF8", phase, state="waiting").tobytes()
            for state in ("approval", "question"):
                self.assertEqual(dot_matrix.animation_tile("#978FF8", phase, state=state).tobytes(), waiting)
        for pattern in DOT_PATTERNS:
            dark = dot_matrix.animation_tile("#978FF8", pattern=pattern, active=False).tobytes()
            for state in ("idle", "offline", "unknown"):
                self.assertEqual(dot_matrix.animation_tile("#978FF8", .4, pattern=pattern, state=state).tobytes(), dark)
        dark = dot_matrix.animation_tile("#978FF8", pattern="thinking", active=False).tobytes()
        for state in ("approval", "question", "done", "error"):
            self.assertEqual(dot_matrix.animation_tile("#978FF8", .4, pattern="thinking", state=state).tobytes(), dark)

    def test_both_modes_use_the_requested_high_density(self):
        for pattern in DOT_PATTERNS:
            tile = dot_matrix.animation_tile("#978FF8", pattern=pattern, active=False)
            background = Image.new("RGB", tile.size, render.BACKGROUND).getpixel((0, 0))
            pixels = {(x, y) for y in range(tile.height) for x in range(tile.width)
                      if max(abs(a-b) for a,b in zip(tile.getpixel((x, y)), background)) >= 10}
            components = 0
            while pixels:
                stack = [pixels.pop()]
                components += 1
                while stack:
                    x, y = stack.pop()
                    for adjacent in ((x-1, y), (x+1, y), (x, y-1), (x, y+1)):
                        if adjacent in pixels:
                            pixels.remove(adjacent)
                            stack.append(adjacent)
            self.assertEqual(components, 137)

    def test_nonworking_text_does_not_receive_a_status_overlay(self):
        with tempfile.TemporaryDirectory(prefix="dot-requests-test-") as directory:
            for state in ("approval", "question", "done", "error", "unknown", "offline"):
                frames = []
                for pattern in DOT_PATTERNS:
                    path = Path(directory) / (state + pattern + ".png")
                    render.render({"source": "codex", "state": state}, path, {"dot_pattern": pattern})
                    with Image.open(path) as image:
                        frames.append(image.tobytes())
                self.assertEqual(frames[0], frames[1])

    def test_single_gif_retains_dot_grid_and_stock_budget(self):
        with tempfile.TemporaryDirectory(prefix="dot-single-test-") as directory:
            for pattern in DOT_PATTERNS:
                with self.subTest(pattern=pattern):
                    path = Path(directory) / (pattern + ".gif")
                    render.render({"source": "codex", "state": "working"}, path, {"dot_pattern": pattern})
                    self.assertLessEqual(path.stat().st_size, 50000)
                    with Image.open(path) as image:
                        tiles = []
                        previous = None
                        for index in range(image.n_frames):
                            image.seek(index)
                            current = image.convert("RGB")
                            tiles.append(current.crop((152, 104, 216, 168)))
                            if previous:
                                box = ImageChops.difference(previous, current).getbbox()
                                if box:
                                    self.assertTrue(box[0] >= 152 and box[1] >= 104 and box[2] <= 216 and box[3] <= 168)
                            previous = current
                    self.assert_fixed_lattice(tiles)

    def test_native_carousel_retains_the_same_dot_grid(self):
        with tempfile.TemporaryDirectory(prefix="dot-carousel-test-") as directory:
            path = Path(directory) / "native.gif"
            carousel.render_carousel([
                {"source": "codex", "state": "working", "session_id": "a"},
                {"source": "claude", "state": "working", "session_id": "b"},
            ], path, {"dot_pattern": "thinking"}, max_bytes=None)
            self.assertEqual(carousel.carousel_info(path)["dot_pattern"], "thinking")
            with Image.open(path) as image:
                tiles = []
                for index in range(carousel.NATIVE_DOT_FRAMES):
                    image.seek(index)
                    tiles.append(image.convert("RGB").crop((152, 104, 216, 168)))
            self.assert_fixed_lattice(tiles)


if __name__ == "__main__":
    unittest.main()
