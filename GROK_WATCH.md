# Grok watch adapter

`grok_watch.py` implements a bounded wire parser for the installed Grok Bot
0.78.4 App's `aiserver.v1.GrokBotService/WatchGrokBotTranscripts` method. It has
no network implementation, credential reader, blob fetcher or persistence.
Creating a client does not perform any I/O. A caller must explicitly provide
authentication and a cancelable transport.

This is **not a status-only endpoint**. The App protocol also sends transcript
row metadata and client state. The adapter requests `inline_body_max_bytes=1`,
examines only wire lengths in transcript rows, and aborts when an inline body
length exceeds one byte. It never decodes or returns any inline body, entry
kind, blob hash, client preview, activity text, failure summary or page title.
It never requests omitted bodies or blobs. One-byte bodies are skipped too.

## Verified installed schema

Source: the installed App archive, extracted read-only to
`/tmp/grok-app-inspect/dist__electron-main__proto.cjs` and
`/tmp/grok-app-inspect/dist__node-agent-coordinator__main.cjs`.
The generated descriptors identify the following protobuf fields:

| Message | Fields used or deliberately skipped |
| --- | --- |
| `WatchGrokBotTranscriptsRequest` | 1 repeated `cursors`; 2 optional bool `include_unlisted_agents`; 3 uint32 `inline_body_max_bytes` |
| `GrokBotTranscriptCursor` | 1 string `agent_id`; 2 uint32 `generation`; 3 uint64 `after_updated_seq`; 4 string `session_id` |
| `GrokBotTranscriptWatchFrame` | 1 `connected`; 2 `rows`; 3 `cleared`; 4 `cursor_too_old`; 5 `heartbeat`; 6 `agent_state`; 7 `computer_actions`; 8 `agent_state_changed`; 9 `turn_failed`; 10 `roster_changed`; 11 `box_state`; 12 `page_title_changed` (oneof) |
| `GrokBotTranscriptWatchAgentState` | 1 repeated `live`; 2 bool `snapshot`; 3 repeated `client` (skipped without traversal) |
| `GrokBotTranscriptWatchRows` | 3 repeated `entries` (wire structure inspected for body lengths only) |
| `GrokBotTranscriptEntry` | 3 optional bytes `body`; 7 bool `body_omitted`; all values are discarded |

The live-state fields use the same verified schema as `grok_status._live`:
agent ID is field 1; running/composing/retrying are 2/3/4; awaiting is 6;
updated timestamp and stale TTL are 7/8; session ID is 11; running subagents
is 13; settlement is 16. Activity, handoff instructions and task identifiers
are not decoded. Awaiting exposes only `since_ms`; settlement exposes only
turn ID, the allowlisted outcome and settled timestamp. No start time is
invented from `updated_at_ms`.

## What the byte cap proves, and what remains unverified

The installed coordinator defines `AQ=256*1024` and calls
`watch({cursors:Y,includeUnlistedAgents:true,inlineBodyMaxBytes:AQ},signal)`.
Its ordinary transcript reader handles `bodyOmitted` by re-listing omitted
entries, or reads a referenced blob. This is direct evidence of a positive
inline-byte limit and an omitted-body mechanism. Our adapter does neither
follow-up operation.

The installed client does **not** contain the server implementation, a minimum
allowed value, or proof that the server honors the value `1` without clamping.
The descriptor allows uint32 `1`; enforcement remains unverified until an
explicitly authorized bounded trial. If a larger inline body is declared, the
adapter raises `GrokBodyLimitError` immediately when its nested length header
arrives, without waiting for or decoding the body's bytes. Bytes already in
the transport's chunk may have arrived; no parser can prevent already-received
network bytes. No raw frame is persisted, logged or returned.

The App's `tI()` emits only real cached cursors with a known generation or
explicit session. Cold start has `cursors=[]`. This adapter mirrors that
default; the exact cold-start protobuf is `10 01 18 01`. A supplied cursor must
carry a real generation/session and sequence. Zero or maximal sequences are
not manufactured to pretend history can be omitted. `include_unlisted_agents`
is account-wide discovery, not an agent-ID filter. `open(agent_ids)` filters
only the sanitized returned states; it does not narrow the server's stream.

## API and transport boundary

```python
client = WatchClient(token_provider=provider.token,
                     header_provider=provider.headers,
                     transport=explicitly_authorized_transport)
with client.open(known_agent_ids) as subscription:
    for event in subscription:
        if event["kind"] == "agent_state":
            for status in event["statuses"]:
                consume_status(status)
```

Transport signature:
`transport(url, headers, framed_request, timeout) -> (status, headers, chunks)`.
`chunks` is an iterable of bytes with `close()` that interrupts pending reading.
The transport must refuse redirects, automatic decompression and raw logging;
limit chunks to 64 KiB; and impose a real wall-clock deadline. The only allowed
origin remains the independently verified `https://api2.cursor.sh`. This module
does not implement a transport or perform a trial.

The parser accepts at most 1 MiB per normal frame, 16 KiB per EndStream frame,
4 MiB total and 2,048 frames. It rejects compressed envelopes, reserved flags,
nonidentity HTTP/Connect encodings, malformed lengths, missing EndStream on
ordinary EOF, and bytes after EndStream. Explicit `close()` is cancellation and
does not require a successful EndStream. Errors contain no response body or
credential. Successful EndStream yields `{"kind":"end"}`; service errors are
reported generically, without their message/details.

Other frame kinds return only a name such as `rows_skipped` or `state_changed`;
they do not trigger additional RPCs. An invalidation event is not working/done
evidence. `agent_state` yields `{kind,snapshot,statuses}`; each status uses the
existing `{agent_id,is_running,live}` contract. An empty snapshot is not
fabricated activity.

Connect framing follows the [official streaming protocol](https://connectrpc.com/docs/protocol/#streaming-request):
one flags byte plus four unsigned big-endian length bytes; bit 0 is compression,
bit 1 is EndStream. Requests contain one ordinary framed protobuf message and
use `application/connect+proto`. Responses require the
[JSON EndStream frame](https://connectrpc.com/docs/protocol/#error-and-endstreamresponse);
HTTP 200 alone does not imply RPC success.

## Validation

`PYTHONDONTWRITEBYTECODE=1 python3 -m unittest test_grok_watch` runs synthetic
fixtures only. Tests cover exact requests, real cursor validation, lifecycle
extraction, invalid UTF-8 private values that remain untraversed, body-limit
failure before body arrival, arbitrary chunk boundaries, compression and size
rejection, malformed nested messages, EndStream errors, cancellation and
closing transports on failure. No live endpoint or login is used by tests.
