import json
import unittest
from unittest.mock import Mock, patch

import grok_watch as watch
from grok_status import _varint


def field(number, value):
    if isinstance(value, int):
        return _varint(number << 3) + _varint(value)
    if isinstance(value, str):
        value = value.encode()
    return _varint(number << 3 | 2) + _varint(len(value)) + value


def state(identifier="agent-1", live=b"", client=b""):
    return field(6, field(1, field(1, identifier) + live) + field(2, 1) + field(3, client))


def transcript(body):
    entry = field(1, 3) + field(2, b"\xffprivate-kind") + field(3, body) + field(4, b"\xffprivate-blob")
    return field(2, field(1, "agent-1") + field(3, entry))


class Chunks:
    def __init__(self, data):
        self.data = data
        self.closed = False

    def __iter__(self):
        yield from self.data

    def close(self):
        self.closed = True


class GrokWatchTests(unittest.TestCase):
    def test_cold_start_and_verified_resume_request(self):
        self.assertEqual(watch.encode_request(), b"\x10\x01\x18\x01")
        cursor = {"agent_id": "a", "generation": 2, "after_updated_seq": 7, "session_id": "s"}
        expected = field(1, "a") + field(2, 2) + field(3, 7) + field(4, "s")
        self.assertEqual(watch.encode_request([cursor]), field(1, expected) + b"\x10\x01\x18\x01")
        for bad in [dict(cursor, generation=0, session_id=""), dict(cursor, generation=True),
                    dict(cursor, after_updated_seq=-1), dict(cursor, agent_id="a\n")]:
            with self.assertRaises(ValueError):
                watch.encode_request([bad])
        with self.assertRaises(ValueError):
            watch.encode_request([cursor, cursor])

    def test_state_returns_only_lifecycle_and_ignores_private_fields(self):
        live = field(2, 1) + field(7, 1234) + field(8, 90000) + field(11, "session")
        live += field(5, b"\xffprivate activity") + field(10, b"\xffprivate instruction")
        live += field(6, field(2, b"\xffprivate question") + field(3, 1230))
        live += field(16, field(1, "turn") + field(2, "success") + field(3, 1220))
        event = watch.decode_frame(state(live=live, client=b"\xffprivate preview"))
        row = event["statuses"][0]
        self.assertEqual(event["kind"], "agent_state")
        self.assertTrue(event["snapshot"])
        self.assertTrue(row["is_running"])
        self.assertEqual(row["live"]["awaiting"], {"since_ms": 1230})
        self.assertNotIn("private", json.dumps(event))
        self.assertNotIn("started_at", json.dumps(event))
        self.assertFalse(watch.decode_frame(state())["statuses"][0]["is_running"])

    def test_transcript_is_never_decoded_or_returned(self):
        self.assertEqual(watch.decode_frame(transcript(b"\xff")), {"kind": "rows_skipped"})
        with self.assertRaises(watch.GrokBodyLimitError):
            watch.decode_frame(transcript(b"private body"))
        for frame in (field(7, b"\xffprivate actions"), field(9, b"\xffprivate summary"),
                      field(10, b"\xffprivate roster"), field(12, b"\xffprivate title")):
            self.assertNotIn("private", json.dumps(watch.decode_frame(frame)))

    def test_body_limit_aborts_before_body_bytes_arrive(self):
        # Complete container/length headers, no body bytes: fail immediately.
        body_head = _varint(3 << 3 | 2) + _varint(400)
        entry_head = _varint(3 << 3 | 2) + _varint(len(body_head) + 400)
        row_head = _varint(2 << 3 | 2) + _varint(len(entry_head) + len(body_head) + 400)
        partial = row_head + entry_head + body_head
        header = b"\0" + (len(partial) + 400).to_bytes(4, "big")
        parser = watch.ConnectStreamParser()
        with self.assertRaises(watch.GrokBodyLimitError):
            parser.feed(header + partial)
        self.assertTrue(parser.closed)
        self.assertEqual(parser._buffer, b"")

    def test_chunk_boundaries_endstream_and_connection_events(self):
        wire = watch.envelope(field(1, field(1, b"\xffprivate-stream-id") + field(2, 123)))
        wire += watch.envelope(state(live=field(2, 1)))
        wire += watch.envelope(field(5, field(1, 234))) + watch.envelope(b"{}", 2)
        parser, events = watch.ConnectStreamParser(), []
        for byte in wire:
            events.extend(parser.feed(bytes((byte,))))
        parser.finish()
        self.assertEqual([event["kind"] for event in events], ["connected", "agent_state", "heartbeat", "end"])
        self.assertEqual(events[0], {"kind": "connected", "server_time_ms": 123})
        self.assertTrue(parser.closed)

    def test_compression_reserved_bits_sizes_and_truncation_fail(self):
        for header in (b"\1\0\0\0\0", b"\4\0\0\0\0",
                       b"\0" + (watch.MAX_FRAME_BYTES + 1).to_bytes(4, "big")):
            with self.assertRaises(watch.GrokProtocolError):
                watch.ConnectStreamParser().feed(header)
        parser = watch.ConnectStreamParser()
        parser.feed(watch.envelope(state()))
        with self.assertRaises(watch.GrokProtocolError):
            parser.finish()
        with self.assertRaises(watch.GrokProtocolError):
            watch.ConnectStreamParser().feed(b"x" * (watch.MAX_CHUNK_BYTES + 1))
        with patch.object(watch, "MAX_STREAM_BYTES", 8):
            with self.assertRaises(watch.GrokProtocolError):
                watch.ConnectStreamParser().feed(watch.envelope(state()))
        with patch.object(watch, "MAX_FRAMES", 1):
            with self.assertRaises(watch.GrokProtocolError):
                watch.ConnectStreamParser().feed(watch.envelope(state()) * 2)

    def test_malformed_nested_containers_and_oneof_fail(self):
        for frame in (field(2, field(3, b"\x80")), field(2, field(3, field(3, 1))),
                      field(2, field(3, 1)), field(2, 1), state() + state(),
                      field(6, field(1, b""))):
            with self.assertRaises(watch.GrokProtocolError):
                watch.decode_frame(frame)

    def test_endstream_error_never_exposes_message_and_trailing_data_fails(self):
        for payload in [b'{"error":{"code":"internal","message":"private"}}', b"not-json"]:
            with self.assertRaises((watch.GrokProtocolError, watch.GrokTransportError)) as error:
                watch.ConnectStreamParser().feed(watch.envelope(payload, 2))
            self.assertNotIn("private", str(error.exception))
        for payload in [watch.envelope(b"{}", 2) + watch.envelope(state()), watch.envelope(b"{}", 2) + b"x"]:
            with self.assertRaises(watch.GrokProtocolError):
                watch.ConnectStreamParser().feed(payload)

    def client(self, chunks, headers=None):
        return watch.WatchClient(token_provider=lambda: "fixture-token", header_provider=lambda: {},
                                 transport=lambda *args: (200, headers or {"content-type": "application/connect+proto"}, chunks))

    def test_default_does_not_read_auth_or_network(self):
        network, provider = Mock(), Mock()
        with self.assertRaises(watch.GrokAuthorizationRequired):
            watch.WatchClient(transport=network).open()
        network.assert_not_called()
        with self.assertRaises(watch.GrokTransportError):
            watch.WatchClient(token_provider=provider, header_provider=provider).open()
        provider.assert_not_called()

    def test_injected_transport_filtering_and_headers_are_not_retained(self):
        seen = {}
        chunks = Chunks([watch.envelope(state()) + watch.envelope(state("other")) + watch.envelope(b"{}", 2)])
        def transport(url, headers, body, timeout):
            seen.update(url=url, headers_ref=headers, headers_copy=dict(headers), body=body)
            return 200, {"content-type": "application/connect+proto"}, chunks
        client = watch.WatchClient(token_provider=lambda: "fixture-token", header_provider=lambda: {}, transport=transport)
        result = list(client.open(["agent-1"]))
        self.assertEqual(len(result[0]["statuses"]), 1)
        self.assertEqual(result[1]["statuses"], [])
        self.assertTrue(chunks.closed)
        self.assertEqual(seen["body"], watch.envelope(b"\x10\x01\x18\x01"))
        self.assertEqual(seen["headers_copy"]["connect-accept-encoding"], "identity")
        self.assertEqual(seen["headers_ref"], {})

    def test_cancellation_closes_transport_and_stops_pending_events(self):
        chunks = Chunks([watch.envelope(state()) * 2])
        subscription = self.client(chunks).open()
        iterator = iter(subscription)
        next(iterator)
        subscription.close()
        self.assertEqual(list(iterator), [])
        self.assertTrue(chunks.closed)
        self.assertTrue(subscription.parser.closed)
        unopened = self.client(Chunks([b"invalid"])).open()
        unopened.close()
        self.assertEqual(list(unopened), [])

    def test_rejected_headers_and_body_cap_close_transport(self):
        for headers in [{"content-type": "application/proto"},
                        {"content-type": "application/connect+proto", "connect-content-encoding": "gzip"},
                        {"content-type": "application/connect+proto", "content-encoding": "gzip"}]:
            chunks = Chunks([])
            with self.assertRaises(watch.GrokProtocolError):
                self.client(chunks, headers).open()
            self.assertTrue(chunks.closed)
        chunks = Chunks([watch.envelope(transcript(b"private body"))])
        with self.assertRaises(watch.GrokBodyLimitError):
            list(self.client(chunks).open())
        self.assertTrue(chunks.closed)


if __name__ == "__main__":
    unittest.main()
