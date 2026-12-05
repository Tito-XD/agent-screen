#!/usr/bin/env python3
"""Compatibility entry point for the managed small-screen background service."""
import argparse
import json
from pathlib import Path
import subprocess

from display_services import WORKER_ROOT

ROOT = Path(__file__).resolve().parent
RUNTIME = ROOT / "runtime"
SCRIPT = str(WORKER_ROOT / "screen.py")


def is_bridge(pid):
    try:
        command = subprocess.check_output(["/bin/ps", "-p", str(pid), "-o", "command="], text=True).strip()
        return SCRIPT in command and " run" in command
    except (OSError, ValueError, subprocess.CalledProcessError):
        return False


def current_pid():
    try:
        pid = int((RUNTIME / "bridge.pid").read_text())
        if is_bridge(pid):
            return pid
    except (OSError, ValueError):
        pass
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["start", "stop", "status"])
    args = parser.parse_args()
    RUNTIME.mkdir(exist_ok=True)
    if args.action == "status":
        pid = current_pid()
        path = RUNTIME / "status.json"
        state = json.loads(path.read_text()) if path.exists() else {}
        state["running"], state["pid"] = pid is not None, pid
        print(json.dumps(state, ensure_ascii=False, indent=2))
        return
    from display_services import start, stop
    result = start("smalltv") if args.action == "start" else stop("smalltv")
    print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
