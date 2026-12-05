//! Reads the original App's selected login only after explicit local consent.
//! No refresh token is returned, used, persisted, or logged.
use anyhow::{anyhow, ensure, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::{Command, Stdio},
};

pub struct Identity {
    pub token: String,
    pub headers: BTreeMap<String, String>,
    pub expires_at: f64,
    pub scope: Option<String>,
}
impl Drop for Identity {
    fn drop(&mut self) {
        unsafe { self.token.as_bytes_mut().fill(0) }
        self.headers.clear();
    }
}
struct Secret(Vec<u8>);
impl Drop for Secret {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}
fn read_store(path: &Path) -> Result<Value> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| anyhow!("Grok 登录存储不可读"))?;
    let meta = file
        .metadata()
        .map_err(|_| anyhow!("Grok 登录存储不可读"))?;
    ensure!(
        meta.is_file() && meta.len() <= 1024 * 1024,
        "Grok 登录存储格式不支持"
    );
    let mut data = Secret(Vec::new());
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut data.0)
        .map_err(|_| anyhow!("Grok 登录存储读取失败"))?;
    ensure!(data.0.len() <= 1024 * 1024, "Grok 登录存储格式不支持");
    let store: Value =
        serde_json::from_slice(&data.0).map_err(|_| anyhow!("Grok 登录存储格式不支持"))?;
    ensure!(
        store.is_object() && store.get("version").map_or(true, |v| v.as_u64() == Some(1)),
        "Grok 登录存储格式不支持"
    );
    Ok(store)
}
fn keychain_password() -> Result<Secret> {
    ensure!(cfg!(target_os = "macos"), "Grok 登录读取仅支持 macOS");
    let output = Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            "Grok Bot Safe Storage",
            "-a",
            "Grok Bot Key",
            "-w",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| anyhow!("Grok 钥匙串访问未完成"))?;
    let mut bytes = Secret(output.stdout);
    ensure!(output.status.success(), "Grok 钥匙串访问未完成");
    if bytes.0.last() == Some(&b'\n') {
        bytes.0.pop();
    }
    ensure!(
        !bytes.0.is_empty() && bytes.0.len() <= 4096,
        "Grok 钥匙串条目格式不支持"
    );
    Ok(bytes)
}
pub fn decrypt_v10(ciphertext: &[u8], password: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        ciphertext.starts_with(b"v10")
            && ciphertext.len() >= 19
            && (ciphertext.len() - 3) % 16 == 0
            && ciphertext.len() <= 128 * 1024,
        "不支持的 Grok 密文版本或长度"
    );
    ensure!(!password.is_empty(), "Grok 解密环境不可用");
    #[cfg(not(target_os = "macos"))]
    {
        anyhow::bail!("Grok 解密仅支持 macOS")
    }
    #[cfg(target_os = "macos")]
    unsafe {
        type Derive = unsafe extern "C" fn(
            u32,
            *const u8,
            usize,
            *const u8,
            usize,
            u32,
            u32,
            *mut u8,
            usize,
        ) -> i32;
        type Crypt = unsafe extern "C" fn(
            u32,
            u32,
            u32,
            *const u8,
            usize,
            *const u8,
            *const u8,
            usize,
            *mut u8,
            usize,
            *mut usize,
        ) -> i32;
        struct Library(*mut libc::c_void);
        impl Drop for Library {
            fn drop(&mut self) {
                unsafe {
                    libc::dlclose(self.0);
                }
            }
        }
        let library = Library(libc::dlopen(
            c"/usr/lib/system/libcommonCrypto.dylib".as_ptr(),
            libc::RTLD_NOW,
        ));
        ensure!(!library.0.is_null(), "Grok 解密环境不可用");
        let derive = libc::dlsym(library.0, c"CCKeyDerivationPBKDF".as_ptr());
        let crypt = libc::dlsym(library.0, c"CCCrypt".as_ptr());
        ensure!(!derive.is_null() && !crypt.is_null(), "Grok 解密环境不可用");
        let derive: Derive = std::mem::transmute(derive);
        let crypt: Crypt = std::mem::transmute(crypt);
        let mut key = Secret(vec![0; 16]);
        let mut output = Secret(vec![0; ciphertext.len()]);
        let mut moved = 0usize;
        ensure!(
            derive(
                2,
                password.as_ptr(),
                password.len(),
                b"saltysalt".as_ptr(),
                9,
                1,
                1003,
                key.0.as_mut_ptr(),
                16
            ) == 0,
            "Grok 登录解密失败"
        );
        ensure!(
            crypt(
                1,
                0,
                1,
                key.0.as_ptr(),
                16,
                b"                ".as_ptr(),
                ciphertext[3..].as_ptr(),
                ciphertext.len() - 3,
                output.0.as_mut_ptr(),
                output.0.len(),
                &mut moved
            ) == 0
                && moved <= output.0.len(),
            "Grok 登录解密失败"
        );
        Ok(output.0[..moved].to_vec())
    }
}
fn unwrap(value: &Value, expected: Option<&str>) -> Result<(Vec<u8>, Option<String>)> {
    let mut value = value
        .as_str()
        .filter(|s| s.len() <= 256 * 1024)
        .ok_or_else(|| anyhow!("Grok 登录密文无效"))?;
    let mut scope = None;
    if value.starts_with("scoped:v1:") {
        let mut parts = value.splitn(4, ':');
        parts.next();
        parts.next();
        let selected = parts.next().unwrap_or("");
        ensure!(
            selected.len() == 64
                && selected
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "Grok 登录账号范围无效"
        );
        ensure!(
            expected.map_or(true, |s| s == selected),
            "Grok 登录账号范围不匹配"
        );
        scope = Some(selected.to_owned());
        value = parts.next().unwrap_or("");
    }
    let decoded = STANDARD
        .decode(value)
        .map_err(|_| anyhow!("Grok 登录密文编码无效"))?;
    ensure!(decoded.starts_with(b"v10"), "不支持的 Grok 密文版本");
    Ok((decoded, scope))
}
pub fn expiry(token: &str, now: f64) -> Result<f64> {
    let payload = token
        .split('.')
        .nth(1)
        .ok_or_else(|| anyhow!("Grok 登录已过期或需由原 App 刷新"))?;
    let payload = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|_| anyhow!("Grok 登录格式不支持"))?;
    let value: Value =
        serde_json::from_slice(&payload).map_err(|_| anyhow!("Grok 登录格式不支持"))?;
    let expiry = value["exp"]
        .as_f64()
        .filter(|v| v.is_finite() && *v > now + 30.)
        .ok_or_else(|| anyhow!("Grok 登录已过期或需由原 App 刷新"))?;
    Ok(expiry)
}
pub fn load_identity(path: &Path, consent: bool, now: f64) -> Result<Identity> {
    ensure!(consent, "尚未授权访问 Grok 登录身份");
    let store = read_store(path)?;
    ensure!(
        store.get("xai-identity-cleanup-pending").is_none(),
        "Grok 正在退出登录，请先在原 App 完成登录"
    );
    // The only verified/allowlisted endpoint is api2.cursor.sh, which cannot
    // serve an isolated xAI issuer. Never guess a different credential origin.
    ensure!(
        store.get("xai-identity-session").is_none(),
        "需先确认 Grok xAI 登录对应的官方服务地址"
    );
    let accounts = if let Some(accounts) = store.get("cursor-accounts") {
        let decoded: Value = serde_json::from_str(
            accounts
                .as_str()
                .ok_or_else(|| anyhow!("Grok 当前账号索引无效"))?,
        )
        .map_err(|_| anyhow!("Grok 当前账号索引无效"))?;
        ensure!(decoded["accounts"].is_object(), "Grok 当前账号索引无效");
        Some(decoded)
    } else {
        None
    };
    let scope = if let Some(a) = &accounts {
        Some(
            a["active"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow!("Grok 尚未选择当前账号"))?
                .to_owned(),
        )
    } else {
        None
    };
    let selected = if let Some(a) = &accounts {
        let selected = &a["accounts"][scope.as_deref().unwrap()];
        ensure!(selected.is_object(), "Grok 当前账号不存在");
        selected
    } else {
        &Value::Null
    };
    let wrapped = if selected.get("cursor-access-token").is_some() {
        &selected["cursor-access-token"]
    } else {
        let value = &store["cursor-access-token"];
        if accounts.is_some() {
            let (_, s) = unwrap(value, scope.as_deref())?;
            ensure!(s == scope, "Grok 当前账号缺少匹配的登录身份");
        }
        value
    };
    let (ciphertext, wrapped_scope) = unwrap(wrapped, scope.as_deref())?;
    let password = keychain_password()?;
    let mut plaintext = Secret(decrypt_v10(&ciphertext, &password.0)?);
    let token = String::from_utf8(std::mem::take(&mut plaintext.0))
        .map_err(|_| anyhow!("Grok 登录解密格式不支持"))?;
    ensure!(
        !token.is_empty() && token.len() <= 32768 && token.bytes().all(|b| (33..=126).contains(&b)),
        "Grok access token 格式不支持"
    );
    let expires_at = expiry(&token, now)?;
    let scope = scope.or(wrapped_scope);
    let mut headers = BTreeMap::from([
        ("x-ghost-mode".into(), "true".into()),
        ("x-cursor-client-type".into(), "sand".into()),
        ("x-cursor-client-source".into(), "sand-desktop".into()),
        ("x-cursor-client-version".into(), "0.78.4".into()),
        ("x-cursor-client-os".into(), "darwin".into()),
        ("x-sand-box-namespace".into(), "prod".into()),
    ]);
    let mut team_value = selected.get("cursor-selected-team-id");
    if team_value.is_none() {
        if let Some(candidate) = store.get("cursor-selected-team-id") {
            let (_, team_scope) = unwrap(candidate, None)?;
            if team_scope == scope || accounts.is_none() && team_scope.is_none() {
                team_value = Some(candidate);
            }
        }
    }
    if let Some(value) = team_value {
        let (data, _) = unwrap(value, scope.as_deref())?;
        let plain = Secret(decrypt_v10(&data, &password.0)?);
        let team = std::str::from_utf8(&plain.0).map_err(|_| anyhow!("Grok 团队范围无效"))?;
        ensure!(
            !team.is_empty()
                && team.len() <= 16
                && team.as_bytes()[0] != b'0'
                && team.bytes().all(|b| b.is_ascii_digit()),
            "Grok 团队范围无效"
        );
        headers.insert("x-cursor-team-id".into(), team.into());
    }
    Ok(Identity {
        token,
        headers,
        expires_at,
        scope,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consent_is_checked_before_file_access() {
        let e = load_identity(Path::new("/never-open-this"), false, 0.)
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("尚未授权"));
    }
    #[test]
    fn expired_tokens_do_not_refresh() {
        let token = format!("a.{}.c", URL_SAFE_NO_PAD.encode(br#"{"exp":100}"#));
        assert!(expiry(&token, 80.).is_err());
        assert_eq!(expiry(&token, 10.).unwrap(), 100.);
    }
    #[test]
    fn unsupported_ciphertext_rejected_before_platform_access() {
        assert!(decrypt_v10(b"v11invalid", b"pw").is_err());
    }
    #[test]
    fn scope_mismatch_is_closed() {
        let value = json_for_scope();
        assert!(unwrap(&value, Some(&"b".repeat(64))).is_err());
    }
    fn json_for_scope() -> Value {
        Value::String(format!(
            "scoped:v1:{}:{}",
            "a".repeat(64),
            STANDARD.encode(b"v10ciphertext")
        ))
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn chromium_official_known_answer() {
        let ciphertext=hex::decode("763130bf086d2056861a80de825fc935868630644f2ca187450213ae6681b4d643d19b2581c85c8878c1bc97e726a10e51ea77").unwrap();
        assert_eq!(
            decrypt_v10(&ciphertext, b"mock_password").unwrap(),
            (0u8..32).collect::<Vec<_>>()
        );
    }
    #[test]
    fn secret_store_rejects_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fixture.json");
        fs::write(&file, b"{\"version\":1}").unwrap();
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(file, &link).unwrap();
        assert!(read_store(&link).is_err());
    }
}
