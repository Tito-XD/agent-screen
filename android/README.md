# Android / RG Rotate

原生 Android 显示端，复用 Mac 的 Rust 状态采集、真实统计、MiSans 和现有主题。RG Rotate 使用 720×720 原生分辨率渲染文字、点阵与图形，支持单屏、两至四屏横排和四宫格。传输使用无损 PNG。APK 不读取 Android 上其他应用的数据；已接入的 Claude Code 单次权限请求可由用户明确点选允许或拒绝。

## 首次连接

1. 打开 [Mac 版 Agent Screen](https://github.com/Tito-XD/agent-screen/releases)，进入「设备」。安装包已内置 APK。若提示缺少 adb，按提示安装 Android 平台工具。
2. 在掌机开发者选项中开启 USB 调试，用数据线连接 Mac，解锁掌机并允许调试。
3. Mac 点「安装并连接」。确认掌机可能出现的安装提示。配对自动完成，无需输入地址或配对码。

重新插线后可再次点「安装并连接」，保留原配置。关闭 Mac 窗口时 Android 连接继续运行，退出 App 时停止。单独安装 APK 后，首次打开也可选择「手动配对」。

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

目标帧率可选 15 / 30 / 60 fps，默认 30；实际速度受主机渲染与连接影响。客户端最多保留一个取帧请求，按实际请求耗时调整节奏，相同画面通过 ETag 返回 304。进入后台停止请求。USB 断开或 Mac 休眠时保留最近画面并显示断线；来源暂时不可用时单独提示。显示设置只接受白名单字段，不提供设备启停命令。

已接入真实权限回传的 Claude Code 请求会出现“待确认”按钮。审批卡保留周围状态画面，操作说明以大字显示，完整参数可滚动查看；底部绿底白勾“允许一次”和红底白叉“拒绝”是独立大按钮。右上角灰底关闭只忽略当前卡片，不提交任何决定。初始焦点在关闭按钮，手柄 A 只激活当前焦点。提交前重新核对请求，收到后台回执后只显示“已提交”，不把回执当作工具已经执行；结果保留 5 秒后回到主画面，等待用户操作时不会自动批准或拒绝。内容截断、请求过期或断线时不能允许。Codex 桌面没有可用的权限回传通道，仍需在电脑处理，不提供无效的确认按钮。

RG Rotate 原生 720×720 四宫格 USB 实测约 19–20 FPS，尚未达到 60 FPS；完整测试范围见 [验证记录](VALIDATION.md)。PNG 压缩不损失画质，画面不再经过 240px 缩图或 RGB565 降色。

## 主机接口与验证

```sh
export CARGO_TARGET_DIR=/tmp/agent-screen-rust-target
cargo test --locked --manifest-path rust-backend/Cargo.toml
cargo build --locked --manifest-path rust-backend/Cargo.toml --bin agent-screen
python3 android/check-bridge.py
```

默认监听 `127.0.0.1:18404`，仅 USB 转发可达。`--root` 指向现有安装数据目录；`--token-file` 指定私有配对文件；`--fixture examples/render-demo.json` 只渲染合成数据，用于离线验证。fixture 的字体、图标仍从 `--root` 读取。

| 接口 | 用途 |
| --- | --- |
| `GET /health` | 无需鉴权，仅返回服务存活 |
| `GET /v1/status` | 精简显示状态及设置 JSON，不包含原始 payload |
| `GET /v1/frame?size=720` | 原生 PNG，跟随同步后的 Android 主题和布局 |
| `GET /v1/settings` | 当前显示设置 |
| `POST /v1/settings` | JSON 部分更新，例如 `{"android_orientation":"landscape"}` |

除 health 外均需要 `Authorization: Bearer …`。帧支持 `If-None-Match`；200 和 304 均附带来源与统计有效性响应头。诊断时可显式传 `theme=auto|clock|system|sky|pet` 或 `task=0` 至 `task=5`，但不能绕过待处理请求。设置 POST 需要 `Content-Type: application/json`，正文不超过 4096 字节；fixture 模式禁止更新。HTTP 成功发送不等于屏幕显示确认；真机截图与用户实物验收应单独记录。

如需局域网连接，可显式用 `--bind LAN_IP:18404` 启动桥，并在应用设置对应地址。该模式使用带配对码的明文 HTTP，仅适合可信局域网；默认 USB 模式无需暴露网络端口。

macOS 仍负责状态采集，主机休眠或断开后 APK 无法独立更新 Agent、天气或宠物画面。当前未提供主机登录自启，也未测长时间耗电。

开发版可通过 `adb shell run-as cafe.tito.agentscreen cat files/display-status.json` 读取私有诊断：每两秒记录实际接收/绘制帧数、画面尺寸、内容角度、传感器方向和请求耗时，不含配对信息或任务标题。帧数是新图片完成 `onDraw` 的次数，不能据此声称达到所选的目标帧率。
