"""Native geometry and minute-rollover behavior for the bedside clock."""
from datetime import datetime
import unittest
from zoneinfo import ZoneInfo

from PIL import ImageChops

from times_gate_clock import COLON_LEVELS, PANEL_NAMES, render_clock_panels


def timestamp(hour, minute):
    return datetime(2026, 11, 7, hour, minute, tzinfo=ZoneInfo("Asia/Shanghai")).timestamp()


class TimesGateClockTests(unittest.TestCase):
    def test_shanghai_time_and_native_panel_contract(self):
        panels = render_clock_panels(timestamp(3, 27))
        self.assertEqual([p["name"] for p in panels], list(PANEL_NAMES))
        self.assertEqual("".join(p["value"] for p in panels), "03:27")
        for panel in panels:
            self.assertEqual(panel["image"].size, (128, 128))
            self.assertEqual(panel["image"].mode, "RGB")
            self.assertEqual(panel["image"].getpixel((0, 0)), (0, 0, 0))

    def test_colon_animation_only_touches_the_two_dots(self):
        on = render_clock_panels(timestamp(3, 27), colon_on=True)
        off = render_clock_panels(timestamp(3, 27), colon_on=False)
        for index in (0, 1, 3, 4):
            self.assertIsNone(ImageChops.difference(on[index]["image"], off[index]["image"]).getbbox())
        self.assertIsNone(off[2]["image"].getbbox())
        self.assertEqual(on[2]["image"].getbbox(), (56, 36, 72, 92))
        self.assertIsNone(on[2]["image"].crop((0, 52, 128, 76)).getbbox())

    def test_hour_rollover_updates_digits_and_keeps_colon(self):
        before = render_clock_panels(timestamp(9, 59))
        after = render_clock_panels(timestamp(10, 0))
        self.assertEqual("".join(p["value"] for p in before), "09:59")
        self.assertEqual("".join(p["value"] for p in after), "10:00")
        for index in (0, 1, 3, 4):
            self.assertIsNotNone(ImageChops.difference(before[index]["image"], after[index]["image"]).getbbox())
        self.assertIsNone(ImageChops.difference(before[2]["image"], after[2]["image"]).getbbox())

    def test_numerals_are_large_and_clear_of_the_screen_edges(self):
        for minute in range(0, 10):
            image = render_clock_panels(timestamp(0, minute))[4]["image"]
            left, top, right, bottom = image.getbbox()
            self.assertGreaterEqual(left, 8)
            self.assertGreaterEqual(top, 3)
            self.assertLessEqual(right, 120)
            self.assertLessEqual(bottom, 125)
            self.assertGreaterEqual(bottom - top, 107)
            # Separate circular pixels retain black gaps between each dot row.
            self.assertIsNone(image.crop((0, 23, 128, 26)).getbbox())

    def test_soft_pulse_keeps_digits_still_and_dots_dim_but_visible(self):
        frames = [render_clock_panels(timestamp(3, 27), colon_level=level)
                  for level in COLON_LEVELS]
        self.assertEqual(len(frames) * 125, 1000)
        for frame in frames:
            for index in (0, 1, 3, 4):
                self.assertIsNone(ImageChops.difference(
                    frames[0][index]["image"], frame[index]["image"]).getbbox())
            self.assertEqual(frame[2]["image"].getbbox(), (56, 36, 72, 92))
            self.assertGreater(frame[2]["image"].getpixel((64, 44))[0], 0)
            self.assertLess(frame[2]["image"].getpixel((64, 44))[0], 100)
        self.assertIsNotNone(ImageChops.difference(frames[0][2]["image"], frames[3][2]["image"]).getbbox())
        self.assertIsNone(ImageChops.difference(frames[0][2]["image"], frames[-1][2]["image"]).getbbox())

    def test_day_and_night_preserve_geometry_and_return_independent_images(self):
        night = render_clock_panels(timestamp(3, 27), night=True)
        day = render_clock_panels(timestamp(3, 27), night=False)
        for dim, bright in zip(night, day):
            self.assertEqual(dim["image"].getbbox(), bright["image"].getbbox())
            self.assertLess(max(dim["image"].getchannel("R").getextrema()),
                            max(bright["image"].getchannel("R").getextrema()))
        night[0]["image"].paste((255, 0, 0), (0, 0, 128, 128))
        again = render_clock_panels(timestamp(3, 27), night=True)
        self.assertEqual(again[0]["image"].getpixel((0, 0)), (0, 0, 0))


if __name__ == "__main__":
    unittest.main()
