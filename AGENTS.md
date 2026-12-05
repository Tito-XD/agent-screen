# Agent Screen 工作约定

- 删掉多余的标语、说明文字和次要标签；若界面因此难以理解，改进布局。修改同时考虑用户、开发者和 AI Agent 的使用体验，不破坏现有功能。
- 独立仓库从根目录构建 `rust-backend/`。设备适配入口见 `docs/PORTING_EINK.md`；离线示例为 `examples/render-demo.json`，测试和渲染使用隔离临时目录。
- 当前生产后台是 `rust-backend/`，安装入口是 `~/Library/Application Support/Agent Screen/agent-screen`。Swift App 直接调用它；不要再启动旧 Python 常驻程序。
- Python 文件只用于历史对照、开发 fixtures 与回退。日常控制使用 Rust 的 `status`、`device-start`、`device-stop`、`device-autostart` JSON 接口，详见 `RUST_MIGRATION.md`。
- 两屏独立受 launchd 管理，共享一次状态采集和统计。不要同时启动多个输出进程，手动停止使用服务管理接口。
- 保留已认可的 Times Gate 逐词布局、仅首屏 App 图标、左对齐、空余屏内容；00:00–07:00 为圆点点阵五屏时间、25% 亮度与弱光冒号；中文标题与正文保留 MiSans。
- 工作主题仅保留 `classic`，待机主题为 `clock`、`system`、`sky`、`pet`；退休主题只保留配置迁移，不恢复其渲染或 UI。
- 工作点阵使用独立字段 `dot_pattern`，默认 `agent_status`，仅保留 `agent_status`、`thinking` 两个官网示例；统一使用 13×13 圆形网格（137 个点）；只按真实状态选择图案，不复制官网虚拟状态轮播。参数来自 `visuals/dot-matrix.json`，原生 App 缩略图为 `previews/themes/classic-<id>.png`。
- 更新只涉及内容变化的屏，按已确认像素去重。不得把真实统计替换成模拟用量。
- 开发机的 `runtime`、`previews` 可能是指向安装数据的链接，干净克隆不包含它们；凭据、原照片、状态不可提交或输出。设备配置不能覆盖重建。
- 构建使用 `CARGO_TARGET_DIR=/tmp/agent-screen-rust-target`，避免云目录占位文件。先通过测试/本地图像对照，再更新真实设备；将代码测试、设备ACK和用户视觉确认分开报告。
