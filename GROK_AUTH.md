# Grok Bot 登录访问评审

用户已明确授权 Grok 登录访问。2026-11-07 本模块通过系统正常授权流程完成一次指定 Keychain 条目读取，`OSStatus 0`；返回数据仅在内存中检查访问成功并清零，没有输出/保存。此诊断未打开真实 secret store、没有发送 Grok RPC；状态接入是否成功需要由 worker 另行验证。`grok_status.py` 的网络 transport 必须显式注入。

当前唯一允许的服务 origin 是 **`https://api2.cursor.sh`**。2026-11-07 非秘密复核：Grok 主进程与 coordinator 已建立到代理地址 `198.18.0.4:443` 的连接；对官方域名做 DNS 查询得到 `api2.cursor.sh → 198.18.0.4`。`api3.cursor.sh → 198.18.0.23` 对应另一条连接，而安装包将它用于 telemetry。Info.plist 无 origin 覆盖，部署 URL 的两项 defaults 未设置，package 无 `sandOrbit` 标记；与静态默认值一致。没有读取进程环境或抓取网络流量。只能确认该 App 实际连接这个 origin，具体 status 方法是否对当前账号启用仍待授权后请求验证。客户端和认证 provider 均先核对固定白名单，不能用任意 HTTPS 地址替换。

## 权限范围

`ListGrokBotAgentStatuses` 是已安装 Grok Bot 0.78.4 内部协议的只读方法，但它使用正常 App 登录 access token。没有找到专属的只读 status OAuth scope、独立只读 token 或官方外部 token broker。凭据本身可能具有该账号的其他权限；只调用一个只读方法是本客户端的代码限制，不是服务端授予的只读权限。

用户授权的动作是：读取 Grok Bot 自身的加密登录存储；通过 macOS 对应 Keychain 项目申请解密所需的密码；在本进程内解密当前登录 access token；仅向已确认的官方服务发送 `ListGrokBotAgentStatuses`，请求体只有本地 roster 的 Agent ID。系统可能弹出钥匙串授权，用户可以拒绝。不会请求 refresh、转存 access/refresh token、改登录文件、改 Keychain ACL、打开 DevTools 或代替用户操作 Grok 窗口。

## 已核对的加密格式

本机 `/Applications/Grok Bot.app/Contents/Info.plist` 的 App 名为 `Grok Bot`；内嵌 Electron Framework 版本是 `42.11.16`。对应 [Electron 42.11.16 上游源码](https://github.com/electron/electron/blob/v42.11.16/shell/browser/electron_browser_main_parts.cc#L517) 在 macOS 使用 `app_name + " Safe Storage"` 作为 service、`app_name` 作为 account，但这不足以确定已有钥匙串条目。授权后的精确 service 元数据查询实际返回 **service `Grok Bot Safe Storage` / account `Grok Bot Key`**；`Grok Bot` 账号查询没有匹配项。helper 已改用实测账号。上游推导与既有条目为何不同尚未查明，不能把上游名称假设继续当成本机事实。

诊断同时确认 uid/euid/console uid 都是 501、Security session 有 GUI 且非 remote，默认钥匙串是 `login.keychain-db`。工具沙箱内旧 `SecKeychainFindGenericPassword` 元数据查询返回 `-50`，正常获准的沙箱外同服务查询可以读取属性；这不能直接解释为用户拒绝。现使用现代 `SecItemCopyMatching`，以 `kSecClassGenericPassword`、精确 service/account、`kSecReturnData=true`、`kSecMatchLimitOne` 查询。实际单次读取已成功，失败时只返回 OSStatus，不显示条目内容。

App 的 `main-core.cjs` 将 `safeStorage.encryptString(value)` 返回的 Buffer 存成 Base64。[同版本 Electron 同步 API](https://github.com/electron/electron/blob/v42.11.16/shell/browser/api/electron_api_safe_storage.cc#L185) 调用 Chromium OSCrypt；[DEPS](https://github.com/electron/electron/blob/v42.11.16/DEPS#L3) 对应 Chromium 148.0.7778.280。该版本 [macOS OSCrypt](https://github.com/chromium/chromium/blob/148.0.7778.280/components/os_crypt/sync/os_crypt_mac.mm#L111) 使用 PBKDF2-HMAC-SHA1、salt `saltysalt`、1003 次、16 字节 key；输出为 `v10` 三字节前缀后接 AES-128-CBC 密文，IV 是 16 个 ASCII 空格。CBC 通过 [AES 实现](https://github.com/chromium/chromium/blob/148.0.7778.280/crypto/aes_cbc.cc) 完成块填充；本模块使用 SDK 的 CommonCrypto PKCS7 选项。只接受 `v10`，对 `v11`、`v20`、其他前缀或明文包装直接报不支持，不猜解密算法。

macOS [Electron safeStorage 文档](https://www.electronjs.org/docs/latest/api/safe-storage) 说明密钥在 Keychain，其他应用通常需要用户覆盖授权。本实现将 Security.framework 返回的 CFData 限制为 4096 字节以内，复制到内存后释放 CFData/查询字典/字符串；不会创建条目或改 ACL，也不设置绕过交互的选项。CommonCrypto/SDK 常量及函数签名已核对本机 Xcode SDK。CBC 没有认证标签，错误 key 偶尔可产生合法 padding；后续还必须通过 UTF-8/登录格式/过期检查和服务端认证，不能将解密成功说成 token 已验证。

## 存储包装与当前账号

只读 `~/Library/Application Support/Grok Bot/sand-secrets.json`，拒绝文件软链接、超 1 MiB 文件、非 version 1。当前只确认文件存在，没有打开真实内容。App 中兼容名 `user-secrets.json` 本机不存在，本实现不搜索其他路径。

- 普通项是 Base64 safeStorage Buffer。旧包装是 `scoped:v1:<64位小写hex账号范围>:<Base64>`；选中账号和包装范围不一致时拒绝。App 的旧 `plaintext:v1:` 迁移路径不在本实现范围内。
- Cursor 分支：读取 `cursor-accounts` JSON 字符串，严格选择 `active` 指定账号的 `cursor-access-token`；兼容 App 的旧顶层 token。不会挑选“第一个账号”，不会迁移、刷新或解密 refresh token。选中账号不存在、token 无明确 JWT exp 或不足 30 秒有效期时失败。
- xAI 分支：仅当 `xai-identity-session` 存在、已配置的 HTTPS tenant 为 `api.cursor.<suffix>` 或 `api.cursor-staging.<suffix>`，且密文 JSON 中的 issuer 对应 `auth.grok.<suffix>` 或 `auth.grok-staging.<suffix>` 时接受。该 JSON 同时含 refresh token，但本模块不返回、不使用它。清理标记 `xai-identity-cleanup-pending` 存在即停止。默认 `api2.cursor.sh` 与此 tenant 分支不匹配时不会猜服务地址或降级到另一账号。
- 选中团队从对应身份的 team secret 读取；旧 scoped team 不能借给其他账号。未解密 machine ID、个人资料、其他账号、其他 secret。当前 headers 包含客户端类型/版本/系统/namespace 和隐私模式；尚未验证服务是否强制要求 App 的 checksum header。

`SavedGrokAuth(consent=False, base_url=..., clock=None, path=None, secret_loader=None, keychain_reader=None, decryptor=None)` 构造时无副作用。`.token()` 和 `.headers()` 默认抛 `GrokAuthorizationRequired`；只有 `consent is True` 才可能读取文件/Keychain。身份只缓存于长驻 worker 内存，剩余有效期不足 30 秒才重读，绝不刷新；`.invalidate()` 丢弃缓存，`.close()` 同时撤销该对象的许可。`AccessIdentity` 的 repr 隐去凭据。Python 不保证所有临时字符串都可擦除；没有承诺“内存中没有令牌”，只是不输出/落盘/转存。CommonCrypto 的可变 key/password/output buffer 在使用后清零。

当前生产白名单没有 xAI tenant，上述 xAI 解析仅作为已核对的格式分支保留，测试临时注入 `.example.test` fixture origin。遇到真实 xAI 登录会停止并要求先核定它对应的 origin，不自动扩大白名单。worker 如发现 App 登录文件变化或返回 401/403，应 `.invalidate()` 后重新读取当前身份；不要把旧缓存继续当作当前选中账号。

## Wire 与状态边界

`StatusClient(token_provider=auth.token, header_provider=auth.headers, transport=...)` 每次只构造一个 status RPC。transport 必须禁止重定向、限制响应体大小、保证 HTTPS、不要记录 header/body。默认无 transport，未获授权时也不会调用任何 provider。错误不回显服务正文、异常中的 token 或 request headers。窄 decoder 不遍历 `client`，因此不解码其中的 message/entry preview；也跳过活动详情、handoff 文本及 awaiting.reason 自由文本。未知 settlement outcome 返回 `unknown`。

`live.stale_after_ms` 已由本机 coordinator `X0` 的实际调度确认是 **TTL**：`remaining = (staleAfterMs > 0 ? staleAfterMs : 90000) - max(0, now - updatedAtMs)`。只有 `live.isRunning` 建立此定时器；过期清 running/工作任务，但保留 awaiting 和 handoff。请求完成时间不能冒充服务端更新时间，也不能延长已过期的工作状态。该接口没有任务开始字段，不能生成任务耗时。

`PYTHONDONTWRITEBYTECODE=1 python3 -m unittest test_grok_status test_grok_auth` 的 20 个自动化测试全部使用 fixture；CommonCrypto known-answer 使用 [Chromium `OSCryptMacTest.KnownAnswers`](https://github.com/chromium/chromium/blob/148.0.7778.280/components/os_crypt/sync/os_crypt_mac_unittest.mm) 的公开 `mock_password` / 32 字节顺序明文 / 既定密文。自动化测试不访问用户真实登录；上文记录的单次系统 Keychain 诊断是在用户授权后单独执行。
