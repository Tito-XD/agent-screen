# 点阵视觉

工作状态使用可选的循环点阵动效；时钟数字统一为 5×7 圆点。工作页保留真实状态、任务标题、请求详情与步骤，中文仍使用 MiSans。SmallTV 的双行时钟、Times Gate 的五屏时钟和固件离线时钟使用同一份数字字形。

| 动效 | `dot_pattern` | 点阵 |
| --- | --- | --- |
| Agent Status（默认） | `agent_status` | 13×13 圆形网格，137 个圆点 |
| Thinking | `thinking` | 13×13 圆形网格，137 个圆点 |

App 的“工作时”菜单仅保留这两个示例；“点阵动画”控制是否播放。旧版五项选择、未知或缺失字段均在读取时回退为 `agent_status`，其余偏好保留。写入接口只接受当前两个标识。

工作中的两个示例使用相同的 Metaballs 融合动画；Agent Status 还会按真实状态选择图案。Metaballs 采用官网公式：三个圆形融合、分离，按设备展示需要统一使用 13×13 圆形网格，保留官网运动规律和点间距比例；SmallTV 原生循环为 3.2 秒、40 帧。Agent Status 在有空间的 Times Gate 活动页按真实状态显示等待、完成或错误标记，完成和错误保持终态。工作卡的请求正文和大字状态布局不因图标而挤压。

官网演示按时间轮播搜索、阅读、工具、写作、完成等虚拟状态。本项目不复制该轮播：当前采集器未区分这些工作子状态时，使用其 thinking 图案，不推断具体动作或完成情况。

![合成状态示例：工作中、等待、完成、错误](images/dot-states.png)

## 来源

改编自 [Dots Engine 首页](https://dotsengine.dev/) 的 Agent Status 和 Thinking 两个实际示例，以及共享 5×7 数字。具体组件 URL、registry 来源与 SHA-256 记录在 [`visuals/dot-matrix.json`](../visuals/dot-matrix.json)。原生移植使用 Metaballs 的平滑融合、Breathe 等待图案和 Check/Cross 终态；没有引入 React 或远程脚本。设备保留自己的局部刷新与画面切换，不照搬网页状态切换计时。

官网 Agent Status 徽标使用 5×5 网格，设备版与 Thinking 统一为 13×13；融合与状态图案的计算规律保持不变。圆点尺寸随网格变化，亮度底色、颜色仍适配原设备和用户设置。关闭动画及缩略图使用固定代表帧；Times Gate 保留已有帧数和播放间隔约束。

这些部分适用 [MIT + Commons Clause 及上游补充许可](../licenses/LICENSE-DotsEngine.txt)，允许放在公开仓库和应用中，但不是纯 MIT 或 OSI 开源许可。项目其余原创代码和第三方素材各自的许可保持有效。

## 实现边界

- `visuals/dot-matrix.json` 是字形与动画参数的共同来源。Rust 编译时嵌入，Python 对照实现与固件字形生成器读取同一文件。
- SmallTV 的工作动效保持原 64px 局部区域和有界帧缓存；关闭动画后输出固定帧，不再持续重绘。
- 动效按固定周期循环，缓存与预览区分 `dot_pattern`；缩略图输出到 `previews/themes/classic-<id>.png`，`classic.png` 保留默认动效兼容入口。
- 时钟只改变字形和秒针表现。Times Gate 保留五屏分工、夜间亮度和冒号独立脉动，数字未变化的屏继续按像素去重。
- 固件仍从 flash 中流式读取 RLE 字形到显示内存，日期使用 MiSans；不新增字体文件系统，不改变断线时间、天气缓存或心跳协议。
- 萤火虫、Agent 天气、流沙、推箱子和熔岩灯、代码雨、花园、鱼缸的绘制实现与菜单已移除。旧主题标识仅用于迁移与迁移测试：工作回退为 `classic`，待机回退为 `clock`，其余设置保留。
- 天空中的真实天气、系统指标、宠物、请求固定及真实统计保留。点阵动画不代表进度百分比。

## 修改与检查

修改字形后运行 `python3 firmware/generate_standby_font.py` 更新附带的固件表。运行 Rust/Python 回归，并用 `render-fixture` 检查工作、长标题、审批、无动画及两种时钟；固件用 `python3 firmware/test_standby_clock.py --preview /tmp/agent-screen-dot-clock.png` 检查全天时间宽度和实际显示原语。

本轮代码测试与本地预览不等同于实体设备视觉验收。新固件只有重新编译、刷入后才会改变设备断线时钟，主机更新不会替代刷机。
