# 独立本地状态读取

生产 Rust `state::fetch_state()` 直接读取本机已有文件，不启动或依赖 Glance；读取本身不安装 hooks、不改 agent 配置。Cursor 可另经用户明确授权安装观察 hooks，采集器只读其窄状态缓存。返回 `sessions`、`paused`，并附带 `source_status` 和每个会话的 `updated_at`。历史 Python 实现仅用于开发对照。

| 来源 | 读取方式 | 能力边界 |
| --- | --- | --- |
| Codex | `.codex/sessions` JSONL 生命周期 | 工作、完成、中断、错误；普通提问与明确授权分别显示question/waiting。可选明确原因、结构化错误、真实计划或操作计数。包含具有独立生命周期记录的子 agent 和 Guardian review，隔离继承的父聊天历史。 |
| Claude Code | `.claude/projects` JSONL | 根据 user/assistant 类型及 stop_reason 判断；非 sidechain。没有可靠的审批字段时不猜测审批。 |
| Kimi Code | `.kimi-code/sessions` 的 `main/wire.jsonl` | 已知 Turn/Step/Tool/Approval 事件；未知格式不会假装有状态。 |
| WorkBuddy | `.workbuddy/workbuddy.db` sessions.status | updated_at 判存活；可用的 last_activity_at 仅用于同级会话切换，不当作任务开始/耗时；兼容没有该字段的旧版。 |
| ZCode | `.zcode/v2/tasks-index.sqlite` tasks.task_status | 同上。 |
| OpenCode | `.local/share/opencode/opencode.db` | 查询消息角色、完成时间、错误是否存在，不查询消息正文。 |
| Cursor | 用户观察 hooks + 本地 state.vscdb 明确状态／标题 | 实时事件覆盖持久化的旧状态；pending actions 仅在明确字段存在时识别。用户级 hooks 不覆盖 Cloud VM；未识别状态不猜测。 |
| MiMo | role_chat_record 会话 ID/更新时间 | 本机任务表为空；task_status 生命周期尚未验证，暂只提供记录。 |
| Zed | threads 的顶层会话 ID/更新时间 | 会话摘要不代表工作状态，只提供记录，不读取 data BLOB。 |
| Gemini CLI | chats 下 JSON/JSONL 会话 ID/更新时间 | 本机文件只有会话元数据，只提供记录。 |
| GitHub Copilot CLI | workspace.yaml 的 ID/时间 | 本机没有 events.jsonl，不能验证任务生命周期，只提供记录。 |
| Antigravity | chat.ChatSessionStore.index 的 entries | 索引键不是任务状态，只提供记录；空 entries 是零会话。 |
| Grok Bot | 本地roster元数据；明确授权后读取独立worker的窄状态缓存 | 默认仅记录；授权后成功且20秒内的新鲜RPC缓存可提供生命周期。登录由用户明确授权的worker读取，observer不读取凭据。 |
| Nowledge Mem | 知识库事件 ID/创建时间 | 知识事件不等于 Agent 工作状态，只提供记录。 |

前 7 项的 `source_status.capability` 为 `lifecycle`，后 7 项默认是 `metadata`。Grok在明确授权后可切换为lifecycle：只有成功且20秒内的状态缓存能产生实时会话；授权已撤销则回到roster元数据，已授权但缓存失败/过期则显示不可用，不保留陈旧working。其他元数据来源返回 `metadata_only: true` 和 `state: stale`（屏幕未知），不能称为已接通实时工作状态。MiMo即便出现未验证的task_status文本，也不会据此猜测生命周期。其他Agent没有本地适配，不因有配色就标为支持。

健康状态为 `missing`、`unverified`、`readable` 或 `unavailable`。生命周期来源的 `session_count` 通常是最近 30 分钟读取到的会话数；纯元数据来源是最多 40 条去重历史记录数，Nowledge 为事件数，不是运行中会话数。除 WorkBuddy 外，工作/等待超过 10 分钟没有状态记录会变成 `stale`（屏幕映射为未知），完成提示 60 秒后变为空闲。长时间无日志的工具执行可能暂时显示未知，不能用静默推断完成。历史纯元数据记录不受活动时间窗限制；选择屏幕时应优先已有生命周期会话，避免旧记录盖过实时状态。

返回会话 ID、来源、明确的会话标题、项目目录名、状态和时间；Codex 还可附带下文定义的有界原因／错误摘要和真实进度字段。用户已明确授权显示原标题：Codex 优先读取 state 数据库的 threads.name，再用 title，数据库不可读时退到 session_index 的 thread_name；WorkBuddy 优先 custom_title 再用 title；Claude 读取 custom-title 记录。没有明确标题的来源回退项目目录名，不从用户消息正文猜标题。标题最多保留 2048 字符供显示层分页。不返回完整对话、回答、推理、工具参数或工具输出；原因与计划仅取白名单结构中的明确字段。JSONL 使用有界读取，忽略末尾尚未写完的一行。SQLite 使用只读连接；没有 WAL 时使用 immutable 快照，有 WAL 却没有共享内存文件时跳过，防止读取时新建 sidecar。

WorkBuddy 可选 `activity_at` 来自 `last_activity_at`，转换为 Unix 秒；它不生成 `started_at` 或 `elapsed_seconds`。旧会话的 `created_at` 不代表本轮任务开始。可选 `cwd` 只保留最后一段作为项目名，完整路径不进入返回结果。WorkBuddy 可能在长时间调用期间不写数据库，工作状态 30 分钟无更新才转为未知；完成状态保留 15 分钟后转为空闲。

Codex 候选读取上限为最近 120 份文件。首条 `session_meta` 固定会话身份；子 agent 按 `subagent_history_start_ordinal` 区分自有记录和继承历史，旧格式使用可靠的创建时间界限。没有可验证边界或独立生命周期证据的子任务不参与显示。`is_subagent`、`parent_session_id`、`agent_path`、`agent_nickname` 和 `agent_kind` 保留明确元数据；标题仍优先使用会话原标题，缺失时退到 agent 名称或稳定短 ID，不解析任务正文生成摘要。审批／提问优先、最多六页与超时规则不变；子任务不重复计入用户任务完成数和累计用时。

进程内最多缓存 256 份已解析的允许字段，不缓存对话正文。文件大小、纳秒修改时间或明确标题变更会触发重读；状态过期与秒级用时仍按当前时间更新，未来时间到点会重新验证。两个显示服务继续共享有锁的两秒状态快照。

在 `rust-backend/` 下运行 `CARGO_TARGET_DIR=/tmp/agent-screen-rust-target ~/.cargo/bin/cargo test --locked state::` 可验证生产采集器的生命周期、原因／进度边界、陈旧状态和数据库只读行为。`python3 -m unittest test_observer` 与 `python3 observer.py` 保留为历史实现的测试和元数据输出，不覆盖 Rust 新增字段。

2026-11-06 本机只读核验：Codex 当前任务为 working；MiMo 空表、Antigravity 空索引；Zed 1、Gemini 2、Copilot 1、Grok 10 份 transcript、Nowledge 24 条知识事件均仅能确认记录存在。Kimi 未找到。不能用这些历史记录证明对应 Agent 现在正在运行。

纯元数据记录仅用于控制窗接入列表，不参与实时小屏选择，也不会覆盖其他 Agent 的工作、完成或空闲状态。

## Cursor 本地观察事件

Cursor 3.25.6 的 Agents／Glass 窗口仍通过各工作区 Composer 执行本地任务。当前数据库会把本地 `generating` 持久化为 `aborted`，因此仅靠 SQLite 不能判断工作中。用户已授权的七个事件为 `beforeSubmitPrompt`、`afterShellExecution`、`afterMCPExecution`、`afterFileEdit`、`afterAgentThought`、`afterAgentResponse`、`stop`；工具与思考事件只表示工作，只有明确 stop 的 completed/error/aborted 分别产生 done/error/idle。

安装器把纯标准库脚本复制到 `~/.cursor/agent-screen/cursor_hook.py`（0700），通过 `~/.cursor/hooks.json` 注册，并使用 `~/.cursor/agent-screen/events/`（目录0700，文件0600）。`runtime/cursor-hooks-backups/` 保留变更前的私有配置备份。配置修改原子写入、重复安装不增加条目、移除只匹配本项目命令；原有其他配置保留，非法配置不覆写。元数据包括会话／generation ID、事件类型、状态、项目 basename 和时间，不保存完整路径、提示词、回答、思考、命令或用户邮箱。

`beforeSubmitPrompt` 返回 `{"continue":true}`，其余观察事件返回 `{}`；不注册工具权限事件，不注入上下文或后续消息。异常及参数错误静默退出1，`failClosed:false`，超时3秒。读取器接收完整 JSON 即处理，兼容分块UTF-8输入；这只是输入健壮性，不是本机超时的已证实原因。本机直接执行 Documents 项目中的脚本曾在10秒内未进入 Python，改为独立用户目录后成功；未修改系统权限，也没有把 TCC 或 FileProvider 断言为具体根因。

思考事件可使用 `<turn UUID>-<计数>-<4位小写字母数字>` 的 step invocation ID；按已安装源码中的确切格式归一到同一 generation，避免误拒绝基础 UUID 的 stop。旧轮次迟到事件不能关闭新轮；子代理与归档会话排除。明确标题取 header/composer 的 name，实时 hook 覆盖状态时保留原标题。`fetch_state(home=…/paths=…)` 默认禁用真实缓存，测试须显式传 `cursor_hooks`，避免读取用户实际状态。

2026-11-07 受控本地只读测试实际采到working与done。最终正式配置的提交／思考／工具／响应／stop均成功；stop缓存与observer给出done和真实会话名，Cursor及Agent Screen实际窗口的完成状态一致。工作与完成的直接采样来自两次测试，详细时间和物理屏仍处于idle-away的边界见[VALIDATION.md](VALIDATION.md)，不把fixture或配置加载成功当作真实事件通过。

## Codex异步提问与授权

`request_user_input_async`的accepted回执仅表示问题已展示。采集器在最多8MB的生命周期回看范围内跟踪call ID及问题索引，保留分类枚举、当前未答项的有界显示文字及稳定标识，不保留答案；无关工具和推理事件不会清除未答项。明确匹配的回复逐题清除，拒绝展示或任务完成/中断会清除该请求。

当前分类只检查结构化 `title` 和选项标签。标题明确询问“是否允许／是否同意／是否授权／是否批准”时直接返回`waiting`，不依赖否定选项措辞，也适用于无选项问题；“暂时保留仅记录”“保留原相册”不会使授权请求退回普通问题。明确英文请求如`May I access…`、`Do you approve…`、`Permission to…`也按授权处理。以“授权连接”“批准执行”等开头的简短标题仍结合许可/拒绝选项识别。普通Wi-Fi操作说明、权限现状问题以及正文中提到授权不会据此升级；一般“是/否”也不代表授权。

`waiting`由sessions映射为`approval`，画面为`your / turn.`；普通`question`为`over / to you.`。多个未答问题中只要还有授权题就优先waiting；授权题答完但普通题未答时转为question，全部答完恢复working。

`approval_request`、`exec_approval_request`、`request_permissions`明确请求仍支持waiting。此前的42项observer测试覆盖后台活动、混合问题、逐题回复、拒绝回执、尾部回看、原生审批，以及许可/保留选项、无选项授权和普通权限现状；17项sessions测试覆盖后续映射。当时对两份真实既有会话日志各最多8MB的重放得到4题：2个普通问题为question，2个明确授权问题为waiting，核验输出只有分类枚举。此计数仅代表当次有界窗口，不能当作整段会话的全部题目。超过回看范围、格式不匹配或没有明确请求标记时不猜测授权。

## Codex 原因、错误与进度

以下字段均可省略；缺少明确事件或可靠计数时，不根据标题、日志长度或调用耗时猜测内容。

| 字段 | 含义与边界 |
| --- | --- |
| `detail` | 最多 512 字符的当前审批原因、问题、结构化错误摘要或明确计划步骤。 |
| `detail_kind` | `approval`、`question`、`error`、`step`，必须与当前状态对应；状态离开后不沿用旧说明。 |
| `detail_id` | 可选，最多 160 字符。异步问题使用 call ID 与问题索引；原生请求使用明确请求 ID 或稳定事件标识，帮助同标题的新请求重置分页。 |
| `progress.kind` | `plan` 表示真实结构化计划；`tools` 只表示本轮已观察到的操作计数。 |
| `progress.completed` | 已知的非负整数；计划为已完成步骤数，操作为匹配调用与回包后去重的次数。 |
| `progress.total` | 仅在确实知道总步数时提供；操作次数没有推算的总量或百分比。 |
| `progress.label` | 可选，最多 160 字符，只取计划中明确标为 `in_progress` 的当前步骤。 |

异步问题优先使用结构化 `title`，其次使用 `question`；原生审批只取明确的 `justification`／`reason`。错误来自本轮 `error`／`turn_failed` 的结构化错误字段，不摘取任意工具输出、命令或推理来生成摘要。显示文字移除控制／方向控制字符，并隐藏已识别的常见凭据形式，再限制长度。

计划来自有效的 `plan_update`／`plan_updated` 事件，或获得明确成功回执的 `update_plan`／`plan_update` 控制调用；步骤只接受 `pending`、`in_progress`、`completed`。控制回执接受精确的 `Plan updated` 文本、`ok:true` 或 `accepted:true`，任何明确失败标记优先否定；空值、未知回执、被拒绝或仍未确认的计划不会成为进度。没有有效计划时，只有观察到本轮开始并能完整追踪调用／回包，才提供 `tools` 次数；这表示收到回包的操作数量，不表示每次操作成功或整项任务完成。子 agent 只使用自己的生命周期边界和事件，不继承父会话的计划或计数。

`progress` 仅随 working／done 输出；审批、提问和错误页优先显示当前说明。新轮次、请求解决、完成后转为空闲或状态过期时会清理不再适用的字段。控制接口 sessions、共享状态和小屏投递校验都保留这些语义字段；原因或进度变化后，旧画面 ACK 不会被当作新内容已投递。

原生小屏的经典页及 Times Gate 逐词页先显示品牌状态，再轮换同一会话的说明页；审批／提问仍固定到请求解决。说明更新或逐题回答后切到当前内容，正常会话的 30 秒轮播不变。任务名、审批原因与错误摘要逐字显示，问题和当前计划步骤直接静态显示；计时秒数和操作次数变化不会重启打字。首次光标帧 ACK 后才按名义 65ms／字素推进，末尾光标明暗各 280ms、闪两次后停止；完整文字 ACK 后才开始阅读停留时间，并在各自进程的 128 项有界完成缓存中避免重复打字。关闭动画后直接显示完整文字。小屏其他工作主题保留原有布局；Times Gate 仅使用原状态词占用的屏幕，余屏和夜间时钟保持原策略，按每屏完整语义和实际帧分别确认，秒数与打字只更新变化的 LCD。

## Grok Bot 0.78.4 授权前本机复核（2026-11-07）

本节保留授权前的只读调查。随后已获明确同意并完成受控RPC验证，当前能力见文末“已授权状态接入”。

用户使用期间只读检查了 `sand-client-persistence` 的 transcript 和 roster 元数据，以及已安装应用包中的状态序列化代码。应用的实时对象确实包含 `isRunning`、`isRunningTurn`、`currentActivity`、`lastTurnSettlement`，但保存 `roster.last-roster` 的序列化函数 `hXn` 省略这些字段；本机 9 条持久化 roster 均没有这些字段。`awaitingUserResponse` 有持久化，但本次全部为空。10 份 transcript 均没有 `isStreaming: true` 或 `streaming: true`；发送记录和 `persistedAt` 更新不能证明云端任务仍在执行，`isStreaming: false` 也不能证明整轮任务完成。

应用包另有带显式 `status` 的 `agent-tasks.last-thread-rows` 缓存实现，当时本机没有该缓存文件。`.grokbot` 的本地执行 daemon 日志提供连接健康事件，不提供当前云端 Agent 的完整开始/等待/完成生命周期。因此授权前保留 `metadata_only`，没有用消息时间或应用进程伪造 `working`。完整接入需经过授权的实时接口；此调查阶段没有读取认证文件、调用网络接口或修改 Grok 设置。

继续追踪 0.78.4 的运行期代码：实时状态来自云端 `WatchGrokBotTranscripts` 的 `agentState` 帧；协议另有 `ListGrokBotAgentStatuses` 只读方法。桌面内部使用 Electron `MessageChannelMain` 转交端口，`coordinator-main.listAgents` 不是对外公开的本地 HTTP API。本机 Grok 主进程及所有 Helper 均没有 TCP 监听；可见 Unix socket 为 Chromium SingletonSocket 和匿名进程间连接，没有找到独立状态 socket。

本机未安装 Grok 官方 CLI。[官方 CLI 命令表](https://docs.x.ai/build/cli/reference)和[会话存储说明](https://docs.x.ai/build/cli/headless-scripting)属于 Grok Build，其 `grok sessions` 与 `~/.grok/sessions` 不能代表 Grok Bot 的云端会话。此调查阶段没有调用云端状态方法或从 App 提取认证信息。公开的第三方桌面桥接方案依赖重新启动 App、开放 DevTools 并读取页面；本项目未安装或启用这类通路。

### 只读云端状态接口的静态核验

以下来自已安装 0.78.4 应用的 `dist/electron-main/proto.cjs`、`main-app.cjs`、`main-core.cjs` 和 `dist/node-agent-coordinator/main.cjs`，是应用内部协议，不是承诺稳定的公开API。以下条目记录授权前静态分析时的验证边界；随后实测结果单列于下一节。

- 服务为 `aiserver.v1.GrokBotService/ListGrokBotAgentStatuses`，ConnectRPC unary、默认二进制 protobuf。base URL 按 `SAND_BACKEND_URL` → `CURSOR_API_BASE_URL` → `https://api2.cursor.sh` 选择；没有读取当前进程环境，因此最后一项是代码默认值，不能当作已验证的运行期 endpoint。
- 请求 `ListGrokBotAgentStatusesRequest` 只有字段 1 `repeated string agent_ids`，可以只发送本地 roster 中当前账号的 Agent ID。
- 响应字段 1 为重复 `GrokBotAgentStatus`：字段 1 `agent_id`，2 `live`，3 `client`，4 `is_running`。`live` 的 2 `is_running`、6 `awaiting`、7 `updated_at_ms`、8 `stale_after_ms`、11 `session_id`、13 `has_running_subagents`、16 `last_turn_settlement` 足够形成真实状态。settlement 有 `turn_id`、`outcome`、`settled_at_ms`，应用接受 `success`、`error`、`cancelled`；未知值不得当作完成。该 schema 没有任务开始时间，不能把 `updated_at_ms` 当作 `started_at`。
- `client` 中含 `last_message_preview` 和 `last_entry_preview`，请求没有字段掩码。未来实现应使用窄 protobuf decoder，跳过整个 `client` 字段和 `live` 的 activity detail/target、handoff instruction 等文本，不能把完整响应转为 JSON 或写入日志。标题可用本地 roster 的明确 `title`/`name`，无需请求 transcript。
- 请求使用 App 的标准 Bearer access-token 提供器。它可能是 Cursor 登录，也可能是 xAI identity 登录；`InferenceService/Stream` 的专用 token 分支不适用于本方法。应用通常另附 `x-cursor-team-id`（如有）、`x-cursor-checksum`、`x-ghost-mode`、客户端版本/来源/系统、box namespace、request ID。外部调用是否必须附全部 header 尚未实测。
- 凭据存储由 Electron `safeStorage.encryptString/decryptString` 保护，路径为 `~/Library/Application Support/Grok Bot/sand-secrets.json`（仅确认文件存在）。代码中另有 `user-secrets.json` 兼容名称，本机没有该文件。Cursor 分支读取 `cursor-accounts` 内 active account 的 `cursor-access-token`，兼容旧顶层同名项；xAI 分支读取 `xai-identity-session`，内含 access/refresh token 和过期时间。选中团队和 machine ID 也通过同一 secret store 读取。未打开上述文件或获得其值。
- 没有发现可供独立应用调用的 token broker 或状态 socket。独立进程复用登录必须自行获得系统 Keychain 对 safeStorage 的解密权限，然后仅在内存中使用 access token；这不是“完全不接触凭据”的接入。若后续实现，应避免刷新/旋转 refresh token、改写原 App 的 secret store，遇到过期或权限拒绝明确显示不可用，等待原 App 完成登录刷新。是否获准访问 Keychain、当前 token 是否能直接调用该方法、服务端是否启用该方法都未验证。

### 已授权状态接入（2026-11-07）

Grok默认禁用。用户在内嵌授权卡明确同意后，`grok_bridge.py`才启用独立worker；`grok_auth.py`使用系统Keychain API访问Grok Bot登录条目，仅在内存中解密和使用access token，不写回登录存储、不调用refresh token、不把凭据放入子进程参数或日志。断开先撤销同意，再停止worker；凭据提供器和HTTP transport调用前分别复核同意状态。存在多账号索引时必须明确当前账号，顶层迁移token必须与该账号scope相同；没有账号索引时才允许legacy未scoped存储。

实际网络仅访问固定的`https://api2.cursor.sh/aiserver.v1.GrokBotService/ListGrokBotAgentStatuses`，拒绝其他origin且不跟随重定向。请求只带本地roster明确列出的Agent ID；protobuf decoder跳过整个client预览、activity正文和handoff文本，缓存只写ID、状态及必要时间戳。空roster或失败请求不报告connected。该内部RPC及登录格式仍可能随Grok Bot更新变化，格式或认证失效时显示不可用。

受控记录`runtime/grok-list-validation.json`为`working_verified=true`：2026-11-07 19:34:16 +08:00完成核验，采样从9个idle变为8个idle、1个working。`runtime/bridge.log`随后记录`delivered work grok`，证明此状态进入主机原生发送/ACK链路。本次验证覆盖idle→working；等待批准、等待回答、完成、失败和账号切换的完整实机链路仍没有全部验证，相关安全分支仅有fixture回归。不能将“connected”理解为所有Agent都在工作，也不能据此声称整个内部协议稳定公开。

固定渐变、30秒原生轮播及问题/授权文字的显示验证见[VALIDATION.md](VALIDATION.md)。Cursor本地用户目录安装后的真实工作／完成记录也列在该文件末尾，不与Grok的验证范围混用。
