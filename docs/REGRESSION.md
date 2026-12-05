# 回归记录

## Agent Status / Thinking 高密度版 · 2026-12-05

- 动画选择精简为 Agent Status、Thinking，统一 13×13 圆形网格、137 个圆点。工作中使用官网 Metaballs 公式；Agent Status 活动页按真实状态显示等待、完成、错误，不播放虚拟任务状态序列。
- Rust 完整回归 228 项通过、10 项手动画廊测试默认忽略；随后统一点数后的密度、周期、缓存、状态、颜色和 GIF 容量专项检查通过。Python 完整回归 422 项通过；后续颜色及统一密度的受影响检查通过。
- SmallTV 原生使用 40 帧／3.2 秒，原厂 GIF 通过 50 KB 预算和周期检查。高密度 ASR2 局部帧观测为 3404 B，仍小于 64×64 RGB565 原始 tile，更新范围保持在原工作点阵区域。Times Gate 保留既有帧数与播放节奏。
- App 1.2（3）及最终 release 后端已安装，Swift 构建、严格签名验证通过。正式 App 实测两项选择、缩略图和保存，并恢复默认 Agent Status；已查看实际 Rust 两种循环与等待／完成／错误状态图。
- 旧五项配置读取时只迁移动画标识；字号、亮度、颜色、宠物、设备配置和凭据保留。两个设备服务、自启动状态恢复，均取得新版输出 ACK；正式 App 运行检查未发现新增闪退记录。
- 固件及点阵字形未改、未刷写；设备 ACK 不代替用户对实物效果的验收。

## 五种循环与本地升级 · 2026-12-05

- Rust 完整回归 225 项通过、10 个手动画廊测试默认忽略；随后追加的缩略图更新检查通过。release 构建、格式检查通过。
- Python 完整回归 418 项通过，覆盖五模式、设置读取迁移与写入校验、关闭动画、局部绘制与 Times Gate 刷新范围。
- macOS App 1.1（2）构建及严格签名校验通过。已替换正式安装目录中的 App 与 Rust 后台，保留旧版备份并恢复原先运行的两条设备服务。
- 已在正式 App 检查五种选择及对应缩略图、保存、精简后的待机菜单和点阵时钟预览。保留原字号、亮度、颜色、宠物、设备配置和凭据；仅增加默认 `dot_pattern=breathe`。
- 已查看实际 Rust 输出的五种 36 帧循环。安装自动刷新五模式及点阵时钟缩略图，避免沿用旧预览。
- 正式 App 启动及交互未产生新增崩溃记录。此前临时截图测试在受限环境的 macOS 图形服务注册阶段中止；同一测试产物获准访问图形服务后可正常完成截图。
- 小方屏与 Times Gate 均取得新版输出 ACK。Times Gate 只读采样中，系统状态屏数据更新使“已同步／等待设备”交替，设备持续确认，未发现新点阵上传错误；不将 ACK 等同于用户实物视觉验收。
- 未刷固件；本轮未改固件字形数据或协议。之前的固件主机检查仍适用于相同代码，缺少 PlatformIO 的限制仍在。

## 点阵视觉 · 2026-12-05

- Rust：220 项通过，0 失败，9 个手动画廊测试默认忽略；另行执行点阵画廊导出并查看。debug CLI 构建通过。
- Python：410 项通过，包括删除主题后的设置迁移、轮播、局部帧和点阵时钟；安装资源专项检查也通过。
- macOS App：Swift 构建及严格签名校验通过。合成旧设置确认安全回退，最小窗口主题区域截图已查看。
- 固件主机侧测试：全天 1,440 个时间、同步/断线生命周期、缓存天气、准备式过渡、Wi-Fi 生命周期、ASR2 协议与图像往返通过。
- 本地视觉：已检查实际 Rust 工作页/Orbit 动画、SmallTV 点阵时钟、Times Gate 五屏数字，以及固件实际显示原语生成的时钟预览。输入均为合成数据。
- 未安装到正在运行的 App/后台，未刷固件、取得新设备 ACK 或进行用户实物视觉验收。本机缺少 PlatformIO，本轮未执行 ESP8266 编译。

实现和许可见 [DOT_VISUALS.md](DOT_VISUALS.md)。

## 首次发布 · 2026-12-05

在 macOS 的隔离副本中执行。未携带原有 `runtime`、`previews`、固件密钥或个人素材；未安装/重启后台服务、刷机或向真实设备投送。

| 检查 | 结果 |
| --- | --- |
| `cargo test --locked --manifest-path rust-backend/Cargo.toml` | 216 通过，0 失败，9 个手动画廊导出测试按默认设置忽略 |
| `cargo build --locked --manifest-path rust-backend/Cargo.toml` | debug CLI 构建通过 |
| `python3 -m unittest discover -s . -p 'test_*.py'` | 401 通过 |
| `zsh control-app/build.sh`，输出到临时目录 | Swift App 构建及 `codesign --verify --strict` 通过 |
| `firmware/test_wifi_lifecycle.py` | Wi-Fi 生命周期检查通过 |
| `firmware/test_standby_clock.py` | 离线时钟及 1440 分钟渲染检查通过 |
| `firmware/test_standby_weather.py` | 缓存天气检查通过 |
| `firmware/test_prepared_transition.py` | 准备式过渡与协议回调检查通过 |
| `firmware/test_protocol.py` | 无私有预览时通过；10 个分块边界、13 个异常/局部帧案例、6 次合成图 RGB565 往返 |
| `render-fixture examples/render-demo.json` | 生成 240×240 SmallTV 图及 5 张 128×128 Times Gate 图，中文和步骤显示已本地查看 |
| 固件构建流水线 | 模拟编译器检查通过：缺少私有预览时保留附带 fallback；重复构建保留本地密钥；文件权限、压缩产物与 manifest 哈希一致 |

Rust 网络测试仅启动本机回环模拟服务器。受限沙箱最初阻止 27 项测试监听 `127.0.0.1`；允许回环监听后上述 216 项全部通过。

本机没有 PlatformIO，本轮未实际编译 ESP8266 固件；模拟编译器流水线检查不能代替固件编译。未执行实机 ACK、重启/断网验收、墨水屏残影/耗电测试，也未新增用户实物视觉确认。`VALIDATION.md`、`TIMES_GATE_VALIDATION.md`、`RUST_MIGRATION.md` 中的实机记录是历史证据，不代表本轮重新验收。

独立仓库另外检查了文件边界：包含全部 7 个 `rust-backend/src/state/` 源文件；排除运行数据链接、备份、密钥和个人素材。固件协议回归使用自行生成的固定测试图，干净克隆不依赖个人预览。
