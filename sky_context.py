"""Combine cached weather with local astronomy, without network or location I/O."""
import copy
from functools import lru_cache
import math
import time

from astronomy import sky_state


@lru_cache(maxsize=96)
def _at_minute(minute, latitude, longitude, timezone_name):
    return sky_state(minute * 60, latitude, longitude, timezone_name=timezone_name)


def enrich_weather(snapshot, now=None):
    """Return an independent snapshot with minute-resolution astronomical data.

    The selected city remains available when weather feedback is disabled or
    offline. Ephemerides need only its coordinates and time, not a weather API.
    """
    result = copy.deepcopy(snapshot) if isinstance(snapshot, dict) else {}
    city = result.get("city")
    if not isinstance(city, dict):
        return result
    try:
        latitude, longitude = city["latitude"], city["longitude"]
        if any(isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value)
               for value in (latitude, longitude)):
            return result
        at = time.time() if now is None else float(now)
        astro = copy.deepcopy(_at_minute(int(at) // 60, latitude, longitude, city.get("timezone") or "UTC"))
    except (ValueError, TypeError, KeyError, OverflowError):
        return result
    sun, moon = astro.get("sun", {}), astro.get("moon", {})
    astro.update(sunrise=sun.get("sunrise"), sunset=sun.get("sunset"),
                 moon_phase_label=moon.get("phase_name", ""))
    result["astronomy"] = astro
    return result
