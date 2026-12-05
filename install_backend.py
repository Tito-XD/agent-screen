#!/usr/bin/env python3
"""Install Agent Screen's Python backend outside a FileProvider workspace.

No services are stopped or started here. Installation requires both display
workers to be stopped, holds their locks, stages every copy before committing,
and leaves the original runtime/preview directories beside their new symlinks.
"""
from contextlib import ExitStack, contextmanager
import argparse
import errno
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
import time


SOURCE = Path(__file__).resolve().parent
DESTINATION = Path.home() / "Library" / "Application Support" / "Agent Screen"
ASSETS = ("fonts", "icons", "licenses", "visuals")
DATA = ("runtime", "previews")


class InstallError(RuntimeError):
    pass


def _roots(source=None, destination=None):
    source = Path(source or SOURCE).expanduser().resolve()
    destination = Path(destination or DESTINATION).expanduser().resolve()
    if not source.is_dir() or not (source / "screen.py").is_file() or not (source / "times_gate.py").is_file():
        raise InstallError("后台源码目录不完整")
    if source == destination or source in destination.parents or destination in source.parents:
        raise InstallError("安装目录必须独立于源码目录")
    if destination.exists() and not destination.is_dir():
        raise InstallError("安装目标不是目录")
    return source, destination


def _same_link(path, target):
    return path.is_symlink() and path.resolve() == target.resolve()


def plan(source=None, destination=None):
    """Describe an install without creating files, locks, directories or jobs."""
    source, destination = _roots(source, destination)
    python_files = sorted(path.name for path in source.glob("*.py")
                          if path.is_file() and not path.name.startswith("test_"))
    assets = [name for name in ASSETS if (source / name).is_dir()]
    data = {}
    for name in DATA:
        origin, target = source / name, destination / name
        if target.is_symlink() or (target.exists() and not target.is_dir()):
            raise InstallError("安装数据目录必须为普通目录：" + name)
        if origin.is_symlink() and not _same_link(origin, target):
            raise InstallError("源码数据目录已有其他链接：" + name)
        if origin.exists() and not origin.is_dir():
            raise InstallError("源码数据路径不是目录：" + name)
        data[name] = {"action": "keep-existing" if target.is_dir() else ("copy" if origin.is_dir() else "create"),
                      "source_link": "unchanged" if _same_link(origin, target) else "replace-with-backup"}
    return {"ok": True, "source_root": str(source), "backend_root": str(destination),
            "python_files": python_files, "python_file_count": len(python_files),
            "asset_directories": assets, "data": data,
            "needs_native_credentials": ((source / "firmware/credentials.local.json").is_file()
                                         and not (destination / "runtime/native-credentials.json").exists()),
            "requires_stopped_workers": True}


def _retry(function):
    for attempt in range(3):
        try:
            return function()
        except OSError as exc:
            if exc.errno not in (errno.EDEADLK, errno.EAGAIN) or attempt == 2:
                raise
            time.sleep(0.15 * (attempt + 1))


def _copy_file(source, destination):
    # Copy bytes, not FileProvider flags/xattrs or placeholder metadata.
    result = _retry(lambda: shutil.copyfile(source, destination))
    os.chmod(destination, stat.S_IMODE(Path(source).stat().st_mode))
    return result


def _copy_tree(source, destination):
    destination.mkdir(mode=0o700)
    for entry in _retry(lambda: list(source.iterdir())):
        target = destination / entry.name
        if entry.is_symlink():
            target.symlink_to(os.readlink(entry), target_is_directory=entry.is_dir())
        elif entry.is_dir():
            _copy_tree(entry, target)
        elif entry.is_file():
            _copy_file(entry, target)
        else:
            raise InstallError("后台目录含不支持的特殊文件：" + str(entry))
    os.chmod(destination, stat.S_IMODE(source.stat().st_mode))


def _remove(path):
    if path.is_symlink() or path.is_file():
        path.unlink()
    elif path.exists():
        shutil.rmtree(path)


def _active_pid(runtime, roots, script):
    pid_path = runtime / "bridge.pid"
    try:
        pid = int(_retry(pid_path.read_text))
    except (FileNotFoundError, ValueError):
        return None
    if pid <= 1:
        return None
    try:
        result = subprocess.run(["/bin/ps", "-p", str(pid), "-o", "command="],
                                capture_output=True, text=True, timeout=5)
    except (OSError, subprocess.TimeoutExpired):
        raise InstallError("无法确认显示后台是否已停止") from None
    if result.returncode:
        if result.returncode == 1 and not result.stderr.strip():
            return None
        raise InstallError("无法确认显示后台是否已停止")
    for root in roots:
        expected = re.escape(str(root / script))
        if re.search(r"(?:^|\s)" + expected + r"\s+run(?:\s|$)", result.stdout):
            return pid
    return None


@contextmanager
def _worker_locks(roots):
    with ExitStack() as stack:
        seen = set()
        for root in roots:
            for suffix, script in (("runtime", "screen.py"), ("runtime/times-gate", "times_gate.py")):
                runtime = root / suffix
                if not runtime.is_dir():
                    continue
                lock_path = runtime / "bridge.lock"
                stream = stack.enter_context(_retry(lambda: lock_path.open("a")))
                file_stat = os.fstat(stream.fileno())
                inode = (file_stat.st_dev, file_stat.st_ino)
                if inode not in seen:
                    try:
                        fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    except BlockingIOError:
                        raise InstallError("请先停止两块屏的后台，再安装") from None
                    seen.add(inode)
                if _active_pid(runtime, roots, script) is not None:
                    raise InstallError("显示后台仍在运行，请先停止")
        yield


def _replace_item(staged, target, rollback, undo):
    previous = None
    if target.exists() or target.is_symlink():
        previous = rollback / (str(len(undo)) + "-" + target.name)
        os.replace(target, previous)
    def restore():
        _remove(target)
        if previous is not None:
            os.replace(previous, target)
    undo.append(restore)
    os.replace(staged, target)


def _link_source(origin, target, undo):
    if _same_link(origin, target):
        return None
    backup = None
    original_mode = None
    if origin.exists() or origin.is_symlink():
        if not origin.is_symlink():
            original_mode = stat.S_IMODE(origin.stat().st_mode)
        backup = origin.with_name(origin.name + ".before-install-" + str(time.time_ns()))
        os.replace(origin, backup)
    temporary = origin.with_name(origin.name + ".link-install-" + str(time.time_ns()))
    def restore():
        _remove(origin)
        temporary.unlink(missing_ok=True)
        if backup is not None:
            os.replace(backup, origin)
            if original_mode is not None:
                os.chmod(origin, original_mode)
    undo.append(restore)
    if backup is not None and original_mode is not None:
        os.chmod(backup, 0o700)
    temporary.symlink_to(target, target_is_directory=True)
    os.replace(temporary, origin)
    return str(backup) if backup else None


def _write_metadata(path, value, undo):
    before = path.read_bytes() if path.exists() else None
    mode = path.stat().st_mode & 0o777 if path.exists() else None
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    def restore():
        if before is None:
            path.unlink(missing_ok=True)
        else:
            path.write_bytes(before)
            os.chmod(path, mode)
    undo.append(restore)
    temporary = path.with_name(path.name + ".install-tmp")
    try:
        fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as stream:
            json.dump(value, stream, ensure_ascii=False, indent=2)
        os.chmod(temporary, 0o600)
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def install(source=None, destination=None):
    source, destination = _roots(source, destination)
    review = plan(source, destination)
    undo, backups = [], []
    with _worker_locks((source, destination)):
        destination.parent.mkdir(parents=True, exist_ok=True)
        stage = Path(tempfile.mkdtemp(prefix=".agent-screen-install-", dir=destination.parent))
        try:
            for name in review["python_files"]:
                _copy_file(source / name, stage / name)
            for name in review["asset_directories"]:
                _copy_tree(source / name, stage / name)
            for name in DATA:
                if review["data"][name]["action"] == "copy":
                    _copy_tree(source / name, stage / name)
                elif review["data"][name]["action"] == "create":
                    (stage / name).mkdir(mode=0o700)
            if (stage / "runtime").exists():
                os.chmod(stage / "runtime", 0o700)
            # Only the native bridge's already-existing secret is migrated.
            # The full firmware project is intentionally excluded.
            credentials = None
            if review["needs_native_credentials"]:
                credentials = stage / "native-credentials.install"
                _copy_file(source / "firmware/credentials.local.json", credentials)
                os.chmod(credentials, 0o600)
            rollback = stage / ".rollback"
            rollback.mkdir()
            destination.mkdir(parents=True, exist_ok=True, mode=0o700)
            # Hold the new runtime's copied lock inodes before exposing them.
            with _worker_locks((stage,)):
                try:
                    for name in review["python_files"] + review["asset_directories"]:
                        _replace_item(stage / name, destination / name, rollback, undo)
                    for name in DATA:
                        if (stage / name).exists():
                            _replace_item(stage / name, destination / name, rollback, undo)
                    if credentials is not None:
                        target_secret = destination / "runtime/native-credentials.json"
                        if not target_secret.exists():
                            _replace_item(credentials, target_secret, rollback, undo)
                    _write_metadata(destination / "runtime/services/installation.json", {
                        "version": 1, "backend_root": str(destination), "source_root": str(source),
                    }, undo)
                    for name in DATA:
                        backup = _link_source(source / name, destination / name, undo)
                        if backup:
                            backups.append(backup)
                except Exception:
                    for restore in reversed(undo):
                        restore()
                    raise
        finally:
            shutil.rmtree(stage, ignore_errors=True)
    return {**review, "installed": True, "backups": backups}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--destination", type=Path)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    try:
        result = plan(args.source, args.destination) if args.dry_run else install(args.source, args.destination)
        print(json.dumps(result, ensure_ascii=False, indent=2))
    except Exception as exc:
        print(json.dumps({"ok": False, "error": str(exc)}, ensure_ascii=False))
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
