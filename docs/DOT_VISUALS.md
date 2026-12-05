# 点阵视觉

工作状态用圆点 Orbit 动画代替花形；时钟数字统一为 5×7 圆点。工作页保留真实状态、任务标题、请求详情与步骤，中文仍使用 MiSans。SmallTV 的双行时钟、Times Gate 的五屏时钟和固件离线时钟使用同一份数字字形。

## 来源

Orbit 场景、圆形点阵取样与 5×7 数字取自 [Dots Engine](https://dotsengine.dev/)，原生移植到 Rust/Python。没有在设备或 App 中引入 React、浏览器或远程脚本。上游下载来源、日期和 registry SHA-256 在 [`visuals/dot-matrix.json`](../visuals/dot-matrix.json)。

具体采用上游 `dot-matrix-patterns.ts` 的 Orbit、`dot-matrix-compile.ts` 的 paint/trail 取样、`dot-matrix-lattice.ts` 的圆形网格，以及 `dot-matrix-font.ts` 的数字、冒号和连字符。未复制整套引擎。显示尺寸、实心圆点、背景色、亮度和缓存由本项目适配；动画速度沿用设备现有调度。

这些部分适用 [MIT + Commons Clause 及上游补充许可](../licenses/LICENSE-DotsEngine.txt)，允许放在公开仓库和应用中，但不是纯 MIT 或 OSI 开源许可。项目其余原创代码和第三方素材各自的许可保持有效。

## 实现边界

- `visuals/dot-matrix.json` 是字形与动画参数的共同来源。Rust 编译时嵌入，Python 对照实现与固件字形生成器读取同一文件。
- SmallTV 的工作动效保持原 64px 局部区域和有界帧缓存；关闭动画后输出固定帧，不再持续重绘。
- 时钟只改变字形和秒针表现。Times Gate 保留五屏分工、夜间亮度和冒号独立脉动，数字未变化的屏继续按像素去重。
- 固件仍从 flash 中流式读取 RLE 字形到显示内存，日期使用 MiSans；不新增字体文件系统，不改变断线时间、天气缓存或心跳协议。
- 萤火虫、Agent 天气、流沙、推箱子和熔岩灯、代码雨、花园、鱼缸的绘制实现与菜单已移除。旧主题标识仅用于迁移与迁移测试：工作回退为 `classic`，待机回退为 `clock`，其余设置保留。
- 天空中的真实天气、系统指标、宠物、请求固定及真实统计保留。点阵动画不代表进度百分比。

## 修改与检查

修改字形后运行 `python3 firmware/generate_standby_font.py` 更新附带的固件表。运行 Rust/Python 回归，并用 `render-fixture` 检查工作、长标题、审批、无动画及两种时钟；固件用 `python3 firmware/test_standby_clock.py --preview /tmp/agent-screen-dot-clock.png` 检查全天时间宽度和实际显示原语。

本轮代码测试与本地预览不等同于实体设备视觉验收。新固件只有重新编译、刷入后才会改变设备断线时钟，主机更新不会替代刷机。
