"""Read local agent records; an explicit URL can use an optional external source.

Glance 0.2.15 names approval requests ``waiting``: its bundled console maps
that state to ``allow.`` and distinguishes it from ``question`` (``tell me.``).
An unrecognized state is never treated as approval or completion.
"""

import json
import math
import subprocess
from typing import Any, Dict, List, Optional
from urllib.parse import urlsplit


DEFAULT_STATE_URL = "http://127.0.0.1:8765/api/state"
MAX_RESPONSE_BYTES = 1024 * 1024
STATE_MAP = {
    "working": "working",
    "waiting": "approval",
    "question": "question",
    "error": "error",
    "done": "done",
    "idle": "idle",
    "stale": "unknown",
}
PRIORITY = {
    "approval": 0,
    "question": 1,
    "error": 2,
    "working": 3,
    "unknown": 4,
    "done": 5,
    "idle": 6,
}
FIELD_LIMITS = {"id": 128, "source": 32, "project": 96, "title": 2048, "state": 32}
MAX_SCREENS = 6
CAROUSEL_STATES = frozenset(("approval", "question", "error", "working", "done"))


def _text(value: Any, limit: int) -> str:
    if not isinstance(value, str):
        return ""
    return " ".join(value.split())[:limit]


def _empty_screen(state: str) -> Dict[str, str]:
    return {"state": state, "source": "", "project": "", "title": "", "session_id": ""}


def fetch_state(url: str = "local", timeout: float = 3) -> Dict[str, Any]:
    """Fetch a snapshot, retaining only display metadata and the paused flag.

    Curl uses macOS's approved network path, which may differ from Python's
    urllib under Local Network permissions. Errors raise RuntimeError; callers
    should display an unavailable state instead of keeping stale success.
    No command text, tool result, detail, or action is retained in the result.
    """
    if url == "local":
        from observer import fetch_state as read_local
        return read_local()
    parsed = urlsplit(url)
    if parsed.scheme not in ("http", "https") or not parsed.hostname:
        raise ValueError("Glance state URL must be an HTTP or HTTPS URL")
    if parsed.username is not None or parsed.password is not None:
        raise ValueError("Glance state URL must not contain credentials")
    if isinstance(timeout, bool) or not isinstance(timeout, (int, float)):
        raise ValueError("timeout must be a positive number")
    if not math.isfinite(timeout) or timeout <= 0:
        raise ValueError("timeout must be a positive number")
    try:
        result = subprocess.run(
            [
                "curl", "--silent", "--show-error", "--fail", "--noproxy", "*",
                "--proto", "=http,https", "--max-time", str(timeout),
                "--max-filesize", str(MAX_RESPONSE_BYTES), "--url", url,
            ],
            capture_output=True, text=True, encoding="utf-8", errors="replace",
            timeout=timeout + 1, check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise RuntimeError("Glance bridge is unavailable") from exc
    if result.returncode != 0:
        raise RuntimeError("Glance bridge request failed (curl exit {})".format(result.returncode))
    if len(result.stdout.encode("utf-8")) > MAX_RESPONSE_BYTES:
        raise RuntimeError("Glance bridge response is too large")
    try:
        payload = json.loads(result.stdout)
    except (ValueError, TypeError) as exc:
        raise RuntimeError("Glance bridge returned invalid JSON") from exc
    if not isinstance(payload, dict) or not isinstance(payload.get("sessions"), list):
        raise RuntimeError("Glance bridge returned an invalid snapshot")
    rows = []
    for row in payload["sessions"]:
        if not isinstance(row, dict):
            raise RuntimeError("Glance bridge returned an invalid session")
        rows.append({key: _text(row.get(key), limit) for key, limit in FIELD_LIMITS.items()})
    return {"sessions": rows, "paused": payload.get("paused") is True}


def _activity_at(row: Dict[str, Any], state: str) -> float:
    # Prefer a user activity/turn boundary to routine log writes during work.
    fields = ("activity_at", "started_at", "updated_at") if state == "working" else ("updated_at",)
    for key in fields:
        value = row.get(key)
        if isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value) and value > 0:
            return value
    return 0


def _rank_screens(payload: Any) -> List[Dict[str, Any]]:
    if not isinstance(payload, dict) or payload.get("paused") is True:
        return [_empty_screen("unknown")]
    rows = payload.get("sessions")
    if not isinstance(rows, list):
        return [_empty_screen("unknown")]
    if not rows:
        sources = [row for row in payload.get("source_status", [])
                   if row.get("supported") and row.get("available")]
        if sources and all(row.get("status") == "unavailable" for row in sources):
            return [_empty_screen("unknown")]
        return [_empty_screen("idle")]
    candidates = []
    for row in rows:
        if not isinstance(row, dict):
            candidates.append((0, _empty_screen("unknown")))
            continue
        # History-only adapters inform the control panel, never the live screen.
        if row.get("metadata_only"):
            continue
        # Codex's internal approval reviewer also writes session records. It is
        # not a user task and otherwise steals the screen on every tool call.
        if row.get("source") == "codex" and row.get("title") == "Guardian review":
            continue
        project = _text(row.get("project"), FIELD_LIMITS["project"])
        state = _text(row.get("state"), FIELD_LIMITS["state"])
        candidate = {
            "state": STATE_MAP.get(state, "unknown"),
            "source": _text(row.get("source"), FIELD_LIMITS["source"]),
            "project": project,
            "title": _text(row.get("title"), FIELD_LIMITS["title"]) or project,
            "session_id": _text(row.get("id"), FIELD_LIMITS["id"]),
        }
        for key in ("started_at", "elapsed_seconds"):
            value = row.get(key)
            if isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value) and value >= 0:
                candidate[key] = value
        candidates.append((_activity_at(row, candidate["state"]), candidate))
    if not candidates:
        return [_empty_screen("idle")]
    return [item[1] for item in sorted(candidates, key=lambda item: (
        PRIORITY[item[1]["state"]], -item[0], item[1]["session_id"],
        item[1]["source"], item[1]["project"], item[1]["title"],
    ))]


def select_screen(payload: Any, now: Optional[float] = None) -> Dict[str, Any]:
    """Choose by state priority, then by recent activity within that priority.

    ``now`` is accepted for caller compatibility. Poll order, displayed elapsed
    time, and wall-clock time do not rotate the screen.
    """
    return _rank_screens(payload)[0]


def select_screens(payload: Any) -> List[Dict[str, Any]]:
    """Keep at most six live pages; idle/history never extend a carousel."""
    ranked = _rank_screens(payload)
    if ranked[0]["state"] not in CAROUSEL_STATES:
        return ranked[:1]
    pages = []
    seen = set()
    for page in ranked:
        key = (page["source"], page["session_id"])
        if page["state"] in CAROUSEL_STATES and key not in seen:
            seen.add(key)
            pages.append(page)
            if len(pages) == MAX_SCREENS:
                break
    return pages


def page_ids(pages):
    """Identity and state of every displayed page, in playback order."""
    return [[page[key] for key in ("source", "session_id", "state")] for page in pages]
