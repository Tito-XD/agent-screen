#!/usr/bin/env python3
"""Local lifecycle, presence and scenes -> stock GIF or authenticated RAM frames."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import signal
import time

from device import Device, FILENAME
from display_plan import TitlePager, view_signature
from experience import Experience
from native_transport import FramePlayer, probe_native
from photos import PhotoArchive
from presence import read_presence
from render import render
from sessions import fetch_state, page_ids
from settings import load_settings, render_signature
from telemetry import sample_metrics
from themes import render_scene
from sky_context import enrich_weather
from weather import get_weather

ROOT = Path(__file__).resolve().parent
RUNTIME = ROOT / "runtime"


def save_status(**values):
    values["updated_at"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    temporary = RUNTIME / "status.tmp"
    temporary.write_text(json.dumps(values, ensure_ascii=False, indent=2))
    temporary.replace(RUNTIME / "status.json")


def render_view(view, settings, native=False):
    destination = RUNTIME / FILENAME
    path = RUNTIME / "render-next.gif"
    pages = view["pages"]
    classic = view["mode"] == "work" and (settings["work_theme"] == "classic" or view.get("holding_request")
                                               or pages[0]["state"] in ("approval", "question", "error", "done", "unknown", "offline"))
    shown = len(pages) if classic else 1
    if classic:
        if shown > 1:
            from carousel import CarouselTooLarge, render_carousel
            while shown > 1:
                try:
                    render_carousel(pages[:shown], path, settings, max_bytes=None if native else 50000)
                    break
                except CarouselTooLarge:
                    shown -= 1
        if shown == 1:
            render(pages[0], path, settings)
        render(pages[0], ROOT / "previews" / "current.png", settings)
    else:
        render_scene(view, path, settings, native=native)
        render_scene(view, ROOT / "previews" / "current.png", settings, native=native)
    path.replace(destination)
    return destination, shown


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["preview", "once", "run", "restore", "status"])
    parser.add_argument("--ip", default="192.168.31.151")
    parser.add_argument("--source", default="local")
    parser.add_argument("--min-update", type=float, default=15)
    parser.add_argument("--exclusive-album", action="store_true")
    args = parser.parse_args()
    RUNTIME.mkdir(exist_ok=True)
    if args.command == "status":
        path = RUNTIME / "status.json"
        print(path.read_text() if path.exists() else '{"running":false}')
        return
    with (RUNTIME / "bridge.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            parser.error("Bridge is running; stop it before previewing or restoring")
        native = probe_native(args.ip, RUNTIME)
        if args.command == "run":
            from grok_bridge import start as start_grok
            start_grok(RUNTIME)  # Inert until the user explicitly authorizes Grok.
        device = native or Device(args.ip, RUNTIME)
        archive = None if native else PhotoArchive(device, RUNTIME)
        protocol = "native" if native else "stock"
        (RUNTIME / "device-kind.json").write_text(json.dumps({"protocol": protocol, "ip": args.ip}))

        def restore_all():
            if native:
                return {"protocol": "native", "stopped": True}
            device.restore()
            archive.restore()
            device.remove_status_image()
            return device.state()

        if args.command == "restore":
            result = restore_all()
            save_status(running=False, restored=not bool(native), protocol=protocol)
            print(json.dumps(result))
            return
        if args.command in ("once", "run") and not native and not args.exclusive_album:
            parser.error("Stock firmware requires --exclusive-album")
        experience, pager = Experience(RUNTIME), TitlePager()
        if args.command in ("preview", "once"):
            cfg = load_settings()
            view = experience.update(fetch_state(args.source), read_presence(), time.time())
            now = time.time()
            view.update(now=now, metrics=sample_metrics(RUNTIME),
                        weather=enrich_weather(get_weather(runtime=RUNTIME), now))
            view["pages"] = pager.apply(view["pages"], time.time(), bool(native))
            path, shown = render_view(view, cfg, bool(native))
            if args.command == "once":
                if native:
                    from PIL import Image
                    with Image.open(path) as image:
                        native.frame(image.convert("RGB"))
                else:
                    try:
                        archive.takeover()
                        archive.ensure_exclusive()
                        device.push(path, pin=False)
                    except Exception:
                        restore_all()
                        raise
            print(json.dumps({"mode": view["mode"], "image": str(path), "pages": shown,
                              "protocol": protocol, "sent": args.command == "once"}))
            return

        stop = False

        def terminate(*_):
            nonlocal stop
            stop = True

        signal.signal(signal.SIGTERM, terminate)
        signal.signal(signal.SIGINT, terminate)
        previous, last_push, last_health, source_failed = None, 0, 0, None
        rendered, last_render = None, 0
        brightness, shown, revision = None, 1, ""
        minimum = 1 if native else max(15, args.min_update)
        player = FramePlayer(native, RUNTIME / FILENAME) if native else None
        player_started = False
        archive_ready = False
        device_failures = 0
        try:
            (RUNTIME / "bridge.pid").write_text(str(os.getpid()))
            while not stop:
                mono, now = time.monotonic(), time.time()
                cfg = load_settings()
                view = None
                try:
                    try:
                        payload = fetch_state(args.source)
                        source_failed = None
                    except Exception:
                        source_failed = source_failed or mono
                        if mono - source_failed < 20:
                            time.sleep(1)
                            continue
                        payload = None
                    view = experience.update(payload, read_presence(), now)
                    view.update(now=now, metrics=sample_metrics(RUNTIME), work_theme=cfg["work_theme"],
                                weather=enrich_weather(get_weather(runtime=RUNTIME), now))
                    if view["mode"] == "work":
                        view["pages"] = pager.apply(view["pages"], mono, bool(native))
                    screen = view["pages"][0]
                    signature = view_signature(view, render_signature(cfg), now)
                    urgent = view["holding_request"] or (view["mode"] == "work" and screen["state"] == "done")
                    interval = 1 if urgent or view["mode"] in ("away", "recap", "offline") else minimum
                    settings_changed = rendered is not None and rendered[2] != signature[2]
                    if signature != rendered and (rendered is None or settings_changed or mono - last_render >= interval):
                        path, shown = render_view(view, cfg, bool(native))
                        revision = hashlib.sha256(path.read_bytes()).hexdigest()
                        rendered, last_render = signature, mono
                    if archive and not archive_ready:
                        archive.takeover()
                        archive_ready = True
                    if native and mono - last_health >= 15:
                        last_health = mono
                        if int(native.state()["brightness"]) != cfg["brightness"]:
                            brightness = None
                    if cfg["brightness"] != brightness:
                        device.set_brightness(cfg["brightness"])
                        brightness = cfg["brightness"]
                    if signature != previous and signature == rendered and mono - last_push >= interval:
                        if archive:
                            archive.ensure_exclusive()
                        if native:
                            if not player_started:
                                player.start()
                                player_started = True
                            if not player.wait_revision(revision, timeout=5):
                                raise RuntimeError("Waiting for a confirmed device frame")
                        else:
                            device.push(path, pin=False)
                        previous, last_push = signature, time.monotonic()
                        pager.displayed(view["pages"], time.monotonic())
                        print(time.strftime("%H:%M:%S"), "delivered", view["mode"], screen["source"], flush=True)
                    elif mono - last_health >= 15 and not native:
                        if int(device.state()["theme"]) != 3:
                            previous = None
                        actual = int(json.loads(device.get("/brt.json"))["brt"])
                        if actual != cfg["brightness"]:
                            brightness = None
                        last_health = mono
                    confirmed = previous == signature
                    device_failures = 0
                    if player_started:
                        playback = player.state()
                        confirmed = confirmed and playback["revision"] == revision and playback["error"] is None
                    display_state = screen["state"] if view["mode"] == "work" else view["mode"]
                    save_status(running=True, pid=os.getpid(), device=args.ip, protocol=protocol,
                                state=display_state, source=screen["source"], session_id=screen["session_id"],
                                mode=view["mode"], holding_request=view["holding_request"],
                                title=screen.get("title", ""), pages=page_ids(view["pages"]), carousel_count=shown,
                                stats=view["stats"], summary=view["summary"], presence=view["presence"],
                                metrics=view["metrics"], delivered=confirmed, checked_at=time.time(),
                                render_revision=revision, brightness=brightness,
                                render_settings=list(render_signature(cfg)))
                except Exception as exc:
                    previous = None
                    device_failures += 1
                    details = {}
                    if view is not None:
                        first = view["pages"][0]
                        details = {"mode":view["mode"], "state":first["state"] if view["mode"] == "work" else view["mode"],
                                   "source":first["source"], "session_id":first["session_id"],
                                   "title":first.get("title", ""), "pages":page_ids(view["pages"]),
                                   "carousel_count":shown, "stats":view["stats"], "summary":view["summary"],
                                   "presence":view["presence"], "metrics":view["metrics"],
                                   "render_settings":list(render_signature(cfg)), "brightness":brightness}
                    save_status(running=True, pid=os.getpid(), device=args.ip, protocol=protocol,
                                delivered=False, error=type(exc).__name__, **details)
                    print(time.strftime("%H:%M:%S"), "display error:", type(exc).__name__, flush=True)
                    if not native and device_failures >= 2:
                        candidate = probe_native(args.ip, RUNTIME)
                        if candidate:
                            native = device = candidate
                            protocol, archive, brightness, minimum = "native", None, None, 1
                            rendered = None
                            player = FramePlayer(native, RUNTIME / FILENAME)
                            (RUNTIME / "device-kind.json").write_text(json.dumps({"protocol": protocol, "ip": args.ip}))
                time.sleep(1 if native else 3)
        finally:
            from grok_bridge import stop as stop_grok
            stop_grok(RUNTIME)
            if player_started:
                player.stop()
            try:
                restore_all()
                save_status(running=False, restored=not bool(native), protocol=protocol)
            except Exception as exc:
                save_status(running=False, restored=False, error=type(exc).__name__)
            (RUNTIME / "bridge.pid").unlink(missing_ok=True)


if __name__ == "__main__":
    main()
