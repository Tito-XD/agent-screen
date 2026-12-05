"""Explicitly authorized Grok status polling; credentials stay in this process."""
import argparse
import fcntl
import http.client
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit

from grok_auth import SavedGrokAuth
from grok_status import DEFAULT_BASE_URL, MAX_RESPONSE_BYTES, GrokAuthorizationRequired, StatusClient

ROOT = Path(__file__).resolve().parent
RUNTIME = ROOT / "runtime"


def _atomic(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as stream:
        temporary = Path(stream.name)
        json.dump(value, stream, ensure_ascii=False)
    os.replace(temporary, path)


def consent(runtime=RUNTIME):
    try:
        value = json.loads((runtime / "grok-consent.json").read_text())
        return value.get("enabled") is True and value.get("origin") == DEFAULT_BASE_URL
    except (OSError, ValueError, AttributeError):
        return False


def transport(url, headers, body, timeout):
    origin = urlsplit(url)
    if "https://" + origin.netloc != DEFAULT_BASE_URL or origin.scheme != "https":
        raise ValueError("Untrusted Grok origin")
    connection = http.client.HTTPSConnection(origin.hostname, timeout=timeout)
    try:
        connection.request("POST", origin.path, body, dict(headers))
        response = connection.getresponse()
        data = response.read(MAX_RESPONSE_BYTES + 1)
        if len(data) > MAX_RESPONSE_BYTES:
            raise ValueError("Status response too large")
        return response.status, dict(response.getheaders()), data
    finally:
        connection.close()


def normalize(status, now):
    live = status.get("live", {})
    updated = live.get("updated_at_ms", 0) / 1000
    row = {"id": status["agent_id"], "state": "idle"}
    if updated > 0:
        row["updated_at"] = updated
    if "awaiting" in live:
        row["state"] = "question"
        since = live["awaiting"].get("since_ms", 0) / 1000
        if since > 0:
            row["updated_at"] = since
        return row
    running = (status.get("is_running") or live.get("is_running") or live.get("has_running_subagents")
               or live.get("is_composing_message") or live.get("is_retrying"))
    ttl = live.get("stale_after_ms", 0) / 1000 or 90
    if running and (updated <= 0 or 0 <= now - updated < ttl):
        row["state"] = "working"
        return row
    if running:
        row["state"] = "unknown"
        return row  # A stale running task must not reuse a prior turn's success.
    settled = live.get("last_turn_settlement", {})
    stamp = settled.get("settled_at_ms", 0) / 1000
    if 0 < stamp <= now and now - stamp <= 900:
        outcome = settled.get("outcome")
        if outcome in ("success", "error"):
            row.update(state="done" if outcome == "success" else "error",
                       updated_at=stamp, settled_at=stamp)
    return row


def _worker_pid(runtime=RUNTIME):
    try:
        pid = int((runtime / "grok-worker.pid").read_text())
        command = subprocess.check_output(["/bin/ps", "-p", str(pid), "-o", "command="],
                                          text=True, stderr=subprocess.DEVNULL)
        return pid if str(Path(__file__).resolve()) in command and " run" in command else None
    except (OSError, ValueError, subprocess.SubprocessError):
        return None


def stop(runtime=RUNTIME):
    pid = _worker_pid(runtime)
    if pid:
        os.kill(pid, signal.SIGTERM)
        for _ in range(10):
            if _worker_pid(runtime) != pid:
                break
            time.sleep(.1)
        else:
            if _worker_pid(runtime) == pid:
                os.kill(pid, signal.SIGKILL)


def start(runtime=RUNTIME):
    if not consent(runtime):
        return False
    if _worker_pid(runtime):
        return True
    try:
        if json.loads((runtime / "grok-live-status.json").read_text()).get("auth_blocked") is True:
            return False
    except (OSError, ValueError, AttributeError):
        pass
    runtime.mkdir(exist_ok=True)
    with (runtime / "grok-worker.log").open("a") as log:
        subprocess.Popen([sys.executable, str(Path(__file__).resolve()), "run"], cwd=ROOT,
                         stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
    return True


def connect(runtime=RUNTIME):
    # Only the explicit App authorization action or an approved setup calls this.
    stop(runtime)
    _atomic(runtime / "grok-consent.json", {"enabled": True, "origin": DEFAULT_BASE_URL,
                                          "approved_at": time.time()})
    _atomic(runtime / "grok-live-status.json", {"version": 1, "authorized": True,
            "ok": False, "checked_at": time.time(), "pending": True, "rows": []})
    start(runtime)
    return {"ok": True, "pending": True}


def disconnect(runtime=RUNTIME):
    _atomic(runtime / "grok-consent.json", {"enabled": False, "origin": DEFAULT_BASE_URL})
    stop(runtime)
    _atomic(runtime / "grok-live-status.json", {"version": 1, "authorized": False,
                                              "ok": False, "checked_at": time.time(), "rows": []})
    return {"ok": True}


def integration_status(runtime=RUNTIME):
    enabled = consent(runtime)
    try:
        cache = json.loads((runtime / "grok-live-status.json").read_text())
    except (OSError, ValueError):
        cache = {}
    connected = enabled and cache.get("ok") is True and 0 <= time.time() - cache.get("checked_at", 0) <= 20
    status = "connected" if connected else ("pending" if cache.get("pending") else "unavailable")
    result = {"enabled": enabled, "connected": connected, "status": status if enabled else "disabled"}
    if enabled and cache.get("error"):
        result["error"] = "登录不可用或状态读取失败，请断开后重新连接"
    return result


def run(runtime=RUNTIME):
    from grok_sources import read_roster
    if not consent(runtime):
        return
    with (runtime / "grok-worker.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return
        (runtime / "grok-worker.pid").write_text(str(os.getpid()))
        auth = SavedGrokAuth(consent=True)
        def authorized_transport(url, headers, body, timeout):
            if not consent(runtime):
                raise GrokAuthorizationRequired("Grok 登录访问已撤销")
            return transport(url, headers, body, timeout)
        def authorized_token():
            if not consent(runtime):
                raise GrokAuthorizationRequired("Grok 登录访问已撤销")
            return auth.token()
        def authorized_headers():
            if not consent(runtime):
                raise GrokAuthorizationRequired("Grok 登录访问已撤销")
            return auth.headers()
        client = StatusClient(token_provider=authorized_token, header_provider=authorized_headers,
                              transport=authorized_transport)
        halted = False
        def halt(*_):
            nonlocal halted
            halted = True
        signal.signal(signal.SIGTERM, halt)
        signal.signal(signal.SIGINT, halt)
        stamp = None
        source = Path.home() / "Library/Application Support/Grok Bot/sand-client-persistence"
        secrets = Path.home() / "Library/Application Support/Grok Bot/sand-secrets.json"
        try:
            while not halted and consent(runtime):
                value = {"version": 1, "authorized": True, "ok": False,
                         "checked_at": time.time(), "rows": []}
                try:
                    current = secrets.stat().st_mtime_ns
                    if stamp is not None and current != stamp:
                        auth.invalidate()
                    stamp = current
                    ids = [row["id"] for row in read_roster(source)]
                    if halted or not consent(runtime):
                        break
                    if not ids:
                        raise ValueError("No Grok agents available")
                    statuses = client.list_statuses(ids)
                    now = time.time()
                    value.update(ok=True, checked_at=now,
                                 rows=[normalize(item, now) for item in statuses])
                except GrokAuthorizationRequired:
                    auth.invalidate()
                    value["error"] = "Grok 登录不可用或尚未完成钥匙串授权"
                    value["auth_blocked"] = True
                except Exception:
                    value["error"] = "Grok 状态读取暂不可用"
                if not consent(runtime):
                    break
                _atomic(runtime / "grok-live-status.json", value)
                if value.get("auth_blocked"):
                    break  # Never repeat a denied Keychain prompt in the background.
                for _ in range(50):
                    if halted or not consent(runtime):
                        break
                    time.sleep(.1)
        finally:
            auth.close()
            (runtime / "grok-worker.pid").unlink(missing_ok=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["run", "status"])
    action = parser.parse_args().action
    try:
        run() if action == "run" else print(json.dumps(integration_status()))
    except Exception:
        # Never let a third-party response or credentials enter a traceback.
        print("Grok 状态进程暂不可用", file=sys.stderr)
        sys.exit(1)
