import base64
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import grok_auth as auth
import grok_status
from grok_status import GrokAuthorizationRequired


NOW = 1800000000
SCOPE = "a" * 64


def jwt(expiry=NOW + 3600):
    payload = base64.urlsafe_b64encode(json.dumps({"exp": expiry}).encode()).decode().rstrip("=")
    return "fixture." + payload + ".signature"


def wrapped(name, scope=None):
    encoded = base64.b64encode(b"v10" + name.encode()).decode()
    return f"scoped:v1:{scope}:{encoded}" if scope else encoded


class GrokAuthTests(unittest.TestCase):
    def load(self, store, plaintexts, **kwargs):
        self.loader = Mock(return_value=store)
        self.keychain = Mock(return_value=bytearray(b"fixture-key"))
        self.decrypt = Mock(side_effect=lambda data, password: plaintexts[data[3:].decode()].encode())
        return auth.load_identity(consent=True, secret_loader=self.loader,
                                  keychain_reader=self.keychain, decryptor=self.decrypt,
                                  now=NOW, **kwargs)

    def test_consent_required_before_every_external_read(self):
        read = Mock()
        for consent in (False, None, 1, "true"):
            with self.assertRaises(GrokAuthorizationRequired):
                auth.load_identity(consent=consent, secret_loader=read, keychain_reader=read)
        read.assert_not_called()
        with patch.object(auth.os, "open", read):
            with self.assertRaises(GrokAuthorizationRequired):
                auth._read_store("unused")
        with patch.object(auth.ctypes, "CDLL", read):
            with self.assertRaises(GrokAuthorizationRequired):
                auth._keychain_password()
        read.assert_not_called()

    def test_reads_only_selected_cursor_account_and_team(self):
        store = {"version": 1, "cursor-accounts": json.dumps({"active": SCOPE, "accounts": {
            SCOPE: {"cursor-access-token": wrapped("chosen"),
                    "cursor-refresh-token": wrapped("never-read-refresh"),
                    "cursor-selected-team-id": wrapped("team")},
            "b" * 64: {"cursor-access-token": wrapped("other-account")}}}),
            "unrelated-secret": wrapped("unrelated")}
        result = self.load(store, {"chosen": jwt(), "team": "42"})
        self.assertEqual(result.kind, "cursor")
        self.assertEqual(result.access_token, jwt())
        self.assertEqual(result.headers["x-cursor-team-id"], "42")
        self.assertEqual(self.decrypt.call_count, 2)
        self.keychain.assert_called_once_with(consent=True)
        self.assertNotIn(jwt(), repr(result))

    def test_legacy_scoped_store_and_foreign_team(self):
        store = {"cursor-access-token": wrapped("chosen", SCOPE),
                 "cursor-selected-team-id": wrapped("foreign", "b" * 64)}
        result = self.load(store, {"chosen": jwt()})
        self.assertNotIn("x-cursor-team-id", result.headers)
        self.assertEqual(self.decrypt.call_count, 1)

    def test_missing_current_account_never_selects_random_saved_account(self):
        for active in (None, "missing"):
            store = {"cursor-accounts": json.dumps({"active": active, "accounts": {
                "other": {"cursor-access-token": wrapped("private")}}})}
            with self.assertRaises(GrokAuthorizationRequired):
                self.load(store, {})
            self.keychain.assert_not_called()

    def test_active_account_without_token_rejects_unscoped_legacy_fallback(self):
        store = {"cursor-accounts": json.dumps({"active": SCOPE, "accounts": {SCOPE: {}}}),
                 "cursor-access-token": wrapped("previous-account")}
        with self.assertRaises(GrokAuthorizationRequired):
            self.load(store, {"previous-account": jwt()})
        self.keychain.assert_not_called()
        self.decrypt.assert_not_called()

    def test_account_index_without_active_rejects_legacy_fallback(self):
        for active in (None, "", "missing"):
            for legacy_scope in (None, SCOPE):
                store = {"cursor-accounts": json.dumps({"active": active, "accounts": {SCOPE: {}}}),
                         "cursor-access-token": wrapped("previous-account", legacy_scope)}
                with self.subTest(active=active, legacy_scope=legacy_scope):
                    with self.assertRaises(GrokAuthorizationRequired):
                        self.load(store, {"previous-account": jwt()})
                    self.keychain.assert_not_called()
                    self.decrypt.assert_not_called()

    def test_matching_scoped_migration_is_accepted_without_foreign_team(self):
        store = {"cursor-accounts": json.dumps({"active": SCOPE, "accounts": {SCOPE: {}}}),
                 "cursor-access-token": wrapped("chosen", SCOPE),
                 "cursor-selected-team-id": wrapped("unscoped-team")}
        result = self.load(store, {"chosen": jwt()})
        self.assertEqual(result.access_token, jwt())
        self.assertNotIn("x-cursor-team-id", result.headers)
        self.assertEqual(self.decrypt.call_count, 1)

    def test_migration_token_from_another_scope_is_rejected(self):
        store = {"cursor-accounts": json.dumps({"active": SCOPE, "accounts": {SCOPE: {}}}),
                 "cursor-access-token": wrapped("foreign", "b" * 64)}
        with self.assertRaises(GrokAuthorizationRequired):
            self.load(store, {"foreign": jwt()})
        self.keychain.assert_not_called()

    def test_selected_token_takes_priority_over_legacy_migration(self):
        store = {"cursor-accounts": json.dumps({"active": SCOPE, "accounts": {
                    SCOPE: {"cursor-access-token": wrapped("chosen")}}}),
                 "cursor-access-token": wrapped("previous-account", "b" * 64)}
        result = self.load(store, {"chosen": jwt()})
        self.assertEqual(result.access_token, jwt())
        self.assertEqual(self.decrypt.call_count, 1)

    def test_unscoped_legacy_token_without_account_index_is_accepted(self):
        result = self.load({"cursor-access-token": wrapped("legacy")}, {"legacy": jwt()})
        self.assertEqual(result.access_token, jwt())
        self.keychain.assert_called_once_with(consent=True)

    def test_expired_cursor_fails_without_refreshing_or_returning_token(self):
        with self.assertRaises(GrokAuthorizationRequired) as caught:
            self.load({"cursor-access-token": wrapped("old")}, {"old": jwt(NOW - 1)})
        self.assertNotIn(jwt(NOW - 1), str(caught.exception))

    def test_xai_requires_matching_tenant_and_ignores_refresh_field(self):
        data = {"v": 1, "issuer": "https://auth.grok.example.test", "clientId": "fixture",
                "accessToken": jwt(), "refreshToken": "private-refresh",
                "expiresAtMs": (NOW + 3600) * 1000}
        store = {"xai-identity-session": wrapped("xai")}
        # Simulated tenant only: production allowlist has no xAI tenant entry.
        with patch.object(grok_status, "ALLOWED_ORIGINS", {"https://api.cursor.example.test"}):
            result = self.load(store, {"xai": json.dumps(data)}, base_url="https://api.cursor.example.test")
        self.assertEqual(result.kind, "xai")
        self.assertNotIn("private-refresh", repr(result.__dict__))
        with self.assertRaises(GrokAuthorizationRequired):
            self.load(store, {"xai": json.dumps(data)})
        self.keychain.assert_not_called()

    def test_cleanup_pending_and_unknown_wrappers_never_prompt(self):
        stores = [{"xai-identity-cleanup-pending": "present"},
                  {"cursor-access-token": "plaintext:v1:bad"},
                  {"cursor-access-token": base64.b64encode(b"v20unknown").decode()},
                  {"version": 2}]
        for store in stores:
            with self.assertRaises(GrokAuthorizationRequired):
                self.load(store, {})
            self.keychain.assert_not_called()

    def test_readonly_fixture_file_and_symlink_rejection(self):
        with tempfile.TemporaryDirectory() as directory:
            p = Path(directory) / "fixture.json"
            p.write_text('{"version":1}')
            before = p.stat().st_mtime_ns
            self.assertEqual(auth._read_store(p, consent=True), {"version": 1})
            self.assertEqual(p.stat().st_mtime_ns, before)
            link = Path(directory) / "link.json"
            link.symlink_to(p)
            with self.assertRaises(GrokAuthorizationRequired):
                auth._read_store(link, consent=True)

    @unittest.skipUnless(sys.platform == "darwin", "CommonCrypto is macOS-only")
    def test_chromium_official_mac_known_answer(self):
        # Chromium OSCryptMacTest.KnownAnswers, not ciphertext generated by this code.
        # components/os_crypt/sync/os_crypt_mac_unittest.mm (Chromium 148).
        ciphertext = bytes.fromhex(
            "763130bf086d2056861a80de825fc935868630644f2ca187450213ae6681b4d643d19b"
            "2581c85c8878c1bc97e726a10e51ea77")
        self.assertEqual(auth.decrypt_v10(ciphertext, b"mock_password"), bytes(range(32)))
        # CBC has no authentication tag: a wrong key can accidentally have valid
        # padding, so only later UTF-8/JWT/server validation can reject that case.
        try:
            wrong = auth.decrypt_v10(ciphertext, b"wrong-fixture-password")
        except GrokAuthorizationRequired:
            pass
        else:
            self.assertNotEqual(wrong, bytes(range(32)))
        with self.assertRaises(GrokAuthorizationRequired):
            auth.decrypt_v10(b"v20" + ciphertext[3:], b"mock_password")

    def test_long_lived_provider_does_not_reread_per_poll(self):
        loader = Mock(return_value={"cursor-access-token": wrapped("chosen")})
        keychain = Mock(return_value=b"fixture-key")
        decrypt = Mock(return_value=jwt().encode())
        provider = auth.SavedGrokAuth(consent=True, clock=lambda: NOW,
                                      secret_loader=loader, keychain_reader=keychain,
                                      decryptor=decrypt)
        loader.assert_not_called()
        for _ in range(10):
            self.assertEqual(provider.token(), jwt())
            self.assertEqual(provider.headers()["x-ghost-mode"], "true")
        keychain.assert_called_once_with(consent=True)
        provider.invalidate()
        provider.token()
        self.assertEqual(keychain.call_count, 2)
        provider.close()
        with self.assertRaises(GrokAuthorizationRequired):
            provider.token()
        self.assertEqual(keychain.call_count, 2)

    def test_default_provider_is_inert(self):
        loader = Mock()
        provider = auth.SavedGrokAuth(secret_loader=loader, keychain_reader=loader)
        with self.assertRaises(GrokAuthorizationRequired):
            provider.headers()
        loader.assert_not_called()

    def test_unconfirmed_origin_rejected_before_login_file_read(self):
        loader = Mock()
        with self.assertRaises(ValueError):
            auth.load_identity(consent=True, base_url="https://unconfirmed.example.test",
                               secret_loader=loader)
        loader.assert_not_called()


if __name__ == "__main__":
    unittest.main()
