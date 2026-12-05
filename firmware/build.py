"""Build a locally provisioned Ultra image. This script never uploads firmware."""
import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import secrets
import shutil
import struct
import subprocess

from encode_frame import encode_frame
from generate_standby_font import generate as generate_standby_font


ROOT = Path(__file__).resolve().parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--environment", choices=("ultra", "ultra_lowlatency"),
                        default="ultra_lowlatency")
    parser.add_argument("--offline-image", type=Path,
                        help="Optional 240x240 offline PNG; otherwise reuse the bundled fallback")
    args = parser.parse_args()
    generate_standby_font()
    credentials_path = ROOT / "credentials.local.json"
    if credentials_path.exists():
        credentials = json.loads(credentials_path.read_text())
    else:
        credentials = {"key": secrets.token_hex(32)}
        fd = os.open(credentials_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, "w") as handle:
            json.dump(credentials, handle)
            handle.write("\n")
    key = credentials["key"]
    if len(key) != 64 or any(c not in "0123456789abcdef" for c in key):
        raise ValueError("Expected the existing 64-character lowercase hexadecimal key")
    os.chmod(credentials_path, 0o600)
    header = ROOT / "src/auth_key.h"
    fd = os.open(header, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as handle:
        handle.write('#pragma once\nstatic const char AUTH_KEY[] = "' + key + '";\n')
    os.chmod(header, 0o600)

    offline_image = args.offline_image or ROOT.parent / "previews/offline.png"
    offline_header = ROOT / "src/offline_frame.h"
    if args.offline_image is not None or offline_image.is_file():
        encoded = encode_frame(offline_image)[12:]
        words = struct.unpack(">" + "H" * (len(encoded) // 2), encoded)
        lines = [", ".join(str(w) for w in words[i:i + 16]) for i in range(0, len(words), 16)]
        offline_header.write_text(
            "#pragma once\n#include <Arduino.h>\n"
            "static const uint16_t OFFLINE_RLE[] PROGMEM = {\n" + ",\n".join(lines) +
            "\n};\nstatic constexpr size_t OFFLINE_WORDS = sizeof(OFFLINE_RLE) / sizeof(uint16_t);\n")
    elif not offline_header.is_file():
        raise FileNotFoundError("Missing bundled fallback; pass --offline-image path/to/240x240.png")
    pio = os.environ.get("AGENT_SCREEN_PIO") or shutil.which("pio")
    if not pio:
        candidate = Path("/private/tmp/agent-screen-firmware-build-venv/bin/pio")
        if candidate.exists():
            pio = str(candidate)
    if not pio:
        raise RuntimeError("Install PlatformIO in a virtual environment and set AGENT_SCREEN_PIO")
    subprocess.run([pio, "run", "-e", args.environment], cwd=ROOT, check=True)
    raw = (Path("/private/tmp/agent-screen-platformio-build") / args.environment / "firmware.bin").read_bytes()
    dist = ROOT / "dist"
    dist.mkdir(exist_ok=True, mode=0o700)
    os.chmod(dist, 0o700)
    outputs = {
        "agent-screen-ultra.bin": raw,
        "agent-screen-ultra.bin.gz": gzip.compress(raw, compresslevel=9, mtime=0),
    }
    manifest = {"board": "geekmagic-ultra", "protocol": "ASR2", "flashed": False,
                "environment": args.environment, "standby_timeout_ms": 60000,
                "transition_formats": ["ASW1", "ASW2", "ASW3"], "transition_max_bytes": 16384,
                "prepared_static_supported": True,
                "transition_duration_ms": 360, "transition_easing": "ease-out-cubic",
                "transition_exit": "device-shrink", "transition_exit_ms": 220,
                "device_shrink_supported": True, "device_shrink_max_bytes": 24576,
                "files": {}}
    for name, data in outputs.items():
        target = dist / name
        target.write_bytes(data)
        os.chmod(target, 0o600)
        manifest["files"][name] = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    (dist / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps(manifest, indent=2))


if __name__ == "__main__":
    main()
