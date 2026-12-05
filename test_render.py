"""Check stationary flower color through the actual single and carousel GIFs."""
from pathlib import Path
import tempfile
import unittest

from PIL import Image, ImageChops

import carousel
import render


class FlowerGradientTests(unittest.TestCase):
    def assert_fixed_interior(self, tiles, phases):
        masks = [render._flower_mask(phase) for phase in phases]
        interior = [(x, y) for y in range(64) for x in range(64)
                    if all(mask.getpixel((x, y)) == 255 for mask in masks)]
        self.assertGreater(len(interior), 500)
        self.assertGreater(len({tiles[0].getpixel(point) for point in interior}), 1)
        for point in interior:
            self.assertEqual(len({tile.getpixel(point) for tile in tiles}), 1,
                             "Gradient moved at tile coordinate {}".format(point))
        self.assertIsNotNone(ImageChops.difference(masks[0], masks[len(masks) // 2]).getbbox())
        self.assertGreater(len({tile.tobytes() for tile in tiles}), 1)

    def test_mask_rotates_over_stationary_gradient(self):
        phases = [0, 3, 6, 9]
        tiles = [render._flower_tile("#978FF8", phase) for phase in phases]
        self.assert_fixed_interior(tiles, phases)
        self.assertIsNone(ImageChops.difference(tiles[0], render._flower_tile("#978FF8", 12)).getbbox())

    def test_single_gif_keeps_shared_interior_colors_fixed(self):
        with tempfile.TemporaryDirectory(prefix="flower-single-test-") as directory:
            path = Path(directory) / "single.gif"
            render.render({"source": "codex", "state": "working"}, path)
            with Image.open(path) as image:
                count = image.n_frames
                tiles = []
                for index in range(count):
                    image.seek(index)
                    tiles.append(image.convert("RGB").crop((152, 104, 216, 168)))
            self.assert_fixed_interior(tiles, [index * 12 / count for index in range(count)])

    def test_native_carousel_keeps_shared_interior_colors_fixed(self):
        with tempfile.TemporaryDirectory(prefix="flower-carousel-test-") as directory:
            path = Path(directory) / "native.gif"
            carousel.render_carousel([
                {"source": "codex", "state": "working", "session_id": "a"},
                {"source": "claude", "state": "working", "session_id": "b"},
            ], path, max_bytes=None)
            with Image.open(path) as image:
                tiles = []
                for index in range(carousel.NATIVE_FLOWER_FRAMES):
                    image.seek(index)
                    tiles.append(image.convert("RGB").crop((152, 104, 216, 168)))
            self.assert_fixed_interior(tiles, [index * 12 / len(tiles) for index in range(len(tiles))])


if __name__ == "__main__":
    unittest.main()
