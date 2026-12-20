# Agent Screen

把本机 Coding Agent 的真实工作状态显示在桌面小屏上。macOS 原生控制 App、Rust 后台，现有设备适配和固件源码一并提供。

启发自 [Agent Glance](https://glance.hnew.city/zh-CN/)。这是独立实现，不是其官方版本；设备协议和固件不能互换。

[通行线运动屏 Lite](toursline/README.md) · 32 × 16 蓝牙点阵屏，工作时显示 Agent 和状态，空闲时小狼打盹。

[![Codex 工作中](docs/images/lite-run.gif)](toursline/README.md) [![Tito 待机](docs/images/lite-idle.gif)](toursline/README.md)

## 支持的设备

| 部分 | 能力 |
| --- | --- |
| Agent 状态 | Codex、Claude Code、Kimi Code、WorkBuddy、ZCode、OpenCode、Cursor；Grok Bot 需单独授权 |
| SmallTV Ultra | ESP8266 + ST7789，240×240，RGB565 全帧/局部刷新、离线时钟；保留原厂相册兼容路径 |
| Times Gate HW400 | 5×128×128，逐词任务状态、按屏更新、五屏时钟 |
| macOS App | 预览、显示设置、来源接入、设备启停和登录自启 |
| [通行线运动屏 Lite](toursline/README.md) | 蓝牙，任务动效、滚动名称、待机小狼，使用独立的 Mac 菜单栏应用 |
| [RG Rotate / Android](android/README.md) | USB 或 Wi-Fi 配对，触屏和手柄操作，掌机本地绘制点阵、天空、宠物与逐字动画 |
| [Rand/0](rand0/README.md) | 200×200 墨水屏，原厂显示屏模式，按键切换任务、展开步骤 |
| [Kindle Paperwhite 2](https://github.com/Tito-XD/kindle-paperwhite-board#接入-agent-screen) | KOReader 看板，通过局域网 SSH 接收任务，前灯提醒审批和提问 |
| Android 墨水屏 | [Agent Screen Ink](android/README.md#agent-screen-ink)，文石 Poke6S 竖版静态看板、任务详情和今日统计 |

**Kindle 看板和 Agent Screen 的关系**　[Tito KPW Board](https://github.com/Tito-XD/kindle-paperwhite-board) 可以独立显示天气、备忘和定时提醒。打开其中的 Agent 页时，看板自带的 Mac 同步工具从 Agent Screen 读取任务，经 SSH 送到 Kindle。任务数据不经过 Cloudflare。文石 Poke6S 则直接运行 Android Ink 应用。

![Rand/0 上的任务、步骤、审批、完成和待机画面](docs/images/rand0.png)

## 点阵动效

彩屏工作页可选 Agent Status 和 Thinking，默认 Agent Status。待机可选点阵时钟、系统状态、天空或宠物。

![Agent Status 与 Thinking 点阵动画](docs/images/dot-loops.gif)

正在等待用户的审批或问题会固定显示。统计来自实际观察到的会话事件，不用动画推断完成百分比。主机真正休眠时暂停采集和投送。

## 用 Android 做小屏

[Releases](https://github.com/Tito-XD/agent-screen/releases) 的安装包按版本提供功能。要使用本页的最新设备支持，可[从源码打包](#从源码打包或安装)。将压缩包里的 **Agent Screen.app** 放入「应用程序」并打开。Mac 包内含后台和 Android 彩屏 APK，Ink 版需单独构建。

**无线连接**（Mac 1.4.0、APK 0.10.0 起）无需数据线、adb 或开发者选项。

1. Mac 打开「设备 → Android → 显示 APK」，把安装包传到 Android 并安装。两端连入同一局域网。
2. Mac 点「无线配对」。Android 打开「无线配对」，选择这台 Mac。找不到时填 Mac 上显示的 IP。
3. 核对两端六位数字，一致后在 Mac 确认，再在 Android 点「完成配对」。方向、布局和帧率在「显示」中调整。

**USB 连接**仍可用。Mac 安装 Android 平台工具，Android 开启 USB 调试，接线并允许调试后，在 Mac「设备」点「安装并连接」。

退出 Mac App 会停止它管理的 Android 连接。重开 App 后已授权的无线设备可以重连。详见[连接与排查](android/README.md)和[权限回传](android/APPROVALS.md)。

Mac 1.6.0 与 APK 0.12.0 支持掌机本地绘制工作点阵、天空动效、宠物和逐字动画。在「显示」里选择 15、30 或 60 FPS。宠物按素材原速播放。新旧版本混用时自动协商兼容模式。

## 先在本地运行

需要 Rust stable / Cargo；macOS App 还需要 Xcode Command Line Tools。Python 3.10+ 和 Pillow 用于旧实现回归与固件开发。

```sh
git clone https://github.com/Tito-XD/agent-screen.git
cd agent-screen
export CARGO_TARGET_DIR=/tmp/agent-screen-rust-target
cargo build --locked --manifest-path rust-backend/Cargo.toml

# 只渲染仓库中的合成任务，不读取会话、不连接设备
demo_root="$(mktemp -d /tmp/agent-screen-demo.XXXXXX)"
cp -R fonts icons "$demo_root/"
AGENT_SCREEN_ROOT="$demo_root" "$CARGO_TARGET_DIR/debug/agent-screen" \
  render-fixture examples/render-demo.json "$demo_root/output"
```

输出 `small.png` 和 `gate-1.png` 至 `gate-5.png`。Android 墨水屏可直接使用 [Ink 版](android/README.md#agent-screen-ink)，其他面板见[适配指南](docs/PORTING_EINK.md)。

## 从源码打包或安装

生成自带后台和 APK 的 Mac 压缩包，需要 [Android 构建环境](android/README.md)。包和 APK 分别输出到 `control-app/dist/`、`android/dist/`。

```sh
./android/build.sh
zsh control-app/package.sh
```

单独开发桌面控制界面或部署原有小屏服务时，可分步安装。

```sh
zsh rust-backend/install.sh --dry-run
zsh rust-backend/install.sh
zsh control-app/install.sh
```

后台安装在 `~/Library/Application Support/Agent Screen/`，App 在 `~/Applications/Agent Screen.app`。安装会更新已有后台并停止显示服务；原设备配置和统计保留。

**首次启用前先配置自己的设备地址和密钥**，参考 [SmallTV 示例](examples/smalltv.example.json)、[Times Gate 示例](examples/times-gate.example.json) 和 [适配指南](docs/PORTING_EINK.md)。旧代码保留了开发设备的默认局域网地址；不要在未配置时直接点“全部启动”。只做墨水屏适配无需安装 App、启用原设备服务或刷固件。

## 回归

```sh
export CARGO_TARGET_DIR=/tmp/agent-screen-rust-target
cargo test --locked --manifest-path rust-backend/Cargo.toml
cargo build --locked --manifest-path rust-backend/Cargo.toml --bin agent-screen
python3 -m unittest discover -s android -p 'test_*.py'
python3 android/check-bridge.py
python3 android/check-wireless.py
python3 -m venv .venv
.venv/bin/python -m pip install -r requirements.txt
.venv/bin/python -m unittest discover -s . -p 'test_*.py'
.venv/bin/python firmware/test_protocol.py
zsh control-app/build.sh "/tmp/agent-screen-check/Agent Screen.app"
```

Rust 的 HTTP 传输测试仅使用本机回环端口，需要运行环境允许监听 `127.0.0.1`。固件构建见 [firmware/README.md](firmware/README.md)，构建不自动刷机。最近一次离线回归与未验证范围见 [回归记录](docs/REGRESSION.md)。

## 代码入口

| 路径 | 用途 |
| --- | --- |
| `rust-backend/src/state/` | 来源采集、会话语义、请求固定和真实统计 |
| `rust-backend/src/render/` | SmallTV / Times Gate 布局与渲染 |
| `rust-backend/src/transport.rs` | 两类设备的协议、确认与差分传输 |
| `rust-backend/src/worker.rs`、`services.rs` | 显示循环与 macOS 服务管理 |
| `control-app/` | Swift 原生 App |
| `android/`、`rust-backend/src/android.rs`、`rust-backend/src/android/wireless.rs` | Android APK、无线和 USB 配对、显示桥及共享设置接口 |
| [`toursline/`](toursline/) | 运动屏 Lite 的蓝牙连接、状态选择与 32×16 画面生成 |
| [`rand0/`](rand0/) | Rand/0 黑白渲染、按键处理与局域网投送 |
| `firmware/` | SmallTV Ultra 固件与主机侧协议测试 |
| 根目录 Python 文件 | 开发对照、离线测试、工具与历史回退实现 |

日常控制使用 Rust JSON CLI；不要同时启动旧 Python 常驻程序。完整功能说明见 [USAGE.md](USAGE.md)，安装和控制接口见 [RUST_MIGRATION.md](RUST_MIGRATION.md)。

## 许可与数据

项目原创代码使用 [MIT License](LICENSE)。Agent Status、Thinking 点阵动画与 5×7 数字改编自 [Dots Engine](https://dotsengine.dev/)，适用 [MIT + Commons Clause](licenses/LICENSE-DotsEngine.txt)。第三方部分继续使用各自许可：天文算法见 [SunCalc BSD-2-Clause](licenses/suncalc-BSD-2-Clause.txt)，字体见 [MiSans 许可说明](fonts/README.md)，图标来源及品牌权利见 [icons/README.md](icons/README.md)。项目许可不授予这些字体、图标或商标的额外权利。

仓库不包含设备密钥、Wi-Fi 配置、会话记录、运行状态、个人照片或桌宠素材。`runtime`、`previews`、固件本地凭据与构建产物已忽略；本地采集得到的 JSON 仍可能包含私人任务标题，分享前请自行脱敏。
