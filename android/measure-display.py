#!/usr/bin/env python3
"""Read-only RG Rotate frame sampling. No screenshots, forwarding or settings writes."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import time

PACKAGE = "cafe.tito.agentscreen"
LOCAL_ADB = Path(__file__).resolve().parent / ".local/platform-tools/adb"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=12)
    args = parser.parse_args()
    if not 4 <= args.seconds <= 300:
        parser.error("Use a sample between 4 and 300 seconds")
    adb = os.environ.get("ADB") or (str(LOCAL_ADB) if LOCAL_ADB.is_file() else "adb")

    def read(*command):
        return subprocess.check_output([adb, "-d", *command], text=True, timeout=10)

    def sample():
        data = json.loads(read("exec-out", "run-as", PACKAGE, "cat", "files/display-status.json"))
        if not all(data.get(k) for k in ("resumed", "connected", "source_fresh", "local_animation_mode")):
            raise SystemExit("Open Agent Screen and wait for a live local animation connection")
        stats = read("shell", "dumpsys", "gfxinfo", PACKAGE)
        timestamp = time.monotonic()
        for key in ("Total frames rendered", "Janky frames"):
            value = re.search(r"^\s*" + key + r":\s*(\d+)", stats, re.MULTILINE)
            if not value:
                raise SystemExit("Android frame counters unavailable")
            data[key] = int(value[1])
        return timestamp, data

    start, first = sample()
    time.sleep(args.seconds)
    end, last = sample()

    def delta(key):
        value = last[key] - first[key]
        if value < 0:
            raise SystemExit("Counters reset during sample")
        return value

    seconds = delta("updated_at") / 1000
    fields = ("transport", "settings_layout", "target_fps", "frame_width", "streaming_tiles",
              "local_dot_tiles", "local_sky_tiles", "local_pet_tiles", "local_text_tiles")
    if seconds <= 0 or any(first[k] != last[k] for k in fields):
        raise SystemExit("Scene changed or diagnostics stopped. Retry with a stable scene")
    result = {k: last[k] for k in fields}
    result.update(android_seconds=round(end - start, 3), app_seconds=seconds,
                  android_fps=round(delta("Total frames rendered") / (end - start), 2),
                  janky_frames=delta("Janky frames"), pet_downloads=delta("pet_downloads"))
    for k in ("network_polls", "received_frames", "local_dot_draws", "local_sky_draws",
              "local_pet_draws", "local_pet_changes"):
        result[k + "_per_second"] = round(delta(k) / seconds, 2)
    text_ms = delta("local_text_ms")
    result["text_active_ms"] = text_ms
    result["text_fps"] = round(delta("local_text_draws") * 1000 / text_ms, 2) if text_ms else None
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
