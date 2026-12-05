#!/usr/bin/python3
"""Observe Cursor lifecycle events without retaining their conversation payload.

Register only EVENTS below, with failClosed:false. Permission/tool gates are
deliberately unsupported. Standard input is transient; only allowlisted scalar
metadata is written atomically to the local runtime directory.
"""

import argparse
import codecs
import fcntl
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sys
import tempfile
import time


STATE_DIR = Path.home() / ".cursor" / "agent-screen" / "events"
EVENTS = frozenset(("beforeSubmitPrompt", "afterShellExecution", "afterMCPExecution",
                    "afterFileEdit", "afterAgentThought", "afterAgentResponse", "stop"))
MAX_INPUT = 8 * 1024 * 1024
MAX_RECORD = 16384


class _Parser(argparse.ArgumentParser):
    def error(self, message):
        # argparse's default exit 2 means "deny" to Cursor, so configuration
        # errors must take the same quiet exit-1 path as runtime errors.
        raise ValueError("Invalid observer arguments")


def _identifier(value):
    return value if isinstance(value, str) and 0 < len(value) <= 128 and not any(
        ord(character) < 32 for character in value) else ""


def _generation(value):
    identifier = _identifier(value)
    # Cursor's extra thinking-block callbacks append an index/random suffix to
    # the turn UUID. Submit, tool, response and stop callbacks keep the base UUID.
    match = re.fullmatch(r"([a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12})-\d+-[a-z0-9]{4}", identifier)
    return match.group(1) if match else identifier


def _read(path):
    try:
        with Path(path).open("rb") as stream:
            data = stream.read(MAX_RECORD + 1)
        value = json.loads(data) if len(data) <= MAX_RECORD else None
        return value if isinstance(value, dict) else {}
    except (OSError, ValueError, UnicodeDecodeError):
        return {}


def record_event(payload, state_dir=STATE_DIR, now=None):
    """Persist one allowlisted event; return the event's non-mutating response.

    A late stop for an older generation never closes the current generation.
    Timestamps come from this event invocation, never file modification times.
    """
    if not isinstance(payload, dict) or payload.get("hook_event_name") not in EVENTS:
        raise ValueError("Unsupported observation event")
    event = payload["hook_event_name"]
    response = {"continue": True} if event == "beforeSubmitPrompt" else {}
    identity = _identifier(payload.get("conversation_id")) or _identifier(payload.get("session_id"))
    generation = _generation(payload.get("generation_id"))
    if not identity or not generation:
        raise ValueError("Missing lifecycle identity")
    # No transcript is opened. Its path is used only to exclude child agents.
    transcript = payload.get("transcript_path")
    if payload.get("is_subagent") is True or payload.get("subagent_type") or (
            isinstance(transcript, str) and "subagents" in transcript.replace("\\", "/").split("/")):
        return response
    at = time.time() if now is None else float(now)
    if not math.isfinite(at) or at <= 0:
        raise ValueError("Invalid event timestamp")
    state = {"completed": "done", "aborted": "idle", "error": "error"}.get(
        payload.get("status"), "stale") if event == "stop" else "working"
    roots = payload.get("workspace_roots")
    project = ""
    if isinstance(roots, list) and roots and isinstance(roots[0], str):
        project = " ".join(roots[0].replace("\\", "/").rstrip("/").rsplit("/", 1)[-1].split())[:96]
    directory = Path(state_dir)
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    name = hashlib.sha256(identity.encode("utf-8")).hexdigest() + ".json"
    path = directory / name
    descriptor = os.open(str(directory / ".lock"), os.O_CREAT | os.O_RDWR, 0o600)
    with os.fdopen(descriptor, "a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        previous = _read(path)
        previous_generation = _generation(previous.get("generation_id"))
        history = list(dict.fromkeys(_generation(value) for value in previous.get("previous_generations", [])
                   if _identifier(value) and _generation(value) != previous_generation)) if isinstance(
                       previous.get("previous_generations"), list) else []
        if previous.get("id") == identity:
            if at < previous.get("updated_at", 0):
                return response
            if generation != previous_generation:
                if generation in history or event == "stop":
                    return response
                if previous_generation:
                    history = (history + [previous_generation])[-16:]
            elif previous.get("event") == "stop" and event != "beforeSubmitPrompt":
                # Asynchronously finishing post-tool hooks cannot resurrect a
                # generation for which the explicit stop already arrived.
                return response
        same_generation = previous.get("id") == identity and previous_generation == generation
        record = {"version": 1, "id": identity, "generation_id": generation,
                  "state": state, "updated_at": at, "event": event,
                  "project": project or (previous.get("project", "") if same_generation else ""),
                  "previous_generations": history}
        started = previous.get("started_at") if same_generation else None
        if event == "beforeSubmitPrompt":
            started = at
        if isinstance(started, (int, float)) and not isinstance(started, bool) and 0 < started <= at:
            record["started_at"] = started
        descriptor, temporary = tempfile.mkstemp(prefix=".event-", dir=str(directory))
        try:
            with os.fdopen(descriptor, "w", encoding="utf-8") as stream:
                json.dump(record, stream, ensure_ascii=False, separators=(",", ":"))
                stream.flush()
                os.fsync(stream.fileno())
            os.replace(temporary, path)
        finally:
            try:
                os.unlink(temporary)
            except FileNotFoundError:
                pass
    return response


def read_events(state_dir):
    """Read bounded metadata snapshots only; fixture callers may disable them."""
    if state_dir is None:
        return []
    result = []
    for path in sorted(Path(state_dir).glob("*.json"))[:1000]:
        if path.is_symlink():
            continue
        record = _read(path)
        if record.get("version") != 1 or not _identifier(record.get("id")) or not _identifier(record.get("generation_id")):
            continue
        if record.get("event") not in EVENTS or record.get("state") not in ("working", "done", "idle", "error", "stale"):
            continue
        result.append({key: record[key] for key in (
            "id", "generation_id", "state", "updated_at", "project", "started_at") if key in record})
    return result


def _read_payload(stream):
    """Read one complete JSON object without requiring the writer to close stdin.

    ``read(n)`` can wait for EOF or n bytes. ``read1`` returns available bytes and
    raw_decode identifies the complete message, including multi-line and split
    UTF-8 input. This tolerates other runners keeping their input pipe open;
    Cursor 3.25.6's current executor explicitly closes stdin after writing JSON.
    """
    decoder = codecs.getincrementaldecoder("utf-8")()
    parser = json.JSONDecoder()
    text, received = "", 0
    while True:
        chunk = stream.read1(min(65536, MAX_INPUT + 1 - received))
        received += len(chunk)
        if received > MAX_INPUT:
            raise ValueError("Oversized hook input")
        text += decoder.decode(chunk, final=not chunk)
        candidate = text.lstrip()
        try:
            value, end = parser.raw_decode(candidate)
        except ValueError:
            if not chunk:
                raise ValueError("Incomplete hook input") from None
            continue
        if candidate[end:].strip() or not isinstance(value, dict):
            raise ValueError("Invalid hook message")
        return value


def main(argv=None):
    # Capture time before parsing/writing so overlapping hooks stay ordered.
    at = time.time()
    parser = _Parser(description="Observe Cursor lifecycle metadata")
    parser.add_argument("--state-dir", type=Path, default=STATE_DIR)
    try:
        arguments = parser.parse_args(argv)
        payload = _read_payload(sys.stdin.buffer)
        response = record_event(payload, arguments.state_dir, now=at)
        print(json.dumps(response, separators=(",", ":")))
        return 0
    except Exception:
        # Never print the exception/input: either may contain private payloads.
        # Exit 1 + failClosed:false uses Cursor's documented fail-open path.
        return 1


if __name__ == "__main__":
    sys.exit(main())
