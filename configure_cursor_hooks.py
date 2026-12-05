#!/usr/bin/python3
"""Install/remove Agent Screen's user-level Cursor observation hooks.

No hook is invoked here. Existing configuration and unrelated entries are
preserved; every changed existing file is backed up before atomic replacement.
"""

import argparse
import copy
import datetime
import hashlib
import json
import os
from pathlib import Path
import shlex
import sys
import tempfile

from cursor_hook import EVENTS


ROOT = Path(__file__).resolve().parent
DEFAULT_SCRIPT = ROOT / "cursor_hook.py"
DEFAULT_CONFIG = Path.home() / ".cursor" / "hooks.json"
DEFAULT_BACKUPS = ROOT / "runtime" / "cursor-hooks-backups"
MAX_CONFIG = 4 * 1024 * 1024


class ConfigurationError(Exception):
    """Safe error text only; never include configuration values."""


def hook_command(script=DEFAULT_SCRIPT, python="/usr/bin/python3"):
    script, interpreter = Path(script).expanduser().absolute(), Path(python).expanduser().absolute()
    return shlex.quote(str(interpreter)) + " " + shlex.quote(str(script))


def _dependencies(script, python):
    for path in (Path(python), Path(script)):
        if not path.is_file() or not os.access(str(path), os.X_OK):
            raise ConfigurationError("Python interpreter or observation script is missing or not executable")


def _read(path):
    if path.is_symlink():
        raise ConfigurationError("Refusing to replace a symlinked hooks configuration")
    try:
        with path.open("rb") as stream:
            data = stream.read(MAX_CONFIG + 1)
    except FileNotFoundError:
        return None, {"version": 1, "hooks": {}}
    if len(data) > MAX_CONFIG:
        raise ConfigurationError("Hooks configuration is too large")
    try:
        value = json.loads(data)
    except (ValueError, UnicodeDecodeError):
        raise ConfigurationError("Hooks configuration is not valid JSON") from None
    if not isinstance(value, dict) or isinstance(value.get("version"), bool) or value.get("version") != 1:
        raise ConfigurationError("Hooks configuration must be an object with version 1")
    hooks = value.get("hooks")
    if not isinstance(hooks, dict) or any(not isinstance(entries, list) or any(
            not isinstance(entry, dict) for entry in entries) for entries in hooks.values()):
        raise ConfigurationError("Hooks configuration must contain an object of hook-entry arrays")
    return data, value


def _backup(data, directory):
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ")
    digest = hashlib.sha256(data).hexdigest()[:12]
    descriptor, name = tempfile.mkstemp(prefix="hooks-" + stamp + "-" + digest + "-", suffix=".json", dir=str(directory))
    with os.fdopen(descriptor, "wb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())
    return Path(name)


def configure(action="install", config=DEFAULT_CONFIG, backup_dir=DEFAULT_BACKUPS,
              script=DEFAULT_SCRIPT, python="/usr/bin/python3", dry_run=False, timeout=3):
    """Return a safe change summary. ``dry-run`` previews installation by default."""
    if action == "dry-run":
        action, dry_run = "install", True
    if action not in ("install", "remove"):
        raise ConfigurationError("Action must be install, remove, or dry-run")
    config, backup_dir = Path(config).expanduser(), Path(backup_dir).expanduser()
    script, python = Path(script).expanduser().absolute(), Path(python).expanduser().absolute()
    deployed_script = config.parent / "agent-screen" / "cursor_hook.py"
    if isinstance(timeout, bool) or not isinstance(timeout, int) or not 1 <= timeout <= 60:
        raise ConfigurationError("Hook timeout must be an integer from 1 to 60 seconds")
    if action == "install":
        _dependencies(script, python)
    command = hook_command(deployed_script, python)
    # Exact legacy workspace command is also ours; this migrates existing
    # installs without touching similarly named third-party hooks.
    owned_commands = {command, hook_command(script, python)}
    original, current = _read(config)
    updated = copy.deepcopy(current)
    hooks = updated["hooks"]
    # Match the exact command only. Never remove another hook based on its
    # filename, prefix, or event; old registrations on other events are ours too.
    for event, entries in hooks.items():
        hooks[event] = [entry for entry in entries if entry.get("command") not in owned_commands]
    if action == "install":
        for event in sorted(EVENTS):
            hooks.setdefault(event, []).append({"command": command, "timeout": timeout, "failClosed": False})
    changed = current != updated or (original is None and action == "install")
    script_data = script.read_bytes() if action == "install" else None
    helper_changed = action == "install" and (not deployed_script.exists() or
        deployed_script.read_bytes() != script_data or not os.access(str(deployed_script), os.X_OK))
    result = {"ok": True, "action": action, "dry_run": bool(dry_run), "changed": changed,
              "event_count": len(EVENTS) if action == "install" else 0,
              "config": str(config), "backup": None, "helper_changed": helper_changed,
              "helper": str(deployed_script), "events_dir": str(deployed_script.parent / "events")}
    if dry_run:
        return result
    if helper_changed:
        deployed_script.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        descriptor, helper_temp = tempfile.mkstemp(prefix=".cursor-hook-", dir=str(deployed_script.parent))
        try:
            with os.fdopen(descriptor, "wb") as stream:
                stream.write(script_data)
                stream.flush()
                os.fsync(stream.fileno())
            os.chmod(helper_temp, 0o700)
            os.replace(helper_temp, deployed_script)
        finally:
            if os.path.exists(helper_temp):
                os.unlink(helper_temp)
    if not changed:
        return result
    data = (json.dumps(updated, ensure_ascii=False, indent=2) + "\n").encode("utf-8")
    config.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    descriptor, name = tempfile.mkstemp(prefix=".agent-screen-hooks-", suffix=".tmp", dir=str(config.parent))
    try:
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        # Do not overwrite edits made while this plan was being prepared.
        latest, _ = _read(config)
        if latest != original:
            raise ConfigurationError("Hooks configuration changed during preparation; retry")
        if original is not None:
            result["backup"] = str(_backup(original, backup_dir))
        os.replace(name, str(config))
    finally:
        try:
            os.unlink(name)
        except FileNotFoundError:
            pass
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description="Manage Agent Screen's Cursor observation hooks")
    parser.add_argument("action", choices=("install", "remove", "dry-run"))
    parser.add_argument("--dry-run", action="store_true", help="Preview install/remove without writing")
    parser.add_argument("--config", type=Path, default=DEFAULT_CONFIG)
    parser.add_argument("--backup-dir", type=Path, default=DEFAULT_BACKUPS)
    parser.add_argument("--script", type=Path, default=DEFAULT_SCRIPT)
    parser.add_argument("--python", default="/usr/bin/python3")
    parser.add_argument("--timeout", type=int, default=3)
    arguments = parser.parse_args(argv)
    try:
        result = configure(arguments.action, arguments.config, arguments.backup_dir,
                           arguments.script, arguments.python, arguments.dry_run, arguments.timeout)
    except ConfigurationError as error:
        print(json.dumps({"ok": False, "error": str(error)}))
        return 1
    except OSError:
        print(json.dumps({"ok": False, "error": "Could not read or atomically update hooks configuration"}))
        return 1
    print(json.dumps(result, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
