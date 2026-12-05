"""Offline tests against JPL Horizons and USNO values, not our own snapshots.

Reference subset provenance and upstream license are recorded in the fixture and
licenses/suncalc-BSD-2-Clause.txt. No online ephemeris is queried by these tests.
"""
from datetime import datetime, timezone
import json
import math
from pathlib import Path
import unittest
from zoneinfo import ZoneInfo

from astronomy import moon_illumination, moon_position, sky_state, sun_position, sun_times


def stamp(iso):
    return datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp()


def separation(azimuth, altitude, expected_azimuth, expected_altitude):
    a, b, c, d = [math.radians(v) for v in (azimuth, altitude, expected_azimuth, expected_altitude)]
    cosine = math.sin(b) * math.sin(d) + math.cos(b) * math.cos(d) * math.cos(a - c)
    return math.degrees(math.acos(max(-1, min(1, cosine))))


class AstronomyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.reference = json.loads((Path(__file__).parent / "fixtures" / "astronomy-reference.json").read_text())

    def test_sun_and_moon_positions_match_independent_jpl_reference(self):
        errors = {"sun": [], "moon": []}
        for reference in self.reference["positions"]:
            with self.subTest(location=reference["location"], body=reference["body"], date=reference["timestamp"]):
                function = sun_position if reference["body"] == "sun" else moon_position
                actual = function(stamp(reference["timestamp"]), reference["latitude"], reference["longitude"])
                error = separation(actual["azimuth_deg"], actual["altitude_deg"], reference["azimuth"], reference["altitude"])
                errors[reference["body"]].append(error)
                self.assertLess(error, .25)
        self.assertEqual(sum(map(len, errors.values())), 64)

    def test_lunar_illumination_and_distance_match_jpl(self):
        for reference in self.reference["moon_geo"]:
            with self.subTest(date=reference["timestamp"]):
                timestamp = stamp(reference["timestamp"])
                actual = moon_illumination(timestamp)
                self.assertLess(abs(actual["illuminated_fraction"] - reference["fraction"]), .005)
                self.assertLess(abs(moon_position(timestamp, 0, 0)["distance_km"] - reference["distance"]), 100)

    def test_solar_rise_set_and_twilight_match_usno_to_one_minute(self):
        for reference in self.reference["solar_times"]:
            with self.subTest(date=reference["date"], field=reference["field"], longitude=reference["longitude"]):
                actual = sun_times(stamp(reference["date"] + "T12:00:00Z"), reference["latitude"], reference["longitude"])
                event = actual[reference["field"]]
                self.assertIsNotNone(event)
                self.assertLess(abs(event - stamp(reference["timestamp"])), 60)

    def test_named_phase_instants_match_usno_to_two_minutes(self):
        for iso, target in self.reference["moon_phases"]:
            with self.subTest(phase=target, time=iso):
                expected = stamp(iso)
                a, b = expected - 12 * 3600, expected + 12 * 3600
                while b - a > .5:
                    midpoint = (a + b) / 2
                    signed = (moon_illumination(midpoint)["phase"] - target + .5) % 1 - .5
                    if signed < 0:
                        a = midpoint
                    else:
                        b = midpoint
                self.assertLess(abs((a + b) / 2 - expected), 120)

    def test_city_civil_date_is_stable_at_midnight_and_during_dst(self):
        for date, latitude, longitude, zone in (("2026-11-07", 30.6, 114.3, "Asia/Shanghai"),
                                                ("2026-03-29", 51.5, -.1, "Europe/London"),
                                                ("2026-11-01", 40.7, -74, "America/New_York")):
            start = datetime.fromisoformat(date).replace(tzinfo=ZoneInfo(zone)).timestamp()
            late = datetime.fromisoformat(date + "T23:59:00").replace(tzinfo=ZoneInfo(zone)).timestamp()
            first = sun_times(start, latitude, longitude, zone)
            last = sun_times(late, latitude, longitude, zone)
            self.assertEqual(first, last)
            self.assertEqual(first["date"], date)
            for field in ("sunrise", "sunset", "dawn", "dusk", "solar_noon"):
                if first[field] is not None:
                    self.assertEqual(datetime.fromtimestamp(first[field], ZoneInfo(zone)).date().isoformat(), date)

    def test_polar_day_and_night_return_null_events_and_finite_json(self):
        for latitude in (78.22334, 90, -90):
            for day, north_summer in (("2026-06-21", True), ("2026-12-21", False)):
                state = sky_state(stamp(day + "T12:00:00Z"), latitude, 15.64689)
                sun = state["sun"]
                self.assertIsNone(sun["sunrise"])
                self.assertIsNone(sun["sunset"])
                self.assertEqual(sun["polar_day"], north_summer == (latitude > 0))
                self.assertNotEqual(sun["polar_day"], sun["polar_night"])
                json.dumps(state, allow_nan=False)

    def test_first_quarter_bright_limb_points_toward_western_sun(self):
        state = sky_state(stamp("2026-10-18T12:00:00Z"), 30.6, 114.3, "Asia/Shanghai")
        moon = state["moon"]
        self.assertTrue(moon["above_horizon"])
        self.assertEqual(moon["phase_name"], "上弦月")
        # Official source values; bright limb is right/down in an E-left sky.
        self.assertAlmostEqual(moon["bright_limb_tilt_deg"], -125.28521716849343, places=6)
        tilt = math.radians(moon["bright_limb_tilt_deg"])
        self.assertGreater(-math.sin(tilt), 0)
        self.assertLess(math.cos(tilt), 0)
        self.assertGreater(state["sun"]["azimuth_deg"], moon["azimuth_deg"])
        self.assertLess(state["sun"]["altitude_deg"], moon["altitude_deg"])

    def test_visible_waning_crescent_is_not_named_new_moon_days_early(self):
        # USNO's next new-moon instant is November 9, 07:02 UTC. On November 7
        # the small but visible illuminated shape is still a waning crescent.
        moon = moon_illumination(stamp("2026-11-07T12:00:00Z"))
        self.assertEqual(moon["phase_name"], "残月")
        self.assertGreater(moon["illuminated_fraction"], .02)
        self.assertLess(moon["illuminated_fraction"], .05)

    def test_invalid_values_fail_without_nans_or_implicit_location(self):
        timestamp = stamp("2026-11-07T12:00:00Z")
        for coordinates in ((True, 10), (91, 10), (10, 181), (math.inf, 1), (1, math.nan)):
            with self.subTest(coordinates=coordinates), self.assertRaises(ValueError):
                sky_state(timestamp, *coordinates)
        for value in (True, math.inf, math.nan, 1e50, "2026-11-07"):
            with self.subTest(timestamp=value), self.assertRaises(ValueError):
                sky_state(value, 30.6, 114.3)
        with self.assertRaises(ValueError):
            sky_state(timestamp, 30.6, 114.3, "Unknown/City")


if __name__ == "__main__":
    unittest.main()
