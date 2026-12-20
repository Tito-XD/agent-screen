#!/usr/bin/env python3
"""Exercise Mac-managed Android pairing over loopback TLS with an isolated fixture."""
from contextlib import contextmanager
from hashlib import sha256
import http.client
import json
import os
from pathlib import Path
import secrets
import select
import ssl
import struct
import subprocess
import tempfile


REPO = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get('AGENT_SCREEN_BACKEND') or os.environ.get('AGENT_SCREEN_BRIDGE')
              or (Path(os.environ.get('CARGO_TARGET_DIR', '/tmp/agent-screen-rust-target')) / 'debug/agent-screen'))
LOOPBACK = '127.0.0.1:0'


def event(process, state=None):
    if not select.select([process.stdout], [], [], 10)[0]:
        raise RuntimeError('Timed out waiting for bridge event')
    line = process.stdout.readline()
    if not line:
        raise RuntimeError('Bridge stopped before expected event')
    data = json.loads(line)
    assert data['event'] == ('wireless' if state else 'listening')
    assert data.get('state') == state, f'Expected {state}, got {data.get("state")}'
    if data.get('address'):
        assert data['address'].startswith('127.0.0.1:') and data['address'] != LOOPBACK
    return data


def command(process, action, state, **fields):
    payload = {'command': 'wireless-' + action, **fields}
    process.stdin.write((json.dumps(payload) + '\n').encode())
    process.stdin.flush()
    return event(process, state)


@contextmanager
def bridge(root):
    args = [str(BINARY), 'android-bridge', '--managed', '--bind', LOOPBACK, '--root', str(root),
            '--fixture', str(REPO / 'examples/render-demo.json'), '--token-file', str(root / 'usb-token')]
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0) as process:
        try:
            yield process, event(process)['address']
            process.stdin.close()
            assert process.wait(timeout=5) == 0, 'Bridge should stop on control pipe EOF'
        finally:
            if process.poll() is None:
                process.kill()


def request(address, path, expected, *, auth=None, method='GET', tls=False, pin=None):
    if tls:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        connection = http.client.HTTPSConnection(address, timeout=10, context=context)
    else:
        connection = http.client.HTTPConnection(address, timeout=10)
    try:
        connection.connect()
        if tls:
            # Only the initial commitment is safe to send before pinning the certificate.
            fingerprint = sha256(connection.sock.getpeercert(binary_form=True)).digest()
            if pin is None:
                assert method == 'POST' and path == '/v1/pair' and auth.startswith('Pair ')
            else:
                assert secrets.compare_digest(pin, fingerprint), 'Bridge certificate changed'
        headers = {'Authorization': auth} if auth else {}
        connection.request(method, path, headers=headers)
        response = connection.getresponse()
        assert response.status == expected, f'{method} {path} expected {expected}, got {response.status}'
        return response.read(), fingerprint if tls else None
    finally:
        connection.close()


def begin_pairing(process):
    address = command(process, 'pair', 'pairing', address=LOOPBACK)['address']
    token = secrets.token_bytes(32)
    auth = 'Pair ' + sha256(token).hexdigest()
    body, pin = request(address, '/v1/pair', 200, method='POST', auth=auth, tls=True)
    salt = bytes.fromhex(json.loads(body)['salt'])
    assert len(salt) == 32
    secure = {'tls': True, 'pin': pin}
    request(address, '/v1/pair', 409, method='POST', auth='Pair ' + secrets.token_hex(32), **secure)
    request(address, '/v1/pair/confirm', 403, method='POST', auth='Pair ' + secrets.token_hex(32), **secure)
    request(address, '/v1/pair/confirm', 202, method='POST', auth='Pair ' + token.hex(), **secure)
    confirmation = event(process, 'confirm')
    digest = sha256(salt + token + pin).digest()
    assert confirmation['code'] == f'{int.from_bytes(digest[:4], "big") % 1000000:06d}'
    bearer = 'Bearer ' + token.hex()
    request(address, '/v1/pair', 202, auth=bearer, **secure)
    request(address, '/v1/status', 401, **secure)
    request(address, '/v1/status', 401, auth=bearer, **secure)
    return address, secure, bearer, confirmation['id']


def main():
    if not __debug__:
        raise RuntimeError('Run without -O to enable assertions')
    with tempfile.TemporaryDirectory(prefix='agent-screen-wireless-check-') as directory:
        root = Path(directory)
        for name in ('fonts', 'icons', 'visuals'):
            (root / name).symlink_to(REPO / name, target_is_directory=True)
        with bridge(root) as (process, usb):
            usb_auth = 'Bearer ' + (root / 'usb-token').read_text().strip()
            command(process, 'start', 'error', address=LOOPBACK)
            address, secure, withdrawn, old_id = begin_pairing(process)
            request(address, '/v1/pair', 200, method='DELETE', auth=withdrawn, **secure)
            event(process, 'pairing')
            request(address, '/v1/pair', 403, auth=withdrawn, **secure)
            command(process, 'cancel', 'off')
            address, secure, bearer, current_id = begin_pairing(process)
            assert current_id != old_id
            command(process, 'approve', 'error', id=old_id)
            request(address, '/v1/pair', 202, auth=bearer, **secure)
            assert command(process, 'approve', 'ready', id=current_id)['paired']
            for name in ('wireless-token', 'wireless-identity.json'):
                assert not (root / 'runtime/android' / name).stat().st_mode & 0o077
            request(address, '/v1/pair', 200, auth=bearer, **secure)
            request(address, '/v1/pair', 403, method='DELETE', auth=bearer, **secure)
            request(address, '/v1/status', 401, auth=usb_auth, **secure)
            request(usb, '/v1/status', 401, auth=bearer)
            request(usb, '/v1/status', 200, auth=usb_auth)
            frame, _ = request(address, '/v1/frame?size=720', 200, auth=bearer, **secure)
            assert frame.startswith(b'\x89PNG\r\n\x1a\n') and struct.unpack('>II', frame[16:24]) == (720, 720)

        with bridge(root) as (process, usb):
            address = command(process, 'start', 'ready', address=LOOPBACK)['address']
            request(address, '/v1/settings', 200, auth=bearer, **secure)
            assert command(process, 'pause', 'off')['paired']
            address = command(process, 'start', 'ready', address=LOOPBACK)['address']
            request(address, '/v1/pair', 403, method='POST', auth='Pair ' + secrets.token_hex(32), **secure)
            address, _, rejected, _ = begin_pairing(process)
            command(process, 'cancel', 'ready')
            request(address, '/v1/pair', 403, auth=rejected, **secure)
            request(address, '/v1/status', 200, auth=bearer, **secure)
            address, _, replacement, next_id = begin_pairing(process)
            command(process, 'approve', 'ready', id=next_id)
            request(address, '/v1/status', 401, auth=bearer, **secure)
            request(address, '/v1/status', 200, auth=replacement, **secure)
            command(process, 'stop', 'off')
            command(process, 'start', 'error', address=LOOPBACK)
            request(usb, '/v1/status', 200, auth=usb_auth)
        print('PASS: TLS pairing, code comparison, cancellation, stale approval, PNG, restart, revocation, independent USB')


if __name__ == '__main__':
    main()
