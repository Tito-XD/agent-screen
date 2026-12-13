#!/usr/bin/env python3
"""Exercise the Android HTTP protocol with synthetic data and isolated state."""
import http.client
import json
import os
from pathlib import Path
import select
import struct
import subprocess
import tempfile


def main():
    repo = Path(__file__).resolve().parents[1]
    binary = Path(os.environ.get('AGENT_SCREEN_BACKEND') or os.environ.get('AGENT_SCREEN_BRIDGE')
                  or (Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/agent-screen-rust-target')) / 'debug/agent-screen'))
    with tempfile.TemporaryDirectory(prefix='agent-screen-android-check-') as directory:
        root = Path(directory)
        for name in ('fonts', 'icons', 'visuals'):
            (root / name).symlink_to(repo / name, target_is_directory=True)
        fixture = json.loads((repo / 'examples/render-demo.json').read_text())
        fixture['view']['payload'] = {'private': 'must-not-leave-host'}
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
            assert not (root / 'runtime').exists(), 'Fixture must never collect real sessions'
            print('PASS: authentication, settings read/fixture write protection, private fields, five themes, ETag/304, fixture isolation')
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == '__main__':
    main()
