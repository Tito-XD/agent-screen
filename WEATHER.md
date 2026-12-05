# Weather service

Weather uses the manually selected city. The default Wuhan record is Open-Meteo / GeoNames ID `1791247`, latitude `30.58333`, longitude `114.26667`, timezone `Asia/Shanghai`, verified against the official geocoding endpoint on 2026-11-07. The service does not use GPS, IP geolocation, system location, account credentials, or an API key.

## Integration

- `weather.status(runtime)` only reads local settings and cache. It never starts a worker or a network request.
- `weather.get_weather(settings=None, runtime=...)` returns a snapshot immediately and schedules a due fetch. Display settings are intentionally ignored; weather owns `runtime/weather-settings.json`.
- `weather.configure({enabled?, city?}, runtime)` validates and atomically saves the partial update, then returns `get_weather`.
- `weather.refresh(runtime)` schedules a manual refresh at most once per 30 seconds and returns immediately.
- `weather.search(query)` makes one bounded public city search and returns canonical city records. Only explicit user searches should call it.

Automatic successful refreshes and failed attempts both have a 15-minute interval. The first check after the selected city's local midnight may refresh immediately; a failed attempt then retains normal backoff. A per-city file lock and reservation prevent duplicate workers across the screen loop and App control processes. The one-shot worker is a detached subprocess with closed standard streams; it continues after a short-lived caller exits. Disabling prevents scheduling and causes a queued worker to stop before requesting. A public request already in flight can finish, but its cache is not usable while disabled. Changing city never exposes the previous city's data as the new city's weather.

Both endpoints are fixed HTTPS origins. Redirects, non-JSON responses, compressed responses, payloads over 256 KiB, malformed numeric values and invalid cities are rejected. Requests use an 8-second socket/read budget; hostname resolution is subject to the operating system resolver. Cached files are written atomically with mode `0600`; cache and lock names are derived from city ID, coordinates and timezone. Errors are fixed short codes, with no server response body or exception detail persisted.

## Snapshot

The snapshot contains `enabled`, canonical `city`, `timezone`, `status`, `updated_at`, `fetched_at`, `checked_at`, `fresh`, `stale`, `refreshing`, `usable`, `age_seconds`, `current`, `daily`, `attribution`, stable `render_key`, and optional `error`. `current` and `daily` are `null` before a successful fetch. `render_key` excludes attempt time and elapsed age, so routine polling does not cause a redraw.

`updated_at` is the provider's current weather timestamp; `fetched_at` is the successful local retrieval time; `checked_at` is the last attempt. These and `daily.sunrise` / `daily.sunset` are Unix seconds in UTC. `daily.date` is the selected city's local calendar date. Use its IANA timezone to format local times; do not apply `utc_offset_seconds` to a Unix timestamp a second time.

Current fields are `temperature_c`, `apparent_temperature_c`, Chinese `condition`, WMO `weather_code`, `cloud_cover`, `precipitation_mm`, `rain_mm`, `snowfall_cm`, `wind_speed_kmh`, `wind_direction_deg`, boolean `is_day`, and `interval_seconds`. Precipitation values describe the provider's backwards aggregation interval, usually 15 minutes. Snowfall is in **centimetres**, not millimetres. Daily fields are `date`, `sunrise`, `sunset`, `temp_max_c` and `temp_min_c`; polar sunrise/sunset can be absent.

A snapshot is fresh only while the fetch is under 15 minutes old and provider data under 30 minutes old. Older data is marked stale. Future timestamps, data over six hours old or a daily record from another local date produce `usable=false`. A new failed attempt never changes the previous `fetched_at` or makes old data fresh. Corrupt explicit settings fail closed with networking disabled.

## Sources and attribution

- [Official forecast API contract](https://open-meteo.com/en/docs): current model conditions, weather codes, units and timestamps. These are model data, not a local sensor observation.
- [Official geocoding API contract](https://open-meteo.com/en/docs/geocoding-api): manual city search, IANA timezones and GeoNames provenance.
- [Open-Meteo data licence](https://open-meteo.com/en/licence): API data is [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Display the supplied Open-Meteo attribution link alongside the weather information. This integration renames fields and supplies Chinese condition labels; values remain in the requested documented units.

The public free API is intended for non-commercial use and has no availability guarantee. The service's API data licence is distinct from the licence of Open-Meteo's server source code.

## Validation

`python3 -m unittest test_weather -v` covers 19 cases: city isolation, atomic private cache, fresh/stale/future data, disabled and queued work, detached-process arguments, rate limits, failed-request backoff, UTC timestamps and snowfall units, malformed settings and provider data, redirect/origin/size rejection, stable redraw keys, and local-midnight refresh with continued failure backoff.

On 2026-11-07 a live official geocode and forecast request succeeded for Wuhan. A separate short process returned `loading` in 2.43 ms and exited; its detached worker then saved a `fresh`, usable result. Temporary evidence is in `/private/tmp/agent-screen-weather-validation/` and is not required at runtime. No system location or device access was used for validation.

`sky_context.enrich_weather(snapshot)` adds locally computed minute-resolution `astronomy` without network access, including App aliases `sunrise`, `sunset` and `moon_phase_label`. It uses the chosen city even when weather feedback is disabled. `screen.py` reads/schedules cached weather without blocking playback; weather render keys affect idle scenes and never restart a working carousel. `themes.py` uses only usable weather for physical sky effects, marks usable stale conditions as `上次`, and falls back to astronomy when the weather has expired. The App retains cached values with their timestamp and has manual-city search, enable/disable and refresh controls.
