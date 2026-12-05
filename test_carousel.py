"""Inspect decoded carousel timelines without contacting a display."""
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image, ImageChops

import carousel
from native_transport import encode_patch


class NativeCarouselTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory(prefix="carousel-test-")
        cls.root = Path(cls.directory.name)
        cls.screens = [
            {"source": "codex", "session_id": "a", "state": "working", "title": "修复设备连接和动画效果"},
            {"source": "workbuddy", "session_id": "b", "state": "working", "title": "完成控制面板布局检查"},
        ]
        cls.path = carousel.render_carousel(cls.screens, cls.root / "native.gif", max_bytes=None)

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def test_native_metadata_preserves_session_identity_and_full_thirty_second_holds(self):
        info = carousel.carousel_info(self.path)
        self.assertEqual(info["transport"], "native")
        self.assertEqual(info["session_keys"], [["codex", "a", "working"], ["workbuddy", "b", "working"]])
        self.assertEqual(info["hold_ms"], 30000)
        self.assertEqual(info["dot_cycle_ms"], 3200)
        self.assertEqual(info["page_frame_counts"], [379, 379])
        self.assertEqual(info["frames"], 758)
        self.assertEqual(info["loop"], 0)
        with Image.open(self.path) as image:
            durations = []
            for index in range(image.n_frames):
                image.seek(index)
                durations.append(image.info["duration"])
        self.assertEqual(set(durations), {80})
        self.assertEqual(sum(durations[:375]), 30000)
        self.assertEqual(sum(durations), 60640)

    def test_dots_move_throughout_hold_without_changing_static_pixels(self):
        with Image.open(self.path) as image:
            first = image.convert("RGB")
            previous = first
            cycle = {first.tobytes()}
            for index in range(1, 375):
                image.seek(index)
                current = image.convert("RGB")
                difference = ImageChops.difference(current, previous)
                box = difference.getbbox()
                # A fixed dot grid can repeat individual quantized frames.
                # A cycle must keep moving, but individual frames may repeat.
                if box:
                    self.assertGreaterEqual(box[0], 152)
                    self.assertGreaterEqual(box[1], 104)
                    self.assertLessEqual(box[2], 216)
                    self.assertLessEqual(box[3], 168)
                    # The dense grid has more short color runs than the old
                    # 5-by-5 grid, but still costs less than a raw RGB565 tile.
                    payload = encode_patch(current, box)
                    self.assertEqual(payload[:4], b"ASR2")
                    self.assertEqual(struct.unpack(">HHHH", payload[4:12]),
                                     (box[0], box[1], box[2] - box[0], box[3] - box[1]))
                    self.assertLess(len(payload) - 12, 64 * 64 * 2)
                cycle.add(current.tobytes())
                if index % carousel.NATIVE_DOT_FRAMES == 0:
                    self.assertIsNone(ImageChops.difference(current, first).getbbox())
                    self.assertGreater(len(cycle), 8)
                    cycle = {current.tobytes()}
                previous = current

    def test_native_transition_changes_only_a_narrow_reveal_strip(self):
        with Image.open(self.path) as image:
            image.seek(374)
            previous = image.convert("RGB")
            for index in range(375, 380):
                image.seek(index)
                current = image.convert("RGB")
                box = ImageChops.difference(current, previous).getbbox()
                self.assertIsNotNone(box)
                self.assertLessEqual(box[2] - box[0], 80)
                previous = current

    def test_animation_off_keeps_each_hold_static_and_retains_thirty_seconds(self):
        path = self.root / "native-static.gif"
        with patch.object(carousel, "_animated_dots", wraps=carousel._animated_dots) as dots:
            carousel.render_carousel(self.screens, path, {"animation": False}, max_bytes=None)
        dots.assert_not_called()
        info = carousel.carousel_info(path)
        self.assertFalse(info["dot_animated"])
        self.assertEqual(info["page_frame_counts"], [124, 124])
        with Image.open(path) as image:
            first = image.convert("RGB")
            elapsed = 0
            for index in range(120):
                image.seek(index)
                self.assertIsNone(ImageChops.difference(first, image.convert("RGB")).getbbox())
                elapsed += image.info["duration"]
            self.assertEqual(elapsed, 30000)

    def test_six_working_pages_reuse_only_one_cycle_per_brand(self):
        sources = ["codex", "claude", "gemini", "workbuddy", "kiro", "qwen"]
        screens = [{"source": source, "session_id": str(index), "state": "working",
                    "title": "核对设备状态并处理多会话轮播与中文标题显示"}
                   for index, source in enumerate(sources)]
        with patch.object(carousel, "_animated_dots", wraps=carousel._animated_dots) as dots:
            path = carousel.render_carousel(screens, self.root / "native-six.gif", max_bytes=None)
        self.assertLessEqual(dots.call_count, carousel.NATIVE_DOT_FRAMES * 6)
        info = carousel.carousel_info(path)
        self.assertEqual(info["pages"], 6)
        self.assertEqual(info["frames"], 6 * 379)
        self.assertEqual(info["session_keys"], [[s["source"], s["session_id"], "working"] for s in screens])
        self.assertGreater(info["bytes"], 50000)

    def test_mixed_states_keep_done_static_and_preserve_custom_color(self):
        screens = [dict(self.screens[0]), dict(self.screens[1], state="done")]
        path = carousel.render_carousel(screens, self.root / "mixed.gif",
                                        {"color_mode": "custom", "custom_color": "#12AB34"}, max_bytes=None)
        info = carousel.carousel_info(path)
        self.assertEqual(info["animated_pages"], [True, False])
        self.assertEqual(info["page_frame_counts"], [379, 124])
        with Image.open(path) as image:
            self.assertIn((18, 171, 52), [color for _, color in image.convert("RGB").getcolors(256)])
            image.seek(379)
            first = image.convert("RGB")
            for index in range(380, 499):
                image.seek(index)
                self.assertIsNone(ImageChops.difference(first, image.convert("RGB")).getbbox())

    def test_stock_keeps_original_budget_and_timeline(self):
        path = carousel.render_carousel(self.screens, self.root / "stock.gif")
        info = carousel.carousel_info(path)
        self.assertLessEqual(info["bytes"], 50000)
        self.assertEqual(info["hold_ms"], 5000)
        self.assertEqual(info["hold_frame_ms"], 250)
        self.assertFalse(info["dot_animated"])
        self.assertNotIn("transport", info)

    def test_failed_stock_encoding_preserves_existing_destination(self):
        path = self.root / "keep.gif"
        path.write_bytes(b"previous image")
        with self.assertRaises(carousel.CarouselTooLarge):
            carousel.render_carousel(self.screens, path, max_bytes=1)
        self.assertEqual(path.read_bytes(), b"previous image")


if __name__ == "__main__":
    unittest.main()
