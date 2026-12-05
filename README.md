# Agent Screen

把本机 Coding Agent 的真实工作状态显示在桌面小屏上。macOS 原生控制 App、Rust 后台，现有设备适配和固件源码一并提供。

启发自 [Agent Glance](https://glance.hnew.city/zh-CN/)。这是独立实现，不是其官方版本；设备协议和固件不能互换。

## 现有实现

| 部分 | 能力 |
| --- | --- |
| Agent 状态 | Codex、Claude Code、Kimi Code、WorkBuddy、ZCode、OpenCode、Cursor；Grok Bot 需单独授权 |
| SmallTV Ultra | ESP8266 + ST7789，240×240，RGB565 全帧/局部刷新、离线时钟；保留原厂相册兼容路径 |
| Times Gate HW400 | 5×128×128，逐词任务状态、按屏更新、五屏时钟 |
| macOS App | 预览、显示设置、来源接入、设备启停和登录自启 |
| 墨水屏 | 尚未适配；可复用状态采集，自行实现布局与设备刷新 |

工作页保留文字状态，点阵动效仅保留 Dots Engine 首页的 Agent Status 和 Thinking，默认 Agent Status。待机可选点阵时钟、系统状态、天空或宠物。

![Agent Status 与 Thinking 点阵动画](docs/images/dot-loops.gif)

正在等待用户的审批或问题会固定显示。统计来自实际观察到的会话事件，不用动画推断完成百分比。主机真正休眠时暂停采集和投送。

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

输出 `small.png` 和 `gate-1.png` 至 `gate-5.png`。朋友适配墨水屏从 [适配指南](docs/PORTING_EINK.md) 开始；它说明 `snapshot` 字段、现有适配模块、刷新策略和本地配置。

## 安装现有 macOS 版本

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
| `firmware/` | SmallTV Ultra 固件与主机侧协议测试 |
| 根目录 Python 文件 | 开发对照、离线测试、工具与历史回退实现 |

日常控制使用 Rust JSON CLI；不要同时启动旧 Python 常驻程序。完整功能说明见 [USAGE.md](USAGE.md)，安装和控制接口见 [RUST_MIGRATION.md](RUST_MIGRATION.md)。

## 许可与数据

项目原创代码使用 [MIT License](LICENSE)。Agent Status、Thinking 点阵动画与 5×7 数字改编自 [Dots Engine](https://dotsengine.dev/)，适用 [MIT + Commons Clause](licenses/LICENSE-DotsEngine.txt)。第三方部分继续使用各自许可：天文算法见 [SunCalc BSD-2-Clause](licenses/suncalc-BSD-2-Clause.txt)，字体见 [MiSans 许可说明](fonts/README.md)，图标来源及品牌权利见 [icons/README.md](icons/README.md)。项目许可不授予这些字体、图标或商标的额外权利。

仓库不包含设备密钥、Wi-Fi 配置、会话记录、运行状态、个人照片或桌宠素材。`runtime`、`previews`、固件本地凭据与构建产物已忽略；本地采集得到的 JSON 仍可能包含私人任务标题，分享前请自行脱敏。
