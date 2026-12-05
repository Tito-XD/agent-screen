from datetime import datetime, timezone
import unittest

from PIL import Image, ImageChops

from display_plan import view_signature
from sky_context import enrich_weather
from themes import _moon_disc, _sky, _sky_bodies, _sky_position
from weather import DEFAULT_CITY


class SkyWeatherTests(unittest.TestCase):
    def test_selected_city_astronomy_is_available_offline_or_disabled(self):
        source = {"enabled": False, "city": dict(DEFAULT_CITY), "status": "disabled"}
        at = datetime(2026, 11, 7, 12, 45, tzinfo=timezone.utc).timestamp()
        result = enrich_weather(source, at)
        self.assertNotIn("astronomy", source)
        self.assertEqual(result["astronomy"]["moon_phase_label"], "残月")
        self.assertFalse(result["astronomy"]["moon"]["above_horizon"])
        self.assertIsInstance(result["astronomy"]["sunrise"], (int, float))

    def test_invalid_city_does_not_fabricate_astronomy(self):
        self.assertNotIn("astronomy", enrich_weather({"city": {"latitude": float("nan"), "longitude": 1}}))

    def test_moon_mask_matches_illuminated_area_and_bright_limb(self):
        def lit(image):
            return sum(p[0] > 180 and p[3] > 240 for p in image.getdata())
        full = lit(_moon_disc(1, 0, True))
        for fraction in (.03, .25, .5, .75):
            self.assertAlmostEqual(lit(_moon_disc(fraction, 60, True)) / full, fraction, delta=.04)
        disc = _moon_disc(.5, 90, True)
        self.assertGreater(disc.getpixel((5, 13))[0], 180)
        self.assertLess(disc.getpixel((20, 13))[0], 60)

    def test_horizon_visibility_and_east_west_projection(self):
        east = _sky_position({"altitude_deg": 30, "azimuth_deg": 90, "above_horizon": True})
        west = _sky_position({"altitude_deg": 60, "azimuth_deg": 270, "above_horizon": True})
        self.assertLess(east[0], west[0])
        self.assertLess(west[1], east[1])
        image = Image.new("RGB", (240, 240))
        _sky_bodies(image, {"sun": {"above_horizon": False}, "moon": {"above_horizon": False}}, True)
        self.assertIsNone(image.getbbox())
        _sky_bodies(image, {"sun": {"altitude_deg": 45, "azimuth_deg": 180, "above_horizon": True}}, False, 0)
        self.assertIsNone(image.getbbox())

    def view(self, enabled=True, usable=True, code=80):
        return {"now": datetime(2026, 11, 7, 22, 0, 10).timestamp(), "_animation_seconds": 60,
                "weather": {"enabled": enabled, "usable": usable, "city": dict(DEFAULT_CITY),
                            "current": {"temperature_c": 16.2, "condition": "小阵雨", "weather_code": code,
                                        "cloud_cover": 100, "wind_speed_kmh": 3.4, "wind_direction_deg": 106},
                            "astronomy": {"sun": {"geometric_altitude_deg": -30, "above_horizon": False},
                                          "moon": {"above_horizon": False}}}}

    def test_rain_changes_the_sky_but_not_the_clock_or_foreground(self):
        rainy = _sky(self.view(), 0)
        dry = _sky(self.view(enabled=False), 0)
        self.assertIsNotNone(ImageChops.difference(rainy.crop((0, 40, 240, 160)), dry.crop((0, 40, 240, 160))).getbbox())
        self.assertIsNone(ImageChops.difference(rainy.crop((0, 184, 240, 240)), dry.crop((0, 184, 240, 240))).getbbox())
        unusable = _sky(self.view(usable=False), 0)
        self.assertIsNone(ImageChops.difference(unusable.crop((0, 40, 240, 180)), dry.crop((0, 40, 240, 180))).getbbox())

    def test_weather_refresh_does_not_restart_a_working_carousel(self):
        view = {"mode": "work", "work_theme": "classic", "pages": [{"elapsed_seconds": 10}],
                "weather": {"render_key": "old"}}
        before = view_signature(view, (), 100)
        view["weather"]["render_key"] = "new"
        self.assertEqual(view_signature(view, (), 100), before)
        view["mode"] = "idle"
        before = view_signature(view, (), 100)
        view["weather"]["render_key"] = "next"
        self.assertNotEqual(view_signature(view, (), 100), before)


if __name__ == "__main__":
    unittest.main()
