import copy
import datetime as dt
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import MagicMock, patch
from zoneinfo import ZoneInfo

import weather


NOW = 1794024000.0
CITY = dict(weather.DEFAULT_CITY)


def payload(now=NOW):
    local = dt.datetime.fromtimestamp(now, ZoneInfo(CITY['timezone']))
    midnight = local.replace(hour=0, minute=0, second=0, microsecond=0).timestamp()
    return {'current': {'time': now - 300, 'interval': 900, 'temperature_2m': 17.2,
                        'apparent_temperature': 16.8, 'weather_code': 3, 'cloud_cover': 94,
                        'precipitation': 0.4, 'rain': 0.3, 'snowfall': 0.1,
                        'wind_speed_10m': 10.8, 'wind_direction_10m': 175, 'is_day': 1},
            'daily': {'time': [midnight], 'sunrise': [midnight + 6 * 3600],
                      'sunset': [midnight + 18 * 3600], 'temperature_2m_max': [22.5],
                      'temperature_2m_min': [13.2]}}


class WeatherTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.runtime = Path(self.tmp.name)
        self.clock = patch('weather.time.time', return_value=NOW)
        self.clock.start()

    def tearDown(self):
        self.clock.stop()
        self.tmp.cleanup()

    def forecast(self, now=NOW):
        with patch('weather._request_json', return_value=payload(now)):
            return weather._forecast(CITY)

    def cache(self, *, city=CITY, fetched=NOW, updated=None, checked=NOW):
        data = self.forecast()
        if updated is not None:
            data['updated_at'] = updated
        key = weather._city_key(city)
        result = {'version': 1, 'city_key': key, 'city': city, 'data': data,
                  'fetched_at': fetched, 'checked_at': checked, 'fetching_until': 0}
        weather._write_json(weather._cache_path(self.runtime, key), result)
        return result

    def test_default_wuhan_and_status_never_schedules(self):
        with patch('weather._spawn_worker') as spawn, patch('weather._request_json') as request:
            result = weather.status(self.runtime)
        self.assertTrue(result['enabled'])
        self.assertEqual(result['city'], CITY)
        self.assertEqual(result['status'], 'unavailable')
        self.assertFalse(result['usable'])
        spawn.assert_not_called()
        request.assert_not_called()
        self.assertFalse((self.runtime / 'weather').exists())

    def test_snapshot_fresh_units_and_utc_sunrise(self):
        self.cache()
        result = weather.status(self.runtime)
        self.assertEqual(result['status'], 'fresh')
        self.assertTrue(result['usable'])
        self.assertEqual(result['updated_at'], NOW - 300)
        self.assertEqual(result['current']['snowfall_cm'], 0.1)
        self.assertEqual(result['current']['precipitation_mm'], 0.4)
        self.assertEqual(result['daily']['sunrise'], payload()['daily']['sunrise'][0])
        self.assertEqual(result['attribution']['license'], 'CC BY 4.0')

    def test_old_future_and_previous_local_day_are_not_usable(self):
        for values in ({'fetched': NOW - 22000}, {'updated': NOW - 22000},
                       {'fetched': NOW + 1}, {'updated': NOW + 1}):
            with self.subTest(values=values):
                self.cache(**values)
                result = weather.status(self.runtime)
                self.assertEqual(result['status'], 'stale')
                self.assertFalse(result['usable'])
                self.assertFalse(result['fresh'])
        cached = self.cache()
        cached['data']['daily']['date'] = '2000-01-01'
        weather._write_json(weather._cache_path(self.runtime, weather._city_key(CITY)), cached)
        self.assertFalse(weather.status(self.runtime)['usable'])

    def test_refresh_failure_preserves_stale_data_and_backs_off(self):
        self.cache(fetched=NOW - 1000, checked=NOW - 1000)
        with patch('weather._spawn_worker') as spawn:
            result = weather.get_weather(runtime=self.runtime)
        self.assertEqual(result['status'], 'stale')
        self.assertTrue(result['refreshing'])
        _, key, attempt = spawn.call_args.args
        with patch('weather._forecast', side_effect=weather.WeatherError('timeout')):
            weather._worker(self.runtime, key, attempt)
        with patch('weather._spawn_worker') as spawn:
            result = weather.get_weather(runtime=self.runtime)
        spawn.assert_not_called()
        self.assertEqual(result['error'], 'timeout')
        self.assertEqual(result['fetched_at'], NOW - 1000)
        self.assertEqual(result['checked_at'], NOW)
        self.assertTrue(result['usable'])

    def test_disabled_does_not_spawn_or_run_queued_worker(self):
        with patch('weather._spawn_worker') as spawn:
            weather.get_weather(runtime=self.runtime)
            _, key, attempt = spawn.call_args.args
            result = weather.configure({'enabled': False}, self.runtime)
            weather.refresh(self.runtime)
        self.assertEqual(spawn.call_count, 1)
        self.assertEqual(result['status'], 'disabled')
        with patch('weather._forecast') as forecast:
            weather._worker(self.runtime, key, attempt)
        forecast.assert_not_called()

    def test_foreground_calls_do_not_request_network_and_claim_once(self):
        with patch('weather._spawn_worker') as spawn, patch('weather._request_json') as request:
            one = weather.get_weather(runtime=self.runtime)
            two = weather.get_weather(runtime=self.runtime)
        self.assertEqual(spawn.call_count, 1)
        request.assert_not_called()
        self.assertEqual(one['status'], 'loading')
        self.assertEqual(one['render_key'], two['render_key'])

    def test_manual_refresh_has_30_second_floor(self):
        self.cache(checked=NOW - 29)
        with patch('weather._spawn_worker') as spawn:
            weather.refresh(self.runtime)
            spawn.assert_not_called()
        self.cache(checked=NOW - 30)
        with patch('weather._spawn_worker') as spawn:
            weather.refresh(self.runtime)
            spawn.assert_called_once()

    def test_local_midnight_refreshes_once_and_failure_keeps_backoff(self):
        midnight = dt.datetime(2026, 11, 8, tzinfo=ZoneInfo(CITY['timezone'])).timestamp()
        self.cache(fetched=midnight - 10, updated=midnight - 300, checked=midnight - 10)
        with patch('weather.time.time', return_value=midnight + 10), patch('weather._spawn_worker') as spawn:
            before = weather.status(self.runtime)
            self.assertEqual(before['status'], 'stale')
            self.assertFalse(before['usable'])
            self.assertFalse(before['fresh'])
            result = weather.get_weather(runtime=self.runtime)
            spawn.assert_called_once()
            self.assertTrue(result['refreshing'])
            _, key, attempt = spawn.call_args.args
            with patch('weather._forecast', side_effect=weather.WeatherError('timeout')):
                weather._worker(self.runtime, key, attempt)
        with patch('weather.time.time', return_value=midnight + 70), patch('weather._spawn_worker') as spawn:
            result = weather.get_weather(runtime=self.runtime)
            spawn.assert_not_called()
            self.assertEqual(result['checked_at'], midnight + 10)
            self.assertEqual(result['fetched_at'], midnight - 10)
            self.assertEqual(result['status'], 'stale')
            self.assertFalse(result['usable'])
            self.assertFalse(result['fresh'])
            self.assertEqual(result['error'], 'timeout')

    def test_utc_date_change_does_not_bypass_local_city_backoff(self):
        utc_midnight = dt.datetime(2026, 11, 8, tzinfo=dt.timezone.utc).timestamp()
        self.cache(fetched=utc_midnight - 10, updated=utc_midnight - 300, checked=utc_midnight - 10)
        with patch('weather.time.time', return_value=utc_midnight + 10), patch('weather._spawn_worker') as spawn:
            weather.get_weather(runtime=self.runtime)
        spawn.assert_not_called()

    def test_local_midnight_does_not_duplicate_an_inflight_fetch(self):
        midnight = dt.datetime(2026, 11, 8, tzinfo=ZoneInfo(CITY['timezone'])).timestamp()
        cached = self.cache(fetched=midnight - 10, updated=midnight - 300, checked=midnight - 10)
        cached['fetching_until'] = midnight + 30
        weather._write_json(weather._cache_path(self.runtime, weather._city_key(CITY)), cached)
        with patch('weather.time.time', return_value=midnight + 10), patch('weather._spawn_worker') as spawn:
            result = weather.get_weather(runtime=self.runtime)
        spawn.assert_not_called()
        self.assertTrue(result['refreshing'])
        self.assertFalse(result['fresh'])
        self.assertFalse(result['usable'])

    def test_successful_worker_and_detached_process_contract(self):
        with patch('weather._spawn_worker') as spawn:
            weather.get_weather(runtime=self.runtime)
        _, key, attempt = spawn.call_args.args
        with patch('weather._request_json', return_value=payload()):
            weather._worker(self.runtime, key, attempt)
        self.assertEqual(weather.status(self.runtime)['status'], 'fresh')
        with patch('weather.subprocess.Popen') as popen:
            weather._spawn_worker(self.runtime, key, attempt)
        self.assertTrue(popen.call_args.kwargs['start_new_session'])
        self.assertTrue(popen.call_args.kwargs['close_fds'])
        self.assertEqual(popen.call_args.kwargs['stdout'], weather.subprocess.DEVNULL)

    def test_city_cache_isolated_including_coordinate_change(self):
        self.cache()
        changed = {**CITY, 'longitude': CITY['longitude'] + 1}
        with patch('weather._spawn_worker'):
            result = weather.configure({'city': changed}, self.runtime)
        self.assertIsNone(result['current'])
        self.assertEqual(result['city']['longitude'], changed['longitude'])
        self.assertNotEqual(weather._city_key(CITY), weather._city_key(changed))
        self.assertTrue(weather._cache_path(self.runtime, weather._city_key(CITY)).exists())

    def test_worker_city_switch_does_not_fetch_old_selection(self):
        with patch('weather._spawn_worker') as spawn:
            weather.get_weather(runtime=self.runtime)
            _, key, attempt = spawn.call_args.args
            weather.configure({'city': {**CITY, 'id': 1, 'longitude': 1}}, self.runtime)
        with patch('weather._forecast') as forecast:
            weather._worker(self.runtime, key, attempt)
        forecast.assert_not_called()

    def test_config_validation_and_corrupt_settings_fail_closed(self):
        for values in ({'enabled': 'true'}, {'url': 'https://example.com'},
                       {'city': {**CITY, 'latitude': float('nan')}},
                       {'city': {**CITY, 'timezone': '../UTC'}}):
            with self.subTest(values=values), self.assertRaises(ValueError):
                weather.configure(values, self.runtime)
        (self.runtime / 'weather-settings.json').write_text('{broken')
        with patch('weather._spawn_worker') as spawn:
            result = weather.get_weather(runtime=self.runtime)
        self.assertEqual(result['status'], 'disabled')
        self.assertEqual(result['error'], 'invalid_settings')
        spawn.assert_not_called()
        weather._write_json(self.runtime / 'weather-settings.json', {'enabled': True, 'city': {**CITY, 'timezone': '../UTC'}})
        self.assertEqual(weather.status(self.runtime)['error'], 'invalid_settings')

    def test_render_key_does_not_change_with_check_or_age_only(self):
        cached = self.cache()
        first = weather.status(self.runtime)
        cached['checked_at'] = NOW + 1
        weather._write_json(weather._cache_path(self.runtime, weather._city_key(CITY)), cached)
        with patch('weather.time.time', return_value=NOW + 10):
            second = weather.status(self.runtime)
        self.assertNotEqual(first['age_seconds'], second['age_seconds'])
        self.assertEqual(first['render_key'], second['render_key'])

    def test_search_normalizes_provider_rows_and_fixed_request(self):
        with patch('weather._request_json', return_value={'results': [CITY, CITY, {'id': 1}]}) as request:
            self.assertEqual(weather.search(' 武汉 '), [CITY])
        self.assertEqual(request.call_args.args[:2], ('geocoding-api.open-meteo.com', '/v1/search'))
        self.assertEqual(request.call_args.args[2]['language'], 'zh')
        with patch('weather._request_json') as request:
            self.assertEqual(weather.search('武'), [])
        request.assert_not_called()

    def test_forecast_query_and_invalid_provider_data(self):
        with patch('weather._request_json', return_value=payload()) as request:
            weather._forecast(CITY)
        params = request.call_args.args[2]
        self.assertEqual(params['timeformat'], 'unixtime')
        self.assertEqual(params['timezone'], 'Asia/Shanghai')
        self.assertEqual(params['wind_speed_unit'], 'kmh')
        bad = payload()
        bad['current']['weather_code'] = None
        with patch('weather._request_json', return_value=bad), self.assertRaises(weather.WeatherError):
            weather._forecast(CITY)

    def test_http_rejects_redirect_wrong_origin_and_oversize(self):
        with patch('weather.http.client.HTTPSConnection') as connection:
            with self.assertRaisesRegex(weather.WeatherError, 'network_error'):
                weather._request_json('localhost', '/v1/forecast', {})
            connection.assert_not_called()
        for status_code, headers, chunks, error in (
            (302, {'Content-Type': 'application/json'}, [], 'http_error'),
            (200, {'Content-Type': 'text/html'}, [], 'invalid_response'),
            (200, {'Content-Type': 'application/json', 'Content-Length': '999999'}, [], 'response_too_large'),
            (200, {'Content-Type': 'application/json'}, [b'x' * 16384] * 17, 'response_too_large'),
        ):
            response = MagicMock(status=status_code)
            response.getheader.side_effect = lambda key, default=None, values=headers: values.get(key, default)
            response.read1.side_effect = chunks
            connection = MagicMock()
            connection.getresponse.return_value = response
            with self.subTest(error=error), patch('weather.http.client.HTTPSConnection', return_value=connection):
                with self.assertRaisesRegex(weather.WeatherError, error):
                    weather._request_json('api.open-meteo.com', '/v1/forecast', {})
            connection.close.assert_called_once()

    def test_cache_mode_and_oversized_or_symlink_cache_rejected(self):
        self.cache()
        path = weather._cache_path(self.runtime, weather._city_key(CITY))
        self.assertEqual(path.stat().st_mode & 0o777, 0o600)
        path.write_bytes(b' ' * (weather.MAX_RESPONSE_BYTES + 1))
        self.assertIsNone(weather.status(self.runtime)['current'])
        path.unlink()
        other = self.runtime / 'other.json'
        other.write_text('{}')
        path.symlink_to(other)
        self.assertIsNone(weather._read_json(path))


if __name__ == '__main__':
    unittest.main()
