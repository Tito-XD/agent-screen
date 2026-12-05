import json
import unittest
from unittest.mock import Mock

import grok_status as grok


def field(number, value):
    if isinstance(value, int):
        return grok._varint(number << 3) + grok._varint(value)
    if isinstance(value, str):
        value = value.encode()
    return grok._varint((number << 3) | 2) + grok._varint(len(value)) + value


def response(live=b"", agent_id="bot-one", client=b""):
    return field(1, field(1, agent_id) + field(2, live) + field(3, client))


class GrokStatusTests(unittest.TestCase):
    def test_request_contains_only_unique_explicit_ids(self):
        self.assertEqual(grok.encode_request(["a", "b", "a"]), b"\x0a\x01a\x0a\x01b")
        for ids in [[], [""], "a", ["a\n"], ["a" * 257], list(map(str, range(101)))]:
            with self.assertRaises(ValueError):
                grok.encode_request(ids)

    def test_client_and_activity_bytes_are_not_decoded(self):
        live = field(2, 1) + field(7, 1800000000000) + field(11, "session-one")
        # Invalid UTF-8 and invalid nested protobuf prove these are not traversed.
        live += field(5, b"\xffprivate activity") + field(10, b"\xffprivate instruction")
        rows = grok.decode_response(response(live, client=b"\xffprivate preview"))
        self.assertTrue(rows[0]["live"]["is_running"])
        self.assertEqual(rows[0]["live"]["updated_at_ms"], 1800000000000)
        self.assertNotIn("private", json.dumps(rows))
        self.assertNotIn("started_at", json.dumps(rows))

    def test_awaiting_and_settlement_expose_lifecycle_only(self):
        awaiting = field(2, b"\xffprivate question") + field(3, 123)
        settled = field(1, "turn-one") + field(2, "success") + field(3, 456)
        live = field(6, awaiting) + field(16, settled) + field(8, 999) + field(13, 1)
        row = grok.decode_response(response(live))[0]["live"]
        self.assertEqual(row["awaiting"], {"since_ms": 123})
        self.assertEqual(row["last_turn_settlement"],
                         {"turn_id": "turn-one", "outcome": "success", "settled_at_ms": 456})
        self.assertTrue(row["has_running_subagents"])
        for outcome in ["error", "cancelled", "new-private-value"]:
            data = response(field(16, field(2, outcome)))
            actual = grok.decode_response(data)[0]["live"]["last_turn_settlement"]["outcome"]
            self.assertEqual(actual, outcome if outcome != "new-private-value" else "unknown")

    def test_unknown_fields_skip_and_malformed_fail_closed(self):
        self.assertEqual(grok.decode_response(field(99, b"private")), [])
        for data in [b"\x00", b"\x0a\x06bad", b"\x80" * 11, b"\x0b",
                     response(field(7, (1 << 64) - 1)), b"\x0a\x00",
                     response(field(2, "wrong wire"))]:
            with self.assertRaises(grok.GrokProtocolError):
                grok.decode_response(data)
        with self.assertRaises(grok.GrokProtocolError):
            grok.decode_response(b"x" * (grok.MAX_RESPONSE_BYTES + 1))

    def client(self, transport):
        return grok.StatusClient(token_provider=lambda: "fixture-token",
                                 header_provider=lambda: {"x-cursor-client-type": "sand"},
                                 transport=transport)

    def test_default_never_fetches_credentials_or_network(self):
        network = Mock()
        with self.assertRaises(grok.GrokAuthorizationRequired):
            grok.StatusClient(transport=network).list_statuses(["bot-one"])
        network.assert_not_called()
        provider = Mock()
        with self.assertRaises(grok.GrokTransportError):
            grok.StatusClient(token_provider=provider, header_provider=provider).list_statuses(["bot-one"])
        provider.assert_not_called()

    def test_injected_request_filters_unrequested_agents_and_discards_auth(self):
        seen = {}
        def transport(url, headers, body, timeout):
            seen.update(url=url, header_ref=headers, header_copy=dict(headers), body=body)
            return 200, {"Content-Type": "application/proto"}, response() + response(agent_id="other")
        client = self.client(transport)
        self.assertEqual(len(client.list_statuses(["bot-one"])), 1)
        self.assertTrue(seen["url"].endswith(grok.METHOD_PATH))
        self.assertEqual(seen["header_copy"]["authorization"], "Bearer fixture-token")
        self.assertEqual(seen["body"], field(1, "bot-one"))
        self.assertEqual(seen["header_ref"], {})
        self.assertNotIn("fixture-token", repr(client.__dict__))

    def test_errors_never_include_raw_service_or_auth_data(self):
        for status in [401, 403, 500]:
            with self.assertRaises(Exception) as caught:
                self.client(lambda *a: (status, {}, b"private-service-error")).list_statuses(["bot-one"])
            self.assertNotIn("private", str(caught.exception))
        def fails(*args):
            raise RuntimeError("fixture-token private response")
        with self.assertRaises(grok.GrokTransportError) as caught:
            self.client(fails).list_statuses(["bot-one"])
        self.assertNotIn("fixture", str(caught.exception))
        with self.assertRaises(grok.GrokProtocolError):
            self.client(lambda *a: (200, {"content-type": "application/json"}, b"{}")).list_statuses(["bot-one"])

    def test_header_injection_and_non_https_rejected(self):
        for origin in ["http://example.com", "https://example.com", "https://user:pass@example.com", "https://example.com/?x=1"]:
            with self.assertRaises(ValueError):
                grok.StatusClient(base_url=origin)
        transport = Mock()
        for extra in [{"authorization": "bad"}, {"x-request-id": "bad\r\nvalue"}]:
            with self.assertRaises(grok.GrokAuthorizationRequired):
                grok.StatusClient(token_provider=lambda: "fixture", header_provider=lambda: extra,
                                  transport=transport).list_statuses(["bot-one"])
        transport.assert_not_called()


if __name__ == "__main__":
    unittest.main()
