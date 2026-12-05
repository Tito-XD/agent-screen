"""Build the optional TCP_NODELAY candidate without altering prior artifacts."""
import configparser
import gzip
import hashlib
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parent
DIST = ROOT / "dist"
CORE = Path("/private/tmp/agent-screen-networkfix-platformio")
BUILD = Path("/private/tmp/agent-screen-networkfix-build")
LIBS = Path("/private/tmp/agent-screen-networkfix-libdeps")


def main():
    key = json.loads((ROOT / "credentials.local.json").read_text())["key"]
    if ('"' + key + '"') not in (ROOT / "src/auth_key.h").read_text():
        raise RuntimeError("Existing firmware key header does not match credentials")
    previous = {name: hashlib.sha256((DIST / name).read_bytes()).hexdigest()
                for name in ("manifest.json", "agent-screen-ultra.bin", "agent-screen-ultra.bin.gz",
                             "networkfix-manifest.json", "networkfix-ultra.bin", "networkfix-ultra.bin.gz",
                             "color-networkfix-manifest.json", "color-networkfix-ultra.bin", "color-networkfix-ultra.bin.gz",
                             "recovery-manifest.json", "recovery-ultra.bin", "recovery-ultra.bin.gz")}
    config = configparser.ConfigParser(interpolation=None)
    config.read(ROOT / "platformio.ini")
    config["platformio"].update(core_dir=str(CORE), build_dir=str(BUILD),
                               libdeps_dir=str(LIBS), default_envs="ultra_lowlatency")
    config["env:ultra"]["lib_ldf_mode"] = "chain+"
    target = DIST / "lowlatency-platformio.ini"
    with target.open("w") as stream:
        config.write(stream)
    pio = os.environ.get("AGENT_SCREEN_PIO", "/private/tmp/agent-screen-firmware-build-venv/bin/pio")
    subprocess.run([pio, "run", "--project-dir", str(ROOT), "--project-conf", str(target),
                    "-e", "ultra_lowlatency"], cwd=ROOT, check=True,
                   env={**os.environ, "PLATFORMIO_CORE_DIR": str(CORE)})
    raw = (BUILD / "ultra_lowlatency/firmware.bin").read_bytes()
    # Current deployed /update passes maxSketchSpace, making staging begin here.
    staging_start = ((360096 + 4095) & ~4095) + 4096
    if staging_start + ((len(raw) + 4095) & ~4095) > 0x100000:
        raise RuntimeError("Network repair OTA could touch the legacy filesystem")
    outputs = {"lowlatency-ultra.bin": raw,
               "lowlatency-ultra.bin.gz": gzip.compress(raw, compresslevel=9, mtime=0)}
    manifest = {"board": "geekmagic-ultra", "variant": "tcp-nodelay-bgr-network-listener-repair",
                "tcp_nodelay": True, "wifi_sleep": "WIFI_NONE_SLEEP",
                "color_order": "BGR", "inverted": True, "rgb565_byte_order": "big-endian",
                "filesystem_mounted": False, "flash_layout": "4m2m",
                "expected_current_raw_bytes": 360096, "ota_staging_start": staging_start,
                "ota_erased_end_exclusive": staging_start + ((len(raw) + 4095) & ~4095),
                "flashed": False, "files": {}}
    for name, data in outputs.items():
        path = DIST / name
        path.write_bytes(data)
        os.chmod(path, 0o600)
        manifest["files"][name] = {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    (DIST / "lowlatency-manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    for name, digest in previous.items():
        assert hashlib.sha256((DIST / name).read_bytes()).hexdigest() == digest
    print(json.dumps(manifest, indent=2))
    print("All prior deployed, recovery, network and color artifacts remain byte-identical")


if __name__ == "__main__":
    main()
