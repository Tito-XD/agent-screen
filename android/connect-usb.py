#!/usr/bin/env python3
"""Pair the Android viewer over adb without printing its private token."""
import argparse
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import subprocess


def bridge_ready(port, token):
    # Always connect directly to this Mac. Environment proxies and HTTP
    # redirects must never forward a local pairing credential elsewhere.
    connection = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
    try:
        connection.request('GET', '/v1/status', headers={'Authorization': 'Bearer ' + token})
        return connection.getresponse().status == 200
    finally:
        connection.close()


def main(argv=None):
    root = Path(__file__).resolve().parent
    sdk = Path(os.environ.get('ANDROID_SDK_ROOT') or os.environ.get('ANDROID_HOME') or Path.home() / 'Library/Android/sdk')
    candidates = [root / '.local/platform-tools/adb', sdk / 'platform-tools/adb', Path('/Applications/Genymotion.app/Contents/MacOS/tools/adb')]
    default_adb = os.environ.get('ADB') or shutil.which('adb') or next((str(path) for path in candidates if path.is_file()), 'adb')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', help='Required when multiple Android devices are attached')
    parser.add_argument('--adb', default=default_adb)
    parser.add_argument('--port', type=int, default=18404)
    parser.add_argument('--token-file', type=Path, default=root / '.local/bridge-token')
    parser.add_argument('--package', default='cafe.tito.agentscreen', help='Android display package to pair')
    parser.add_argument('--install', action='store_true', help='Install or update the built APK, preserving app data')
    parser.add_argument('--apk', type=Path, default=root / 'dist/agent-screen.apk')
    args = parser.parse_args(argv)
    if not 1024 <= args.port <= 65535:
        parser.error('port must be 1024–65535')
    if not re.fullmatch(r'[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+', args.package):
        parser.error('invalid Android package name')
    token = args.token_file.read_text().strip()
    if not re.fullmatch(r'[a-fA-F0-9]{32,128}', token):
        parser.error('invalid token file')
    endpoint = f'http://127.0.0.1:{args.port}'
    try:
        ready = bridge_ready(args.port, token)
    except (OSError, http.client.HTTPException):
        ready = False
    if not ready:
        parser.error('bridge not ready')
    devices = subprocess.check_output([args.adb, 'devices'], text=True)
    connected = [line.split()[0] for line in devices.splitlines()[1:] if len(line.split()) >= 2 and line.split()[1] == 'device']
    if args.serial:
        if args.serial not in connected:
            parser.error('selected device is not connected/authorized')
        serial = args.serial
    elif len(connected) == 1:
        serial = connected[0]
    else:
        parser.error('connect one authorized device or specify --serial')
    adb = [args.adb, '-s', serial]
    if args.install:
        subprocess.run(adb + ['install', '-r', str(args.apk)], check=True)
    subprocess.run(adb + ['reverse', f'tcp:{args.port}', f'tcp:{args.port}'], check=True, stdout=subprocess.DEVNULL)
    # The development APK accepts a one-use file in its private data directory.
    # Keep credentials off command lines, public storage, and Activity logs.
    subprocess.run(adb + ['shell', 'run-as', args.package, 'mkdir', '-p', 'files'], check=True)
    subprocess.run(adb + ['shell', 'run-as', args.package, 'sh', '-c', "'umask 077; cat > files/pairing.tmp && mv files/pairing.tmp files/pairing.json'"],
                   input=json.dumps({'endpoint': endpoint, 'token': token}), text=True,
                   check=True, stdout=subprocess.DEVNULL)
    result = subprocess.run(adb + ['shell', 'am', 'start', '-n', args.package + '/.MainActivity'], capture_output=True, text=True)
    if result.returncode or 'Error:' in result.stdout or 'Exception' in result.stderr:
        raise SystemExit('Android launch failed; inspect the device (pairing token omitted).')
    print(json.dumps({'ok': True, 'transport': 'adb-reverse', 'port': args.port}))


if __name__ == '__main__':
    main()
