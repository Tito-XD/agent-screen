# Rand/0 上的 Agent Screen

Mac 调用已安装的 Agent Screen Rust 后台获取 `snapshot`，将 200×200 黑白图通过[原厂显示屏协议](https://github.com/MindReset/dot_open_platform/blob/main/capabilities/rand_0_display_mode/protocol.md)发给 Rand/0。无需刷机。独立运行，不改变原来的小屏服务或登录项。

![Rand/0 上的任务、步骤、审批、完成和待机画面](../docs/images/rand0.png)

## 使用

1. 在 Mac 上安装 [Agent Screen](../README.md) 和 uv。电脑和设备连接同一个可信 Wi-Fi。在 Rand/0 进入「更多 → 显示屏」。
2. 双击 [Start.command](Start.command)。按回车沿用上次成功连接的 IP，或输入屏幕上的新地址。保持终端开启。
3. 上、下短按切换任务。同时短按两键展开当前步骤，再按收起。30 秒后自动收起。遇到审批或问题请回原应用处理。
4. 双击 [Stop.command](Stop.command) 停止投送，连接正常时会先发一张时钟。也可长按设备上键退出显示屏模式。退出或网络断开后需要重新连接。

该模式没有额外的登录验证，只有一个客户端。任务标题和展开后的步骤会以图像在局域网传输，断线时可能留在屏幕上。请在连接前核对 IP。锁屏、离开或暂停时切换为时钟。采集不可用时明确显示状态，缺少步骤时只使用后台提供的进度或提示缺失。两个键不触发审批或执行命令。

## 命令行

本机已安装的后台位于 `~/Library/Application Support/Agent Screen/agent-screen`。启动脚本优先使用仓库根目录的 `build/rand0-venv`，否则用 uv 加载 Python 3.10+ 和脚本声明的依赖。MiSans、图标和点阵都取自本仓库。

在本目录运行以下命令，将 IP 换成设备显示的地址。加 `--redact` 可隐藏任务原文。

```sh
uv run --script display.py 192.168.x.x
uv run --script display.py --stop
```

只接收 `up` 和 `down` 的短按，在 100 毫秒内收到次序任意的两个不同键时合并。新审批和问题优先，普通任务重新排序时保留选择。每 2.5 秒读取共享快照，以分钟显示耗时。连续帧间隔至少 1.25 秒，合并变化并跳过已发送的相同像素。5000 字节发送成功只代表传输成功，协议没有显示回执。程序只保存上次连接的 IP、停止标记和进程锁，位置在被 Git 忽略的 `state/rand0/`。

## 验证

从项目根目录执行，使用模拟快照和实测按键时序，不接触设备。示例预览写入 `artifacts/rand0/preview.png`。

```sh
uv run --with pillow==12.2.0 --with websockets==17.4 python -B -m unittest discover -s rand0
uv run --with pillow==12.2.0 python -B rand0/preview.py
```
