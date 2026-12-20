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
import time


COLOR_PACKAGE = 'cafe.tito.agentscreen'
INK_PACKAGE = COLOR_PACKAGE + '.ink'
COLOR_APK = 'agent-screen.apk'
INK_APK = 'agent-screen-ink.apk'


def prepare_ink(adb, installing):
    """BOOX can freeze an app immediately after installation, before am start."""
    vendor = subprocess.check_output(adb + ['shell', 'getprop', 'ro.product.manufacturer'], text=True)
    if vendor.strip().lower() not in ('onyx', 'boox'):
        return
    if installing:
        # BOOX's package-added receiver runs asynchronously.
        time.sleep(4)
    disabled = subprocess.check_output(
        adb + ['shell', 'pm', 'list', 'packages', '-d', INK_PACKAGE], text=True).splitlines()
    if 'package:' + INK_PACKAGE in disabled:
        subprocess.run(adb + ['shell', 'pm', 'enable', '--user', 'current', INK_PACKAGE],
                       check=True, stdout=subprocess.DEVNULL)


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
    parser.add_argument('--ink', action='store_true', help='Pair the separate e-ink app with the running Mac app')
    parser.add_argument('--token-file', type=Path, help='Override the Mac app token (ink) or development token (color)')
    parser.add_argument('--package', help='Android display package to pair')
    parser.add_argument('--install', action='store_true', help='Install or update the built APK, preserving app data')
    parser.add_argument('--apk', type=Path, help='Override the built APK to use with --install')
    args = parser.parse_args(argv)
    if not 1024 <= args.port <= 65535:
        parser.error('port must be 1024–65535')
    # Keep the install target, private run-as directory and launch component in
    # sync even when using the existing explicit --package / --apk options.
    ink = args.ink or args.package == INK_PACKAGE or (args.apk is not None and args.apk.name == INK_APK)
    package = args.package if args.package is not None else (INK_PACKAGE if ink else COLOR_PACKAGE)
    if not re.fullmatch(r'[A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+', package):
        parser.error('invalid Android package name')
    if ink and package != INK_PACKAGE:
        parser.error('ink requires --package ' + INK_PACKAGE)
    apk = args.apk or root / 'dist' / (INK_APK if ink else COLOR_APK)
    if apk.name == COLOR_APK and (ink or (args.install and package != COLOR_PACKAGE)):
        parser.error('the color APK does not match the selected package')
    # The ink manifest changes the application ID, not the Java class.
    component = package + '/' + (COLOR_PACKAGE if ink else '') + '.MainActivity'
    token_file = args.token_file or (
        Path.home() / 'Library/Application Support/Agent Screen/runtime/android/bridge-token'
        if ink else root / '.local/bridge-token')
    try:
        with token_file.open('rb') as stream:
            data = stream.read(513)
    except OSError:
        parser.error('cannot read bridge token; start Agent Screen or specify --token-file')
    if len(data) > 512 or not re.fullmatch(rb'[a-fA-F0-9]{32,128}', data.strip()):
        parser.error('invalid token file')
    token = data.strip().decode('ascii')
    endpoint = f'http://127.0.0.1:{args.port}'
    try:
        ready = bridge_ready(args.port, token)
    except (OSError, http.client.HTTPException):
        ready = False
    if not ready:
        parser.error('bridge not ready')
    devices = subprocess.check_output([args.adb, 'devices'], text=True)
    attached = [line.split()[:2] for line in devices.splitlines()[1:] if len(line.split()) >= 2]
    connected = [serial for serial, state in attached if state == 'device']
    if args.serial is not None:
        if connected.count(args.serial) != 1:
            parser.error('selected device is not connected/authorized')
        serial = args.serial
    elif len(connected) == 1 and (not ink or len(attached) == 1):
        # An offline ink reader must not silently select a different authorized handheld.
        serial = connected[0]
    else:
        parser.error('connect one authorized device or specify --serial')
    adb = [args.adb, '-s', serial]
    if args.install:
        subprocess.run(adb + ['install', '-r', str(apk)], check=True)
    if ink:
        prepare_ink(adb, args.install)
    subprocess.run(adb + ['reverse', f'tcp:{args.port}', f'tcp:{args.port}'], check=True, stdout=subprocess.DEVNULL)
    # The development APK accepts a one-use file in its private data directory.
    # Keep credentials off command lines, public storage, and Activity logs.
    subprocess.run(adb + ['shell', 'run-as', package, 'mkdir', '-p', 'files'], check=True)
    subprocess.run(adb + ['shell', 'run-as', package, 'sh', '-c', "'umask 077; cat > files/pairing.tmp && mv files/pairing.tmp files/pairing.json'"],
                   input=json.dumps({'endpoint': endpoint, 'token': token}), text=True,
                   check=True, stdout=subprocess.DEVNULL)
    result = subprocess.run(adb + ['shell', 'am', 'start', '-n', component], capture_output=True, text=True)
    if result.returncode or re.search(r'Error:|Error type \d+|Exception', result.stdout + result.stderr):
        raise SystemExit('Android launch failed; inspect the device (pairing token omitted).')
    print(json.dumps({'ok': True, 'transport': 'adb-reverse', 'port': args.port}))


if __name__ == '__main__':
    main()
