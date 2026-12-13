# 掌机权限确认

Claude Code 的同步 `PermissionRequest` hook 将当前请求交给 Agent Screen 桥。用户在已配对的 APK 上点“允许”或“拒绝”，结果通过 hook 返回 Claude Code，只作用于本次请求，不添加永久规则、不切换权限模式。

当前 Codex 桌面仍为只读显示。日志中的审批状态或 `detail_id` 不代表可执行的批准接口；发送“同意”也不是协议回执。公开 [Codex App Server](https://learn.chatgpt.com/docs/app-server#approvals) 只适用于实际接收了对应请求的控制连接，另起服务不能回答现有桌面会话的请求。

## 安装与移除

先打开一次完整 Mac App，或从源码安装统一后台。审批入口是 `~/Library/Application Support/Agent Screen/agent-screen` 的 `approval-hook` 子命令。在源码目录运行以下脚本检查、注册或移除。

```sh
python3 android/install-approval-hook.py --check
python3 android/install-approval-hook.py --install
python3 android/install-approval-hook.py --remove
```

默认只修改 `~/.claude/settings.json` 的 `hooks.PermissionRequest`，以空 matcher 注册一次同步 command hook，`timeout: 120`，不设置 `async`。已有的其他 hooks 和配置保持不变。每次实际修改前将原文件完整备份到同目录的 `agent-screen-approval-hook-backups/`，备份文件权限为 `0600`。重复安装或移除不再写入。安装时自动迁移本脚本生成的旧命令，移除只匹配指定安装目录的精确命令。

`--check` 不创建文件，仅输出 `ok` 和 `registered`。它检查注册配置，不验证运行中的 Claude 会话是否加载了 hook。注册后在 Claude Code 的 `/hooks` 中确认，必要时重启会话。全局禁用 hooks 的设置不由安装器更改。

`--root` 可指定另一安装目录；`--settings` 可指定隔离配置文件。移除时使用与安装时相同的参数。脚本拒绝损坏或符号链接配置，保存时检测并发修改，使用原子替换。测试只使用临时目录和不会被执行的假二进制：

```sh
python3 -m unittest discover -s android -p 'test_install_approval_hook.py'
```

## 回传边界

桥未运行、请求超时、hook 失败或用户未选择时，不生成允许回执，交回 Claude 原生权限流程。同步 helper 的等待期限短于配置中的 120 秒；已失效或重复处理的请求不能再次执行。界面收到提交确认不等于原工具执行成功。

只有掌机前台近期读取过审批接口，才登记可操作请求。掌机未打开时立即回原生流程；进入后台或断线后，约 6 秒的在线租约到期便交回原生流程。hook 自身的心跳不能延长掌机租约，重新连接也不会复活已过期请求。

同步 hook 必须在退出前输出合法 decision JSON。异步 hook 的 decision 无效。部分沙箱网络请求等场景不会触发此事件。只提供本次工具的允许／拒绝，普通问答、计划确认和持久权限变更仍在电脑处理。

开发验证使用合成请求，分别覆盖允许、拒绝、超时、重复提交、源取消和断线；不能点击真实待审批请求代替 fixture 测试。hook 输入与批准操作的定义见 [Claude Code PermissionRequest](https://code.claude.com/docs/en/hooks#permissionrequest)，失败与超时见 [hooks 超时规则](https://code.claude.com/docs/en/hooks#timeouts)。
