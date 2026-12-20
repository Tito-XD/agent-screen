#!/usr/bin/env python3
"""Exercise the Android HTTP protocol with synthetic data and isolated state."""
from hashlib import sha256
import http.client
import json
import os
from pathlib import Path
import select
import struct
import subprocess
import tempfile
import zlib


def write_pet(root):
    """Two one-pixel RGBA frames and a private PNG label, without external dependencies."""
    def chunk(kind, data):
        return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))

    folder = root / 'pets' / 'standby'
    folder.mkdir(parents=True)
    atlas = (b'\x89PNG\r\n\x1a\n'
             + chunk(b'IHDR', struct.pack('>IIBBBBB', 2, 1, 8, 6, 0, 0, 0))
             + chunk(b'tEXt', b'Comment\0PrivatePet')
             + chunk(b'IDAT', zlib.compress(bytes([0, 220, 50, 10, 255, 20, 140, 220, 128])))
             + chunk(b'IEND', b''))
    (folder / 'atlas.png').write_bytes(atlas)
    (folder / 'manifest.json').write_text(json.dumps({
        'frame_width': 1, 'frame_height': 1, 'columns': 2, 'frames': 2, 'frame_ms': 125,
        'name': 'PrivatePet',
    }))


def check_local_dots(request):
    path = '/v1/frame?size=480&task=0'
    local = {'X-Agent-Local-Dots': '1'}
    assert request(path, False, headers=local)[0] == 401

    # Legacy clients need fully rendered pixels, even after a local-render client connects.
    code, legacy, full_png = request(path)
    assert code == 200 and full_png.startswith(b'\x89PNG\r\n\x1a\n')
    old = json.loads(legacy['X-Agent-Slots'])
    assert old['v'] == 1 and 'local_dots' not in old and 'dots' not in old['slots'][0]
    code, headers, base_png = request(path, headers={**local, 'If-None-Match': legacy['ETag']})
    assert code == 200 and base_png != full_png and headers['ETag'] != legacy['ETag']
    assert struct.unpack('>II', base_png[16:24]) == (480, 480)
    meta = json.loads(headers['X-Agent-Slots'])
    assert meta['v'] == 1 and meta['local_dots'] is True and meta['size'] == 480
    slot, = meta['slots']
    assert slot['state'] == 'working' and slot['id'] == old['slots'][0]['id']
    assert slot['content_id'] == old['slots'][0]['content_id']
    dots = slot['dots']
    assert dots['pattern'] == 'thinking'
    assert dots['fg'] == [18, 58, 188] and dots['bg'] == [14, 16, 15]
    assert (dots['x'], dots['y'], dots['size']) == (304, 208, 128)
    assert 'demo-eink-task' not in headers['X-Agent-Slots']
    code, cached, body = request(path, headers={**local, 'If-None-Match': headers['ETag']})
    assert code == 304 and not body and cached['ETag'] == headers['ETag']
    assert json.loads(cached['X-Agent-Slots']) == meta
    for capability in ({}, {'X-Agent-Local-Dots': '2'}):
        code, restored, body = request(path, headers={**capability, 'If-None-Match': headers['ETag']})
        assert code == 200 and body == full_png and json.loads(restored['X-Agent-Slots']) == old

    # The foreground task, detail pages and idle scenes must agree on who owns the pixels.
    for query, state in [('task=1', 'done'), ('task=2', 'working'), ('theme=clock', 'idle')]:
        path = '/v1/frame?size=240&' + query
        code, _, full_png = request(path)
        assert code == 200
        code, headers, body = request(path, headers=local)
        assert code == 200 and body == full_png, query
        meta = json.loads(headers['X-Agent-Slots'])
        slot, = meta['slots']
        assert meta['local_dots'] is True and slot['state'] == state and 'dots' not in slot, query


def check_local_animations(request, root):
    dots = {'X-Agent-Local-Dots': '1'}
    local = {**dots, 'X-Agent-Local-Animations': '1'}
    private = ('PrivateTitle', 'PrivateDetail', 'PrivateCity', 'PrivatePet',
               'demo-eink-task', 'demo-detail', 'demo-step-2', 'must-not-leave-host')

    def frame(query, expected):
        path = '/v1/frame?size=240&' + query
        code, old, full = request(path, headers=dots)
        assert code == 200
        legacy = json.loads(old['X-Agent-Slots'])
        previous, = legacy['slots']
        assert 'local_animations' not in legacy and not {'text', 'sky', 'pet'}.intersection(previous)
        code, headers, base = request(path, headers=local)
        assert code == 200 and base.startswith(b'\x89PNG\r\n\x1a\n')
        assert set(local).issubset(key.strip() for key in headers['Vary'].split(','))
        meta = json.loads(headers['X-Agent-Slots'])
        assert meta['v'] == 1 and meta['local_dots'] is True and meta['local_animations'] is True
        assert not any(value in json.dumps(meta, ensure_ascii=False) for value in private)
        slot, = meta['slots']
        assert not slot.get('animated') and slot['id'] == previous['id']
        assert {'text', 'sky', 'pet', 'dots'}.intersection(slot) == expected, query
        if expected.intersection({'sky', 'pet'}):
            assert previous['animated'] is True and base != full
        code, again, body = request(path, headers={**local, 'If-None-Match': headers['ETag']})
        assert code == 304 and not body and again['ETag'] == headers['ETag']
        assert json.loads(again['X-Agent-Slots']) == meta
        return slot

    title = frame('task=0', {'text', 'dots'})['text']
    detail = frame('task=2', {'text'})['text']
    assert title['id'] != detail['id']
    for text in (title, detail):
        assert text['lines'] and text['fg'] == [18, 58, 188]
        for top, bottom, *stops in text['lines']:
            assert 0 <= top < bottom <= 240
            assert len(stops) >= 2 and stops == sorted(stops) and 0 <= stops[0] < stops[-1] <= 240
    sky = frame('theme=sky', {'sky'})['sky']
    assert sky['kind'] == 'rain' and sky['clouds'] > 0
    pet = frame('theme=pet', {'pet'})['pet']
    assert pet == {'id': pet['id'], 'frame_width': 1, 'frame_height': 1,
                   'columns': 2, 'frames': 2, 'frame_ms': 125}
    path = '/v1/pet/' + pet['id']
    assert request(path, False)[0] == 401
    assert request(path, method='POST')[0] == 405
    for invalid in ('../standby', 'atlas.png', 'z' * 64, '0' * 64, pet['id'] + '?v=1'):
        assert request('/v1/pet/' + invalid)[0] == 404
    code, headers, png = request(path)
    assert code == 200 and headers['Content-Type'] == 'image/png'
    assert png.startswith(b'\x89PNG\r\n\x1a\n') and struct.unpack('>II', png[16:24]) == (2, 1)
    assert sha256(png).hexdigest() == pet['id'] and b'PrivatePet' not in png
    condition = {'If-None-Match': headers['ETag']}
    code, cached, body = request(path, headers=condition)
    assert code == 304 and not body and cached['ETag'] == headers['ETag']
    # Losing the selected atlas invalidates even a previously cached sheet.
    (root / 'pets' / 'standby' / 'atlas.png').rename(root / 'removed.png')
    assert request(path, headers=condition)[0] == 404
    assert frame('theme=pet', {'sky'})['sky'] == sky


def main():
    repo = Path(__file__).resolve().parents[1]
    binary = Path(os.environ.get('AGENT_SCREEN_BACKEND') or os.environ.get('AGENT_SCREEN_BRIDGE')
                  or (Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/agent-screen-rust-target')) / 'debug/agent-screen'))
    with tempfile.TemporaryDirectory(prefix='agent-screen-android-check-') as directory:
        root = Path(directory)
        for name in ('fonts', 'icons', 'visuals'):
            (root / name).symlink_to(repo / name, target_is_directory=True)
        write_pet(root)
        fixture = json.loads((repo / 'examples/render-demo.json').read_text())
        fixture['view']['payload'] = {'private': 'must-not-leave-host'}
        fixture['view']['weather'] = {'enabled': True, 'usable': True, 'city': {'name': 'PrivateCity'},
                                      'current': {'weather_code': 63, 'temperature_c': 18}}
        fixture['settings'].update(animation=True, dot_pattern='thinking',
                                   color_mode='custom', custom_color='#123ABC')
        pages = fixture['view']['pages']
        pages[0].update(title='PrivateTitle', detail='PrivateDetail')
        pages.extend([dict(pages[0], session_id='demo-done', state='done'),
                      dict(pages[0], session_id='demo-detail', detail_page=1)])
        (root / 'fixture.json').write_text(json.dumps(fixture))
        process = subprocess.Popen([str(binary), 'android-bridge', '--root', str(root), '--bind', '127.0.0.1:0',
                                    '--token-file', str(root / 'token'), '--fixture', str(root / 'fixture.json')],
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            if not select.select([process.stdout], [], [], 10)[0]:
                raise RuntimeError('Bridge startup timed out')
            line = process.stdout.readline()
            if not line:
                raise RuntimeError('Bridge failed to start: ' + process.stderr.read(1000))
            address = json.loads(line)['address']
            token = (root / 'token').read_text().strip()

            def request(path, authenticated=True, method='GET', headers=None, body=None):
                connection = http.client.HTTPConnection(address, timeout=10)
                fields = dict(headers or {})
                if authenticated:
                    fields['Authorization'] = 'Bearer ' + token
                try:
                    connection.request(method, path, body=body, headers=fields)
                    response = connection.getresponse()
                    return response.status, dict(response.getheaders()), response.read()
                finally:
                    connection.close()

            assert request('/health', False)[0] == 200
            assert request('/v1/status', False)[0] == 401
            code, headers, body = request('/v1/status')
            assert code == 200 and b'must-not-leave-host' not in body
            assert json.loads(body)['fixture'] is True
            assert request('/v1/settings', False)[0] == 401
            code, _, body = request('/v1/settings')
            assert code == 200 and json.loads(body)['settings']['idle_theme'] == 'clock'
            assert request('/v1/settings', False, 'POST', {'Content-Type': 'application/json'}, '{}')[0] == 401
            assert request('/v1/settings', True, 'POST', {'Content-Type': 'application/json'}, '{"android_orientation":"landscape"}')[0] == 403
            assert request('/v1/frame?theme=unknown')[0] == 400
            assert request('/v1/frame?size=239')[0] == 400
            assert request('/v1/frame?size=1441')[0] == 400
            assert request('/v1/frame', method='POST')[0] == 405
            for theme in ('auto', 'clock', 'system', 'sky', 'pet'):
                path = '/v1/frame?theme=' + theme
                code, headers, body = request(path)
                assert code == 200 and body.startswith(b'\x89PNG\r\n\x1a\n'), theme
                assert struct.unpack('>II', body[16:24]) == (720, 720), theme
                assert headers['X-Agent-Source-Fresh'] == 'true'
                code, again, body = request(path, headers={'If-None-Match': headers['ETag']})
                assert code == 304 and body == b'' and again['ETag'] == headers['ETag'], theme
                assert again['X-Agent-Source-Fresh'] == 'true'
            check_local_dots(request)
            check_local_animations(request, root)
            assert not (root / 'runtime').exists(), 'Fixture must never collect real sessions'
            print('PASS: authentication, settings read/fixture write protection, private fields, five themes, '
                  'local dots, text, sky, pet sheet, legacy PNG, ETag/304, fixture isolation')
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == '__main__':
    main()
