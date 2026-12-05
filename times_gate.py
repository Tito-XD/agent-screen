#!/usr/bin/env python3
"""Project Agent Screen onto the five Times Gate LCDs.

The original bridge remains the sole writer of activity statistics. This output
reads its snapshots and uses its own lock, status, credentials and previews.
"""
import argparse
from datetime import datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time
from zoneinfo import ZoneInfo

from PIL import Image
from sessions import fetch_state, select_screens
from settings import load_settings
from sky_context import enrich_weather
from weather import status as weather_status
from presence import read_presence
from telemetry import sample_metrics
from display_services import WORKER_ROOT

ROOT = Path(__file__).resolve().parent
SOURCE_RUNTIME = ROOT / "runtime"
RUNTIME = SOURCE_RUNTIME / "times-gate"
SCRIPT = str(WORKER_ROOT / "times_gate.py")
TIMEZONE = ZoneInfo("Asia/Shanghai")
ACTIVE_STATES = frozenset(("working", "approval", "question", "error"))


def read_json(path, default=None):
    try:
        return json.loads(Path(path).read_text())
    except (OSError, ValueError):
        return {} if default is None else default


def write_json(path, value):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(value, ensure_ascii=False, indent=2))
    temporary.replace(path)


def source_view(now=None, runtime=SOURCE_RUNTIME):
    """Read canonical experience data; never start a second statistics writer."""
    now = time.time() if now is None else now
    runtime = Path(runtime)
    cached = read_json(runtime / "status.json")
    stamp = cached.get("checked_at")
    if not isinstance(stamp, (int, float)):
        try:
            stamp = datetime.fromisoformat(cached.get("updated_at", "")).timestamp()
        except (ValueError, TypeError):
            stamp = 0
    fresh = cached.get("running") is True and 0 <= now - stamp < 35
    try:
        payload = fetch_state()
        pages = select_screens(payload)
        source_ok = True
    except Exception:
        pages = [{"state": "offline", "source": "", "title": "", "session_id": ""}]
        source_ok = False
    has_active = any(page.get("state") in ACTIVE_STATES for page in pages)
    mode = cached.get("mode", "work") if fresh else ("work" if has_active else "idle")
    held = fresh and cached.get("holding_request") is True
    # Follow the existing bridge's request/completion focus, including its pin.
    if fresh and (held or cached.get("state") == "done"):
        focus = next((p for p in pages if p.get("session_id") == cached.get("session_id")
                      and p.get("source") == cached.get("source")), None)
        if focus is None and cached.get("state") in ("approval", "question", "error", "done"):
            focus = {k: cached.get(k, "") for k in ("state", "source", "title", "session_id")}
        if focus:
            pages = [focus]
    if not source_ok:
        mode, held = "offline", False
        pages = [{"state": "offline", "source": "", "title": "", "session_id": ""}]
    if not fresh and pages and pages[0].get("state") in ("approval", "question", "error"):
        held = True
        pages = pages[:1]
    presence = cached.get("presence", {}) if fresh else read_presence()
    if presence.get("away") or presence.get("locked") or (presence.get("idle_seconds") or 0) >= 300:
        mode = "away"
    # The other display can be stopped independently. Reuse its last observed
    # daily totals without creating another Experience writer or inventing time.
    recorded = read_json(runtime / "experience-state.json")
    stats = cached.get("stats", {}) if fresh else (
        recorded.get("stats", {}) if recorded.get("day") == datetime.fromtimestamp(now, TIMEZONE).strftime("%Y-%m-%d") else {})
    metrics = cached.get("metrics", {}) if fresh else sample_metrics(runtime / "times-gate", now)
    try:
        weather = enrich_weather(weather_status(runtime), now)
    except Exception:
        weather = {"usable": False, "status": "unavailable"}
    return {"now": now, "mode": mode, "pages": pages, "holding_request": held,
            "stats": stats, "statistics_live": fresh, "has_active": has_active,
            "summary": cached.get("summary", {}) if fresh else {},
            "presence": presence, "metrics": metrics,
            "weather": weather, "source_fresh": source_ok}


def display_policy(view):
    """Night overrides activity; away/idle also become a five-panel clock."""
    night = bool(view.get("clock_override")) or datetime.fromtimestamp(view["now"], TIMEZONE).hour < 7
    active = view.get("has_active", any(p.get("state") in ACTIVE_STATES for p in view.get("pages", [])))
    clock = view.get("clock_override") or night or view.get("mode") in ("away", "offline") or not active
    if view.get("display_hold") and not night and view.get("mode") != "away":
        return {"display": "agents", "night": False, "reason": "settling"}
    return {"display": "clock" if clock else "agents", "night": night,
            "reason": "preview" if view.get("clock_override") else ("night" if night else ("away" if view.get("mode") == "away" else
                      ("idle" if clock else "active")))}


class DisplaySettler:
    """Keep brief quiet gaps from replacing an entire five-panel status line."""
    def __init__(self, quiet_seconds=15):
        self.quiet_seconds = quiet_seconds
        self.showing_agents = False
        self.quiet_since = None

    def prepare(self, view, elapsed):
        policy = display_policy(view)
        if view.get("work_layout") != "ribbon" or policy["night"] or view.get("mode") == "away":
            self.showing_agents = policy["display"] == "agents"
            self.quiet_since = None
            return view
        if policy["display"] == "agents":
            self.showing_agents = True
            self.quiet_since = None
            return view
        if self.showing_agents:
            if self.quiet_since is None:
                self.quiet_since = elapsed
            if elapsed - self.quiet_since < self.quiet_seconds:
                # Preserve today's real idle/done/offline state. Only the
                # layout waits; a stale working state is never fabricated.
                return dict(view, display_hold=True)
        self.showing_agents = False
        self.quiet_since = None
        return view


def signature(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, ensure_ascii=False,
                                     separators=(",", ":")).encode()).hexdigest()


def panel_signatures(view, settings, elapsed):
    """Animate on the device; upload only when real content or a page changes."""
    policy = display_policy(view)
    if policy["display"] == "clock":
        digits = datetime.fromtimestamp(view["now"], TIMEZONE).strftime("%H:%M")
        return [signature(["clock", policy["night"], i, digit]) for i, digit in enumerate(digits)]
    if view.get("work_layout") == "ribbon":
        from times_gate_ribbon import ribbon_content_key
        content = ribbon_content_key(view, settings, elapsed)
        count = content["word_count"]
        key = signature(["ribbon", content])
        auxiliary = panel_signatures(dict(view, work_layout="dashboard"), settings, elapsed)
        return [key] * count + auxiliary[count:]
    pages = [{k: p.get(k) for k in ("source", "session_id", "state", "title", "project")}
             for p in view["pages"]]
    elapsed_minutes = [int(p.get("elapsed_seconds", 0)) // 60 for p in view["pages"]]
    stats = view.get("stats", {})
    # Whole-minute work totals avoid turning a local animation into HTTP spam.
    rounded_stats = {"completed": stats.get("completed_today", 0),
                     "minutes": int(stats.get("today_seconds", 0)) // 60,
                     "sources": {k: [v.get("completed", 0), int(v.get("seconds", 0)) // 60]
                                 for k, v in stats.get("per_source", {}).items()}}
    weather = view.get("weather", {})
    metrics = view.get("metrics", {})
    metrics_bucket = {k: (round(metrics[k] / 5) * 5 if isinstance(metrics.get(k), (int, float)) else None)
                      for k in ("cpu", "memory")}
    shared = [view["mode"], view["source_fresh"], settings.get("animation"),
              settings.get("color_mode"), settings.get("custom_color"), settings.get("show_title")]
    shared.insert(0, "agents")
    return [signature([shared, pages, elapsed_minutes, int(elapsed // 12),
                       view.get("summary"), view.get("holding_request")]),
            signature([shared, pages, rounded_stats, int(elapsed // 45)]),
            signature(["agents", int(view["now"] // 60)]),
            signature(["agents", settings.get("animation"), int(view["now"] // 60), weather.get("render_key"),
                       weather.get("current"), weather.get("usable"), weather.get("stale")]),
            signature([shared, rounded_stats, int(elapsed // 45), int(elapsed // 30), metrics_bucket])]


def build_frames(view, settings, elapsed, indices, animate=True):
    from times_gate_render import render_panels
    policy = display_policy(view)
    if policy["display"] == "clock":
        from times_gate_clock import render_clock_panels, COLON_LEVELS
        first = render_clock_panels(view["now"], policy["night"])
        result = {index: [first[index]["image"]] for index in indices}
        if animate and 2 in result:
            result[2] = [render_clock_panels(view["now"], policy["night"], colon_level=level)[2]["image"]
                         for level in COLON_LEVELS]
        return first, result
    if view.get("work_layout") == "ribbon":
        from times_gate_ribbon import render_ribbon_panels
        first = render_ribbon_panels({**view, "_phase": 0.0}, settings, elapsed)
        result = {index: [first[index]["image"]] for index in indices}
        if animate and settings.get("animation", True) and view["source_fresh"]:
            animated = {i for i in indices if not first[i]["name"].startswith("ribbon:")
                        and first[i]["name"] not in ("clock", "system", "ambient:system")}
            for n in range(1, 12):
                row = render_ribbon_panels({**view, "_phase": n / 12}, settings, elapsed)
                for i in animated:
                    result[i].append(row[i]["image"])
            for i in animated:
                if all(im.tobytes() == result[i][0].tobytes() for im in result[i][1:]):
                    result[i] = result[i][:1]
        return first, result
    first = render_panels({**view, "_phase": 0.0}, settings, elapsed)
    result = {index: [first[index]["image"]] for index in indices}
    if animate and settings.get("animation", True) and view["source_fresh"]:
        animated = {i for i in indices if i != 2
                    and not (i == 0 and (view["mode"] != "work"
                                         or not any(p["state"] == "working" for p in view["pages"])))
                    and first[i]["name"] not in ("system", "ambient:system")}
        for n in range(1, 12):
            row = render_panels({**view, "_phase": n / 12}, settings, elapsed)
            for i in animated:
                result[i].append(row[i]["image"])
        # Static artwork should be a single frame, regardless of theme name.
        for i in animated:
            if all(im.tobytes() == result[i][0].tobytes() for im in result[i][1:]):
                result[i] = result[i][:1]
    return first, result


def changed_frames(frames, accepted, speed_ms):
    """Only send pixels that differ from a completely acknowledged upload."""
    digests = {}
    for index, sequence in frames.items():
        digest = hashlib.sha256(str((len(sequence), speed_ms)).encode())
        for frame in sequence:
            digest.update(frame.tobytes())
        digests[index] = digest.hexdigest()
    return {i: frames[i] for i, key in digests.items() if accepted.get(i) != key}, digests


def due_screens(keys, sent, uploaded, elapsed, *, transition=False, clock=False,
                word_count=0, previous_word_count=0, urgent=False):
    """Schedule changed panels without borrowing another panel's refresh tick.

    A phrase and any panels it takes over/releases change together. Auxiliary
    screens keep their own ten-second cadence and never re-render merely
    because a word changed.
    """
    dirty = [i for i, key in enumerate(keys) if sent.get(i) != key]
    if transition or clock:
        return dirty
    group_count = max(word_count, previous_word_count)
    group_ready = elapsed - max((uploaded.get(i, -100) for i in range(group_count)),
                                default=-100) >= (2 if urgent else 3)
    return [i for i in dirty if (group_ready if i < group_count else
            elapsed - uploaded.get(i, -100) >= (2 if i == 0 and urgent else 10))]


def save_previews(panels, frames=None):
    from times_gate_render import render_strip
    folder = RUNTIME / "preview"
    folder.mkdir(parents=True, exist_ok=True)
    for i, panel in enumerate(panels):
        panel["image"].save(folder / (str(i + 1) + ".png"))
        if frames and i in frames:
            sequence = frames[i]
            sequence[0].save(folder / (str(i + 1) + ".gif"), save_all=True,
                             append_images=sequence[1:], duration=125 if panel["name"] == "clock:colon" else 500, loop=0)
    render_strip(panels).save(folder / "strip.png")
    # An enlarged preview keeps the actual pixel layout visible in the app.
    strip = render_strip(panels)
    strip.resize((strip.width * 2, strip.height * 2), Image.Resampling.NEAREST).save(folder / "strip-2x.png")


def current_pid():
    try:
        pid = int((RUNTIME / "bridge.pid").read_text())
        command = subprocess.check_output(["/bin/ps", "-p", str(pid), "-o", "command="], text=True)
        return pid if SCRIPT in command and " run" in command else None
    except (OSError, ValueError, subprocess.CalledProcessError):
        return None


def run(once=False, static=False, clock_preview=False, layout=None):
    from times_gate_transport import TimesGate
    config = read_json(RUNTIME / "config.json")
    device = TimesGate(config)
    RUNTIME.mkdir(parents=True, exist_ok=True)
    with (RUNTIME / "bridge.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise RuntimeError("Times Gate bridge is already running")
        stop = False
        def terminate(*_):
            nonlocal stop
            stop = True
        signal.signal(signal.SIGTERM, terminate)
        signal.signal(signal.SIGINT, terminate)
        if not once:
            (RUNTIME / "bridge.pid").write_text(str(os.getpid()))
        start = time.monotonic()
        sent, uploaded, failures = {}, {}, 0
        accepted_pixels = {}
        settler = DisplaySettler()
        confirmed_at = None
        reset_pending, brightness, previous_display = True, None, None
        checked_brightness = -100
        panels, last_upload = [], None
        displayed_word_count = 0
        original = read_json(RUNTIME / "before.json").get("Channel/GetAllConf", {})
        day_brightness = config.get("work_brightness", original.get("Brightness"))
        try:
            while not stop:
                in_flight = set()
                try:
                    elapsed = time.monotonic() - start
                    view, settings = source_view(), load_settings()
                    view["work_layout"] = layout or config.get("work_layout", "dashboard")
                    if clock_preview:
                        view["clock_override"] = True
                    view = settler.prepare(view, elapsed)
                    policy = display_policy(view)
                    keys = panel_signatures(view, settings, elapsed)
                    if reset_pending:
                        conf = device.read_conf()
                        brightness = conf["Brightness"]
                        if day_brightness is None:
                            day_brightness = brightness
                        if not (RUNTIME / "before.json").exists():
                            write_json(RUNTIME / "before.json", {"Channel/GetAllConf": conf,
                                        "Channel/GetIndex": device.read_channel_state()})
                        device.reset_pic_counter()
                        reset_pending = False
                    target_brightness = config.get("clock_brightness", 25) if policy["display"] == "clock" else day_brightness
                    if elapsed - checked_brightness >= 30:
                        brightness = device.read_conf()["Brightness"]
                        checked_brightness = elapsed
                    if brightness != target_brightness:
                        device.request({"Command": "Channel/SetBrightness", "Brightness": target_brightness})
                        # The firmware acknowledges before applying the value.
                        time.sleep(0.2)
                        brightness = device.read_conf()["Brightness"]
                        if brightness != target_brightness:
                            raise RuntimeError("Brightness change was not confirmed")
                    # Clock minute changes and display transitions must not wait
                    # behind the dashboard's slower decorative update cadence.
                    transition = previous_display != (policy["display"], policy["night"])
                    urgent = view.get("holding_request")
                    word_count = 0
                    if view["work_layout"] == "ribbon" and policy["display"] == "agents":
                        from times_gate_ribbon import ribbon_content_key
                        word_count = ribbon_content_key(view, settings, elapsed)["word_count"]
                    indices = due_screens(keys, sent, uploaded, elapsed, transition=transition,
                                          clock=policy["display"] == "clock", word_count=word_count,
                                          previous_word_count=displayed_word_count, urgent=urgent)
                    if indices:
                        rendered, frames = build_frames(view, settings, elapsed, indices, not static)
                        speed_ms = 125 if policy["display"] == "clock" else 500
                        changed, digests = changed_frames(frames, accepted_pixels, speed_ms)
                        if changed:
                            in_flight = set(changed)
                            result = device.push_frames(changed, speed_ms=speed_ms)
                            confirmed_at = time.time()
                            last_upload = result
                            print(time.strftime("%H:%M:%S"), "acknowledged", ",".join(str(i + 1) for i in changed),
                                  policy["display"], policy["reason"], flush=True)
                        accepted_pixels.update(digests)
                        completed = time.monotonic() - start
                        for i in indices:
                            sent[i], uploaded[i] = keys[i], completed
                        in_flight.clear()
                        # Keep unchanged previews at their acknowledged pixels,
                        # including the start of the already-playing animation.
                        panels = [rendered[i] if not panels or i in indices else panels[i]
                                  for i in range(5)]
                        save_previews(panels, changed)
                    if all(sent.get(i) == keys[i] for i in range(max(word_count, displayed_word_count))):
                        displayed_word_count = word_count
                    previous_display = (policy["display"], policy["night"])
                    failures = 0
                    state = {"running": not once, "pid": os.getpid(), "device": config["ip"],
                             "hardware": 400, "acknowledged": all(sent.get(i) == keys[i] for i in range(5)),
                             "confirmed_at": confirmed_at, "checked_at": time.time(),
                             "source_fresh": view["source_fresh"], "mode": view["mode"],
                             "display": policy["display"], "display_reason": policy["reason"],
                             "work_layout": view["work_layout"],
                             "night": policy["night"], "night_hours": "00:00-07:00 Asia/Shanghai",
                             "statistics_live": view.get("statistics_live", False),
                             "panels": [p["name"] for p in panels],
                             "focus": {k: panels[0][k] for k in ("source", "state", "session_id", "title",
                                        "task_index", "task_count", "title_page", "title_page_count")
                                       if panels and k in panels[0]},
                             "pending_screens": [i + 1 for i in range(5) if sent.get(i) != keys[i]],
                             "brightness": brightness,
                             "preview": str(RUNTIME / "preview" / "strip.png")}
                    if last_upload is not None:
                        state["last_upload"] = last_upload
                    write_json(RUNTIME / "status.json", state)
                    if once:
                        print(json.dumps(state, ensure_ascii=False))
                        return
                    time.sleep(2)
                except Exception as exc:
                    failures += 1
                    # A partial upload can only invalidate the screens it
                    # touched. Keep the other ACKs and the monotonic picture ID;
                    # a read/render failure must not reset the whole device.
                    for i in in_flight:
                        sent.pop(i, None)
                        accepted_pixels.pop(i, None)
                    write_json(RUNTIME / "status.json", {"running": not once, "pid": os.getpid(),
                               "device": config["ip"], "acknowledged": False,
                               "error": type(exc).__name__ + ": " + str(exc), "checked_at": time.time()})
                    print(time.strftime("%H:%M:%S"), "display error", type(exc).__name__, flush=True)
                    if once:
                        raise
                    time.sleep(min(30, 3 * 2 ** min(failures, 4)))
                    # An initial counter reset that failed is still pending;
                    # later retries allocate fresh IDs without a global reset.
        finally:
            if not once:
                pid_file = RUNTIME / "bridge.pid"
                if pid_file.exists() and pid_file.read_text() == str(os.getpid()):
                    pid_file.unlink()
                state = read_json(RUNTIME / "status.json")
                state.update(running=False, stopped_at=time.time())
                write_json(RUNTIME / "status.json", state)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("preview", "once", "run", "start", "stop", "status", "configure"))
    parser.add_argument("--static", action="store_true", help="Send still frames instead of on-device loops")
    parser.add_argument("--clock", action="store_true", help="Keep the five-screen clock visible for adjustment")
    parser.add_argument("--layout", choices=("ribbon", "dashboard"), help="Choose the unified status line or five independent panels")
    args = parser.parse_args()
    RUNTIME.mkdir(parents=True, exist_ok=True)
    if args.command == "configure":
        from times_gate_transport import TimesGate
        data = json.load(sys.stdin)
        TimesGate(data)  # Validate before persisting; no network call.
        path = RUNTIME / "config.json"
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as stream:
            json.dump({"ip": data["ip"], "local_token": data["local_token"]}, stream)
        os.chmod(path, 0o600)
        print('{"configured":true}')
    elif args.command == "preview":
        view, settings = source_view(), load_settings()
        config = read_json(RUNTIME / "config.json")
        view["work_layout"] = args.layout or config.get("work_layout", "dashboard")
        if args.clock:
            view["clock_override"] = True
        panels, frames = build_frames(view, settings, 0, range(5), not args.static)
        save_previews(panels, frames)
        print(json.dumps({"preview": str(RUNTIME / "preview" / "strip.png"),
                          "panels": [p["name"] for p in panels], "source_fresh": view["source_fresh"]}))
    elif args.command == "status":
        state = read_json(RUNTIME / "status.json")
        state.update(running=current_pid() is not None)
        print(json.dumps(state, ensure_ascii=False, indent=2))
    elif args.command in ("run", "once"):
        run(once=args.command == "once", static=args.static, clock_preview=args.clock, layout=args.layout)
    else:
        from display_services import start, stop
        options = ((["--static"] if args.static else []) + (["--clock"] if args.clock else [])
                   + (["--layout", args.layout] if args.layout else []))
        result = stop("times-gate") if args.command == "stop" else start("times-gate", options=options)
        print(json.dumps(result, ensure_ascii=False))


if __name__ == "__main__":
    main()
