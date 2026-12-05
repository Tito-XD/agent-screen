# Rust 后台

生产入口是安装目录中的 `agent-screen` 二进制。Swift App、两个 launchd 显示服务、Cursor hooks、天气短任务和 Grok 状态轮询都直接使用 Rust，不启动 Python。原 Python 实现留作开发对照与回退，未改设备固件。

两个显示进程各自持有设备锁，独立停止和恢复。状态采集以文件锁和两秒快照共享，日统计只有一次更新；关闭任一屏不会关闭另一屏的数据源。Times Gate 的五屏语义调度、已确认像素去重、局部失败重试均保留。夜间 00:00–07:00 使用 MiSans 五屏大字、25% 亮度、设备端弱光冒号动画。

## 构建、安装与诊断

```sh
cd rust-backend
CARGO_TARGET_DIR=/tmp/agent-screen-rust-target ~/.cargo/bin/cargo test --locked
zsh install.sh --dry-run
zsh install.sh
cd ..
zsh control-app/install.sh
"$HOME/Library/Application Support/Agent Screen/agent-screen" start
```

安装会停止显示服务，备份旧二进制和登录服务定义到私有 `runtime/services/before-rust-时间戳/`，保留配置、令牌、统计和相册恢复记录。确认安装后再启动，或在 App“设备”页分别启动。

```sh
backend="$HOME/Library/Application Support/Agent Screen/agent-screen"
"$backend" status
printf '%s' '{"device":"times-gate"}' | "$backend" device-stop
printf '%s' '{"device":"times-gate"}' | "$backend" device-start
printf '%s' '{"device":"times-gate","enabled":true}' | "$backend" device-autostart
```

`status` 区分服务运行与设备已确认画面；`observe` 提供显示所需的只读来源信息；`render-fixture 输入JSON 输出目录` 可离线重放视图，避免测试向设备发内容。`preview --clock` 只输出本地预览。

登录自启来自 `~/Library/LaunchAgents/cafe.tito.agent-screen.{smalltv,times-gate}.plist`。`RunAtLoad` 和 `KeepAlive` 均开启，短时间反复退出时按 10 秒节流。手动停止卸载当前会话中的 job；仍勾选登录自启时，下次登录恢复。关闭窗口不停止后台。Mac 真正休眠时不更新，未设置阻止休眠。

日志位于 `~/Library/Logs/Agent Screen/`。本地密钥仅从原有私有文件读取，不写入 argv、LaunchAgent 或状态 JSON。Cursor 迁移只替换精确匹配的 Agent Screen 命令，保留其他 hooks 并先备份配置。旧固件仍通过可恢复相册和有上限的差分 GIF 兼容；目前连接的小方屏使用原生内存帧。

## 验证记录

2026-11-08，Rust 0.2.0 release 已安装，安装二进制与最终构建的 SHA-256 一致。Swift App 已更新为直接调用该二进制，当前两台设备和已授权的 Grok 轮询均为 Rust 进程；没有 Python 常驻工作进程。

- 自动测试：85 项通过，0 项失败。默认忽略的导出画廊另行运行并检查渲染；离线对照保留当前布局、主题、夜钟和状态词规则。
- 状态对照：只读采集的 38 个会话、14 个来源与旧实现的状态、稳定字段、项目及选择结果一致；并发采集共享快照，统计不重复更新。
- 硬件：小方屏原生内存帧和 Times Gate HTTP 上传均获得真实设备确认。Times Gate 正常运行日志包含单屏及少量屏更新，全屏上传限于重启等需要重建画面的情况。
- App：真实窗口确认两台设备“已同步”、两项“登录时启动”勾选；Grok 来源已接通。独立停止 Times Gate 后小方屏继续运行，17 秒后仍保持停止；再次启动成功。取消登录自启移除相应 plist，当前进程不受影响，重新勾选后恢复 plist。
- 后台生命周期：退出 App 后，25 秒观察窗口内两个工作进程保持相同 PID 且继续更新。分别强制结束小方屏和 Times Gate 进程，launchd 创建新进程并重新取得设备确认；实测恢复约 1–4 秒。Grok 轮询也验证了异常后重启。
- 接入迁移：7 条原有 Agent Screen Cursor hooks 已切换为 Rust 命令；其他 hooks 保留。Grok 使用已有授权成功读取 9 条状态记录。
- 自启范围：两个 LaunchAgent 均验证 `RunAtLoad=true`、`KeepAlive=true`。未为测试重启 Mac，因此这里确认的是登录启动配置和运行时恢复，不是一次真实重启后的验收。

最终构建的 25.01 秒资源采样在 App 退出、两屏正常工作时进行：

| 工作进程 | 采样结束 RSS | 平均 CPU |
| --- | ---: | ---: |
| 小方屏 | 95.9 MiB | 15.99% |
| Times Gate | 15.1 MiB | 2.72% |
| 合计 | 111.0 MiB | 18.71% |

CPU 的 100% 表示占满一个核心。上述数据只包括两个显示进程，不包括 Grok 轮询、App 或临时天气任务；它是当前画面的短时采样，不是峰值或长期基准。旧 Python 数据没有同条件连续采样，不能据此给出迁移前后的降幅。实际负载仍随动画、会话数量与采集内容变化。

为避免重复渲染，App 的小方屏预览改为显示已确认的画面快照；硬件保留原有动画与轮播。字体、图标和花朵帧使用有上限的缓存。设备固件、原有配置、密钥和统计未重建。新版本的代码测试、本地渲染检查和硬件确认已经完成；本轮没有新增用户对实体屏视觉效果的确认。
