"""Manual-city Open-Meteo weather; bounded detached fetches and read-only snapshots.

API data: https://open-meteo.com/en/docs (CC BY 4.0).
No location services, credentials, third-party packages, or device access.
"""
from __future__ import annotations

import argparse
import datetime as dt
import fcntl
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlencode
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

RUNTIME = Path(__file__).resolve().parent / "runtime"
REFRESH_SECONDS = 900
FORCE_MIN_SECONDS = 30
MAX_USABLE_AGE = 6 * 3600
REQUEST_TIMEOUT = 8
MAX_RESPONSE_BYTES = 256 * 1024
FETCH_LEASE_SECONDS = 45
FUTURE_TOLERANCE_SECONDS = 0
ATTRIBUTION = {"name": "Open-Meteo", "url": "https://open-meteo.com/",
               "license": "CC BY 4.0", "license_url": "https://creativecommons.org/licenses/by/4.0/"}
DEFAULT_CITY = {"id": 1791247, "name": "武汉", "label": "武汉 · 湖北 · 中国",
                "latitude": 30.58333, "longitude": 114.26667, "timezone": "Asia/Shanghai",
                "country": "中国", "country_code": "CN", "admin1": "湖北"}
_ENDPOINTS = {"geocoding-api.open-meteo.com": "/v1/search", "api.open-meteo.com": "/v1/forecast"}
_CURRENT = ("temperature_2m", "apparent_temperature", "weather_code", "cloud_cover", "precipitation",
            "rain", "snowfall", "wind_speed_10m", "wind_direction_10m", "is_day")
_CONDITIONS = {0: "晴", 1: "晴间多云", 2: "多云", 3: "阴", 45: "雾", 48: "雾凇",
               51: "小毛毛雨", 53: "毛毛雨", 55: "强毛毛雨", 56: "冻毛毛雨", 57: "强冻毛毛雨",
               61: "小雨", 63: "中雨", 65: "大雨", 66: "冻雨", 67: "强冻雨",
               71: "小雪", 73: "中雪", 75: "大雪", 77: "雪粒", 80: "小阵雨", 81: "阵雨",
               82: "强阵雨", 85: "阵雪", 86: "强阵雪", 95: "雷暴", 96: "雷暴伴冰雹", 99: "强雷暴伴冰雹"}


class WeatherError(ValueError):
    """Only a fixed, non-sensitive error code is exposed to callers/cache."""


def _number(value, minimum, maximum, *, optional=False):
    if value is None and optional:
        return None
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise WeatherError("invalid_response")
    try:
        finite = math.isfinite(value)
    except OverflowError:
        finite = False
    if not finite:
        raise WeatherError("invalid_response")
    if not minimum <= value <= maximum:
        raise WeatherError("invalid_response")
    return value


def _text(value, maximum=120, *, optional=False):
    if value is None and optional:
        return ""
    if not isinstance(value, str) or len(value) > maximum or any(ord(c) < 32 for c in value):
        raise WeatherError("invalid_city")
    return value.strip()


def _city(value):
    if not isinstance(value, dict):
        raise WeatherError("invalid_city")
    try:
        ident = value["id"]
        if isinstance(ident, bool) or not isinstance(ident, int) or ident <= 0:
            raise WeatherError("invalid_city")
        name = _text(value["name"])
        timezone = _text(value["timezone"], 80)
        if not name or not timezone:
            raise WeatherError("invalid_city")
        ZoneInfo(timezone)
        result = {"id": ident, "name": name,
                  "latitude": _number(value["latitude"], -90, 90),
                  "longitude": _number(value["longitude"], -180, 180), "timezone": timezone,
                  "country": _text(value.get("country"), optional=True),
                  "country_code": _text(value.get("country_code"), 3, optional=True),
                  "admin1": _text(value.get("admin1"), optional=True)}
        result["label"] = " · ".join(dict.fromkeys(x for x in (name, result["admin1"], result["country"]) if x))
        return result
    except (KeyError, ZoneInfoNotFoundError, TypeError, ValueError):
        raise WeatherError("invalid_city") from None


def _city_key(city):
    # Include coordinates and timezone: same provider ID with edited coordinates must not reuse data.
    raw = json.dumps([city["id"], city["latitude"], city["longitude"], city["timezone"]], separators=(",", ":"))
    return hashlib.sha256(raw.encode()).hexdigest()[:24]


def _read_json(path):
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0))
        with os.fdopen(fd, "rb") as source:
            if os.fstat(source.fileno()).st_size > MAX_RESPONSE_BYTES:
                return None
            raw = source.read(MAX_RESPONSE_BYTES + 1)
        if len(raw) > MAX_RESPONSE_BYTES:
            return None
        value = json.loads(raw, parse_constant=lambda _: None)
        return value if isinstance(value, dict) else None
    except (OSError, ValueError, UnicodeError):
        return None


def _write_json(path, value):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd, tmp = tempfile.mkstemp(prefix=".weather-", dir=path.parent)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as target:
            json.dump(value, target, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
            target.write("\n")
        os.replace(tmp, path)
    finally:
        try:
            os.unlink(tmp)
        except FileNotFoundError:
            pass


def load_settings(runtime=RUNTIME):
    path = Path(runtime) / "weather-settings.json"
    if not path.exists():
        return {"enabled": True, "city": dict(DEFAULT_CITY)}
    value = _read_json(path)
    if not value or type(value.get("enabled")) is not bool:
        raise WeatherError("invalid_settings")
    try:
        return {"enabled": value["enabled"], "city": _city(value["city"])}
    except (KeyError, WeatherError):
        raise WeatherError("invalid_settings") from None


def _config(runtime):
    try:
        return load_settings(runtime), None
    except WeatherError:
        # A corrupt explicit setting never silently re-enables network access.
        return {"enabled": False, "city": dict(DEFAULT_CITY)}, "invalid_settings"


def _cache_path(runtime, key):
    return Path(runtime) / "weather" / (key + ".json")


def _cache(runtime, city):
    key = _city_key(city)
    value = _read_json(_cache_path(runtime, key))
    if not value or value.get("version") != 1 or value.get("city_key") != key:
        return {}
    return value


def _timestamp(value):
    try:
        return value if isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value) and value > 0 else None
    except OverflowError:
        return None


def _snapshot(config, cache, now, config_error=None):
    city = config["city"]
    enabled = config["enabled"]
    data = cache.get("data") if isinstance(cache.get("data"), dict) else {}
    fetched = _timestamp(cache.get("fetched_at"))
    checked = _timestamp(cache.get("checked_at"))
    updated = _timestamp(data.get("updated_at"))
    deadline = _timestamp(cache.get("fetching_until"))
    refreshing = bool(enabled and deadline and now < deadline <= now + FETCH_LEASE_SECONDS + 5)
    age = max(0, now - updated) if updated else None
    current = data.get("current") if isinstance(data.get("current"), dict) else None
    daily = data.get("daily") if isinstance(data.get("daily"), dict) else None
    future = any(stamp and stamp > now + FUTURE_TOLERANCE_SECONDS for stamp in (fetched, updated))
    local_date = dt.datetime.fromtimestamp(now, ZoneInfo(city["timezone"])).date().isoformat()
    usable = bool(enabled and current and daily and fetched and updated and not future
                  and now - fetched <= MAX_USABLE_AGE and now - updated <= MAX_USABLE_AGE
                  and daily.get("date") == local_date)
    fresh = bool(usable and now - fetched < REFRESH_SECONDS and now - updated < 1800)
    if not enabled:
        state = "disabled"
    elif fresh:
        state = "fresh"
    elif current:
        state = "stale"
    elif refreshing:
        state = "loading"
    else:
        state = "unavailable"
    error = config_error or cache.get("error")
    # Fixed list ensures cached/provider exception text can never reach UI/logs.
    if error not in {"invalid_settings", "timeout", "network_error", "http_error", "invalid_response",
                     "response_too_large", "refresh_unavailable"}:
        error = None
    result = {"enabled": enabled, "city": city, "timezone": city["timezone"], "status": state,
              "updated_at": updated, "checked_at": checked, "fetched_at": fetched, "fresh": fresh,
              "stale": state == "stale", "refreshing": refreshing, "usable": usable,
              "age_seconds": int(age) if age is not None else None,
              "current": current, "daily": daily, "attribution": dict(ATTRIBUTION)}
    if error:
        result["error"] = error
    stable = [enabled, _city_key(city), state, usable, fetched, data]
    result["render_key"] = hashlib.sha256(json.dumps(stable, sort_keys=True, ensure_ascii=False).encode()).hexdigest()[:20]
    return result


def status(runtime=RUNTIME):
    """Read-only, no spawn/network. Timestamps are Unix seconds in UTC."""
    config, error = _config(runtime)
    return _snapshot(config, _cache(runtime, config["city"]), time.time(), error)


def _request_json(host, path, params):
    if _ENDPOINTS.get(host) != path:
        raise WeatherError("network_error")
    conn = http.client.HTTPSConnection(host, timeout=REQUEST_TIMEOUT)
    deadline = time.monotonic() + REQUEST_TIMEOUT
    try:
        conn.request("GET", path + "?" + urlencode(params), headers={"Accept": "application/json",
                     "Accept-Encoding": "identity", "User-Agent": "Agent-Screen/1.0 (+https://open-meteo.com/)"})
        response = conn.getresponse()
        if response.status != 200:  # No redirect handling, even between allowlisted hosts.
            raise WeatherError("http_error")
        if response.getheader("Content-Encoding", "identity").lower() not in ("identity", ""):
            raise WeatherError("invalid_response")
        if "application/json" not in response.getheader("Content-Type", "").lower():
            raise WeatherError("invalid_response")
        length = response.getheader("Content-Length")
        if length and int(length) > MAX_RESPONSE_BYTES:
            raise WeatherError("response_too_large")
        raw = bytearray()
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise WeatherError("timeout")
            if conn.sock:
                conn.sock.settimeout(remaining)
            chunk = response.read1(min(16384, MAX_RESPONSE_BYTES + 1 - len(raw)))
            if not chunk:
                break
            raw.extend(chunk)
            if len(raw) > MAX_RESPONSE_BYTES:
                raise WeatherError("response_too_large")
        value = json.loads(raw, parse_constant=lambda _: None)
        if not isinstance(value, dict) or value.get("error"):
            raise WeatherError("invalid_response")
        return value
    except WeatherError:
        raise
    except TimeoutError:
        raise WeatherError("timeout") from None
    except (OSError, http.client.HTTPException):
        raise WeatherError("network_error") from None
    except (ValueError, TypeError, UnicodeError):
        raise WeatherError("invalid_response") from None
    finally:
        conn.close()


def search(query):
    """One bounded public city lookup; no automatic location discovery."""
    query = _text(query, 100)
    if len(query) < 2:
        return []
    response = _request_json("geocoding-api.open-meteo.com", "/v1/search",
                             {"name": query, "count": 10, "language": "zh", "format": "json"})
    rows = response.get("results", [])
    if not isinstance(rows, list):
        raise WeatherError("invalid_response")
    result = []
    for row in rows[:10]:
        try:
            city = _city(row)
        except WeatherError:
            continue
        if city["id"] not in {entry["id"] for entry in result}:
            result.append(city)
    return result


def _forecast(city):
    raw = _request_json("api.open-meteo.com", "/v1/forecast", {
        "latitude": city["latitude"], "longitude": city["longitude"], "timezone": city["timezone"],
        "current": ",".join(_CURRENT), "daily": "temperature_2m_max,temperature_2m_min,sunrise,sunset",
        "forecast_days": 1, "timeformat": "unixtime", "temperature_unit": "celsius",
        "wind_speed_unit": "kmh", "precipitation_unit": "mm"})
    try:
        current, daily = raw["current"], raw["daily"]
        code = _number(current["weather_code"], 0, 99)
        if int(code) != code:
            raise WeatherError("invalid_response")
        updated = _number(current["time"], 1, 4102444800)
        day_start = _number(daily["time"][0], 1, 4102444800)
        is_day = _number(current["is_day"], 0, 1)
        if is_day not in (0, 1):
            raise WeatherError("invalid_response")
        return {"updated_at": updated, "current": {
            "temperature_c": _number(current["temperature_2m"], -100, 80),
            "apparent_temperature_c": _number(current.get("apparent_temperature"), -120, 100, optional=True),
            "condition": _CONDITIONS.get(int(code), "未知"), "weather_code": int(code),
            "cloud_cover": _number(current.get("cloud_cover"), 0, 100, optional=True),
            "precipitation_mm": _number(current.get("precipitation"), 0, 10000, optional=True),
            "rain_mm": _number(current.get("rain"), 0, 10000, optional=True),
            "snowfall_cm": _number(current.get("snowfall"), 0, 10000, optional=True),
            "wind_speed_kmh": _number(current.get("wind_speed_10m"), 0, 1000, optional=True),
            "wind_direction_deg": _number(current.get("wind_direction_10m"), 0, 360, optional=True),
            "is_day": bool(is_day), "interval_seconds": _number(current.get("interval", 900), 1, 86400)},
            "daily": {"date": dt.datetime.fromtimestamp(day_start, ZoneInfo(city["timezone"])).date().isoformat(),
                      "sunrise": _number(daily["sunrise"][0], 0, 4102444800, optional=True) or None,
                      "sunset": _number(daily["sunset"][0], 0, 4102444800, optional=True) or None,
                      "temp_max_c": _number(daily["temperature_2m_max"][0], -100, 80, optional=True),
                      "temp_min_c": _number(daily["temperature_2m_min"][0], -100, 80, optional=True)}}
    except (KeyError, TypeError, IndexError, OverflowError):
        raise WeatherError("invalid_response") from None


def _lock(runtime, key):
    directory = Path(runtime) / "weather"
    directory.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd = os.open(directory / (key + ".lock"), os.O_CREAT | os.O_RDWR | getattr(os, "O_NOFOLLOW", 0), 0o600)
    return os.fdopen(fd, "a")


def _spawn_worker(runtime, key, attempt):
    subprocess.Popen([sys.executable, str(Path(__file__).resolve()), "fetch", "--runtime", str(Path(runtime).resolve()),
                      "--city-key", key, "--attempt", attempt], stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True)


def _schedule(runtime, force=False):
    config, error = _config(runtime)
    if error or not config["enabled"]:
        return
    city = config["city"]
    key = _city_key(city)
    now = time.time()
    with _lock(runtime, key) as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return
        cache = _cache(runtime, city)
        deadline = _timestamp(cache.get("fetching_until"))
        if deadline and now < deadline <= now + FETCH_LEASE_SECONDS + 5:
            return
        checked = _timestamp(cache.get("checked_at"))
        if checked and checked <= now + FUTURE_TOLERANCE_SECONDS and now - checked < (FORCE_MIN_SECONDS if force else REFRESH_SECONDS):
            timezone = ZoneInfo(city["timezone"])
            checked_date = dt.datetime.fromtimestamp(checked, timezone).date()
            current_date = dt.datetime.fromtimestamp(now, timezone).date()
            # A new local date needs today's sunrise/sunset. Reserving this
            # attempt sets checked_at to today, retaining normal failure backoff.
            if checked_date >= current_date:
                return
        attempt = os.urandom(12).hex()
        cache.update(version=1, city_key=key, city=city, checked_at=now,
                     fetching_until=now + FETCH_LEASE_SECONDS, attempt_id=attempt)
        _write_json(_cache_path(runtime, key), cache)
        try:
            _spawn_worker(runtime, key, attempt)
        except (OSError, subprocess.SubprocessError):
            cache.update(fetching_until=0, error="refresh_unavailable")
            _write_json(_cache_path(runtime, key), cache)


def get_weather(settings=None, runtime=RUNTIME):
    """Nonblocking read/schedule for long loops and short-lived App control processes.

    ``settings`` is accepted for the screen integration; weather preferences are
    intentionally stored separately and are never read from display settings.
    """
    try:
        _schedule(runtime)
    except OSError:
        pass
    return status(runtime)


def configure(values, runtime=RUNTIME):
    if not isinstance(values, dict) or set(values) - {"enabled", "city"}:
        raise WeatherError("invalid_settings")
    config, _ = _config(runtime)
    if "enabled" in values:
        if type(values["enabled"]) is not bool:
            raise WeatherError("invalid_settings")
        config["enabled"] = values["enabled"]
    if "city" in values:
        config["city"] = _city(values["city"])
    _write_json(Path(runtime) / "weather-settings.json", config)
    return get_weather(runtime=runtime)


def refresh(runtime=RUNTIME):
    try:
        _schedule(runtime, force=True)
    except OSError:
        pass
    return status(runtime)


def _worker(runtime, key, attempt):
    config, error = _config(runtime)
    if error or not config["enabled"] or _city_key(config["city"]) != key:
        return
    city = config["city"]
    cache = _cache(runtime, city)
    if cache.get("attempt_id") != attempt:
        return
    try:
        data, error = _forecast(city), None
    except WeatherError as exc:
        data, error = None, str(exc)
    except Exception:
        data, error = None, "invalid_response"
    with _lock(runtime, key) as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        cache = _cache(runtime, city)
        if cache.get("attempt_id") != attempt:
            return
        cache.update(fetching_until=0, error=error)
        if data is not None:
            cache.update(data=data, fetched_at=time.time())
        _write_json(_cache_path(runtime, key), cache)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["fetch"])
    parser.add_argument("--runtime", type=Path, required=True)
    parser.add_argument("--city-key", required=True)
    parser.add_argument("--attempt", required=True)
    args = parser.parse_args()
    if len(args.city_key) == 24 and len(args.attempt) == 24 and all(c in "0123456789abcdef" for c in args.city_key + args.attempt):
        _worker(args.runtime, args.city_key, args.attempt)
