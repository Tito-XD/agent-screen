"""Local Agent Screen snapshots. Never forward the collector's raw response to the display."""
import hashlib
import json
from pathlib import Path
import subprocess
import time


_BACKEND = Path.home() / "Library/Application Support/Agent Screen/agent-screen"
_SOURCES = (
    "codex", "claude", "cursor", "kimi", "workbuddy", "zcode", "opencode",
    "mimo", "zed", "gemini", "copilot", "antigravity", "grok", "nowledge",
)
_TITLES = {
    "working": "正在处理", "approval": "等待审批", "question": "等待回答",
    "error": "遇到错误", "done": "已完成",
}


def _count(value):
    return value if type(value) is int and 0 <= value <= 0xFFFFFFFF else None


def _progress(progress):
    if not isinstance(progress, dict):
        return ""
    kind = progress.get("kind")
    done = _count(progress.get("completed"))
    total = _count(progress.get("total"))
    if done is None or kind not in ("tools", "plan"):
        return ""
    label = "工具调用" if kind == "tools" else "计划进度"
    suffix = f"/{total}" if total and total >= done else ""
    return f"{label} {done}{suffix}"


def _seconds(value):
    return value if type(value) in (int, float) and 0 <= value <= 0xFFFFFFFF else None


def _text(value):
    return " ".join(value.split()) if isinstance(value, str) else ""


def _digest(*identity):
    """Opaque identifiers for the local page selector. Never render or log them."""
    return hashlib.blake2s(json.dumps(identity).encode(), digest_size=8).hexdigest()


def _page(row, index, private_text):
    state = row["state"]
    source = row.get("source")
    session = row.get("session_id")
    # Use the page index only when the collector cannot identify the session.
    key = _digest(_text(source), session if isinstance(session, str) and session else index)
    request = ""
    if state in ("approval", "question"):
        reason = _text(row.get("detail_id")) or _text(row.get("detail")) or _text(row.get("title"))
        request = _digest(key, state, reason)
    seconds = _seconds(row.get("elapsed_seconds"))
    minutes = int(seconds) // 60 if seconds is not None else None
    title = ("子任务" if row.get("is_subagent") is True else "") + _TITLES[state]
    progress = row.get("progress")
    detail = _progress(progress) if state in ("working", "done") else ""
    if private_text is True:
        title = _text(row.get("title"))[:128] or title
        if state == "working" and isinstance(progress, dict):
            detail = _text(progress.get("label"))[:256] or detail
        kind = "step" if state == "working" else state
        if row.get("detail_kind") == kind:
            detail = _text(row.get("detail"))[:256] or detail
    return {"key": key, "request": request, "source": source if source in _SOURCES else "agent", "state": state,
            "title": title, "detail": detail, "minutes": minutes}


def read_snapshot(private_text: bool = False) -> dict:
    """Consume the installed Rust collector's shared snapshot, with no fallback to sample tasks."""
    offline = {"status": "offline", "pages": [], "completed": None, "today_seconds": None}
    try:
        result = subprocess.run([str(_BACKEND), "snapshot"], capture_output=True,
                                timeout=6, check=True)
        view = json.loads(result.stdout)
    except (OSError, subprocess.SubprocessError, ValueError, RecursionError):
        return offline
    if not isinstance(view, dict) or view.get("ok") is False:
        return offline
    stamp, now = view.get("now"), time.time()
    # The collector caches for two seconds. Reject stale data even if the cache flags look valid.
    if (type(stamp) not in (int, float) or not now - 15 <= stamp <= now + 2
            or view.get("source_fresh") is not True or view.get("display_hold")):
        return offline
    mode = view.get("mode")
    presence = view.get("presence")
    if (mode == "away" or view.get("paused") or not isinstance(presence, dict)
            or presence.get("available") is not True or presence.get("locked") is not False
            or presence.get("away") is not False):
        return {**offline, "status": "private"}
    stats = view.get("stats")
    completed = today_seconds = None
    if (isinstance(stats, dict) and view.get("statistics_live") is True
            and not view.get("statistics_unavailable")):
        completed = _count(stats.get("completed_today"))
        today_seconds = _seconds(stats.get("today_seconds"))
    summary = {"completed": completed, "today_seconds": today_seconds}
    if mode in ("quiet", "idle", "recap"):
        return {"status": "idle", "pages": [], **summary}
    if mode != "work" or not isinstance(view.get("pages"), list):
        return offline
    pages = [_page(row, index, private_text) for index, row in enumerate(view["pages"][:6])
             if isinstance(row, dict) and isinstance(row.get("state"), str)
             and row["state"] in _TITLES]
    return {"status": "live", "pages": pages, **summary} if pages else offline
