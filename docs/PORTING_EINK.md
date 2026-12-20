# 适配自己的墨水屏

文石 Poke6S 已有 [Agent Screen Ink](../android/README.md#agent-screen-ink) 独立 APK。它使用 Mac 的鉴权状态接口，在 Android 本地分区绘制 758×1024 静态页面。代码见 [InkBoard](../android/app/src/ink/java/cafe/tito/agentscreen/InkBoard.java) 和 [InkSnapshot](../android/app/src/ink/java/cafe/tito/agentscreen/InkSnapshot.java)。实际面板波形、局刷与清残影由系统控制。

[Rand/0](../rand0/README.md) 由 Mac 将任务绘制为 200×200 的单色图，使用原厂显示屏模式。Kindle Paperwhite 2 的 [KOReader 插件与 Mac 同步工具](https://github.com/Tito-XD/kindle-paperwhite-board#接入-agent-screen) 在独立看板仓库维护，Mac 只通过 SSH 发送精简状态，由 Kindle 本地绘制。

下文面向其他硬件或自行驱动的面板。当前主机端运行在 macOS，已有 GeekMagic SmallTV Ultra（240×240 彩屏）和 Divoom Times Gate HW400（五块 128×128 彩屏）。本仓库尚无通用墨水屏驱动。

最小接入方式：保留 Mac 上的 Rust 状态采集，让一个独立消费者读取 `snapshot` JSON，按墨水屏尺寸绘制静态页面，再交给你自己的设备传输或驱动。这样可以复用会话判断与统计，不必先改 Swift App 或现有两块屏的服务。

## 先跑离线样例

以下命令在独立仓库根目录执行。需要 Rust 和 macOS 命令行开发工具；首次构建需要下载 Cargo 依赖。

```sh
CARGO_TARGET_DIR=/tmp/agent-screen-rust-target \
  cargo build --locked --manifest-path rust-backend/Cargo.toml

demo_root="$(mktemp -d /tmp/agent-screen-demo.XXXXXX)"
cp -R fonts icons "$demo_root/"
AGENT_SCREEN_ROOT="$demo_root" \
  /tmp/agent-screen-rust-target/debug/agent-screen \
  render-fixture examples/render-demo.json "$demo_root/output"
open "$demo_root/output"
```

输出为 `small.png`（240×240）和 `gate-1.png` 至 `gate-5.png`（各 128×128），JSON 回包包含渲染元数据。这些是现有彩屏的参考画面，不是墨水屏预览。样例中的任务、步骤、用时都是合成数据；不能混入实时统计。

`render-fixture` 只读取输入与显示资源并写入指定输出目录，不采集本机会话、不探测设备、不启动服务。隔离目录不带 `runtime` 或 `previews` 链接。可修改样例里的 `view.pages` 来检查 `approval`、`question`、`error`、`done` 等状态，并保持 `detail_kind` 与状态对应。

## 接实时状态

正常安装后，在 Mac 上执行：

```sh
backend="$HOME/Library/Application Support/Agent Screen/agent-screen"
"$backend" snapshot
```

命令向标准输出返回一个 JSON 对象。消费者应使用参数数组启动进程、检查退出码、解析 JSON；非零退出或 `{"ok":false,"error":"…"}` 不能当作正常空闲。推荐先每 2 秒采集一次，再由墨水屏策略决定何时刷新。采集器在同一个 `AGENT_SCREEN_ROOT` 下使用文件锁和两秒缓存，共享统计，避免两块彩屏与新消费者重复记账。

`snapshot` 会读取本机 Agent 数据并写入自己的私有缓存和统计，不是完全无副作用的命令。默认数据根目录是 `~/Library/Application Support/Agent Screen/`，可用 `AGENT_SCREEN_ROOT` 指定；该变量只改变资源和运行数据位置，不改变被观察的用户会话来源。不要在多个数据根目录各自累加后再相加。

| 字段 | 用法与边界 |
| --- | --- |
| `mode` | 当前展示模式：`work`、`quiet`、`idle`、`away`、`recap` 或 `offline`。优先按模式选页面，不要只看第一条任务。 |
| `pages` | 已选择、排序的显示任务，最多六条。常见状态为 `approval`、`question`、`error`、`working`、`done`、`idle`、`unknown`，来源失败时可能为 `offline`；原始来源的 `waiting` 已转换为 `approval`。 |
| `pages[].source`、`session_id` | 联合标识任务。标题相同不代表同一任务；标题变化也不应新增完成次数。 |
| `pages[].title`、`project` | 显式标题与项目名称。按你的屏幕分页；不要把个人标题写进公共示例、遥测或公开日志。 |
| `pages[].detail`、`detail_kind`、`detail_id` | 可选的审批原因、当前问题、错误摘要或步骤。`detail_kind` 分别为 `approval`、`question`、`error`、`step`。相同任务可以出现新问题，需比较内容和 `detail_id`。 |
| `pages[].progress` | 可选的真实 `plan` 或 `tools` 计数。`completed` 表示已完成步骤或已收到匹配回包的操作次数；`total` 可能缺失。没有总数时不要绘制完成百分比。 |
| `pages[].elapsed_seconds` | 可选的真实用时。缺失表示未知，不能显示为 0 秒；墨水屏可按分钟显示以减少刷新。 |
| `holding_request` | 当前页面被待处理请求或错误固定。不要让普通任务轮播覆盖它；请求解决后跟随下一份快照。 |
| `presence`、`paused` | 锁屏/离开状态与展示暂停。`presence.available=false` 表示系统信号不完整，不等于用户在场。 |
| `summary` | 离开回顾中的 `needs_you`、`done`、`away_seconds`。仅在对应模式使用。 |
| `stats` | `completed_today`、`today_seconds`，以及 `per_source` 下各来源的 `{completed, seconds}`。仅统计实际观察到的事件；总体工作时长不是并行来源时长之和。 |
| `source_fresh`、`statistics_live` | 来源与统计是否来自当前有效采集。为 false 时不得呈现为正在实时更新。 |
| `display_hold` | 来源暂时失败时可能要求保留上一份内容；保留画面同时标记来源暂不可用，不要重新播放完成提示。 |
| `statistics_unavailable` | 为 true 时统计持久化失败，不应声称统计完整。 |
| `now`、`metrics` | 采集时间和系统指标。指标可能为 null；缺失指标不等于 0。 |
| `payload` | 底层来源和会话信息。第一版适配通常只需要上述显示字段；不要把整个 payload 发到外部服务。 |

字段可能缺失，未知字段应忽略，未知模式/状态应降级为“状态不可用”。当前 JSON 接口没有独立的版本协商协议；固定所用提交，并用自己的样例覆盖升级。

`observe` 返回更底层的来源信息，需要自行处理展示选择；`status` 还会检查 launchd、探测现有 SmallTV 并调度天气。墨水屏数据消费者优先使用 `snapshot`。`snapshot` 本身不追加天气；现有 worker 在采集后另行附加天气数据。

## 墨水屏刷新策略

- 用面板的实际分辨率、旋转、可用灰阶和安全边距重新布局。保留状态、任务名与当前请求，默认白底黑字；不要依赖品牌颜色传递状态。
- 关闭点阵循环动效、逐字、扫线和呼吸冒号。时间按分钟、用时按适合设备的粒度更新；首次显示完整文字。
- 只比较真正显示的字段，或比较量化后的最终像素。不要把 `now`、采集时间或秒级用时加入每次刷新的签名。
- 合并短时间内的普通变化，单独设置最短刷新间隔。审批、提问、错误可以优先安排下一次允许的刷新，但仍遵守驱动的 busy/冷却约束；没有适用于所有面板的通用间隔。
- 灰阶/黑白转换先在主机完成。文字优先清晰的黑白边缘；图片可尝试固定阈值或有序抖动。每次画面采用一致算法，避免动态抖动导致全屏差分。
- 按面板能力对齐局刷矩形，必要时合并。全刷周期、局刷次数上限、温度补偿和波形由具体面板决定，不能照搬彩屏 RGB565 差分参数。
- 串行发送，等驱动完成刷新后才更新“已显示”缓存。设备重启、确认丢失、传输中断后让下次更新重建完整画面；不要把已发送当作已显示。
- 主机睡眠或断线时保留最近画面和最后同步时间。设备端有时钟才能独立走时；恢复后重新取快照。保留旧数据不代表数据仍实时。

初版可先只做全刷和单个静态任务页，确认中文可读、请求不会被覆盖，再增加轮播和局刷。设备端只需接收用于显示的内容，不需要 Agent 日志、访问令牌或 Mac 登录凭据。

## 代码入口

| 路径 | 可复用部分 |
| --- | --- |
| `rust-backend/src/control.rs` | `snapshot`、`observe`、`render-fixture` 等 CLI 分发；错误以 JSON 返回。 |
| `rust-backend/src/state/mod.rs` | `Collector`、共享快照、任务排序和显示字段整理。 |
| `rust-backend/src/state/observer.rs` | 各来源的只读生命周期采集；`experience.rs` 负责请求固定、离开回顾与真实统计。 |
| `rust-backend/src/render/mod.rs` | `render_small`、`render_gate`；输入视图与设置，输出像素和元数据。现有尺寸固定，适合参考，需为墨水屏新增布局。 |
| `rust-backend/src/transport.rs` | SmallTV 的 ACK/差分/重连处理和 Times Gate 的按屏上传，可参考确认逻辑。设备协议不能直接移植。 |
| `rust-backend/src/worker.rs` | 设备循环、更新节奏、预览和已确认画面。当前按设备 ID 分流。 |
| `rust-backend/src/services.rs` | macOS launchd 服务，设备 ID 目前仅 `smalltv` 与 `times-gate`。 |
| `firmware/` | SmallTV Ultra 的 ESP8266/ST7789 固件与协议测试；不是墨水屏固件。 |

目前没有可注册的通用设备适配器接口。外部消费者跑通后，若要把墨水屏纳入原生 App，需要同时增加 worker 路由、独立服务/运行目录、配置校验、设备状态、预览和 Swift 设备页面，保留已有设备的独立启停。

## 配置与验证

复现现有设备时，可参考两份配置模板。`192.0.2.x` 是文档占位地址，必须换成自己的局域网地址；Times Gate 的 `local_token: 0` 是刻意无效的占位值，必须换成本机已有配对令牌（整数 1–2147483647）。模板不能直接启用设备。

| 模板 | 首次配置的保存位置，相对于安装数据根目录 |
| --- | --- |
| [`smalltv.example.json`](../examples/smalltv.example.json) | `runtime/device-kind.json`。`native` 对应本项目自制固件；原厂相册兼容路径使用 `stock`。自制固件还需要与设备匹配的 `runtime/native-credentials.json`，由本地固件构建生成并由安装器导入，不提供通用密钥。 |
| [`times-gate.example.json`](../examples/times-gate.example.json) | `runtime/times-gate/config.json`，保存后设为仅当前用户可读写（`chmod 600`）。目前仅声明 HW400。 |

这些文件用于首次配置；已有安装请直接检查自己的配置，不要复制模板覆盖。模板不包含设备发现或配对流程。

新适配器的地址、分辨率、旋转、刷新参数与密钥放在自己的本地配置中；公开仓库仅提供占位示例。不要复制作者的 `runtime`、`previews`、固件凭据、设备备份或桌宠素材。沿用已安装的 SmallTV/Times Gate 时，保留各自现有配置，不要由适配器覆盖。

配置文件按当前用户限制读取权限，密钥通过文件或标准输入传入，不放在命令行、日志或截图。局域网 HTTP 不加密；新的网络适配器需要自行确定认证与传输方式。显示器没有批准工具执行或回复问题的权限，看到审批页只表示提醒用户回到原 Agent。

至少验证：无任务、长中文标题、多个任务、同一任务的下一道问题、审批固定、错误、完成、锁屏、来源失败、Mac 睡眠、设备重启和中断后恢复。先用合成 fixture 验证布局，再测试设备通信，最后在实物上检查残影、可读性与耗电。代码测试通过、设备回执成功和实物视觉验收是三个独立结果。

macOS 是当前主机能力边界：Swift App、launchd、系统闲置/锁屏和部分来源路径依赖 macOS。若把采集器一并移到 Linux、Windows 或设备上，还需要独立移植这些部分；仅换一块墨水屏时可以继续让 Mac 负责采集。
