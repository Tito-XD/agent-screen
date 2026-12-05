"""Read Grok roster metadata and an explicitly authorized local status cache.

No account/authentication blobs, transcripts, credentials, or network requests
are opened here. A separate opt-in worker owns the live cache.
"""
import base64
import datetime
import json
import math
from pathlib import Path
import re


CACHE_MAX_AGE = 20
MAX_ROWS = 100
MAX_JSON_BYTES = 4 * 1024 * 1024
LIVE_STATES = frozenset(("working", "question", "error", "done", "idle", "unknown"))


def _text(value, limit):
    return " ".join(value.split())[:limit] if isinstance(value, str) else ""


def _stamp(value):
    if isinstance(value, bool):
        return 0.0
    try:
        number = float(value)
        if not math.isfinite(number) or number <= 0:
            return 0.0
        return number / 1000 if number > 1e12 else number
    except (ValueError, TypeError):
        try:
            return datetime.datetime.fromisoformat(str(value).replace("Z", "+00:00")).timestamp()
        except (ValueError, TypeError, OverflowError):
            return 0.0


def _json(path):
    if path.is_symlink():
        raise ValueError("Grok metadata cannot be a symbolic link")
    with path.open("rb") as stream:
        data = stream.read(MAX_JSON_BYTES + 1)
    if len(data) > MAX_JSON_BYTES:
        raise ValueError("Grok metadata exceeds the size limit")
    return json.loads(data)


def _blob_metadata(path):
    """Decode allowlisted filename namespaces only; never open a transcript."""
    if path.suffix != ".blob" or path.is_symlink():
        return None
    try:
        name = base64.b32decode(path.stem.upper() + "=" * (-len(path.stem) % 8)).decode("utf-8")
    except (ValueError, UnicodeDecodeError):
        return None
    if name == "roster.last-roster":
        return "", "roster", None
    match = re.fullmatch(r"sand\.client\.slice\.account\.([^.]+)\.(.+)", name)
    if match is None:
        return None
    scope, suffix = match.groups()
    if suffix == "roster.last-roster":
        return scope, "roster", None
    transcript = re.fullmatch(r"transcript\.replicas\.([A-Za-z0-9_-]{1,256})", suffix)
    return (scope, "transcript", transcript.group(1)) if transcript else None


def _scoped_files(path, account_scope=None):
    path = Path(path)
    if path.is_symlink():
        raise ValueError("Grok metadata cannot be a symbolic link")
    candidates = path.glob("*.blob") if path.is_dir() else [path]
    entries = [(candidate, metadata) for candidate in candidates
               if (metadata := _blob_metadata(candidate)) is not None]
    scopes = {metadata[0] for _, metadata in entries}
    if account_scope is None:
        if len(scopes) > 1:
            raise ValueError("Grok has multiple accounts; select the current account scope")
        selected = next(iter(scopes), None)
    else:
        if not isinstance(account_scope, str) or account_scope not in scopes:
            raise ValueError("Grok account metadata is unavailable")
        selected = account_scope
    return selected, [(candidate, metadata) for candidate, metadata in entries
                      if metadata[0] == selected]


def _roster_items(candidate):
    document = _json(candidate)
    value = document.get("value") if isinstance(document, dict) else None
    rows = value.get("rows") if isinstance(value, dict) else None
    if not isinstance(rows, list):
        raise ValueError("Grok roster structure is unavailable")
    return [row for row in rows if isinstance(row, dict)]


def read_status_candidates(path, account_scope=None):
    """Status-query IDs from roster metadata and transcript *filenames* only.

    Multiple account namespaces require an explicitly selected scope. Unlisted
    IDs are discovery candidates, not evidence that a task is working; no title,
    message, lifecycle state, or task time is inferred from transcript files.
    """
    scope, entries = _scoped_files(path, account_scope)
    roster, visible, transcripts = set(), set(), set()
    hidden, removed = set(), set()
    for candidate, (_, kind, identifier) in entries:
        if kind == "transcript":
            transcripts.add(identifier)
            continue
        for item in _roster_items(candidate):
            identifier = item.get("id")
            if (not isinstance(identifier, str) or not identifier or len(identifier) > 256
                    or any(ord(c) < 33 or ord(c) > 126 for c in identifier)):
                continue
            roster.add(identifier)
            if item.get("isHiddenFromSidebar") is True:
                hidden.add(identifier)
            if item.get("isRemovedFromSidebar") is True:
                removed.add(identifier)
            if identifier not in hidden and identifier not in removed:
                visible.add(identifier)
    unlisted = transcripts - roster
    ids = sorted(visible) + sorted(transcripts - visible)
    return {"account_scope": scope, "agent_ids": ids[:MAX_ROWS],
            "unlisted_ids": sorted(unlisted)[:MAX_ROWS],
            "roster_count": len(roster), "visible_roster_count": len(visible),
            "transcript_filename_count": len(transcripts), "unlisted_count": len(unlisted),
            "hidden_count": len(hidden), "removed_count": len(removed),
            "candidate_count": len(ids), "truncated": len(ids) > MAX_ROWS}


def read_roster(path, account_scope=None):
    """Return explicit ID/title/project/time scalars from roster.last-roster only."""
    _, candidates = _scoped_files(path, account_scope)
    result = {}
    for candidate, (_, kind, _) in candidates:
        if kind != "roster":
            continue
        for item in _roster_items(candidate):
            if item.get("isRemovedFromSidebar") is True or item.get("isHiddenFromSidebar") is True:
                continue
            identifier = item.get("id")
            if not isinstance(identifier, str) or not identifier or len(identifier) > 256:
                continue
            row = {"id": identifier, "title": _text(item.get("title"), 2048) or _text(item.get("name"), 2048),
                   "updated_at": _stamp(item.get("updatedAt"))}
            location = item.get("path")
            if isinstance(location, str) and location.strip():
                row["project"] = _text(location.replace("\\", "/").rstrip("/").rsplit("/", 1)[-1], 96)
            previous = result.get(identifier)
            if previous is None or row["updated_at"] >= previous["updated_at"]:
                result[identifier] = row
    return sorted(result.values(), key=lambda row: (-row["updated_at"], row["id"]))[:MAX_ROWS]


def read_live_rows(path, cache_path, now):
    """Return observer rows and health from the version-1 local cache contract.

    Cache: {version:1, authorized:bool, ok:bool, checked_at:Unix seconds,
            rows:[{id,state,updated_at?:Unix seconds,settled_at?:Unix seconds}]}.
    Only a successful, authorized snapshot no older than 20 seconds provides
    lifecycle state. Missing/revoked authorization leaves roster-only metadata.
    ``cache_path=None`` disables cache access for isolated fixture reads.
    """
    cache_path = Path(cache_path) if cache_path is not None else None
    cache = None
    status = {"authorized": False, "capability": "metadata", "status": "readable"}
    try:
        if cache_path is not None and (cache_path.exists() or cache_path.is_symlink()):
            cache = _json(cache_path)
            if not isinstance(cache, dict):
                raise ValueError("Invalid Grok status cache")
            if cache.get("authorized") is True:
                status.update(authorized=True, capability="lifecycle")
        roster = read_roster(path)
    except (OSError, ValueError):
        status["status"] = "unavailable"
        return [], status
    metadata = [{**item, "source": "grok", "state": "stale", "project": item.get("project", ""),
                 "metadata_only": True} for item in roster]
    if cache is None or cache.get("authorized") is False:
        return metadata, status
    checked_at = _stamp(cache.get("checked_at"))
    if (cache.get("authorized") is not True or type(cache.get("version")) is not int or cache["version"] != 1
            or cache.get("ok") is not True or not checked_at or not 0 <= now - checked_at <= CACHE_MAX_AGE
            or not isinstance(cache.get("rows"), list) or len(cache["rows"]) > MAX_ROWS):
        status["status"] = "unavailable"
        return [], status
    by_id = {item["id"]: item for item in roster}
    rows, seen = [], set()
    for value in cache["rows"]:
        if (not isinstance(value, dict) or not isinstance(value.get("id"), str)
                or value.get("state") not in LIVE_STATES or value["id"] in seen):
            status["status"] = "unavailable"
            return [], status
        identifier = value["id"]
        seen.add(identifier)
        if identifier not in by_id:
            continue
        state = value["state"]
        stamp = _stamp(value.get("updated_at"))
        if state in ("done", "error"):
            stamp = _stamp(value.get("settled_at")) or stamp
            if not stamp or stamp > now:
                state = "stale"  # Never manufacture a completion timestamp.
            elif now - stamp > 15 * 60:
                state = "idle"
        row = {**by_id[identifier], "source": "grok", "state": state,
               "project": by_id[identifier].get("project", ""),
               "updated_at": stamp if 0 < stamp <= now else checked_at}
        if state == "stale":
            row["updated_at"] = 0.0
        rows.append(row)
    rows.extend(item for item in metadata if item["id"] not in seen)
    return rows, status
