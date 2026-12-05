"""Check scene timing and localized motion without contacting the display."""
from datetime import datetime
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image, ImageChops

import themes


class IdleMotionTests(unittest.TestCase):
    def view(self, hour=22, second=10):
        return {"mode": "idle", "now": datetime(2026, 11, 7, hour, 0, second).timestamp(),
                "pages": [], "_native_scene": True, "_animation_seconds": 60}

    def test_night_twinkles_without_repainting_the_landscape_or_clock(self):
        first = themes._sky(self.view(), 0)
        later = themes._sky(self.view(), 0.1)
        difference = ImageChops.difference(first, later)
        self.assertIsNotNone(difference.getbbox())
        self.assertLess(difference.getbbox()[3], 165)
        changed = sum(any(pixel) for pixel in difference.getdata())
        self.assertGreater(changed, 0)
        self.assertLess(changed, 160)

    def test_cloud_positions_survive_a_minute_refresh(self):
        first = self.view(12, 58)
        refreshed = dict(first, now=first["now"] + 4)
        # Ignore the intentionally updated minute label. The art continues at
        # the same wall-clock position instead of restarting its short loop.
        before = themes._sky(first, 4 / 60).crop((0, 0, 240, 180))
        after = themes._sky(refreshed, 0).crop((0, 0, 240, 180))
        self.assertIsNone(ImageChops.difference(before, after).getbbox())
        earlier = themes._sky(first, 0).crop((0, 0, 240, 180))
        self.assertIsNotNone(ImageChops.difference(earlier, after).getbbox())

    def test_meteor_is_brief_and_not_a_permanent_streak(self):
        view = self.view(22, 43)
        view["now"] += 0.9
        during = themes._sky(view, 0)
        after = themes._sky(dict(view, now=view["now"] + 2), 0)
        self.assertGreater(sum(during.getpixel((143, 58))) - sum(after.getpixel((143, 58))), 300)

    def test_native_uses_a_minute_timeline_without_stock_album_budget(self):
        with tempfile.TemporaryDirectory() as directory:
            native = Path(directory) / "native.gif"
            stock = Path(directory) / "stock.gif"
            stock.write_bytes(b"previous good render")
            with patch.object(themes, "MAX_BYTES", 500):
                themes.render_scene(self.view(), native, {"idle_theme": "sky"}, native=True)
                with self.assertRaises(themes.SceneTooLarge):
                    themes.render_scene(self.view(), stock, {"idle_theme": "sky"})
            self.assertEqual(stock.read_bytes(), b"previous good render")
            with Image.open(native) as image:
                info = json.loads(image.info["comment"].split(b":", 1)[1])
                self.assertEqual(info["transport"], "native")
                self.assertEqual(image.n_frames * info["frame_ms"], 60000)

    def test_animation_toggle_still_produces_one_frame(self):
        with tempfile.TemporaryDirectory() as directory:
            path = themes.render_scene(self.view(), Path(directory) / "still.gif",
                                       {"idle_theme": "sky", "animation": False}, native=True)
            with Image.open(path) as image:
                self.assertEqual(image.n_frames, 1)


class ThemeRetirementTests(unittest.TestCase):
    def test_removed_scenes_cannot_be_selected_or_rendered(self):
        self.assertEqual(set(themes.SCENES), {"clock", "system", "sky"})
        self.assertEqual(themes.WORK_THEMES, ("classic",))
        self.assertEqual(set(themes.IDLE_THEMES), {"clock", "system", "sky", "pet"})

    def test_saved_retired_themes_render_the_safe_replacement(self):
        view = {"mode": "work", "now": 1794063600, "pages": [
            {"source": "codex", "state": "working", "title": "保留真实任务"}]}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            expected = themes.render_scene(view, root / "classic.png", {"work_theme": "classic"})
            for old in themes.RETIRED_WORK_THEMES:
                path = themes.render_scene(view, root / (old + ".png"), {"work_theme": old})
                self.assertEqual(path.read_bytes(), expected.read_bytes())
            view["mode"] = "idle"
            expected = themes.render_scene(view, root / "clock.png", {"idle_theme": "clock"})
            for old in themes.RETIRED_IDLE_THEMES:
                path = themes.render_scene(view, root / (old + ".png"), {"idle_theme": old})
                self.assertEqual(path.read_bytes(), expected.read_bytes())

    def test_unknown_theme_still_reports_invalid_configuration(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(ValueError):
                themes.render_scene({"mode": "idle"}, Path(directory) / "invalid.png",
                                    {"idle_theme": "not-a-theme"})

    def test_python_pet_fallback_matches_sky(self):
        view = {"mode": "idle", "now": 1794063600, "pages": []}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            pet = themes.render_scene(view, root / "pet.png", {"idle_theme": "pet"})
            sky = themes.render_scene(view, root / "sky.png", {"idle_theme": "sky"})
            self.assertEqual(pet.read_bytes(), sky.read_bytes())


if __name__ == "__main__":
    unittest.main()
