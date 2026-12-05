"""Per-display launchd management for Agent Screen, with no device I/O in status.

Only the controller writes LaunchAgent definitions. Workers run in the foreground
under launchd, retain their existing device locks, and keep credentials in their
existing private runtime files. Closing the app does not stop these services.
"""
from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import signal
import subprocess
import sys
import time


ROOT = Path(__file__).resolve().parent
RUNTIME = ROOT / "runtime"
SERVICE_RUNTIME = RUNTIME / "services"
LAUNCH_AGENTS = Path.home() / "Library" / "LaunchAgents"
LOG_DIRECTORY = Path.home() / "Library" / "Logs" / "Agent Screen"
WORKING_DIRECTORY = Path.home()
PYTHON = str(Path(sys.executable).resolve())
APP_IDENTIFIER = "cafe.tito.agent-screen.control"
DEVICES = {
    "smalltv": {"name": "小方屏", "script": "screen.py", "args": ["run", "--exclusive-album"],
                "runtime": "", "label": "cafe.tito.agent-screen.smalltv"},
    "times-gate": {"name": "Times Gate", "script": "times_gate.py", "args": ["run"],
                   "runtime": "times-gate", "label": "cafe.tito.agent-screen.times-gate"},
}


class ServiceError(RuntimeError):
    """A safe controller-facing lifecycle error; never include command payloads."""


def _device(device_id):
    try:
        return DEVICES[device_id]
    except (KeyError, TypeError):
        raise ValueError("未知显示设备") from None


def _runtime(device_id):
    return RUNTIME / _device(device_id)["runtime"]


def _target(device_id):
    return "gui/{}/{}".format(os.getuid(), _device(device_id)["label"])


def _login_path(device_id):
    return LAUNCH_AGENTS / (_device(device_id)["label"] + ".plist")


def _definition_path(device_id):
    return SERVICE_RUNTIME / (_device(device_id)["label"] + ".plist")


def _read_json(path):
    try:
        value = json.loads(path.read_text())
        return value if isinstance(value, dict) else {}
    except (OSError, ValueError):
        return {}


def _resolve_worker_root():
    value = _read_json(SERVICE_RUNTIME / "installation.json").get("backend_root")
    if isinstance(value, str) and Path(value).is_absolute():
        return Path(value)
    return ROOT


# Source-tree control remains usable after its runtime points at the installed
# backend. Workers themselves import this module from the installed root.
WORKER_ROOT = _resolve_worker_root()


def _preferences():
    value = _read_json(SERVICE_RUNTIME / "settings.json").get("devices", {})
    return value if isinstance(value, dict) else {}


def _preference(device_id):
    value = _preferences().get(device_id, {})
    return value if isinstance(value, dict) else {}


def _atomic_write(path, content, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    temporary = path.with_name(path.name + ".tmp")
    fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, mode)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(content)
        os.chmod(temporary, mode)
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def _save_preference(device_id, **values):
    devices = _preferences()
    current = devices.get(device_id, {})
    devices[device_id] = {**(current if isinstance(current, dict) else {}), **values}
    _atomic_write(SERVICE_RUNTIME / "settings.json",
                  json.dumps({"version": 1, "devices": devices}, indent=2).encode())


@contextmanager
def _control_lock():
    SERVICE_RUNTIME.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (SERVICE_RUNTIME / "control.lock").open("a") as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        yield


def _options(device_id, options=None):
    if options is None:
        return []
    if not isinstance(options, (list, tuple)) or any(not isinstance(x, str) for x in options):
        raise ValueError("后台启动选项无效")
    if device_id != "times-gate" and options:
        raise ValueError("小方屏不接受额外启动选项")
    flags, layout = set(), None
    index = 0
    while index < len(options):
        option = options[index]
        if option in ("--static", "--clock") and option not in flags:
            flags.add(option)
        elif option == "--layout" and layout is None and index + 1 < len(options):
            index += 1
            layout = options[index]
            if layout not in ("ribbon", "dashboard"):
                raise ValueError("显示布局无效")
        else:
            raise ValueError("后台启动选项无效")
        index += 1
    return [flag for flag in ("--static", "--clock") if flag in flags] + (["--layout", layout] if layout else [])


def definition(device_id, options=None):
    """A reviewable plist value; no tokens, account data or copied environment."""
    device = _device(device_id)
    return {
        "Label": device["label"],
        "ProgramArguments": [PYTHON, str(WORKER_ROOT / device["script"]), *device["args"], *_options(device_id, options)],
        # launchd opens these before exec; Documents is privacy-protected even
        # when the eventual Python worker can access the repository itself.
        "WorkingDirectory": str(WORKING_DIRECTORY),
        "RunAtLoad": True,
        "KeepAlive": True,
        "ThrottleInterval": 10,
        "ExitTimeOut": 60,
        "ProcessType": "Background",
        "Umask": 0o077,
        "AssociatedBundleIdentifiers": [APP_IDENTIFIER],
        "EnvironmentVariables": {"PYTHONUNBUFFERED": "1", "PYTHONDONTWRITEBYTECODE": "1",
                                 "PATH": "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin"},
        "StandardOutPath": str(LOG_DIRECTORY / (device_id + ".log")),
        "StandardErrorPath": str(LOG_DIRECTORY / (device_id + ".log")),
    }


def _write_definitions(device_id, autostart, options=None):
    _runtime(device_id).mkdir(parents=True, exist_ok=True)
    LOG_DIRECTORY.mkdir(parents=True, exist_ok=True, mode=0o700)
    content = plistlib.dumps(definition(device_id, options), sort_keys=False)
    _atomic_write(_definition_path(device_id), content)
    if autostart:
        # Preview overrides survive a worker crash, but login starts normally.
        _atomic_write(_login_path(device_id), plistlib.dumps(definition(device_id), sort_keys=False), 0o644)
    else:
        _login_path(device_id).unlink(missing_ok=True)


def _launchctl(*arguments, check=True):
    try:
        result = subprocess.run(["/bin/launchctl", *arguments], capture_output=True,
                                text=True, timeout=75 if arguments[0] == "bootout" else 15)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ServiceError("后台服务操作未完成（{}）".format(type(exc).__name__)) from None
    if check and result.returncode:
        raise ServiceError("后台服务{}失败（退出码{}）".format(arguments[0], result.returncode))
    return result


def _job(device_id):
    result = _launchctl("print", _target(device_id), check=False)
    if result.returncode:
        # launchctl's no-such-service return is the ordinary not-loaded state.
        if "Could not find service" in result.stderr or result.returncode == 113:
            return {"loaded": False, "pid": None, "state": "unloaded"}
        raise ServiceError("无法读取后台服务（退出码{}）".format(result.returncode))
    match = re.search(r"^\s*pid = (\d+)\s*$", result.stdout, re.MULTILINE)
    state = re.search(r"^\s*state = (.+)$", result.stdout, re.MULTILINE)
    path = re.search(r"^\s*path = (.+)$", result.stdout, re.MULTILINE)
    result_value = {"loaded": True, "pid": int(match.group(1)) if match else None,
            "state": state.group(1).strip() if state else "waiting",
            "path": path.group(1).strip() if path else None}
    for field, key in (("working directory", "WorkingDirectory"),
                       ("stdout path", "StandardOutPath"), ("stderr path", "StandardErrorPath")):
        value = re.search(r"^\s*" + field + r" = (.+)$", result.stdout, re.MULTILINE)
        if value:
            result_value[key] = value.group(1).strip()
    arguments = re.search(r"^\s*arguments = \{\n(.*?)^\s*\}", result.stdout, re.MULTILINE | re.DOTALL)
    if arguments:
        result_value["ProgramArguments"] = [line.strip() for line in arguments.group(1).splitlines() if line.strip()]
    return result_value


def _definition_digest(device_id, options):
    return hashlib.sha256(plistlib.dumps(definition(device_id, options), sort_keys=True)).hexdigest()


def _current_options(device_id, job, preference):
    return ([] if job.get("path") == str(_login_path(device_id))
            else preference.get("run_options", []))


def _job_matches(device_id, job, options, preference):
    expected = definition(device_id, options)
    visible_fields = ("WorkingDirectory", "StandardOutPath", "StandardErrorPath", "ProgramArguments")
    # Compare loaded values, not a plist file which may already be rewritten.
    if any(key in job and job[key] != expected[key] for key in visible_fields):
        return False
    digest_key = "login_definition" if job.get("path") == str(_login_path(device_id)) else "loaded_definition"
    return preference.get(digest_key) == _definition_digest(device_id, options)


def _process_matches(device_id, pid):
    if type(pid) is not int or pid <= 1:
        return False
    try:
        result = subprocess.run(["/bin/ps", "-p", str(pid), "-o", "command="],
                                capture_output=True, text=True, timeout=5)
    except (OSError, subprocess.TimeoutExpired):
        return False
    expected = re.escape(str(WORKER_ROOT / _device(device_id)["script"]))
    return result.returncode == 0 and re.search(r"(?:^|\s)" + expected + r"\s+run(?:\s|$)", result.stdout) is not None


def _current_pid(device_id):
    try:
        pid = int((_runtime(device_id) / "bridge.pid").read_text())
    except (OSError, ValueError):
        return None
    return pid if _process_matches(device_id, pid) else None


def _configured(device_id):
    return device_id == "smalltv" or (_runtime(device_id) / "config.json").is_file()


def _one_status(device_id):
    device = _device(device_id)
    preferences = _preference(device_id)
    persisted = _read_json(_runtime(device_id) / "status.json")
    job_error = None
    try:
        job = _job(device_id)
    except ServiceError as exc:
        job = {"loaded": False, "pid": None, "state": "unknown"}
        job_error = str(exc)
    pid = _current_pid(device_id)
    if pid is None and _process_matches(device_id, job["pid"]):
        pid = job["pid"]
    running = pid is not None
    stamp = persisted.get("checked_at")
    fresh = (running and persisted.get("pid") == pid and isinstance(stamp, (int, float))
             and 0 <= time.time() - stamp < 35)
    acknowledged = fresh and persisted.get("acknowledged" if device_id == "times-gate" else "delivered") is True
    error = job_error
    if fresh and persisted.get("error"):
        # Workers already redact transport errors. Do not copy arbitrary values.
        error = str(persisted["error"])[:240]
    configured = _configured(device_id)
    if not configured:
        state = "unconfigured"
    elif error:
        state = "error"
    elif acknowledged:
        state = "synced"
    elif running:
        state = "waiting"
    elif job["loaded"]:
        state = "restarting"
    else:
        state = "stopped"
    ip = (_read_json(_runtime(device_id) / "config.json").get("ip") if device_id == "times-gate"
          else _read_json(RUNTIME / "device-kind.json").get("ip", "192.168.31.151"))
    return {
        "id": device_id, "name": device["name"], "configured": configured,
        "managed": bool(preferences.get("managed") or job["loaded"] or _login_path(device_id).exists()),
        "loaded": job["loaded"], "running": running, "pid": pid,
        "autostart": _login_path(device_id).is_file(),
        "enabled": bool(job["loaded"] or preferences.get("enabled", False)),
        "auto_restart": job["loaded"], "acknowledged": bool(acknowledged),
        "status": state, "error": error, "ip": ip if isinstance(ip, str) else None,
        "checked_at": stamp if fresh else None,
        "preview": str(WORKER_ROOT / "runtime" / "times-gate" / "preview" / "strip.png") if device_id == "times-gate"
                   else str(WORKER_ROOT / "previews" / "current.png"),
        "log": str(LOG_DIRECTORY / (device_id + ".log")),
    }


def status(device_id=None):
    """Read local process and launchd state only; never contact a display."""
    if device_id is not None:
        return _one_status(device_id)
    return {key: _one_status(key) for key in DEVICES}


def _wait_stopped(device_id, pid, timeout=65):
    deadline = time.monotonic() + timeout
    while pid and _process_matches(device_id, pid):
        if time.monotonic() >= deadline:
            raise ServiceError(_device(device_id)["name"] + "仍在停止，未强制中断恢复")
        time.sleep(0.2)
    runtime = _runtime(device_id)
    runtime.mkdir(parents=True, exist_ok=True)
    with (runtime / "bridge.lock").open("a") as stream:
        while True:
            try:
                fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
                fcntl.flock(stream, fcntl.LOCK_UN)
                return
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise ServiceError(_device(device_id)["name"] + "仍被其他进程占用")
                time.sleep(0.2)


def _stop_worker(device_id):
    job = _job(device_id)
    pid = _current_pid(device_id)
    if pid is None and _process_matches(device_id, job["pid"]):
        pid = job["pid"]
    if job["loaded"]:
        result = _launchctl("bootout", _target(device_id), check=False)
        if result.returncode and _job(device_id)["loaded"]:
            raise ServiceError(_device(device_id)["name"] + "后台停止失败")
    elif pid is not None:
        # A detached predecessor is only signalled after validating its command.
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
    _wait_stopped(device_id, pid)


def _restore_smalltv():
    # Preserve the previous launcher's repeatable stock-album recovery contract.
    # The native firmware path treats restore as a non-destructive stop.
    try:
        result = subprocess.run([PYTHON, str(WORKER_ROOT / "screen.py"), "restore"], cwd=str(WORKER_ROOT),
                                capture_output=True, text=True, timeout=90)
    except (OSError, subprocess.TimeoutExpired):
        raise ServiceError("小方屏停止后恢复未完成，请查看运行日志") from None
    if result.returncode:
        raise ServiceError("小方屏停止后恢复未完成，请查看运行日志")


def _start(device_id, options=None):
    device = _device(device_id)
    options = _options(device_id, options)
    if not _configured(device_id):
        raise ServiceError(device["name"] + "尚未配置")
    if not Path(PYTHON).is_file() or not (WORKER_ROOT / device["script"]).is_file():
        raise ServiceError(device["name"] + "后台程序不存在")
    preference = _preference(device_id)
    autostart = bool(preference.get("autostart", _login_path(device_id).is_file()))
    _write_definitions(device_id, autostart, options)
    _save_preference(device_id, managed=True, enabled=True, autostart=autostart)
    job = _job(device_id)
    current_options = _current_options(device_id, job, preference)
    if job["loaded"] and (current_options != options or not _job_matches(device_id, job, options, preference)):
        _stop_worker(device_id)
        job = _job(device_id)
    if not job["loaded"]:
        predecessor = _current_pid(device_id)
        _stop_worker(device_id)
        if predecessor is not None and device_id == "smalltv":
            _restore_smalltv()
        _launchctl("enable", _target(device_id))
        _launchctl("bootstrap", "gui/{}".format(os.getuid()), str(_definition_path(device_id)))
    else:
        # Without -k this is idempotent and never kills a healthy worker.
        _launchctl("kickstart", _target(device_id))
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        row = _one_status(device_id)
        if row["loaded"] and row["running"]:
            _save_preference(device_id, run_options=options,
                             loaded_definition=_definition_digest(device_id, options),
                             login_definition=_definition_digest(device_id, []))
            return row
        time.sleep(0.2)
    raise ServiceError(device["name"] + "后台尚未启动，请查看运行日志")


def start(device_id, options=None):
    _device(device_id)
    _options(device_id, options)
    with _control_lock():
        return _start(device_id, options)


def stop(device_id):
    _device(device_id)
    with _control_lock():
        _save_preference(device_id, managed=True, enabled=False)
        _stop_worker(device_id)
        if device_id == "smalltv":
            _restore_smalltv()
        return _one_status(device_id)


def set_autostart(device_id, enabled):
    _device(device_id)
    if type(enabled) is not bool:
        raise ValueError("登录启动设置必须是布尔值")
    with _control_lock():
        preference = _preference(device_id)
        job = _job(device_id)
        options = _current_options(device_id, job, preference)
        _write_definitions(device_id, enabled, options)
        if enabled:
            _launchctl("enable", _target(device_id))
        _save_preference(device_id, managed=True, autostart=enabled)
        if job["loaded"] and not _job_matches(device_id, job, options, preference):
            return _start(device_id, options)
        return _one_status(device_id)


def _all(action):
    errors = []
    for device_id in DEVICES:
        if not _configured(device_id):
            continue
        try:
            action(device_id)
        except Exception as exc:
            errors.append("{}：{}".format(_device(device_id)["name"], exc))
    if errors:
        raise ServiceError("；".join(errors))
    return status()


def start_all():
    return _all(start)


def stop_all():
    return _all(stop)
