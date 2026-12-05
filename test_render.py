"""Check localized dot motion through the actual single and carousel GIFs."""
from pathlib import Path
import tempfile
import unittest

from PIL import Image, ImageChops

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
        for mask in masks[1:]:
            self.assertIsNone(ImageChops.difference(mask, masks[0]).getbbox(),
                              "Dot centers and sizes must stay fixed while brightness moves")
        self.assertGreater(len({tile.tobytes() for tile in tiles}), 1)

    def test_every_pattern_moves_on_a_fixed_dot_grid_and_loops(self):
        for pattern in DOT_PATTERNS:
            with self.subTest(pattern=pattern):
                tiles = [render._dot_tile("#978FF8", phase, pattern) for phase in (0, 1, 2, 3)]
                self.assert_fixed_lattice(tiles)
                self.assertIsNone(ImageChops.difference(tiles[0], render._dot_tile("#978FF8", 12, pattern)).getbbox())
                self.assertEqual(tiles[0].getpixel((0, 0)), Image.new("RGB", (1, 1), render.BACKGROUND).getpixel((0, 0)))

    def test_cached_patterns_are_distinct_and_return_independent_images(self):
        tiles = [render._dot_tile("#978FF8", 0, pattern) for pattern in DOT_PATTERNS]
        self.assertEqual(len({tile.tobytes() for tile in tiles}), len(DOT_PATTERNS))
        original = tiles[0].tobytes()
        tiles[0].paste("#FF0000", (0, 0, 64, 64))
        self.assertEqual(render._dot_tile("#978FF8", 0, DOT_PATTERNS[0]).tobytes(), original)
        self.assertIsNotNone(dot_matrix._cached_tile.cache_info().maxsize)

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
            ], path, {"dot_pattern": "weave"}, max_bytes=None)
            self.assertEqual(carousel.carousel_info(path)["dot_pattern"], "weave")
            with Image.open(path) as image:
                tiles = []
                for index in range(carousel.NATIVE_DOT_FRAMES):
                    image.seek(index)
                    tiles.append(image.convert("RGB").crop((152, 104, 216, 168)))
            self.assert_fixed_lattice(tiles)


if __name__ == "__main__":
    unittest.main()
