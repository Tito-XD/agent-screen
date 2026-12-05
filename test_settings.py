"""Retired theme settings migrate without discarding unrelated preferences."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import settings


class ThemeMigrationTests(unittest.TestCase):
    def test_retired_themes_preserve_other_preferences(self):
        for work in settings.RETIRED_WORK_THEMES:
            for idle in settings.RETIRED_IDLE_THEMES:
                with self.subTest(work=work, idle=idle):
                    value = settings.validate({"work_theme": work, "idle_theme": idle,
                                               "brightness": 42, "font_size": 70,
                                               "show_title": False, "animation": False})
                    self.assertEqual((value["work_theme"], value["idle_theme"]), ("classic", "clock"))
                    self.assertEqual((value["brightness"], value["font_size"]), (42, 70))
                    self.assertFalse(value["show_title"])
                    self.assertFalse(value["animation"])

    def test_load_migrates_in_memory_without_rewriting_file(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "settings.json"
            original = json.dumps({"work_theme": "fireflies", "idle_theme": "matrix", "brightness": 75})
            path.write_text(original)
            with patch.object(settings, "SETTINGS_PATH", path):
                value = settings.load_settings()
            self.assertEqual(value["work_theme"], "classic")
            self.assertEqual(value["idle_theme"], "clock")
            self.assertEqual(value["brightness"], 75)
            self.assertEqual(path.read_text(), original)

    def test_save_normalizes_retired_values(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "settings.json"
            with patch.object(settings, "SETTINGS_PATH", path):
                saved = settings.save_settings({"work_theme": "pushbox", "idle_theme": "lava"})
            self.assertEqual(json.loads(path.read_text()), saved)
            self.assertEqual((saved["work_theme"], saved["idle_theme"]), ("classic", "clock"))

    def test_remaining_idle_themes_including_pet_are_valid(self):
        for idle in ("clock", "system", "sky", "pet"):
            self.assertEqual(settings.validate({"idle_theme": idle})["idle_theme"], idle)

    def test_unknown_theme_still_rejected(self):
        for value in ({"work_theme": "missing"}, {"idle_theme": "missing"}):
            with self.assertRaisesRegex(ValueError, "主题无效"):
                settings.validate(value)

    def test_missing_pattern_defaults_without_resetting_other_preferences(self):
        legacy = {"brightness": 166, "font_size": 70, "idle_theme": "pet", "animation": False}
        value = settings.validate(legacy)
        self.assertEqual(value["dot_pattern"], "agent_status")
        self.assertEqual({key: value[key] for key in legacy}, legacy)
        self.assertNotIn("dot_pattern", legacy)

    def test_every_pattern_round_trips_and_changes_render_signature(self):
        signatures = set()
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(settings, "SETTINGS_PATH", Path(directory) / "settings.json"):
                for pattern in settings.DOT_PATTERNS:
                    saved = settings.save_settings({"dot_pattern": pattern})
                    self.assertEqual(settings.load_settings()["dot_pattern"], pattern)
                    signatures.add(settings.render_signature(saved))
        self.assertEqual(len(signatures), len(settings.DOT_PATTERNS))

    def test_invalid_pattern_is_rejected(self):
        for pattern in ("missing", "", None, False, [], {}, "breathe", "ripple", "wave", "weave", "orbit"):
            with self.subTest(pattern=pattern), self.assertRaisesRegex(ValueError, "点阵动画无效"):
                settings.validate({"dot_pattern": pattern})

    def test_load_recovers_unknown_pattern_without_rewriting_file(self):
        for pattern in ("missing", None, "breathe", "ripple", "wave", "weave", "orbit"):
            with self.subTest(pattern=pattern), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "settings.json"
                original = json.dumps({"dot_pattern": pattern, "brightness": 166, "idle_theme": "pet"})
                path.write_text(original)
                with patch.object(settings, "SETTINGS_PATH", path):
                    recovered = settings.load_settings()
                self.assertEqual((recovered["dot_pattern"], recovered["brightness"], recovered["idle_theme"]),
                                 ("agent_status", 166, "pet"))
                self.assertEqual(path.read_text(), original)


if __name__ == "__main__":
    unittest.main()
