#!/usr/bin/env python3
"""Register Agent Screen's synchronous Claude permission hook; never invoke it."""

import argparse
import copy
import datetime
import json
import os
from pathlib import Path
import shlex
import sys
import tempfile


DEFAULT_ROOT = Path.home() / "Library/Application Support/Agent Screen"
DEFAULT_SETTINGS = Path.home() / ".claude/settings.json"
MAX_SETTINGS = 4 * 1024 * 1024


class ConfigurationError(Exception):
    """Messages must not include existing settings or hook commands."""


def hook_command(root):
    root = Path(root).expanduser().absolute()
    return "{} approval-hook --root {}".format(
        shlex.quote(str(root / "agent-screen")), shlex.quote(str(root)))


def legacy_hook_command(root):
    root = Path(root).expanduser().absolute()
    return "{} --root {}".format(
        shlex.quote(str(root / "agent-screen-approval-hook")), shlex.quote(str(root)))


def read_settings(path):
    if path.is_symlink():
        raise ConfigurationError("Refusing to replace symlinked Claude settings")
    try:
        with path.open("rb") as stream:
            original = stream.read(MAX_SETTINGS + 1)
    except FileNotFoundError:
        return None, {}
    if len(original) > MAX_SETTINGS:
        raise ConfigurationError("Claude settings exceed the size limit")
    try:
        value = json.loads(original)
    except (ValueError, UnicodeDecodeError):
        raise ConfigurationError("Claude settings are not valid JSON") from None
    if not isinstance(value, dict) or not isinstance(value.get("hooks", {}), dict):
        raise ConfigurationError("Claude settings must contain a hooks object")
    entries = value.get("hooks", {}).get("PermissionRequest", [])
    if not isinstance(entries, list) or any(
        not isinstance(entry, dict)
        or not isinstance(entry.get("hooks"), list)
        or any(not isinstance(hook, dict) for hook in entry["hooks"])
        for entry in entries
    ):
        raise ConfigurationError("Claude PermissionRequest hooks have an invalid structure")
    return original, value


def owned(hook, command):
    return hook.get("type") == "command" and hook.get("command") == command


def registered(value, command):
    for entry in value.get("hooks", {}).get("PermissionRequest", []):
        if entry.get("matcher", "") != "":
            continue
        for hook in entry["hooks"]:
            if (owned(hook, command) and hook.get("timeout") == 120
                    and not hook.get("async", False)):
                return True
    return False


def update(value, command, legacy_command, install):
    updated = copy.deepcopy(value)
    entries = updated.get("hooks", {}).get("PermissionRequest", [])
    retained = []
    for entry in entries:
        remaining = [hook for hook in entry["hooks"]
                     if not owned(hook, command) and not owned(hook, legacy_command)]
        if len(remaining) == len(entry["hooks"]):
            retained.append(entry)
        elif remaining:
            entry["hooks"] = remaining
            retained.append(entry)
    if install:
        retained.append({"matcher": "", "hooks": [{
            "type": "command", "command": command, "timeout": 120,
        }]})
    if retained or entries or install:
        updated.setdefault("hooks", {})["PermissionRequest"] = retained
    return updated


def backup_settings(settings, original):
    directory = settings.parent / "agent-screen-approval-hook-backups"
    if directory.is_symlink():
        raise ConfigurationError("Refusing to use a symlinked backup directory")
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    directory.chmod(0o700)
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%S")
    descriptor, name = tempfile.mkstemp(prefix="settings-" + stamp + "-", suffix=".json", dir=directory)
    with os.fdopen(descriptor, "wb") as stream:
        stream.write(original)
        stream.flush()
        os.fsync(stream.fileno())
    return str(Path(name).absolute())


def configure(action, settings=DEFAULT_SETTINGS, root=DEFAULT_ROOT):
    if action not in ("check", "install", "remove"):
        raise ConfigurationError("Unknown hook action")
    settings = Path(settings).expanduser().absolute()
    root = Path(root).expanduser().absolute()
    command = hook_command(root)
    original, current = read_settings(settings)
    if action == "check":
        return {"ok": True, "registered": registered(current, command)}
    if action == "install":
        binary = root / "agent-screen"
        if not binary.is_file() or not os.access(binary, os.X_OK):
            raise ConfigurationError("Install the executable agent-screen first")
    updated = update(current, command, legacy_hook_command(root), action == "install")
    result = {"ok": True, "changed": updated != current,
              "registered": registered(updated, command), "backup": None}
    if updated == current:
        return result
    settings.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    descriptor, temporary = tempfile.mkstemp(prefix=".agent-screen-approval-", dir=settings.parent)
    try:
        with os.fdopen(descriptor, "wb") as stream:
            stream.write((json.dumps(updated, ensure_ascii=False, indent=2) + "\n").encode("utf-8"))
            stream.flush()
            os.fsync(stream.fileno())
        # Claude and other installers do not share a lock; detect intervening edits.
        if read_settings(settings)[0] != original:
            raise ConfigurationError("Claude settings changed during preparation; retry")
        if original is not None:
            result["backup"] = backup_settings(settings, original)
        if read_settings(settings)[0] != original:
            raise ConfigurationError("Claude settings changed during backup; retry")
        os.replace(temporary, settings)
    finally:
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description="Manage Agent Screen's Claude permission hook")
    actions = parser.add_mutually_exclusive_group(required=True)
    for action in ("check", "install", "remove"):
        actions.add_argument("--" + action, dest="action", action="store_const", const=action)
    parser.add_argument("--settings", type=Path, default=DEFAULT_SETTINGS)
    parser.add_argument("--root", type=Path, default=DEFAULT_ROOT)
    args = parser.parse_args(argv)
    try:
        result = configure(args.action, args.settings, args.root)
    except ConfigurationError as error:
        result = {"ok": False, "error": str(error)}
    except OSError:
        result = {"ok": False, "error": "Could not read or atomically update Claude settings"}
    print(json.dumps(result, ensure_ascii=False))
    return 0 if result["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
