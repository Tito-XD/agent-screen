#!/usr/bin/env python3
"""JSON control interface for the native Agent Screen window and local tools."""
import argparse
from collections import Counter
import json
from pathlib import Path
import sys
import time

from device import Device, curl
from identities import canonical_source
from launcher import current_pid
from native_transport import NativeDevice
from grok_bridge import integration_status
from sessions import fetch_state, page_ids, select_screens
from settings import load_settings, save_settings, validate, render_signature

ROOT = Path(__file__).resolve().parent
RUNTIME = ROOT / "runtime"
IP = "192.168.31.151"
LIVE_STATES = frozenset(("working", "approval", "question", "error", "done"))
STATE_ORDER = {"approval": 0, "question": 1, "error": 2, "working": 3, "done": 4, "unknown": 5, "idle": 6}


def weather_status(schedule=False):
    """Display-safe cached weather; scheduling uses a detached bounded worker."""
    import weather
    from sky_context import enrich_weather
    value = weather.get_weather(runtime=RUNTIME) if schedule else weather.status(RUNTIME)
    return enrich_weather(value)


def weather_action(action, values=None):
    import weather
    from sky_context import enrich_weather
    if action == "weather-search":
        if not isinstance(values, dict) or set(values) != {"query"} or not isinstance(values["query"], str):
            raise ValueError("城市搜索格式无效")
        return {"ok": True, "results": weather.search(values["query"])}
    if action == "weather-set":
        if not isinstance(values, dict) or not values or not set(values) <= {"enabled", "city"}:
            raise ValueError("天气设置格式无效")
        value = weather.configure(values, RUNTIME)
    elif action == "weather-refresh":
        value = weather.refresh(RUNTIME)
    else:
        raise ValueError("未知天气操作")
    return {"ok": True, "weather": enrich_weather(value)}


def device_rows():
    """Return only the service manager's public, credential-free device state."""
    from display_services import status
    return list(status().values())


def device_action(action, values):
    import display_services
    fields = {"device", "enabled"} if action == "device-autostart" else {"device"}
    if not isinstance(values, dict) or set(values) != fields:
        raise ValueError("设备操作格式无效")
    device = values["device"]
    if device not in ("smalltv", "times-gate"):
        raise ValueError("未知设备")
    if action == "device-autostart":
        if type(values["enabled"]) is not bool:
            raise ValueError("登录启动设置必须为开或关")
        row = display_services.set_autostart(device, values["enabled"])
    elif action == "device-start":
        row = display_services.start(device)
    elif action == "device-stop":
        row = display_services.stop(device)
    else:
        raise ValueError("未知设备操作")
    return {"ok": True, "device": row}


def all_devices_action(action):
    import display_services
    rows = display_services.start_all() if action == "start" else display_services.stop_all()
    return {"ok": True, "devices": list(rows.values())}


def agent_rows(payload):
    """Separate actual lifecycle activity from installed/history-only sources."""
    groups = {}
    for row in payload.get("sessions", []):
        if row.get("source") == "codex" and row.get("title") == "Guardian review":
            continue
        key = canonical_source(row.get("source"))
        if key:
            groups.setdefault(key, []).append(row)
    result = []
    for source in payload.get("source_status", []):
        key = source["id"]
        records = groups.get(key, [])
        lifecycle = source.get("capability") == "lifecycle"
        live = [r for r in records if lifecycle and not r.get("metadata_only")
                and r.get("state") in ("working", "waiting", "question", "error", "done")]
        selected = select_screens({"sessions": live or [r for r in records if not r.get("metadata_only")]})[0]
        state = selected["state"] if lifecycle else "unknown"
        label = {"missing": "未发现", "unverified": "未验证", "readable": "已读取",
                 "unavailable": "读取失败"}.get(source.get("status"), "未收到")
        if source.get("status") == "readable" and not lifecycle:
            label = "仅记录"
        icon = ROOT / "icons" / (canonical_source(key) + ".png")
        sessions = []
        for record in live:
            item = select_screens({"sessions": [record]})[0]
            sessions.append({"id": item["session_id"], "source": key, "state": item["state"],
                             "title": item["title"], "project": item["project"],
                             **({"elapsed_seconds": item["elapsed_seconds"]} if "elapsed_seconds" in item else {})})
        result.append({"id": key, "name": source["name"], "status": label,
                       "capability": source.get("capability", "metadata"), "active": bool(live),
                       "state": state, "active_session_count": len(live),
                       "project": selected.get("project", ""), "title": selected.get("title", ""),
                       "received": bool(records), "session_count": len(records),
                       "sessions": sessions,
                       "icon_path": str(icon) if icon.is_file() else ""})
    result.sort(key=lambda r: (not r["active"], STATE_ORDER.get(r["state"], 5), r["name"].lower()))
    return result


def snapshot():
    settings = load_settings()
    pid = current_pid()
    persisted = {}
    try:
        persisted = json.loads((RUNTIME / "status.json").read_text())
    except (OSError, ValueError):
        pass
    problems = []
    counts = Counter()
    sources = []
    selected = {}
    ids = []
    screen = {"source": "", "state": "unknown", "updated_at": persisted.get("updated_at", "")}
    try:
        payload = fetch_state()
        sources = payload.get("source_status", [])
        pages = select_screens(payload)
        selected, ids = pages[0], page_ids(pages)
        screen.update({key: selected[key] for key in ("source", "state")})
        for row in payload["sessions"]:
            if row["source"] == "codex" and row["title"] == "Guardian review":
                continue
            if row["source"]:
                counts[canonical_source(row["source"])] += 1
        if payload.get("paused"):
            problems.append("状态读取已暂停")
    except Exception:
        problems.append("本机 Agent 状态读取失败")
    try:
        kind = json.loads((RUNTIME / "device-kind.json").read_text()).get("protocol", "stock")
    except (OSError, ValueError):
        kind = "stock"
    device = {"ip": IP, "reachable": False, "brightness": None, "theme": None, "protocol": kind}
    cache_path = RUNTIME / "device-status.json"
    try:
        cached = json.loads(cache_path.read_text()) if cache_path.exists() else {}
        if (0 <= time.time() - cached.get("checked_at", 0) < 12
                and cached.get("device", {}).get("protocol", "stock") == kind):
            device = cached["device"]
        else:
            if kind == "native":
                state = NativeDevice(IP, RUNTIME).state()
                device.update(reachable=True, theme="native")
                brightness = state.get("brightness")
            else:
                display = Device(IP, RUNTIME)
                try:
                    state = json.loads(curl(display.base + "/app.json", "--max-time", "2"))
                    if not isinstance(state, dict) or "theme" not in state:
                        raise ValueError("设备状态格式无效")
                    theme = int(state["theme"])
                except Exception:
                    # The control window must recognize an upgraded display even
                    # when the bridge has never run to refresh the protocol cache.
                    state = NativeDevice(IP, RUNTIME).state()
                    kind = "native"
                    device.update(reachable=True, theme="native", protocol=kind)
                    brightness = state.get("brightness")
                    (RUNTIME / "device-kind.json").write_text(json.dumps({"protocol": kind, "ip": IP}))
                else:
                    device.update(reachable=True, theme=theme)
                    brightness = json.loads(curl(display.base + "/brt.json", "--max-time", "2")).get("brt")
            if brightness is not None:
                device["brightness"] = int(brightness)
            cache_path.write_text(json.dumps({"checked_at": time.time(), "device": device}))
    except Exception:
        cache_path.write_text(json.dumps({"checked_at": time.time(), "device": device}))
    if not device["reachable"]:
        problems.append("小屏未连接")
    agents = agent_rows(payload) if sources else []
    mode = persisted.get("mode", "work")
    current_ids = {tuple(key) for row in payload.get("sessions", []) if not row.get("metadata_only")
                   for key in page_ids(select_screens({"sessions": [row]}))} if sources else set()
    stored_ids = persisted.get("pages", [])
    pages_match = stored_ids == ids
    if persisted.get("holding_request") or persisted.get("state") == "done":
        pages_match = bool(stored_ids) and all(tuple(key) in current_ids for key in stored_ids)
    if mode != "work":
        pages_match = True
    delivered = (pid is not None and device["reachable"] and persisted.get("delivered") is True
                 and device.get("theme") in (3, "native")
                 and device.get("brightness") == settings["brightness"]
                 and time.time() - persisted.get("checked_at", 0) < 35
                 and pages_match
                 and persisted.get("render_settings") == list(render_signature(settings)))
    if mode != "work":
        screen.update(state=mode, source="")
    if delivered:
        screen["carousel_count"] = persisted.get("carousel_count", 1)
    screen["carousel_interval_seconds"] = 30 if device.get("protocol") == "native" else 5
    screen["mode"] = mode
    result = {"running": pid is not None, "device": device, "screen": screen,
              "settings": settings, "agents": agents, "delivered": delivered,
              "stats": persisted.get("stats", {})}
    result["integrations"] = {"grok": integration_status(RUNTIME)}
    try:
        result["devices"] = device_rows()
    except Exception:
        # Management diagnostics must not hide the existing display or agents.
        result["devices"] = []
        result["devices_error"] = "无法读取后台服务状态"
    try:
        result["weather"] = weather_status(schedule=True)
    except Exception:
        # Weather failures must not make device/agent controls unavailable.
        result["weather"] = {"status": "unavailable", "error": "天气服务暂不可用"}
    if problems:
        result["error"] = "；".join(problems)
    return result


def update(values):
    before = load_settings()
    if not isinstance(values, dict):
        raise ValueError("设置格式无效")
    after = validate({**before, **values})
    if after["brightness"] != before["brightness"]:
        try:
            native = json.loads((RUNTIME / "device-kind.json").read_text()).get("protocol") == "native"
        except (OSError, ValueError):
            native = False
        display = NativeDevice(IP, RUNTIME) if native else Device(IP, RUNTIME)
        display.set_brightness(after["brightness"])
        (RUNTIME / "device-status.json").unlink(missing_ok=True)
    return {"ok": True, "settings": save_settings(after)}


def configure_wifi(values):
    if not isinstance(values, dict) or set(values) != {"ssid", "password"}:
        raise ValueError("Wi-Fi 设置格式无效")
    result = NativeDevice("192.168.4.1", RUNTIME).configure_wifi(values["ssid"], values["password"])
    try:
        (RUNTIME / "device-status.json").unlink(missing_ok=True)
    except OSError:
        pass  # Cache cleanup cannot turn an acknowledged submission into failure.
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["status", "set", "start", "stop", "wifi", "wifi-status",
                                           "grok-connect", "grok-disconnect", "weather-search", "weather-set", "weather-refresh",
                                           "device-start", "device-stop", "device-autostart"])
    action = parser.parse_args().action
    try:
        if action == "status":
            result = snapshot()
        elif action in ("grok-connect", "grok-disconnect"):
            from grok_bridge import connect, disconnect
            result = connect(RUNTIME) if action == "grok-connect" else disconnect(RUNTIME)
        elif action == "wifi-status":
            result = {"ok": True, "device": NativeDevice("192.168.4.1", RUNTIME).state()}
        elif action == "weather-refresh":
            result = weather_action(action)
        elif action in ("set", "wifi", "weather-search", "weather-set", "device-start", "device-stop", "device-autostart"):
            data = sys.stdin.read(4097)
            if len(data) > 4096:
                raise ValueError("设置数据过长")
            values = json.loads(data)
            if action == "wifi":
                result = configure_wifi(values)
            elif action.startswith("weather-"):
                result = weather_action(action, values)
            elif action.startswith("device-"):
                result = device_action(action, values)
            else:
                result = update(values)
        else:
            result = all_devices_action(action)
        print(json.dumps(result, ensure_ascii=False))
    except Exception as exc:
        print(json.dumps({"ok": False, "error": str(exc)}, ensure_ascii=False))
        sys.exit(1)


if __name__ == "__main__":
    main()
