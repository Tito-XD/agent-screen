"""Read local coding-agent lifecycle metadata with optional observation hooks.

Only identifiers, explicit titles, project names, event types and timestamps leave this
module. User/assistant text, tool arguments, tool output and credentials are
neither retained nor returned. See OBSERVER.md for each adapter's limits.
"""

import datetime
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sqlite3
import time
from typing import Any, Dict, List, Optional

from grok_sources import read_live_rows
from cursor_hook import read_events as read_cursor_events


TAIL_BYTES = 512 * 1024
MAX_FILES = 40
ACTIVE_SECONDS = 600
RECENT_SECONDS = 1800
WORKBUDDY_ACTIVE_SECONDS = 1800
WORKBUDDY_DONE_SECONDS = 900
ACTIVE_STATES = frozenset(("working", "waiting", "question"))
TIMING_SCAN_BYTES = 8 * 1024 * 1024
TIMING_MAX_AGE = 6 * 60 * 60
_TURN_START_CACHE = {}
_ASYNC_QUESTION_CACHE = {}
GROK_LIVE_CACHE = Path(__file__).resolve().parent / "runtime" / "grok-live-status.json"
CURSOR_HOOK_DIR = Path.home() / ".cursor" / "agent-screen" / "events"
UUID = re.compile(r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}")
SOURCE_NAMES = {
    "codex": "Codex", "claude": "Claude Code", "kimi": "Kimi Code",
    "workbuddy": "WorkBuddy", "zcode": "ZCode", "opencode": "OpenCode",
    "cursor": "Cursor", "mimo": "小米 MiMo", "zed": "Zed",
    "gemini": "Gemini CLI", "copilot": "GitHub Copilot CLI",
    "antigravity": "Antigravity", "grok": "Grok Bot", "nowledge": "Nowledge Mem",
}
LIFECYCLE_ADAPTERS = frozenset(("codex", "claude", "kimi", "workbuddy", "zcode", "opencode", "cursor"))
METADATA_ADAPTERS = frozenset(("mimo", "zed", "gemini", "copilot", "antigravity", "grok", "nowledge"))
LOCAL_ADAPTERS = LIFECYCLE_ADAPTERS | METADATA_ADAPTERS


def _clean(value: Any, limit: int = 96) -> str:
    return " ".join(value.split())[:limit] if isinstance(value, str) else ""


def _title(value: Any) -> str:
    """Explicit conversation-title fields only; do not derive titles from text."""
    return value.strip()[:2048] if isinstance(value, str) else ""


def _codex_titles(root: Path):
    databases = sorted(root.glob("state_*.sqlite"),
                       key=lambda path: int(path.stem.split("_")[-1]) if path.stem.split("_")[-1].isdigit() else -1,
                       reverse=True)
    for path in databases:
        try:
            columns = {item["name"] for item in _sql(path, "PRAGMA table_info(threads)")}
            choices = ["NULLIF(name,'')"] if "name" in columns else []
            if "title" in columns:
                choices.append("title")
            if not choices:
                continue
            expression = "COALESCE(" + ",".join(choices) + ", '')"
            where = " WHERE archived=0" if "archived" in columns else ""
            order = " ORDER BY updated_at DESC" if "updated_at" in columns else ""
            rows = _sql(path, "SELECT id," + expression + " AS display_title FROM threads" + where + order + " LIMIT 1000")
            return {str(row["id"]): _title(row["display_title"]) for row in rows if _title(row["display_title"])}
        except (OSError, ValueError, sqlite3.Error):
            continue
    result = {}
    try:
        for record in _records(root / "session_index.jsonl"):
            name = _title(record.get("thread_name")) or _title(record.get("name")) or _title(record.get("title"))
            if name and isinstance(record.get("id"), str):
                result[record["id"]] = name
    except OSError:
        pass
    return result


def _stamp(value: Any) -> float:
    if isinstance(value, bool):
        return 0
    try:
        number = float(value)
        if not math.isfinite(number):
            return 0
        return number / 1000 if number > 1e12 else number
    except (TypeError, ValueError):
        try:
            return datetime.datetime.fromisoformat(str(value).replace("Z", "+00:00")).timestamp()
        except (TypeError, ValueError, OverflowError):
            return 0


def _identity(path: Path) -> str:
    matches = UUID.findall(str(path))
    return matches[-1].lower() if matches else path.stem[:128]


def source_paths(home: Optional[Path] = None) -> Dict[str, Path]:
    home = Path(home) if home is not None else Path.home()
    codex = Path(os.environ.get("CODEX_HOME", str(home / ".codex")))
    support = home / "Library/Application Support"
    return {
        "codex": codex / "sessions", "claude": home / ".claude/projects",
        "kimi": home / ".kimi-code/sessions", "workbuddy": home / ".workbuddy/workbuddy.db",
        "zcode": home / ".zcode/v2/tasks-index.sqlite",
        "opencode": home / ".local/share/opencode/opencode.db",
        "cursor": support / "Cursor/User/globalStorage/state.vscdb",
        "mimo": support / "Xiaomi MiMo/db/rolechat.db", "zed": support / "Zed/threads/threads.db",
        "gemini": home / ".gemini/tmp", "copilot": home / ".copilot/session-state",
        "antigravity": support / "Antigravity/User/globalStorage/state.vscdb",
        "grok": support / "Grok Bot/sand-client-persistence",
        "nowledge": support / "co.nowledge.mem.desktop/builtin_agents/events",
    }


def _files(root: Path, source: str) -> List[Path]:
    found = []
    visited = 0
    for directory, dirs, names in os.walk(str(root), followlinks=False):
        base = Path(directory)
        depth = len(base.relative_to(root).parts)
        dirs[:] = [name for name in dirs if name not in ("subagents", "archived", "node_modules")
                   and not (base / name).is_symlink()] if depth < 7 else []
        for name in names:
            visited += 1
            if visited > 20000:
                return [item[1] for item in sorted(found, reverse=True)[:MAX_FILES]]
            path = base / name
            if not name.endswith(".jsonl") or path.is_symlink():
                continue
            if source == "kimi" and (name != "wire.jsonl" or base.name != "main"):
                continue
            try:
                found.append((path.stat().st_mtime, path))
            except OSError:
                continue
    return [item[1] for item in sorted(found, reverse=True)[:MAX_FILES]]


def _records(path: Path):
    """Bounded, complete JSONL records only; a writer's incomplete line is ignored."""
    with path.open("rb") as handle:
        first = handle.readline(2 * 1024 * 1024)
        length = handle.seek(0, 2)
        offset = max(0, length - TAIL_BYTES)
        handle.seek(offset)
        data = handle.read(TAIL_BYTES)
    lines = data.splitlines(keepends=True)
    if offset:
        lines = [first] + lines[1:]
    for line in lines:
        if not line.endswith(b"\n"):
            continue
        try:
            value = json.loads(line)
        except (ValueError, UnicodeDecodeError):
            continue
        if isinstance(value, dict):
            yield value


def _row(source: str, identity: str, state: str, at: float, project: str, now: float):
    age = now - at
    active_limit = WORKBUDDY_ACTIVE_SECONDS if source == "workbuddy" else ACTIVE_SECONDS
    recent_limit = max(RECENT_SECONDS, active_limit + 600) if state in ACTIVE_STATES else RECENT_SECONDS
    if not at or at > now + 30 or age > recent_limit:
        return None
    if state in ACTIVE_STATES and age > active_limit:
        state = "stale"
    done_limit = WORKBUDDY_DONE_SECONDS if source == "workbuddy" else 60
    if state == "done" and age > done_limit:
        state = "idle"
    if state == "error" and age > 120:
        state = "stale"
    return {"id": _clean(identity, 128), "source": source, "state": state,
            "project": _clean(project), "title": _clean(project), "updated_at": at}


def _reverse_lifecycle(path: Path):
    """Read at most 8 MB backwards, parsing only lifecycle-shaped JSONL lines."""
    with path.open("rb") as stream:
        position = stream.seek(0, 2)
        remaining, carry, discard_tail = TIMING_SCAN_BYTES, b"", None
        while position > 0 and remaining > 0:
            amount = min(position, remaining, 65536)
            position -= amount
            remaining -= amount
            stream.seek(position)
            data = stream.read(amount) + carry
            lines = data.split(b"\n")
            carry = lines.pop(0) if position else b""
            if discard_tail is None:
                discard_tail = not data.endswith(b"\n")
            if discard_tail and lines:
                lines.pop()  # The writer's unfinished last record is not an event.
                discard_tail = False
            for line in reversed(lines):
                if not any(marker in line for marker in (b'"task_started"', b'"task_complete"',
                           b'"turn_complete"', b'"turn_aborted"', b'"turn_failed"')):
                    continue
                try:
                    record = json.loads(line)
                except (ValueError, UnicodeDecodeError):
                    continue
                if isinstance(record, dict) and record.get("type") == "event_msg":
                    yield record


def _codex_start(path: Path, turn_id: str, now: float, finished: bool) -> float:
    key = (str(path), turn_id)
    cached = _TURN_START_CACHE.get(key, 0) if turn_id else 0
    if cached and 0 <= now - cached <= TIMING_MAX_AGE:
        return cached
    for record in _reverse_lifecycle(path):
        payload = record.get("payload")
        if not isinstance(payload, dict):
            continue
        at = _stamp(record.get("timestamp"))
        if not at or at > now or now - at > TIMING_MAX_AGE:
            continue
        identity = _clean(payload.get("turn_id"), 128)
        if turn_id and identity != turn_id:
            continue
        event = payload.get("type")
        if event == "task_started":
            if turn_id:
                if len(_TURN_START_CACHE) >= 128:
                    _TURN_START_CACHE.clear()
                _TURN_START_CACHE[key] = at
            return at
        if not finished and event in ("task_complete", "turn_complete", "turn_aborted", "turn_failed"):
            return 0  # Never borrow the start of an already finished turn.
    return 0


def _question_reply_ids(payload):
    """Return only call IDs and indexes from the desktop's explicit reply wrapper."""
    content = payload.get("content", [])
    blocks = content if isinstance(content, list) else [content]
    opening, closing = "<send_user_message_question_reply>", "</send_user_message_question_reply>"
    for block in blocks:
        text = block.get("text", "") if isinstance(block, dict) else block
        if not isinstance(text, str) or not text.lstrip().startswith(opening):
            continue
        text = text.lstrip()[len(opening):]
        if closing not in text:
            continue
        try:
            replies = json.loads(text.split(closing, 1)[0])
        except (ValueError, TypeError):
            continue
        for reply in replies if isinstance(replies, list) else []:
            if not isinstance(reply, dict):
                continue
            key = reply.get("questionItemId")
            try:
                key = json.loads(key) if isinstance(key, str) else key
            except (ValueError, TypeError):
                continue
            if (isinstance(key, list) and len(key) >= 3 and isinstance(key[0], str)
                    and key[0].rsplit(".", 1)[-1] == "request_user_input_async"
                    and isinstance(key[1], str) and type(key[2]) is int and key[2] >= 0):
                yield key[1], key[2]


def _async_question_state(question) -> str:
    """Classify only structured consent titles/options; never inspect body text."""
    if not isinstance(question, dict):
        return "question"
    title = question.get("title")
    options = question.get("options")
    if not isinstance(title, str):
        return "question"
    # An explicit permission request remains approval even when the alternative
    # is phrased as "keep the current setup", or the question is free-form.
    if re.search(r"是否(?:允许|同意|授权|批准)", title) or re.search(
            r"^\s*(?:(?:may|can)\s+i\s+(?:access|read|use|write|delete|remove|install|connect|send|run|execute|deploy|publish|proceed)\b"
            r"|(?:do|would)\s+you\s+(?:allow|approve|authorize|authorise|consent)\b"
            r"|(?:grant|give)\s+(?:me\s+)?permission\b|permission\s+to\b)", title, re.IGNORECASE):
        return "waiting"
    # Short request headings such as "授权连接" also need opposed options.
    # Incidental permission words in Wi-Fi instructions/status questions do not.
    if not isinstance(options, list) or not re.search(
            r"^\s*(?:请(?:你|您)?\s*)?(?:允许|同意|授权|批准)", title):
        return "question"
    allow, deny = False, False
    for option in options:
        label = option if isinstance(option, str) else (
            option.get("label", option.get("title", "")) if isinstance(option, dict) else "")
        if not isinstance(label, str):
            continue
        negative = bool(re.search(r"拒绝|暂不|不(?:允许|同意|授权|批准|读取|访问|连接|使用)|取消", label))
        deny = deny or negative
        allow = allow or (not negative and bool(re.search(r"允许|同意|授权|批准", label)))
    return "waiting" if allow and deny else "question"


def _codex_async_question_pending(path: Path) -> str:
    """Bounded lookback retains requests pushed out of the ordinary display tail.

    Only request IDs/indexes and state enums are kept while scanning. Neither
    question text nor answer text is retained in the cache or session result.
    """
    stat = path.stat()
    signature = (stat.st_ino, stat.st_size, stat.st_mtime_ns)
    cached = _ASYNC_QUESTION_CACHE.get(str(path))
    if cached and cached[0] == signature:
        return cached[1]
    pending = {}
    terminal = ("task_complete", "turn_complete", "turn_aborted", "turn_failed", "error")
    markers = (b"request_user_input_async", b"<send_user_message_question_reply>") + tuple(
        ('"' + name + '"').encode() for name in terminal)
    with path.open("rb") as stream:
        offset = max(0, stat.st_size - TIMING_SCAN_BYTES)
        stream.seek(offset)
        if offset:
            stream.readline()  # Ignore a partial record at the scan boundary.
        data = stream.read(max(0, stat.st_size - stream.tell()))
        for line in data.splitlines(keepends=True):
            if not line.endswith(b"\n"):
                continue
            if not any(marker in line for marker in markers) and not (
                    any(marker in line for marker in (b"function_call_output", b"custom_tool_call_output"))
                    and any(key.encode() in line for key in pending)):
                continue
            try:
                record = json.loads(line)
            except (ValueError, UnicodeDecodeError):
                continue
            payload = record.get("payload") if isinstance(record, dict) else None
            if not isinstance(payload, dict):
                continue
            kind, event = record.get("type"), payload.get("type")
            if kind == "event_msg" and event in terminal:
                pending.clear()
            elif kind == "response_item":
                call_id = _clean(payload.get("call_id"), 128)
                if (event in ("function_call", "custom_tool_call") and call_id
                        and str(payload.get("name", "")).rsplit(".", 1)[-1] == "request_user_input_async"):
                    try:
                        arguments = payload.get("arguments", {})
                        arguments = json.loads(arguments) if isinstance(arguments, str) else arguments
                    except (ValueError, TypeError):
                        arguments = {}
                    questions = arguments.get("questions") if isinstance(arguments, dict) else None
                    pending[call_id] = ({index: _async_question_state(question)
                                        for index, question in enumerate(questions)}
                                       if isinstance(questions, list) and questions else {-1: "question"})
                elif event in ("function_call_output", "custom_tool_call_output") and call_id in pending:
                    try:
                        output = payload.get("output", {})
                        output = json.loads(output) if isinstance(output, str) else output
                    except (ValueError, TypeError):
                        output = {}
                    if isinstance(output, dict) and (output.get("accepted") is False or output.get("isError") is True):
                        pending.pop(call_id, None)
                elif event == "message" and payload.get("role") == "user":
                    for request_id, index in _question_reply_ids(payload):
                        if request_id in pending:
                            pending[request_id].pop(index, None)
                            pending[request_id].pop(-1, None)
                            if not pending[request_id]:
                                pending.pop(request_id)
    result = ("waiting" if any("waiting" in questions.values() for questions in pending.values())
              else "question" if pending else "")
    if len(_ASYNC_QUESTION_CACHE) >= 128:
        _ASYNC_QUESTION_CACHE.clear()
    _ASYNC_QUESTION_CACHE[str(path)] = (signature, result)
    return result


def _log_session(path: Path, source: str, now: float, titles=None):
    identity, project, state, at = _identity(path), "", "stale", 0.0
    explicit_title = ""
    active = None
    has_codex_metadata = False
    started_at, ended_at, turn_id = 0.0, 0.0, ""
    for record in _records(path):
        kind = record.get("type")
        payload = record.get("payload")
        payload = payload if isinstance(payload, dict) else {}
        event = payload.get("type")
        timestamp = _stamp(record.get("timestamp", record.get("time")))
        next_state = None
        if source == "codex":
            record_turn = _clean(payload.get("turn_id"), 128)
            if record_turn and kind in ("event_msg", "turn_context", "token_usage_record"):
                if turn_id and record_turn != turn_id:
                    started_at, ended_at = 0.0, 0.0
                turn_id = record_turn
            if kind == "session_meta":
                has_codex_metadata = True
                origin = payload.get("source")
                if (isinstance(origin, dict) and "subagent" in origin) or payload.get("agent_path"):
                    return None  # Guardian and spawned agents must not take over the parent task.
                if payload.get("title") == "Guardian review":
                    return None
                identity = _clean(payload.get("id"), 128) or identity
                cwd = payload.get("cwd")
                project = Path(cwd).name if isinstance(cwd, str) else ""
                explicit_title = _title(payload.get("title")) or explicit_title
            if kind == "event_msg":
                if event == "task_started":
                    active, next_state = True, "working"
                    started_at, ended_at = timestamp, 0.0
                elif event in ("task_complete", "turn_complete"):
                    active, next_state = False, "done"
                    ended_at = timestamp
                elif event == "turn_aborted":
                    active, next_state = False, "idle"
                    ended_at = timestamp
                elif event in ("turn_failed", "error"):
                    active, next_state = False, "error"
                    ended_at = timestamp
                elif event in ("approval_request", "exec_approval_request", "request_permissions"):
                    next_state = "waiting"
                elif event == "request_user_input":
                    next_state = "question"
                elif event == "token_count" and active is not False:
                    # Tokens establish activity but never revoke a known completion.
                    next_state = state if state in ("waiting", "question") else "working"
            elif kind == "response_item":
                if event == "message" and payload.get("role") == "user":
                    active, next_state = True, "working"
                elif event in ("function_call", "custom_tool_call"):
                    name = str(payload.get("name", ""))
                    next_state = "question" if "request_user_input" in name else (
                        "waiting" if "request_permissions" in name or "exec_approval_request" in name else "working")
                    active = True
                elif event in ("reasoning", "function_call_output", "custom_tool_call_output") and active is not False:
                    next_state = "working"
                elif event == "message" and payload.get("role") == "assistant" and payload.get("phase") in ("final", "final_answer") and active is None:
                    next_state = "done"  # Legacy files without lifecycle events.
        elif source == "claude":
            if record.get("isSidechain") is True:
                continue
            identity = _clean(record.get("sessionId"), 128) or identity
            if kind == "custom-title":
                explicit_title = _title(record.get("customTitle")) or explicit_title
            cwd = record.get("cwd")
            if isinstance(cwd, str):
                project = Path(cwd).name
            message = record.get("message")
            message = message if isinstance(message, dict) else {}
            if kind == "assistant":
                reason = message.get("stop_reason")
                next_state = "done" if reason == "end_turn" else "working"
            elif kind == "user":
                next_state = "working"
            elif kind == "system" and record.get("subtype") == "api_error":
                next_state = "error"
        elif source == "kimi":
            event_data = record.get("event", payload)
            if not isinstance(event_data, dict):
                continue
            event = event_data.get("type")
            if event in ("TurnBegin", "turn.prompt"):
                started_at, ended_at = timestamp, 0.0
            elif event in ("TurnEnd", "turn.cancel", "StepInterrupted"):
                ended_at = timestamp
            if event == "step.end":
                reason = event_data.get("finishReason")
                next_state = "done" if reason == "end_turn" else "error" if reason == "error" else "working"
            else:
                next_state = {"turn.prompt": "working", "tool.call": "working", "tool.result": "working",
                              "permission.record_approval_result": "working", "TurnBegin": "working",
                              "ToolCall": "working", "ToolResult": "working", "ApprovalResponse": "working",
                              "step.begin": "working", "llm.request": "working", "StepBegin": "working",
                              "permission.request": "waiting", "ApprovalRequest": "waiting",
                              "QuestionRequest": "question", "turn.cancel": "idle",
                              "StepInterrupted": "idle", "TurnEnd": "done"}.get(event)
        if next_state is not None and timestamp >= at:
            state, at = next_state, timestamp
    if source == "codex" and not has_codex_metadata:
        return None  # Do not mistake an unidentifiable reviewer tail for a user task.
    row = _row(source, identity, state, at, project, now)
    if source == "codex" and row is not None and row["state"] in ("working", "question"):
        pending_state = _codex_async_question_pending(path)
        if pending_state:
            row["state"] = pending_state  # accepted:true acknowledges display, not an answer.
    if row is not None:
        row["title"] = (titles or {}).get(identity) or explicit_title or row["project"]
    if row is not None and source in ("codex", "kimi") and row["state"] != "stale":
        finished = row["state"] in ("done", "idle", "error")
        if source == "codex" and not started_at:
            started_at = _codex_start(path, turn_id, now, finished)
        end = ended_at if finished else now
        if (started_at and 0 <= now - started_at <= TIMING_MAX_AGE and end >= started_at
                and (finished or not ended_at)):
            row["started_at"] = started_at
            row["elapsed_seconds"] = max(0, int(end - started_at))
    return row


def _sql(path: Path, query: str):
    wal, shm = Path(str(path) + "-wal"), Path(str(path) + "-shm")
    before = path.stat()
    has_wal = wal.exists()
    if has_wal and not shm.exists():
        raise sqlite3.OperationalError("WAL snapshot unavailable without creating shared memory")
    uri = path.resolve().as_uri() + "?mode=ro" + ("" if has_wal else "&immutable=1")
    with sqlite3.connect(uri, uri=True, timeout=0.15) as connection:
        connection.execute("PRAGMA query_only=ON")
        connection.row_factory = sqlite3.Row
        result = [dict(row) for row in connection.execute(query)]
    after = path.stat()
    if not has_wal and (before.st_mtime_ns != after.st_mtime_ns or before.st_size != after.st_size or wal.exists()):
        raise sqlite3.OperationalError("Database changed while reading")
    return result


def _normalize(raw: Any) -> str:
    return {"busy": "working", "running": "working", "in_progress": "working", "working": "working",
            "thinking": "working", "reviewing": "working", "retry": "working",
            "waiting": "waiting", "waiting_for_input": "waiting", "needs_input": "waiting",
            "pending_approval": "waiting", "permission": "waiting", "question": "question",
            "complete": "done", "completed": "done", "done": "done", "success": "done",
            "failed": "error", "error": "error", "terminated": "idle", "cancelled": "idle",
            "interrupted": "idle", "idle": "idle"}.get(str(raw).lower(), "stale")


def _database(source: str, path: Path, now: float):
    if source == "workbuddy":
        columns = {item["name"] for item in _sql(path, "PRAGMA table_info(sessions)")}
        optional = (",last_activity_at AS activity_at" if "last_activity_at" in columns else "")
        optional += ",cwd" if "cwd" in columns else ""
        title_fields = ["NULLIF(custom_title,'')"] if "custom_title" in columns else []
        if "title" in columns:
            title_fields.append("title")
        if title_fields:
            optional += ",COALESCE(" + ",".join(title_fields) + ",'') AS display_title"
        query = ("SELECT id,status,updated_at" + optional + " FROM sessions WHERE deleted_at IS NULL "
                 "AND status != 'archived' ORDER BY updated_at DESC LIMIT 60")
    elif source == "zcode":
        query = "SELECT task_id AS id,task_status AS status,updated_at FROM tasks WHERE deleted=0 AND archived=0 ORDER BY updated_at DESC LIMIT 60"
    elif source == "opencode":
        query = """SELECT m.session_id AS id,m.time_updated AS updated_at,
          json_extract(m.data,'$.role') AS role,json_type(m.data,'$.error') AS error,
          json_extract(m.data,'$.time.completed') AS completed
          FROM message m JOIN session s ON s.id=m.session_id
          WHERE s.time_archived IS NULL ORDER BY m.time_updated DESC LIMIT 100"""
    elif source == "cursor":
        query = """SELECT h.composerId AS id,h.lastUpdatedAt AS updated_at,
          COALESCE(NULLIF(json_extract(h.value,'$.name'),''),json_extract(c.value,'$.name'),'') AS display_title,
          json_extract(h.value,'$.hasBlockingPendingActions') AS waiting,
          json_extract(c.value,'$.status') AS status,
          json_array_length(json_extract(c.value,'$.generatingBubbleIds')) AS generating
          FROM composerHeaders h LEFT JOIN cursorDiskKV c ON c.key='composerData:'||h.composerId
          WHERE COALESCE(h.isArchived,0)=0 AND COALESCE(h.isSubagent,0)=0
          ORDER BY h.lastUpdatedAt DESC LIMIT 60"""
    else:
        return []
    result, seen = [], set()
    for item in _sql(path, query):
        identity = str(item.get("id", ""))
        if identity in seen:
            continue
        if source == "opencode":
            if item.get("role") not in ("user", "assistant"):
                continue
            state = "error" if item.get("error") not in (None, "null") else (
                "done" if item["role"] == "assistant" and item.get("completed") is not None else "working")
        elif source == "cursor":
            state = "waiting" if item.get("waiting") else "working" if (
                item.get("generating", 0) or item.get("status") in ("generating", "running")) else (
                _normalize(item.get("status")) if item.get("status") in ("completed", "error", "failed") else "stale")
        else:
            state = _normalize(item.get("status"))
        seen.add(identity)
        project = ""
        if source == "workbuddy" and isinstance(item.get("cwd"), str):
            project = item["cwd"].replace("\\", "/").rstrip("/").rsplit("/", 1)[-1]
        row = _row(source, identity, state, _stamp(item.get("updated_at")), project, now)
        if row:
            row["title"] = _title(item.get("display_title")) or row["project"]
            if source == "workbuddy":
                activity_at = _stamp(item.get("activity_at"))
                if 0 < activity_at <= now + 30:
                    # Last activity is a selection hint, not proof of a turn start.
                    row["activity_at"] = activity_at
            result.append(row)
    return result


def _metadata_row(source: str, identity: Any, at: Any):
    """Historical records establish availability, never current agent activity."""
    return {"id": _clean(str(identity), 128), "source": source, "state": "stale",
            "project": "", "title": "", "updated_at": _stamp(at), "metadata_only": True}


def _cursor_sessions(path: Path, now: float, hook_dir: Optional[Path]):
    events = read_cursor_events(hook_dir)
    excluded, generations = set(), {}
    try:
        rows = _database("cursor", path, now) if path.exists() else []
        if events and path.exists():
            metadata = _sql(path, """SELECT h.composerId AS id,h.isArchived,h.isSubagent,
              h.lastUpdatedAt AS updated_at,
              COALESCE(NULLIF(json_extract(h.value,'$.name'),''),json_extract(c.value,'$.name'),'') AS display_title,
              json_extract(c.value,'$.latestChatGenerationUUID') AS generation_id
              FROM composerHeaders h LEFT JOIN cursorDiskKV c ON c.key='composerData:'||h.composerId""")
            excluded = {str(item["id"]) for item in metadata if item["isArchived"] or item["isSubagent"]}
            generations = {str(item["id"]): item for item in metadata}
    except (OSError, ValueError, sqlite3.Error):
        if not events:
            raise
        rows = []
    merged = {row["id"]: row for row in rows}
    for event in events:
        identity = event["id"]
        if identity in excluded:
            continue
        at = _stamp(event.get("updated_at"))
        metadata = generations.get(identity, {})
        # A cached earlier generation must not overwrite a newer database turn.
        if metadata.get("generation_id") and metadata["generation_id"] != event["generation_id"] and (
                _stamp(metadata.get("updated_at")) > at):
            continue
        previous = merged.get(identity)
        if previous and previous["updated_at"] > at and (
                previous["state"] in ("waiting", "question", "working") or event["state"] != "working"):
            continue
        row = _row("cursor", identity, event["state"], at, _clean(event.get("project")), now)
        if row is None:
            continue
        row["title"] = _title(metadata.get("display_title")) or (
            previous.get("title", "") if previous else "") or row["project"]
        started = _stamp(event.get("started_at"))
        if started and started <= at:
            row["started_at"] = started
            row["elapsed_seconds"] = int(max(0, (now if row["state"] == "working" else at) - started))
        row["generation_id"] = event["generation_id"]
        merged[identity] = row
    return list(merged.values())


def _metadata_files(root: Path, names=None, extensions=None):
    found, visited = [], 0
    for directory, dirs, files in os.walk(root, followlinks=False):
        base = Path(directory)
        dirs[:] = [name for name in dirs if not (base / name).is_symlink()
                   and name not in ("node_modules", ".git")] if len(base.relative_to(root).parts) < 5 else []
        for name in files:
            visited += 1
            if visited > 2000:
                return [path for _, path in sorted(found, reverse=True)[:MAX_FILES]]
            path = base / name
            if path.is_symlink() or (names is not None and name not in names) or (
                    extensions is not None and path.suffix not in extensions):
                continue
            found.append((path.stat().st_mtime, path))
    return [path for _, path in sorted(found, reverse=True)[:MAX_FILES]]


def _small_json(path: Path):
    with path.open("rb") as stream:
        data = stream.read(4 * 1024 * 1024 + 1)
    if len(data) > 4 * 1024 * 1024:
        return None
    try:
        return json.loads(data)
    except (ValueError, UnicodeDecodeError):
        return None


def _metadata(source: str, path: Path):
    rows = []
    if source == "mimo":
        # The installed schema exposes task_status, but this machine has no rows
        # with which to validate its lifecycle. Do not invent a status mapping.
        for item in _sql(path, "SELECT session_id,updated_at FROM role_chat_record ORDER BY updated_at DESC LIMIT 40"):
            rows.append(_metadata_row(source, item["session_id"], item["updated_at"]))
    elif source == "zed":
        for item in _sql(path, "SELECT id,updated_at FROM threads WHERE parent_id IS NULL ORDER BY updated_at DESC LIMIT 40"):
            rows.append(_metadata_row(source, item["id"], item["updated_at"]))
    elif source == "antigravity":
        records = _sql(path, "SELECT value FROM ItemTable WHERE key='chat.ChatSessionStore.index'")
        for record in records:
            index = json.loads(record["value"])
            entries = index.get("entries", {}) if isinstance(index, dict) else {}
            if isinstance(entries, dict):
                for identifier, entry in list(entries.items())[:MAX_FILES]:
                    entry = entry if isinstance(entry, dict) else {}
                    rows.append(_metadata_row(source, identifier, entry.get("lastUpdated", entry.get("updatedAt", 0))))
    elif source == "gemini":
        for file in _metadata_files(path, extensions={".json", ".jsonl"}):
            if "chats" not in file.relative_to(path).parts:
                continue
            records = _records(file) if file.suffix == ".jsonl" else [_small_json(file)]
            for record in records:
                if isinstance(record, dict) and isinstance(record.get("sessionId"), str):
                    rows.append(_metadata_row(source, record["sessionId"], record.get("lastUpdated", record.get("startTime"))))
                    break
    elif source == "copilot":
        # The installed CLI has workspace.yaml but no events.jsonl. Read only
        # its identity/time scalars; task text and workspace paths are not kept.
        for file in _metadata_files(path, names={"workspace.yaml"}):
            values = {}
            with file.open("r", encoding="utf-8") as stream:
                for line in stream.read(16384).splitlines():
                    if line.startswith((" ", "\t")) or ":" not in line:
                        continue
                    key, value = line.split(":", 1)
                    if key in ("id", "updated_at", "created_at"):
                        values[key] = value.strip().strip("\"'")
            if values.get("id"):
                rows.append(_metadata_row(source, values["id"], values.get("updated_at", values.get("created_at"))))
    elif source == "nowledge":
        for file in _metadata_files(path, extensions={".jsonl"}):
            for record in _records(file):
                if isinstance(record.get("event_type"), str) and record.get("id"):
                    rows.append(_metadata_row(source, record["id"], record.get("created_at")))
    unique = {row["id"]: row for row in rows}
    return sorted(unique.values(), key=lambda row: -row["updated_at"])[:MAX_FILES]


def fetch_state(home: Optional[Path] = None, now: Optional[float] = None,
                paths: Optional[Dict[str, Path]] = None,
                grok_cache: Optional[Path] = None,
                cursor_hooks: Optional[Path] = None) -> Dict[str, Any]:
    """Return display-safe local state. Missing/unverified sources remain explicit.

    ``paths`` and ``now`` allow isolated deterministic tests; no agent is launched
    and no settings, hooks, SQLite journals or session files are written.
    Explicit ``home``/``paths`` disable real runtime caches unless ``grok_cache``
    or ``cursor_hooks`` is supplied. Ordinary no-argument calls use runtime data.
    """
    cache_path = grok_cache if grok_cache is not None else (
        None if home is not None or paths is not None else GROK_LIVE_CACHE)
    cursor_hook_dir = cursor_hooks if cursor_hooks is not None else (
        None if home is not None or paths is not None else CURSOR_HOOK_DIR)
    now = time.time() if now is None else now
    paths = source_paths(home) if paths is None else paths
    sessions, health = [], []
    for source, path in paths.items():
        path = Path(path)
        status = {"id": source, "name": SOURCE_NAMES.get(source, source),
                  "available": path.exists(), "supported": source in LOCAL_ADAPTERS,
                  "capability": "metadata" if source in METADATA_ADAPTERS else "lifecycle",
                  "status": "missing", "session_count": 0}
        if source == "cursor" and cursor_hook_dir is not None and Path(cursor_hook_dir).is_dir():
            status["available"] = True
        if not status["available"]:
            health.append(status)
            continue
        if not status["supported"]:
            status["status"] = "unverified"
            health.append(status)
            continue
        try:
            if source in ("codex", "claude", "kimi"):
                rows = []
                titles = _codex_titles(path.parent) if source == "codex" else {}
                for file in _files(path, source):
                    row = _log_session(file, source, now, titles)
                    if row is not None:
                        rows.append(row)
            elif source == "grok":
                rows, live_status = read_live_rows(path, cache_path, now)
                status.update(live_status)
            elif source == "cursor":
                rows = _cursor_sessions(path, now, cursor_hook_dir)
            elif source in METADATA_ADAPTERS:
                rows = _metadata(source, path)
            else:
                rows = _database(source, path, now)
            if source != "grok":
                status["status"] = "readable"
            status["session_count"] = len(rows)
            sessions.extend(rows)
        except (OSError, ValueError, sqlite3.Error):
            status["status"] = "unavailable"
            status["error"] = "本地数据暂不可读或结构尚未适配"
        health.append(status)
    sessions.sort(key=lambda row: (-row["updated_at"], row["source"], row["id"]))
    return {"sessions": sessions, "paused": False, "source_status": health}


read_state = fetch_state


if __name__ == "__main__":
    # Diagnostics contain lifecycle metadata only, never conversation content.
    print(json.dumps(fetch_state(), ensure_ascii=False))
