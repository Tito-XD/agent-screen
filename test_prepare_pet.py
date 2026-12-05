import json
from pathlib import Path
import tempfile
import unittest

from PIL import Image, ImageDraw

from prepare_pet import prepare


class PreparePetTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.source = self.root / "source"
        self.source.mkdir()

    def tearDown(self):
        self.temporary.cleanup()

    def frame(self, name, box, color=(220, 130, 40, 255), size=(20, 20)):
        image = Image.new("RGBA", size)
        if box is not None:
            ImageDraw.Draw(image).rectangle(box, fill=color)
        image.save(self.source / name)

    def test_uniform_crop_preserves_motion_natural_order_and_transparency(self):
        self.frame("frame10.png", (10, 8, 13, 11))
        self.frame("frame2.png", (6, 8, 9, 11))
        output = self.root / "result"
        report = prepare(self.source, output)
        self.assertEqual(report["alpha_bbox"], [6, 8, 14, 12])
        self.assertEqual(report["crop"], [4, 6, 16, 14])
        self.assertEqual(report["resized_size"], [160, 107])
        with Image.open(output / "atlas.png") as atlas:
            first = atlas.crop((0, 0, 160, 150)).getchannel("A").getbbox()
            second = atlas.crop((160, 0, 320, 150)).getchannel("A").getbbox()
            self.assertGreater(second[0] - first[0], 45)
            self.assertEqual(first[1], second[1])
            self.assertEqual(atlas.getpixel((0, 0))[3], 0)
        manifest = json.loads((output / "manifest.json").read_text())
        self.assertEqual(manifest, {"frame_width": 160, "frame_height": 150, "columns": 2, "frame_ms": 100, "frames": 2})
        original = (output / "atlas.png").read_bytes()
        with self.assertRaisesRegex(ValueError, "already exist"):
            prepare(self.source, output)
        self.assertEqual((output / "atlas.png").read_bytes(), original)

    def test_fifty_frames_and_boundary_padding_match_the_official_export(self):
        for index in range(50):
            self.frame(f"{index:02}.png", (1050, 579, 1184, 714), size=(1280, 717))
        output = self.root / "result"
        report = prepare(self.source, output)
        self.assertEqual(report["crop"], [1048, 577, 1187, 717])
        self.assertEqual(report["atlas_size"], [1600, 750])
        self.assertEqual(report["frames"], 50)
        self.assertLess(report["atlas_bytes"], 8 * 1024 * 1024)

    def test_clipped_or_empty_or_mismatched_frames_are_rejected(self):
        for box in [(0, 4, 3, 8), (4, 0, 8, 3), (16, 4, 19, 8), (4, 16, 8, 19)]:
            self.frame("one.png", box, color=(10, 20, 30, 1))
            with self.assertRaisesRegex(ValueError, "source edge"):
                prepare(self.source, self.root / "result")
        self.frame("one.png", None)
        with self.assertRaisesRegex(ValueError, "fully transparent"):
            prepare(self.source, self.root / "result")
        self.frame("one.png", (3, 3, 7, 7))
        self.frame("two.png", (3, 3, 7, 7), size=(21, 20))
        with self.assertRaisesRegex(ValueError, "same dimensions"):
            prepare(self.source, self.root / "result")
        self.assertFalse((self.root / "result").exists())

    def test_full_character_228_stride_two_preserves_duration_and_decode_budget(self):
        for index in range(50):
            self.frame(f"{index:02}.png", (4, 4, 14, 14), color=(index, 80, 160, 255))
        output = self.root / "large"
        report = prepare(self.source, output, frame_size=(228, 228), stride=2)
        self.assertEqual(report["frames"], 25)
        self.assertEqual(report["source_frames"], 50)
        self.assertEqual(report["frame_ms"], 200)
        self.assertEqual(report["atlas_size"], [1140, 1140])
        self.assertEqual(report["decoded_bytes"], 5_198_400)
        self.assertLess(report["decoded_bytes"], 6 * 1024 * 1024)
        manifest = json.loads((output / "manifest.json").read_text())
        self.assertEqual(manifest, {"frame_width": 228, "frame_height": 228, "columns": 5, "frame_ms": 200, "frames": 25})
        self.assertEqual(manifest["frames"] * manifest["frame_ms"], 5000)
        with Image.open(output / "atlas.png") as atlas:
            self.assertEqual(atlas.getpixel((228 + 114, 114))[0], 2)
            self.assertEqual(atlas.getpixel((4 * 228 + 114, 4 * 228 + 114))[0], 48)
        with self.assertRaisesRegex(ValueError, "decode budget"):
            prepare(self.source, self.root / "oversized", frame_size=(228, 228))

    def test_global_optional_palette_preserves_identical_frames_and_alpha(self):
        self.frame("one.png", (4, 4, 14, 14), color=(138, 81, 211, 127))
        self.frame("two.png", (4, 4, 14, 14), color=(138, 81, 211, 127))
        output = self.root / "result"
        report = prepare(self.source, output, colors=16)
        self.assertEqual(report["colors"], 16)
        with Image.open(output / "atlas.png") as atlas:
            self.assertEqual(atlas.crop((0, 0, 160, 150)).tobytes(), atlas.crop((160, 0, 320, 150)).tobytes())
            self.assertLessEqual(len(atlas.getcolors(256)), 16)
            self.assertEqual(atlas.getpixel((0, 0))[3], 0)

    def test_limits_protect_source_runtime_and_frame_timing(self):
        self.frame("one.png", (4, 4, 8, 8))
        for output in [self.source, self.source / "output", self.root / "runtime" / "pet", self.root / "Runtime" / "pet"]:
            with self.assertRaises(ValueError):
                prepare(self.source, output)
        for duration in [0, 19, 10001]:
            with self.assertRaises(ValueError):
                prepare(self.source, self.root / "result", frame_ms=duration)
        for colors in [15, 257]:
            with self.assertRaises(ValueError):
                prepare(self.source, self.root / "result", colors=colors)
        for index in range(50):
            self.frame(f"extra{index}.png", (4, 4, 8, 8))
        with self.assertRaisesRegex(ValueError, "1–50"):
            prepare(self.source, self.root / "result")


if __name__ == "__main__":
    unittest.main()
