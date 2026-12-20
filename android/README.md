# Android / RG Rotate / BOOX

原生 Android 显示端，复用 Mac 的 Rust 状态采集、真实统计、MiSans 和现有主题。RG Rotate 使用 720×720 原生分辨率，支持单屏、两至四屏横排和四宫格。Mac 传输无损 PNG 底图，掌机本地绘制点阵、天空动效、宠物、逐字和切换动画。APK 不读取 Android 上其他应用的数据。已接入的 Claude Code 单次权限请求可由用户明确点选允许或拒绝。

## Agent Screen Ink

文石 Poke6S 使用独立的 `cafe.tito.agentscreen.ink`。原生竖屏 758×1024，白底黑字，保留 MiSans 字体和静态点阵。Ink 只读 Mac 的 `/v1/status`，不发送审批决定，也不改掌机的动画、方向、布局和亮度。

| [单任务](../docs/images/ink-poke6s.png) | [六任务](../docs/images/ink-tasks.png) | [空闲](../docs/images/ink-idle.png) |
| --- | --- | --- |
| ![单任务和系统负载](../docs/images/ink-poke6s.png) | ![待审批优先](../docs/images/ink-tasks.png) | ![空闲月历](../docs/images/ink-idle.png) |

图中为独立预览包在 Poke6S 上运行的合成示例。实际任务数量取决于 Mac 发来的页面，最多六项，固定审批时可能仅有一项。

先打开打包好的 Mac 版 Agent Screen，完成后台安装。如果之前没有配过 Android，且本机状态桥尚未运行，请在单独的终端执行 `"$HOME/Library/Application Support/Agent Screen/agent-screen" android-bridge` 并保持运行。已有状态桥时无需重复启动。

连接已允许 USB 调试的阅读器，在仓库根目录执行以下命令。Mac 1.6.0 内置的安装按钮仍提供彩屏版。

```sh
ANDROID_SDK_ROOT=/path/to/android-sdk bash android/build.sh --ink
python3 android/connect-usb.py --ink --install
```

重新插线后若转发消失，执行 `python3 android/connect-usb.py --ink`。接入多台设备时追加 `--serial 设备序列号`。文石如自动冻结 Ink，脚本仅启用这个包。USB 与已授权的无线掌机可以同时使用。Mac 当前只保留一台无线设备，确认新的无线配对会替换原授权。

- 点任务打开详情，左右轻触或滑动翻页，点左下角返回。点顶部打开刷新、休眠、配对与退出菜单。前台默认保持唤醒。
- 工作时约每 2 秒拉取一次状态，空闲时约 5 秒一次。时钟、用时与主机负载按分钟显示。单任务或空闲时，若有有效数据，显示 CPU、内存及最近三分钟趋势。底部条形图按各来源工作时长相对最长来源绘制。
- 没有持续动画、逐字、闪烁光标或自动翻页。标题、任务、统计分区按变化重绘。锁屏、暂停或来源失效时隐藏任务。传输中断时保留上次画面，顶部标记连接中断。
- 独立预览用 `bash android/build-ink-preview.sh`，包名为 `cafe.tito.agentscreen.ink.preview`，无联网权限。该包使用临时签名，重复构建后需要移除之前的预览包。正式版不含预览数据。

## 无线配对

使用 Mac 1.4.0 和 APK 0.10.0 或更新版本。不需要 adb、USB 调试或无线调试。

1. 在 Mac「设备 → Android」点「显示 APK」，将安装包传到 Android 并安装。使用相同签名可直接更新。
2. 让两端接入同一局域网。Android 可在「无线配对」中点「Wi-Fi 设置」选择网络，Mac 也可以接网线。
3. Mac 点「无线配对」。若有多个地址，先选 Android 能访问的网卡。两分钟内在 Android 打开「无线配对」，点选 Mac。已用 USB 连接过的设备可轻触画面进入「连接设置」。
4. 核对六位数字。一致时在 Mac 点「号码一致，配对」，再在 Android 点「完成配对」。数字不一致时取消。

Mac 每次只授权一台无线设备。Mac 确认替换后旧设备的无线凭据立即失效。取消或超时不会替换授权。在 Mac 点「取消配对」可撤销无线访问，USB 保持独立。关窗后连接继续，退出 App 后停止。重开 App 自动恢复已授权连接，添加新设备仍需手动开启配对。

**找不到 Mac** 时，直接输入 Mac 上显示的 IPv4 地址，不用输入协议或端口。确认两端允许本地网络访问、Mac 防火墙允许 Agent Screen 接入、路由器没有启用访客隔离。用设备名配对后，APK 断线时会尝试重新发现 Mac 并验证证书。手填 IP 后如果地址变化，需用新地址重新配对。

## USB 连接

1. 打开 [Mac 版 Agent Screen](https://github.com/Tito-XD/agent-screen/releases)，进入「设备」。安装包已内置 APK。若提示缺少 adb，按提示安装 Android 平台工具。
2. 在掌机开发者选项中开启 USB 调试，用数据线连接 Mac，解锁掌机并允许调试。
3. Mac 点「安装并连接」。确认掌机可能出现的安装提示。配对自动完成，无需输入地址或配对码。

重新插线后可再次点「安装并连接」。APK 会切换到 USB。原有的「手动配对」保留给自行运行显示桥的用户。

## 构建

需要 JDK 17、Android SDK Platform 35 和 Build Tools 35.0.0，无第三方 Java 依赖，也不需要 Gradle。SDK 可通过 [Android 官方命令行工具](https://developer.android.com/tools) 安装。

```sh
ANDROID_SDK_ROOT=/path/to/android-sdk ./android/build.sh
```

输出 `android/dist/agent-screen.apk`，支持 Android 8.0 及以上。当前是开发签名 APK；签名密钥保存在忽略提交的 `android/.local/debug.keystore`，保留该文件可覆盖更新而不丢配对。不要公开 `.local/`。

## 从终端运行

Mac 已安装并配置 Agent Screen，掌机开启 USB 调试并授权这台 Mac 后，从仓库根目录执行：

```sh
./android/run-usb.sh
# 多台设备时：
./android/run-usb.sh --serial YOUR_DEVICE_SERIAL
```

脚本构建统一后台，调用 `agent-screen android-bridge`，再安装 APK，通过 `adb reverse` 连接并配对。若 Mac App 已管理此连接，先退出 App 释放端口。支持 PATH、`android/.local/platform-tools/adb`、Android SDK 或 `ADB=/path/to/adb`。保持终端运行，Ctrl-C 只结束 Android 桥。原来的 SmallTV / Times Gate 服务与配置不变。

桥已启动时，重新插线后执行：

```sh
python3 android/connect-usb.py
```

配对凭据通过 stdin 写入应用私有目录，再由应用读取并删除；不会作为启动参数或日志输出。原生设置页也可修改地址和配对码。

## 操作

| 操作 | 功能 |
| --- | --- |
| 左右滑动、方向左右、摇杆左右、L1 / R1 | 切换自动、时钟、系统、天空、宠物 |
| A | 回到自动显示 |
| 轻触、START | 打开主题、显示设置和连接菜单 |
| X | 打开待确认的真实权限请求 |
| B / 返回 | 关闭菜单；回到自动；自动页再返回则退出 |

审批、问题和错误会优先固定显示，长正文沿用现有分页。自动页跟随 Mac 的工作和待机设置；缺少宠物素材时沿用天空回退。前台保持亮屏，夜间调暗开启时，00:00–07:00 将本应用亮度限制到 25%，退出后恢复系统亮度。

电脑 App 的“显示”页和 APK 的“显示设置”共用主机配置。主题、字号、标题、动画、点阵和颜色保持同步；Android 区域还包括屏幕布局、自动重力方向 / 四个手动方向、掌机亮度、夜间调暗和目标帧率。APK 每两秒同步设置，电脑 App 沿用三秒刷新。编辑时只提交变更字段，避免覆盖另一端修改的其他字段。连接地址、配对码仅保存在本机。

方向作用于整个应用界面，不依赖 RG 的系统屏幕旋转。手动 0° / 90° / 180° / 270° 相对默认画面旋转；自动模式使用重力方向，平放时保持上一方向，边界有滞回避免抖动。主题菜单、显示设置、连接设置、选择列表和状态条一起旋转；弹窗打开时改变方向也会跟随，编辑中的内容保留。系统输入法仍由 Android 管理。

会话新增、结束、换位和状态变化使用 Android 硬件画布上的缓出位移、淡入淡出和内容交叉淡化。后台提供稳定会话标识与区域，客户端只在语义或位置变化时启动过渡；点阵连续帧不会反复重启动画。过渡按屏幕刷新节奏绘制，独立于 PNG 到达速度。关闭“动画”立即切换；旧后台未提供区域信息时回退整帧显示。

Android 按屏幕刷新时间绘制，目标帧率可选 15 / 30 / 60 FPS，默认 30。退出前台、确认断线或来源失效时停止本地刷新。关闭动画后显示静态画面。

| 动画 | 掌机上的绘制方式 |
| --- | --- |
| 工作点阵 | 两端共用 `visuals/dot-matrix.json`，保留 13×13 网格和 3.2 秒周期。多个工作格共享一次计算。 |
| 天空 | Mac 更新天体、地平线、时间和天气文字。APK 计算云层、星光、流星、雨雪、闪电和雾的运动。无动态元素时停止重绘。 |
| 宠物 | APK 在后台按哈希下载并验证当前选中的透明图集，按素材原始帧时长在内存里播放。时间和天气文字保持在前景。 |
| 逐字 | Mac 提供 MiSans 完整字形和每行字素边界。掌机每 65 毫秒揭示一个字素，末尾光标闪两次。换页或收到相同内容时不会从头重播已读文字。 |

从 Mac 1.5.0 和 APK 0.11.0 起，掌机通过 `X-Agent-Local-Dots: 1` 协商本地点阵。Mac 1.6.0 和 APK 0.12.0 另用 `X-Agent-Local-Animations: 1` 启用其余三类动画。`X-Agent-Slots` 在 200 和 304 中返回协商结果和各格参数。旧版端继续使用本地点阵或完整 PNG。没有连续主机动画时每 250 毫秒检查一次画面，同一时间只发一个取帧请求。显示设置只接受白名单字段，不提供设备启停命令。

已接入真实权限回传的 Claude Code 请求会出现“待确认”按钮。审批卡保留周围状态画面，操作说明以大字显示，完整参数可滚动查看；底部绿底白勾“允许一次”和红底白叉“拒绝”是独立大按钮。右上角灰底关闭只忽略当前卡片，不提交任何决定。初始焦点在关闭按钮，手柄 A 只激活当前焦点。提交前重新核对请求，收到后台回执后只显示“已提交”，不把回执当作工具已经执行；结果保留 5 秒后回到主画面，等待用户操作时不会自动批准或拒绝。内容截断、请求过期或断线时不能允许。Codex 桌面没有可用的权限回传通道，仍需在电脑处理，不提供无效的确认按钮。

RG Rotate 原生 720×720 无线四宫格下，工作点阵实测约 60 FPS。底图接收和本地绘制分别计数，详见[验证记录](VALIDATION.md)。

## 主机接口与验证

```sh
export CARGO_TARGET_DIR=/tmp/agent-screen-rust-target
cargo test --locked --manifest-path rust-backend/Cargo.toml
cargo build --locked --manifest-path rust-backend/Cargo.toml --bin agent-screen
python3 android/check-bridge.py
python3 android/check-wireless.py
```

默认只监听本机 `127.0.0.1:18404`，供 USB 转发使用。`--root` 指向现有安装数据目录，`--token-file` 指定私有 USB 配对文件，`--fixture examples/render-demo.json` 只渲染合成数据，用于离线验证。fixture 的字体、图标仍从 `--root` 读取。

Mac App 通过 `android-bridge --managed` 的私有管道控制无线监听。仅在配对或恢复授权时，对选中的局域网 IPv4 地址开放 HTTPS 18405，通过 Bonjour `_agent-screen._tcp` 发现。USB 和无线共用一个采集器及审批服务。无线证书、私钥和授权记录位于 `runtime/android/`，请勿分享此目录或记录管道输出。

无线握手先提交随机凭据的 SHA-256 摘要，再固定 Mac 证书并提交凭据。双方用随机盐、凭据和证书指纹计算核对数字。只有 Mac 控制管道能批准。网络接口、状态码及重连回归示例见 [check-wireless.py](check-wireless.py)，只使用临时目录、回环地址和合成数据。

| 接口 | 用途 |
| --- | --- |
| `GET /health` | 无需鉴权，仅返回服务存活 |
| `GET /v1/status` | 精简显示状态及设置 JSON，不包含原始 payload |
| `GET /v1/frame?size=720` | 原生 PNG，跟随同步后的 Android 主题和布局 |
| `GET /v1/pet/<id>` | 仅当前宠物，id 为重新打包的透明 PNG 的 SHA-256。选择变化后旧 id 失效 |
| `GET /v1/settings` | 当前显示设置 |
| `POST /v1/settings` | JSON 部分更新，例如 `{"android_orientation":"landscape"}` |

除 health 外均需要 `Authorization: Bearer …`。帧支持 `If-None-Match`；200 和 304 均附带来源与统计有效性响应头。诊断时可显式传 `theme=auto|clock|system|sky|pet` 或 `task=0` 至 `task=5`，但不能绕过待处理请求。设置 POST 需要 `Content-Type: application/json`，正文不超过 4096 字节；fixture 模式禁止更新。HTTP 成功发送不等于屏幕显示确认；真机截图与用户实物验收应单独记录。

旧版命令行 `--bind LAN_IP:18404` 配合「手动配对」仍使用明文 HTTP。日常无线连接请用上面的「无线配对」。

macOS 仍负责状态采集，主机休眠或断开后 APK 无法独立更新 Agent、天气或宠物画面。当前未提供主机登录自启，也未测长时间耗电。

开发版接入一台 USB 调试设备后，从仓库根目录运行 `python3 android/measure-display.py --seconds 12`。脚本只读取 Android 的 `gfxinfo` 和应用私有的 `files/display-status.json`，不会切换主题、截屏或设置 USB 转发。系统帧率、收到的底图、本地绘制和宠物实际换帧分别统计。逐字帧率只统计动画活跃时间，采样期间没有打字时为 `null`。
