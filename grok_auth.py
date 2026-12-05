"""Explicit-consent Grok Bot login provider; never invoked automatically.

See GROK_AUTH.md for the verified Electron/Chromium formats and permission scope.
No network, refresh-token use, credential export, Keychain writes, or logging.
"""

import base64
import ctypes
from dataclasses import dataclass, field
import json
import math
import os
from pathlib import Path
import re
import stat
import sys
import threading
import time
from urllib.parse import urlsplit

from grok_status import DEFAULT_BASE_URL, GrokAuthorizationRequired, validate_origin


KEYCHAIN_SERVICE = "Grok Bot Safe Storage"
KEYCHAIN_ACCOUNT = "Grok Bot Key"
_MAX_STORE = 1024 * 1024
_MAX_SECRET = 128 * 1024


@dataclass(repr=False)
class AccessIdentity:
    kind: str
    access_token: str = field(repr=False)
    headers: dict = field(repr=False)
    expires_at: float

    def __repr__(self):
        return f"AccessIdentity(kind={self.kind!r}, credentials=<redacted>)"


class SavedGrokAuth:
    """In-memory provider for one long-lived polling worker.

    Pass .token and .headers to StatusClient. Only explicit consent=True allows
    first use; construction is inert. Expired data is reread, never refreshed.
    """

    def __init__(self, *, consent=False, base_url=DEFAULT_BASE_URL, clock=None,
                 path=None, secret_loader=None, keychain_reader=None, decryptor=None):
        self._consent = consent
        self._clock = clock or time.time
        self._options = dict(base_url=base_url, path=path, secret_loader=secret_loader,
                             keychain_reader=keychain_reader, decryptor=decryptor)
        self._identity = None
        self._lock = threading.RLock()

    def _current(self):
        _require_consent(self._consent)
        with self._lock:
            now = self._clock()
            if self._identity is None or self._identity.expires_at <= now + 30:
                self._identity = None
                self._identity = load_identity(consent=True, now=now, **self._options)
            return self._identity

    def token(self):
        return self._current().access_token

    def headers(self):
        return dict(self._current().headers)

    def invalidate(self):
        with self._lock:
            self._identity = None

    def close(self):
        with self._lock:
            self._identity = None
            self._consent = False


def _require_consent(consent):
    if consent is not True:
        raise GrokAuthorizationRequired("尚未授权访问 Grok 登录身份")


def _read_store(path, *, consent=False):
    _require_consent(consent)
    try:
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
        with os.fdopen(descriptor, "rb") as handle:
            info = os.fstat(handle.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_size > _MAX_STORE:
                raise ValueError()
            raw = handle.read(_MAX_STORE + 1)
        if len(raw) > _MAX_STORE:
            raise ValueError()
        result = json.loads(raw)
        if not isinstance(result, dict) or result.get("version", 1) != 1:
            raise ValueError()
        return result
    except (OSError, ValueError, TypeError):
        raise GrokAuthorizationRequired("Grok 登录存储不可读或格式不支持") from None


def _keychain_password(*, consent=False):
    """Read exactly one generic-password item; macOS may request user approval."""
    _require_consent(consent)
    if sys.platform != "darwin":
        raise GrokAuthorizationRequired("此登录读取仅支持 macOS")
    security = ctypes.CDLL("/System/Library/Frameworks/Security.framework/Security")
    foundation = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
    release = foundation.CFRelease
    release.argtypes = [ctypes.c_void_p]
    release.restype = None
    create_string = foundation.CFStringCreateWithCString
    create_string.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_uint32]
    create_string.restype = ctypes.c_void_p
    create_dictionary = foundation.CFDictionaryCreate
    create_dictionary.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_void_p),
                                  ctypes.POINTER(ctypes.c_void_p), ctypes.c_long,
                                  ctypes.c_void_p, ctypes.c_void_p]
    create_dictionary.restype = ctypes.c_void_p
    copy_matching = security.SecItemCopyMatching
    copy_matching.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_void_p)]
    copy_matching.restype = ctypes.c_int32
    foundation.CFGetTypeID.argtypes = [ctypes.c_void_p]
    foundation.CFGetTypeID.restype = ctypes.c_ulong
    foundation.CFDataGetTypeID.argtypes = []
    foundation.CFDataGetTypeID.restype = ctypes.c_ulong
    foundation.CFDataGetLength.argtypes = [ctypes.c_void_p]
    foundation.CFDataGetLength.restype = ctypes.c_long
    foundation.CFDataGetBytePtr.argtypes = [ctypes.c_void_p]
    foundation.CFDataGetBytePtr.restype = ctypes.c_void_p
    constant = lambda library, name: ctypes.c_void_p.in_dll(library, name).value
    service = create_string(None, KEYCHAIN_SERVICE.encode(), 0x08000100)
    account = create_string(None, KEYCHAIN_ACCOUNT.encode(), 0x08000100)
    query, returned = None, ctypes.c_void_p()
    try:
        if not service or not account:
            raise GrokAuthorizationRequired("Grok 钥匙串查询初始化失败")
        pairs = [
            (constant(security, "kSecClass"), constant(security, "kSecClassGenericPassword")),
            (constant(security, "kSecAttrService"), service),
            (constant(security, "kSecAttrAccount"), account),
            (constant(security, "kSecReturnData"), constant(foundation, "kCFBooleanTrue")),
            (constant(security, "kSecMatchLimit"), constant(security, "kSecMatchLimitOne")),
        ]
        keys = (ctypes.c_void_p * len(pairs))(*(k for k, _ in pairs))
        values = (ctypes.c_void_p * len(pairs))(*(v for _, v in pairs))
        query = create_dictionary(None, keys, values, len(pairs),
                                  ctypes.byref(ctypes.c_byte.in_dll(foundation, "kCFTypeDictionaryKeyCallBacks")),
                                  ctypes.byref(ctypes.c_byte.in_dll(foundation, "kCFTypeDictionaryValueCallBacks")))
        if not query:
            raise GrokAuthorizationRequired("Grok 钥匙串查询初始化失败")
        status = copy_matching(query, ctypes.byref(returned))
        if status != 0:
            raise GrokAuthorizationRequired(f"Grok 钥匙串访问未完成（OSStatus {status}）")
        if not returned.value or foundation.CFGetTypeID(returned) != foundation.CFDataGetTypeID():
            raise GrokAuthorizationRequired("Grok 钥匙串条目格式不支持")
        length = foundation.CFDataGetLength(returned)
        pointer = foundation.CFDataGetBytePtr(returned)
        if not pointer or not 0 < length <= 4096:
            raise GrokAuthorizationRequired("Grok 钥匙串条目格式不支持")
        return bytearray(ctypes.string_at(pointer, length))
    finally:
        for reference in (returned.value, query, service, account):
            if reference:
                release(reference)


def decrypt_v10(ciphertext, password):
    """Pure in-memory Chromium macOS v10 decryption using CommonCrypto.

    This accepts supplied bytes only and never reads files/Keychain. It rejects
    every format except the documented synchronous macOS v10 envelope.
    """
    if (not isinstance(ciphertext, bytes) or not ciphertext.startswith(b"v10")
            or len(ciphertext) < 19 or (len(ciphertext) - 3) % 16
            or len(ciphertext) > _MAX_SECRET):
        raise GrokAuthorizationRequired("不支持的 Grok 密文版本或长度")
    if sys.platform != "darwin" or not isinstance(password, (bytes, bytearray)) or not password:
        raise GrokAuthorizationRequired("Grok 解密环境不可用")
    crypto = ctypes.CDLL("/usr/lib/system/libcommonCrypto.dylib")
    derive = crypto.CCKeyDerivationPBKDF
    derive.argtypes = [ctypes.c_uint32, ctypes.c_void_p, ctypes.c_size_t,
                       ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32,
                       ctypes.c_uint32, ctypes.c_void_p, ctypes.c_size_t]
    derive.restype = ctypes.c_int
    crypt = crypto.CCCrypt
    crypt.argtypes = [ctypes.c_uint32, ctypes.c_uint32, ctypes.c_uint32,
                      ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p,
                      ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p,
                      ctypes.c_size_t, ctypes.POINTER(ctypes.c_size_t)]
    crypt.restype = ctypes.c_int
    password_buffer = ctypes.create_string_buffer(bytes(password))
    key = ctypes.create_string_buffer(16)
    output = ctypes.create_string_buffer(len(ciphertext))
    moved = ctypes.c_size_t()
    try:
        # SDK constants: PBKDF2=2, HMAC-SHA1=1, decrypt=1, AES=0, PKCS7=1.
        if derive(2, password_buffer, len(password), b"saltysalt", 9, 1, 1003, key, 16):
            raise GrokAuthorizationRequired("Grok 登录解密失败")
        encrypted = ciphertext[3:]
        if crypt(1, 0, 1, key, 16, b" " * 16, encrypted, len(encrypted),
                 output, len(output), ctypes.byref(moved)):
            raise GrokAuthorizationRequired("Grok 登录解密失败")
        return output.raw[:moved.value]
    finally:
        for buffer in (password_buffer, key, output):
            ctypes.memset(ctypes.addressof(buffer), 0, ctypes.sizeof(buffer))


def _unwrap(value, expected_scope=None):
    if not isinstance(value, str) or len(value) > _MAX_SECRET * 2:
        raise GrokAuthorizationRequired("Grok 登录密文无效")
    scope = None
    if value.startswith("scoped:v1:"):
        parts = value.split(":", 3)
        if len(parts) != 4 or not re.fullmatch(r"[0-9a-f]{64}", parts[2]):
            raise GrokAuthorizationRequired("Grok 登录账号范围无效")
        scope, value = parts[2:]
        if expected_scope is not None and scope != expected_scope:
            raise GrokAuthorizationRequired("Grok 登录账号范围不匹配")
    try:
        decoded = base64.b64decode(value, validate=True)
    except (ValueError, TypeError):
        raise GrokAuthorizationRequired("Grok 登录密文编码无效") from None
    if not decoded.startswith(b"v10"):
        raise GrokAuthorizationRequired("不支持的 Grok 密文版本")
    return decoded, scope


def _expiry(token, now):
    try:
        encoded = token.split(".")[1]
        payload = json.loads(base64.urlsafe_b64decode(encoded + "=" * (-len(encoded) % 4)))
        expiry = payload["exp"]
        if isinstance(expiry, bool) or not isinstance(expiry, (int, float)) or not math.isfinite(expiry):
            raise ValueError()
        if expiry <= now + 30:
            raise ValueError()
        return float(expiry)
    except (ValueError, KeyError, IndexError, TypeError):
        raise GrokAuthorizationRequired("Grok 登录已过期或需由原 App 刷新") from None


def load_identity(*, consent=False, path=None, base_url=DEFAULT_BASE_URL,
                  now=None, secret_loader=None, keychain_reader=None, decryptor=None):
    """Load the selected identity only after explicit consent=True.

    Returned token is an ordinary App login token, NOT a read-only token.
    No refresh token is returned or used. All external dependencies are injectable
    for fixture tests. Unknown/ambiguous identities fail closed, without migration.
    """
    _require_consent(consent)  # Before touching even the secret path or libraries.
    base_url = validate_origin(base_url)
    now = time.time() if now is None else now
    loader = secret_loader or _read_store
    keychain = keychain_reader or _keychain_password
    decrypt = decryptor or decrypt_v10
    path = path or Path.home() / "Library/Application Support/Grok Bot/sand-secrets.json"
    try:
        store = loader(path, consent=True)
    except GrokAuthorizationRequired:
        raise
    except Exception:
        raise GrokAuthorizationRequired("Grok 登录存储读取失败") from None
    if not isinstance(store, dict) or store.get("version", 1) != 1:
        raise GrokAuthorizationRequired("Grok 登录存储格式不支持")
    if "xai-identity-cleanup-pending" in store:
        raise GrokAuthorizationRequired("Grok 正在退出登录，请先在原 App 完成登录")
    password = None

    def read(value, scope=None):
        nonlocal password
        ciphertext, wrapped_scope = _unwrap(value, scope)
        if password is None:
            password = bytearray(keychain(consent=True))
        try:
            return decrypt(ciphertext, password).decode("utf-8"), wrapped_scope
        except (UnicodeError, ValueError):
            raise GrokAuthorizationRequired("Grok 登录解密格式不支持") from None

    try:
        team_value, scope = None, None
        if "xai-identity-session" in store:
            # The app activates xAI identity only on supported isolated tenants.
            url = urlsplit(base_url)
            host = url.hostname or ""
            prefix = next((p for p in ("api.cursor.", "api.cursor-staging.") if host.startswith(p)), None)
            if url.scheme != "https" or prefix is None or url.username or url.password:
                raise GrokAuthorizationRequired("需先确认 Grok xAI 登录对应的官方服务地址")
            expected_issuer = "https://" + ("auth.grok." if prefix == "api.cursor." else "auth.grok-staging.") + host[len(prefix):]
            plaintext, _ = read(store["xai-identity-session"])
            identity = json.loads(plaintext)
            if not isinstance(identity, dict) or identity.get("v") != 1 or identity.get("issuer") != expected_issuer:
                raise GrokAuthorizationRequired("Grok xAI 登录服务不匹配")
            token = identity.get("accessToken")
            expires = identity.get("expiresAtMs")
            if isinstance(expires, bool) or not isinstance(expires, (float, int)) or not math.isfinite(expires) or expires <= (now + 30) * 1000:
                raise GrokAuthorizationRequired("Grok 登录已过期，请等待原 App 刷新")
            expiry, kind = expires / 1000, "xai"
            team_value = store.get("xai-identity-selected-team-id")
        else:
            selected = {}
            has_accounts = "cursor-accounts" in store
            if has_accounts:
                accounts = json.loads(store["cursor-accounts"])
                if not isinstance(accounts, dict) or not isinstance(accounts.get("accounts"), dict):
                    raise GrokAuthorizationRequired("Grok 当前账号索引无效")
                scope = accounts.get("active")
                if not isinstance(scope, str) or not scope:
                    raise GrokAuthorizationRequired("Grok 尚未选择当前账号")
                selected = accounts["accounts"].get(scope)
                if not isinstance(selected, dict):
                    raise GrokAuthorizationRequired("Grok 当前账号不存在")
                wrapped = selected.get("cursor-access-token")
                if wrapped is None:
                    # A migration record must prove that it belongs to the
                    # selected account. An unscoped legacy token cannot do so.
                    wrapped = store.get("cursor-access-token")
                    _, migration_scope = _unwrap(wrapped, scope)
                    if migration_scope != scope:
                        raise GrokAuthorizationRequired("Grok 当前账号缺少匹配的登录身份")
            else:
                wrapped = store.get("cursor-access-token")
            token, wrapped_scope = read(wrapped, scope)
            scope = scope or wrapped_scope
            expiry, kind = _expiry(token, now), "cursor"
            team_value = selected.get("cursor-selected-team-id")
            if team_value is None and "cursor-selected-team-id" in store:
                # Legacy unscoped team is accepted only with legacy token storage.
                candidate = store["cursor-selected-team-id"]
                _, team_scope = _unwrap(candidate)
                if team_scope == scope or not has_accounts and team_scope is None:
                    team_value = candidate
        if not isinstance(token, str) or not token or len(token) > 32768 or any(ord(c) < 33 or ord(c) > 126 for c in token):
            raise GrokAuthorizationRequired("Grok access token 格式不支持")
        headers = {"x-ghost-mode": "true", "x-cursor-client-type": "sand",
                   "x-cursor-client-source": "sand-desktop", "x-cursor-client-version": "0.78.4",
                   "x-cursor-client-os": "darwin", "x-sand-box-namespace": "prod"}
        if team_value is not None:
            team, _ = read(team_value, scope)
            if not re.fullmatch(r"[1-9][0-9]{0,15}", team):
                raise GrokAuthorizationRequired("Grok 团队范围无效")
            headers["x-cursor-team-id"] = team
        return AccessIdentity(kind, token, headers, expiry)
    except GrokAuthorizationRequired:
        raise
    except Exception:
        raise GrokAuthorizationRequired("Grok 登录身份格式不支持") from None
    finally:
        if password is not None:
            password[:] = b"\x00" * len(password)
