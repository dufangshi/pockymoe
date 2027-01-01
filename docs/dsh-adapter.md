# DSH（DeepSeek Harness）接入：bridge 架构、差异与路线图

适配验证范围为 npm `@deepseek-ai/dsh@0.2.0-rc.2 – 0.3.0-rc.4`（实测 `0.2.0-rc.2`、`0.2.1-rc.2`、`0.2.2-rc.5`，`0.3.0-rc.4` 验证控制台链路）。升级 DSH 时至少覆盖基线 `0.2.0-rc.2`、当前 latest 与下一个 prerelease。

## 结论

DSH 本身是 Cordis 全插件平台，但它**刻意把 ACP 定为“仅自动化”协议**（[设计记录](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.0-rc.2/.agents/notes/implemented/simplification/2026-07-23-acp-automation-only-protocol.md)）：只有 model/reasoning 两个 config option、按步提交的整段消息、`kind:"other"` 的通用工具卡。没有流式输出、modes、commands、plan，也没有问答、插件管理或 fork/load。只靠 ACP 永远拿不到 DSH 的主要能力，不能指望上游在 ACP 里补。

可行方案是 **adapter 级扩展 + Web 的 DSH 线程面板**，分四层：

1. DSH 侧 `deepseek-bridge.mjs`：用 DSH 官方 `--patch` 插入 ACP 所在的同一进程。
2. **原生组合（`web` profile 对齐）**：启动 `dsh --profile web --patch <dsh-acp-app>`，即以用户的 `web` profile 为基座再叠加同版本 `@deepseek-ai/dsh-acp-app` 的 patch（启用 ACP、保持 `hmr` 关闭以保护 stdio）与 bridge 覆盖层。这样用户在 DSH 自带应用里安装的插件（如 `dsh-purge-community`、`@liustack/modlens`）直接加载，会话支持运行模式，且同进程带着 DSH 自己的 Web 控制台且所有设置可写。
3. Rust `acp/deepseek.rs`：负责 bridge 通道、`web` profile 组合发现、`acp → web` 托管上游平滑迁移和语义映射。
4. Web 的 DSH 线程面板与嵌入式控制台：
   - DSH 线程（`agentId` 为 `deepseek`）的工作台侧栏（手机为工具菜单/更多面板）出现「DeepSeek Harness」按钮，在工具抽屉里打开 `DshPluginPanel`。分屏时由工具抽屉所对应那一栏的线程决定。它不是插件，没有开关：每个 DSH 线程都有，其他线程没有。
   - 同一面板也出现在 `/harness` 对话框里；在线程面板、`/harness` 和「设置 → Harnesses → DeepSeek Harness」中均可直接在 Pockymoe 内打开嵌入式 DSH 控制台。
   - 以前这里是内置插件 **DeepSeek Harness**（`remote-codex.deepseek-harness`）。它的按对话开关出现在每个对话的插件列表里，在非 DSH 线程上什么也不做，而且每一轮都要检查 `dsh` 是否在 PATH 上，所以已移除。设备会清理它留下的设置，Web 会忽略未更新设备仍上报的这个插件（见[内置插件](builtin-plugins.md#retired-plugins)）。

bridge 是 DSH 的又一个 carrier：它通过 `ctx.typertGateway.invoke()` 调用 DSH 自己 Web 客户端使用的 `@Remote` 方法（`commands`、`goals`、`permissionPresets`、`pluginManager`、`llm`），通过 `agentPresets` 绑定运行模式，并订阅 DSH 自己的 session projection。它不改 DSH 内核。

**网关 Peer 契约与错误上报：**

- DSH `0.2.0` 的 `typertGateway` 提供 `operatorPeer()` 默认值（`operator-default` 契约）；Web 组合存在 `connection.operator` 时直接传入，纯 ACP 模式省略 `peer`。
- DSH `0.2.1+` 移除了 `operatorPeer()`，要求每次 `typertGateway.invoke()` 都显式携带活跃的 `PeerScope`（`peer-required` 契约）。bridge 优先调用 `connection.createPeer({ principal: { kind: 'owner' }, interactions: 'none' })`（与 DSH Web 客户端一致，不索取高于 `owner` 的主体，且不截留 `$events` 交互流），其次复用 `connection.browserPeer`，无 `connection` 的纯 ACP 组合则构造同生命周期的本机 `owner` `PeerScope` 并在 `dispose` 时中止。
- DSH `0.2.2+` 从 `agents` 移除了 `roots()` 与 `isOwnedBy()`，改为由 `subagents.rootOf(agent)` 解析根会话与子代理归属；bridge 同时兼容 `0.2.0–0.2.1` 与 `0.2.2+` 的会话树接口。
- `snapshot` 与 `session` 不再静默吞掉失败的 `@Remote` 调用，而是按模块把失败记录在 `errors` 中：面板用通俗说明 + `ErrorMark`（含 DSH 原始错误详情与重试）展示不可用项，Supervisor 对每个会话的每一类错误只记一次日志（不随轮询刷屏）。
- bridge 启动时把已安装的 DSH 版本与已验证范围和网关契约一并写入 `hello.compatibility`；若高于已验证范围，Supervisor 记一次警告日志，面板给出升级提示，而不是静默退化。

面板入口：`MatterWorkbench` 的 `toolPanels` 选项把 DSH 面板放进侧栏和工具抽屉（`ThreadDetailPage` 的 `dshPanelAvailable`），只看工具抽屉所对应线程的 `agentId`，不看插件状态。

## DSH 与 Codex / Claude Code 的差异

| 维度 | Codex（ACP + app-server bridge） | Claude Code（ACP adapter） | DSH（`dsh --profile acp`） | 接入要点 |
|---|---|---|---|---|
| 内核 | 固定 Rust 内核 | 固定内核 + SDK | 一切皆 Cordis 插件；profile = bundle 叠加 + 用户 patch | 工具、persona、插件都可能随配置变化，能力必须运行时探测 |
| 协议面 | 完整交互：modes、commands、fork、goal | 交互式：modes、commands、ExitPlanMode | 仅自动化：只有 `set_config_option`（model/reasoning） | 交互能力只能走 bridge 调 DSH 自己的 API |
| 流式 | token 级 chunk | token 级 chunk | 每步提交后一次性整段发送 | bridge 转发 `agent/assistant-stream`，再与提交块对账 |
| 权限 | ACP mode / app-server policy | ACP mode | 进程启动时读 `DSH_PERMISSION_MODE`；会话级 `/permission` | 启动 env + 运行时命令，再读 projection 确认 |
| 计划模式 | mode | mode + ExitPlanMode | `/plan` 命令；`exit_plan_mode` 走 user-questions 审阅 | bridge 下发 `/plan`，并充当问题应答方 |
| 自治工作 | goal 由 Codex 驱动 | 后台任务 | `create_goal` 或 `/goal` 后在 ACP prompt **结束后**继续自动跑轮次 | 回合持续到 DSH 空闲；Stop 时同时暂停 goal |
| 会话 | load/fork（经 bridge） | load | 只有 list/resume/close；无 load/fork/回放；所有 profile 共享 `$DSH_HOME/sessions` | 历史由 Pockymoe 自己保存；fork 由 bridge 用 DSH 自己的种子会话实现 |
| 设置存储 | `CODEX_HOME` config | `CLAUDE_CONFIG_DIR` | volatile 字段整行写进 profile 的 `cordis.patch.yml`；acp 禁用 HMR，需重启；凭据在 `.credentials.yaml`（监听热更新） | 带 revision 写，标注“重连生效”，写前备份 |
| 模型 | 固定目录 | 固定目录 | 运行时 provider 注册（DeepSeek、pi-ai 的 40+ provider、自定义网关） | 可选项以 ACP 的 config options 为准；推理档位按模型逐个解析 |
| 工具展示 | 命令、diff、终端输出 | 富卡片 | 只有 `kind:"other"`、`title` = 工具名、`rawInput`、结果文本 | 尚未做：可由 bridge 转发工具的 presentation |
| 进程 | 每线程一个 | 每线程一个 | 每线程一个，空闲约 170 MB RSS | 进程级 env（权限）正好需要每线程独立进程 |
| 稳定性 | 稳定协议 | 稳定协议 | 公开 API 处于 pre-stable 阶段，0.1.5 → 0.2 已改模型目录和设置存储 | bridge 按服务逐项探测并带协议版本；任一功能缺失只降级该功能 |
| 隐私 | — | — | `session-log-deepseek.enabled` 默认把会话日志随请求上传；OTEL 默认 `FEEDBACK_ONLY` | 面板展示并可修改该开关 |

## bridge 架构

**启动顺序与 `acp → web` 升级兼容。** Rust 先在 `127.0.0.1:0` 监听并生成一次性 token，然后启动 `dsh --profile web --patch <dsh-acp-app> --patch <bridge>`，并按线程权限设置 `DSH_PERMISSION_MODE`。

原生组合的加载与迁移规则：

- 找到与 `dsh` **同一版本**的 `@deepseek-ai/dsh-acp-app` 时，以 `--profile web` 启动并叠加 `dsh-acp-app` 声明的 patch（支持单文件与数组清单；可用 `POCKYMOE_DSH_ACP_APP` 指定位置），保持 `hmr: disabled: true` 以免重载打断 ACP stdio，同时让 `profiles/web/cordis.patch.yml` 保持完全可写。
- 再追加一份覆盖层，把 Web 主机限制为：OS 分配的回环端口、不打印 URL（stdout 是 ACP 帧）、不开浏览器、`trustedHosts` 为空。
- **从旧 `acp` profile 升级时什么迁移、什么保留：**
  - **自动同步（只增不覆）：** 首次以 `--profile web` 启动前，`sync_legacy_acp_to_web` 检查 `profiles/acp/cordis.patch.yml` 中由 Pockymoe 托管的上游路由（`llm-pi-ai` 的 `remote-codex*` 路由、带 `REMOTE_CODEX_DSH_*` 的 `llm-deepseek` 路由及匹配的 `agent-default-model`），若 `profiles/web/cordis.patch.yml` 中尚未定义同名路由，则先备份 `web` 再补齐，绝不覆盖 `web` 已有配置。
  - **原地保留：** `profiles/acp/` 目录原样保留（不删不改）；`$DSH_HOME/sessions/` 与 `.credentials.yaml` 在所有 profile 之间共享，旧 `acp` 线程的会话、历史、续聊（resume）与分叉（fork）无缝继续工作；Pockymoe 上游设置默认读写 `profiles/web/cordis.patch.yml`，已保存的旧 `"profile": "acp"` 上游修改时也会同步镜像到 `web`。
  - **手动安装插件：** 此前装在 `profiles/web` 的插件（如 DSH 桌面/Web 应用安装的插件）直接生效；仅装在 `profiles/acp` 的第三方插件不会被自动搬迁，可在嵌入式控制台的「Plugins」页按需安装。
- 原生组合启动失败或缺少同版本 `dsh-acp-app` 时退回纯 `--profile acp`，失败原因记入 `compositionError`。
- `POCKYMOE_DSH_NATIVE=0` 可以完全关闭原生组合（退回纯 `--profile acp`）。
- 实测常驻内存与纯 acp 相近（约 169 MB）。bridge 在 `appReady` 之后反向连接，发送 `hello` 快照（协议版本、DSH 版本、profile、各模型推理档位、权限预设、插件/bundle/provider 清单、功能开关）。Rust 收到 hello 之后才发 ACP `initialize`/`session/new`。原因是 ACP 会先于其他插件就绪，过早初始化会拿到不完整的 provider 目录。

**通道协议**（JSON lines，单行上限 2 MB）：

- Rust 调用：
  - `snapshot`：含 `runModes`，以及 `console`/`runModes` 功能位；
  - `runModes`：新建线程、设备模板和 CLI 发现使用同一次探测中的模型与运行模式。插件可能在 `appReady` 后才注册，读取 `agentPresets.list()` 直到 ID 列表稳定 1.2 秒，最多轮询 5 秒；不以启动快照或其他工作区的缓存代替。显式选择时若模式还未注册，在新会话内最多轮询 5 秒，拒绝损坏的模式，并核对 `agentPreset` 投影后才允许提交首轮；
  - `session`：projection、全部命令、运行状态、`presetLocked`；
  - `watchTurn`：提交前按根会话和 Pockymoe 轮次登记失败监听，等待 bridge 确认后才发请求；
  - `invoke`：白名单 Remote；
  - `command`：会话里注册的任意命令，包括 DSH 插件的命令；未注册的命令报错；
  - `selectPreset`；
  - `console`：设备侧回环代理端口与相对路径 `/`（DSH 启动 token 与会话 cookie 全部留在设备侧代理内，不出现在返回值或 URL 中）；
  - `settings`、`updateSetting`。
- DSH 事件：
  - `stream`：attempt 的 start、text/reasoning delta、end，delta 按 40 ms 合并；
  - `status` 同时报告整棵会话树的 idle/running、主代理的 `rootRunning` 和运行中的 `activeSubagents`。主代理或子代理列表变化时都发送更新。`session` 也返回这份快照，供事件丢失时恢复；
  - `turnFailed`：已登记的根代理在 `turn/start` 后报告 `agent/error` 或以错误结束。按会话和轮次匹配，不用子代理或旧轮的错误结束当前轮；
  - `projection`：plan/goal/todos/permissions/agentPreset 的 client view，与 DSH Web 同源；
  - `question` / `question-cancelled`。
- Rust 用 `answer` 回复问题。

**语义映射：**

- **模型：** ACP config options 是可选项的真相源。bridge 只补充每个模型自己的推理档位和 provider 名称。切换模型后列表重新计算。设置模型必须在返回的 `configOptions` 中确认目标路由；不确认时不向旧模型发送提示。
- **切换时的压缩**。DSH 的 `BasicCompactionEngine` 按目标模型窗口检查历史长度，默认却用上一次请求的模型生成摘要。bridge 在 `compactPressure` 检查切换时为本次调用单独指定目标路由，避免旧模型下线后摘要请求返回 404。纯 ACP 使用全局压缩服务；Web 组合在新建、恢复会话或切换运行模式后通过 `agentPresets.serviceFor` 获取该模式独立的压缩服务。共用一个引擎的会话只挂接一次，最后一个会话释放时还原。显式指定的摘要路由优先。普通压缩、手动压缩、取消和历史写入仍由 DSH 管理。没有对应接口的版本沿用原生行为。升级 DSH 时要检查此接口的签名和摘要路由，并在 Web 组合中恢复长会话后切换模型，验证摘要与正式请求都到达目标路由。
- **上游模型事实：** 应用连接时，Pockymoe 把上游声明的每个模型（名称、上下文窗口、输入模态、推理档位）写进 pi-ai 路由的 `models`；上游说不推理的写 `reasoningEfforts: false`，`none` 写成 `off: none`。上游没声明的事实才用 Codex 模型目录补。规则见 [upstream-connections.md](upstream-connections.md#upstream-metadata)。
- **权限：** 产品的 sandbox 映射为 `read-only` / `workspace-write` / `danger-full-access`。每次应用前读 `permissions` projection，不一致才执行 `/permission`，执行后再读回校验。必须读回，是因为用户的 `permission.defaultPreset` 会覆盖启动 env。
  - profile 没有 permission 插件时，只有启动 env 与要求一致才放行，否则拒绝（fail closed），不会用更宽的沙箱运行。
  - DSH 对未注册的命令返回空结果，一律按错误处理。
- **plan：** `collaborationMode=plan` ↔ `/plan` / `/plan off`，pending 状态按“下一回合翻转”计算。审阅通过后，DSH 先退出 plan；运行时发出 `thread.collaboration.updated`，线程随之改回 default，避免下一回合又进入 plan。
- **问题：** DSH 的 user-questions 与产品现有的 native requestUserInput 结构一致。plan 审阅的正文放进问题文本。用户关闭问题时以错误回复 DSH；没有 active turn 时拒绝回答（fail closed）。
- **流式：** delta 先写入临时段落。提交块内容一致时不再发送；不一致时整段替换；失败的 attempt 标记为 failed，重试写入新段落。工具调用开始前清空待对账状态，保证不会重复。
- **回合：** 回合以 DSH 空闲为结束，而不是以 ACP prompt 返回为结束。
  - bridge 上报的忙碌状态覆盖根会话及其后台子代理：根空闲、子代理仍在跑时也算忙。
  - goal 激活期间的空闲判定窗口为 3 秒。
  - broadcast 丢事件时重新读取状态。根轮次明确失败时不再无限等待 ACP；故障会话退出复用，下次从原会话 ID 重新加载，不停止仍服务其他会话的进程。
  - bridge 断开不代表成功。已确认的 ACP 结果仍有效；若 ACP 也没给出结果，最多再等 2 秒，然后转为「确认状态中」。连接正常且没有终止信号的长任务不设总时限。
  - **大消息。** DSH 把一次工具结果的多个内容块放在同一条 ACP 通知中，3 MiB 图片编码为 Base64 后加上 JSON 就超过常规 4 MiB 限制。仅 DSH 的 `session/update` 展示通知有大帧处理路径，单帧上限 72 MiB，可容纳一张 50 MiB 图片编码后的数据。超出 4 MiB 时，文本回复和思考按 UTF-8 边界分片；工具卡片保留调用 ID、状态和有限的文字预览，过大的参数、结果块及内嵌图片用省略提示代替，不修改 DSH 原始会话。请求、回执、配置通知和入队消息仍受 4 MiB 限制。不能安全处理的帧仍会中断连接，不能据此推断工具是否已执行，也不重发原提示。
  - 选模型时，若原轮次状态待确认且本机没有仍在执行的轮次，用目标模型重连并确认空闲后才放行队列。只投递未开始的消息，原轮次不会重发。详见 [执行与队列](execution-reliability.md#durable-input)。
  - interrupt 先 `session/cancel`；有激活 goal 时再尽力执行 `/goal pause`。DSH 可能已自行暂停，那时失败也不影响停止结果。
  - 模式命令在全局会话锁之外执行，超时 20 秒。
- **goal / compact：** 产品的 goal 流程把 `/goal …` 作为一个回合执行；`set_goal` 映射为 edit/pause/clear；compact 走 `/compact`，不再发 prompt。
- **标题：** DSH 原本用第一条 prompt 给会话起名，而这条 prompt 带有 Pockymoe 的上下文前缀，所以控制台的会话列表里全是 `[remoteCodex: …`。
  - 现在每个回合开始前，如果线程标题有变化，bridge 调 `sessionTitle.rename` 把线程标题写给 DSH。
  - 这相当于用户手动命名：标题被固定，DSH 不再自动生成。
  - 同步尽力而为，超时 2 秒，失败不影响回合。

**面板动作：** `POST /api/threads/{id}/harness` 只接受类型化动作，不存在原样转发任意 RPC 的入口：

- `refresh`、`settings`、`updateSetting`（必须带 revision）；
- `setPluginEnabled`、`setBundleEnabled`；
- `stop`、`restart`；
- `selectRunMode`、`console`；
- `command`：`/plan` `/goal` `/compact` 由线程控件负责；`/permission` 不在 UI 展示，这些命令在面板执行会被拒绝，防止状态失配；回合进行中也拒绝。

relay ACL（`crates/protocol/src/access.rs`）显式拒绝所有非设备主人访问 `/api/threads/{id}/harness` 和 `/api/management/harnesses/deepseek/console`（线程只读/控制分享、工作区分享、设备/项目成员、peer 与访客一律 403/401，有协议层与 Relay E2E 回归测试）。`GET /api/agent-runtimes/acp/harness?agentId=deepseek&cwd=…` 返回新建线程用的运行模式目录，与模型目录一样属于可共享的只读元数据。

`restart` 在线程空闲时关闭该线程的 DSH 进程；下一次请求按已保存的 profile 恢复会话。旧的 `/disconnect` 接口不会重启进程。

**安全约束：**

- 只做白名单式导出：不导出插件 config、环境变量或凭据。
- 设置只接受 JSON 标量，拒绝 `!!` 开头的 YAML tag 和 `__jsExpr` 对象，因为它们会在 DSH 内执行代码。
- 应用级 bundle（base、acp-app、web-app、headless、sdk-app、sdk-minimal）锁定，防止 profile 无法启动。
- 每次写入前把 `cordis.patch.yml` 和 `package.json` 备份到 `profiles/<profile>/.remote-codex/backups/`，保留最近 10 份。

**面板：** `HarnessSettingsFields`（`/harness`）和 DSH 线程的 `DshPluginPanel`（工作台抽屉）都渲染 `DshHarnessPanel`。工作台面板在会话未运行时先发 `refresh` 启动会话；只读查看者不会触发启动。面板保留线程相关的实时能力：

- 会话状态：plan、goal 轮次、todos；回合外自治运行时显示 Stop。
- 运行模式：第一轮前可切换，之后锁定并说明原因。名称和说明与 DSH 一致：标准 / PTC / 极简 / 创造模式；自定义模式显示它自己的名字。
- 嵌入式控制台：位于运行模式下方，在 Pockymoe 内直接打开 DSH 自己的 Web 控制台（见下节）；非主人只读查看时按钮禁用。
- 命令：会话里的命令（含 DSH 插件注册的，不显示 `/permission`），可带参数运行，并显示结果文本。线程负责的命令标“由线程控件管理”；`/export` 只在 Web 里有意义，标“在原生控制台中使用”。`/feedback` 会把会话历史上传给 DeepSeek，所以显示警告并要求确认。
- **已收拢至控制台的冗余列表（仅在纯 ACP 降级模式下保留）：** 当原生控制台可用（`features.console === true`）时，原面板中简陋的「Profile settings」平铺键值表单、「Plugins」勾选列表、「Bundles」勾选列表与「Model providers」只读列表不再重复渲染，改由嵌入式 DSH 控制台提供完整插件界面、校验与保存；若 bridge 某些端点调用失败（`info.errors.*`），对应 `ErrorMark` 诊断仍会显示以便排查。在纯 `--profile acp` 降级模式下（`features.console` 为空/假），这 4 项回退控件完整保留。

## 能力覆盖

| DSH 能力 | 状态 | 方式 |
|---|---|---|
| 模型/推理档位（含自定义 provider） | ✓ | ACP + bridge 补充 |
| sandbox/审批预设 | ✓ | env + `/permission` + projection |
| plan 模式与审阅 | ✓ | `/plan` + user-questions 应答方 |
| goal（显示、创建、暂停、清除、回合内自治） | ✓ | goal projection + `/goal` |
| compact | ✓ | `/compact` |
| 流式文本/推理 | ✓ | assistant-stream |
| todos → 产品 plan 面板 | ✓ | todos projection |
| 插件启停、功能 bundle 启停 | ✓（重连生效） | pluginManager |
| profile 精选设置 | ✓（本线程立即生效，其他线程重连后） | settings.mutate |
| provider 列表 | 只读 | llm |
| 运行模式（标准/PTC/极简/创造及自定义） | ✓ 新建线程与面板，首轮后锁定 | 原生组合 + `agentPresets` |
| 按会话的控件可用性 | ✓ | 极简模式没有 plan/goal/compact，线程隐藏对应控件 |
| 任意 DSH 命令（含插件命令） | ✓ | `commands/list` 校验后执行 |
| DSH 插件自带界面（如 `dsh-purge-community`、`@liustack/modlens`）、官方插件设置页、模式编辑器等全部 Web 功能 | ✓ 嵌入式控制台（本地与 Relay、桌面与手机） | 同进程 Web 主机 + 设备侧 cookie 注入代理 + `embed: true` 预览 |
| 凭据、provider 配置 | 原生控制台里可用；在 Pockymoe 的「上游」tab 中配置 | 计划只写入、不读取 |
| 插件安装/卸载 | 原生控制台里可用；Pockymoe 面板未做 | pnpm 长任务 |
| 会话标题 | ✓ 线程标题同步到 DSH | `sessionTitle.rename` |
| 工具富展示（diff、位置） | 未做 | bridge 转发 presentation |
| MCP 透传、子代理/后台任务面板 | 未做 | 目前 `mcpServers: []` |
| fork（最新轮次或指定轮次） | 原生分叉需原生组合；故障恢复可使用已保存的历史 | 正常时用 bridge 种子会话。失败或中断导致轮次边界不可靠时，从所选位置复制对话，下一条消息携带有长度限制的历史文本，不复制 DSH 内部状态或待发消息。见 [分叉规则](acp-slash-fork-and-usage.md#fork-support) |
| load/回放 | DSH ACP 不支持 | — |

## 运行模式（preset）

DSH 的运行模式就是 agent preset：每种模式是一套工具与 persona 的组合。

| 模式 | 内容 |
|---|---|
| 标准 | 完整编码工具 |
| PTC | 标准工具加程序化工具调用：模型写 TypeScript 批量调用工具 |
| 极简 | 只有一个持久终端 |
| 创造 | 标准工具加 `tool-cordis`：可以编写 DSH 插件、界面和自定义模式 |

**实现。** 不再镜像 web-app 的禁用行，而是直接加载同版本 `dsh-web-app` 自己的 patch，所以不会与 DSH 版本漂移。bridge 在 `agent/created`（串行，会话发布前执行）里绑定模式：

- 新会话：执行 `select(启动 preset 或默认)`；
- 有记录的会话：执行 `recompose(记录值)`；
- 运行模式出现前就已开始的旧会话：执行 `recompose(默认)`；
- 子代理沿用父级的模式。

所选模式由 DSH 写进自己的会话日志，重启或恢复后仍然有效，Pockymoe 不需要另存。

**切换的约束。**

- 切换拿会话的操作锁，回合进行中拒绝，避免第一轮用到切换一半的工具集。
- 目标模式缺少线程正在用的计划模式或目标时（例如开着计划模式切到极简），立即切回原模式并报错，不会悄悄失去计划限制。
- 关闭计划模式时，如果会话没有 `/plan` 命令可以退出，也会报错，不再当作成功。

**锁定。** DSH 只允许在第一轮之前切换（`agent-preset/locked`）：

- `session.presetLocked` 由 turn-boundary projection 计算；
- Pockymoe 开始回合时立即标记为锁定，之后再读回确认。

**新建线程。** 选择 DeepSeek Harness 后显示「运行模式」：

- 列表来自模型探测时缓存的目录，已损坏的 preset 不显示。
- 只对设备 owner 显示；Relay 上的 harness 操作只限 owner。
- 创建线程后立即显式应用所选模式，包括默认模式，因为缓存里的默认值可能已经在原生控制台里被改过。应用失败时提示“线程已创建，但运行模式未生效”，提供重试和“打开线程”，不会重复创建线程。

**实测（真实 DSH 0.2.0-rc.2 + scripted provider）。**

| 模式 | 给模型的工具 |
|---|---|
| 极简 | 只有 `bash` |
| 标准 | `ask_user_question, bash, create_goal, edit, exit_plan_mode, get_goal, glob, grep, …` |

极简会话没有 `/plan`、`/goal`、`/compact`，`patch_capabilities` 按会话命令关闭对应控件。

最理想的上游改动仍是让 DSH ACP 用标准 `configOptions`（category `mode`）公布 preset 和权限预设。

## 嵌入式控制台

**用途与三个入口。** DSH 插件可以注册完整的自定义界面、HTTP 路由与复杂设置页（如 `dsh-purge-community` 的 6 个标签页及 `/dsh-purge/*` 路由、`@liustack/modlens` 的视觉引擎设置、官方 `Subagent` / `Web search` 设置页、preset 编辑器与插件市场）。Pockymoe 在三处提供嵌入式入口，复用 VS Code 面板基础设施（`embed: true` + `EmbeddedPreview`），iframe 内保留 DSH 自身外观，不强行覆盖其样式：

1. **DSH 线程面板（`DshPluginPanel`）**：点击「打开控制台」在线程右侧停靠栏（`ThreadInspector` 的 `dsh-console` 视图）内嵌打开；手机宽度下停靠栏自动切换为全屏视图并带明确关闭 `×` / 返回出口。
2. **`/harness` 对话框（`HarnessSettingsDialog`）**：主线程关闭弹窗并在右侧停靠栏打开控制台；分屏参考线程打开 `DshConsoleSheet` 弹窗。
3. **设置 → Harnesses → DeepSeek Harness（`RuntimeManagement`）**：不依赖打开的线程，调用 `POST /api/management/harnesses/deepseek/console` 启动（或复用）设备级独立 `dsh --profile web` 控制台进程（空闲 10 分钟且无活跃预览连接时自动回收），在 `DshConsoleSheet`（桌面居中弹窗、手机全屏表单含返回箭头）内打开。

**设备侧 Cookie 注入（Cookie 永不离开设备）。** 原生组合让 DSH Web 主机跑在回环地址，bridge 的回环代理全权托管 DSH 鉴权：

- 只接受 `localhost` / `127.0.0.1` / `[::1]` 的 Host；DNS rebinding 或公网名一律 403。
- 把 Host 改写成 DSH 的回环地址；只有同源请求才改写 Origin，跨源请求保留原 Origin 以继续受 DSH 围栏保护。
- 控制台能力检测和打开都使用 DSH 的本机登录入口。旧版调用 `connection.authenticatedUrl`，新版通过 `webserver/entry-url` 事件取得入口，只接受同一回环端口根路径的带 token 登录地址。没有入口时不声明控制台可用。
- 代理启动时在设备本机用 DSH 启动 token 换取 DSH 会话 cookie，保存在代理进程私有的内存中，从不返回给浏览器、不写日志、不出现在浏览器 URL 中（`console` 接口仅返回 `{ port, path: '/' }`）。
- 代理为每条发往 DSH 的 HTTP 请求和 WebSocket `upgrade` 自动注入该 cookie（遇到 GET/HEAD 401 时自动重新换取一次），并剥离上游响应中同名的 `Set-Cookie`，同时去除 `X-Frame-Options`、允许本地回环与 Relay 网关按 `embed: true` 策略内嵌。
- 因此无论本地还是 Relay、桌面还是手机、即使浏览器禁用第三方 cookie，嵌入式控制台都直接进入已登录状态，且首次打开的「Preview Notice → Continue」与各插件设置可直接写入 `profiles/web/cordis.patch.yml` 而不卡死。

**仅限设备主人。**

- 协议层（`crates/protocol/src/access.rs`）显式将 `/api/threads/{id}/harness` 与 `/api/management/harnesses/*` 限定为设备主人专属；线程只读/控制分享、工作区分享、设备/项目成员和访客一律被拒绝（403/401）。
- Relay 端口映射通过 `create_panel_mapping` 创建（`embed: true`、`thread_id: None`，仅限主人），标签为 `DSH console <线程前 8 位>` 或 `DSH console settings`；进程退出后旧映射在下一次打开时清理，不累积到 32 个映射上限。

**本地与远程（Relay）访问。**

- **本地访问：** `DshConsoleEmbed` 直接将 `<iframe>` 指向本机回环代理 `http://<loopback>:<port>/`；从局域网 IP 访问 Supervisor 时拒绝并给出说明。
- **远程访问（Relay）：** 复用 `EmbeddedPreview`：设备返回 `mappingId`、`embed: true` 与 owner 租约 `leaseId`，页面走同站预览域（`p-<id>.<preview-base>`）直接内嵌在停靠栏或弹窗中，不再弹出外部标签页（工具栏保留显式的「在新标签页打开」按钮供需要时使用）。

已用真实 DSH `0.2.2-rc.5` 与同站隔离 Relay 做端到端验证（`e2e/dsh-console-relay.spec.ts`）：验证非主人 403 / 访客 401、零弹窗、URL 无 `?token=`、浏览器零 DSH cookie、首次「Preview Notice → Continue」写入 `profiles/web/cordis.patch.yml` 且刷新不重现、官方插件（`Subagent`）设置保存跨刷新持久化、以及「设置 → Harnesses → DeepSeek Harness」独立控制台正常打开关闭；实验室另实测 `dsh-purge-community`（全部 6 标签页、56 次 `/dsh-purge/*` 路由全部 200、设置保存持久化）与 `@liustack/modlens`（设置保存持久化）。

**注意。** 在控制台里直接对会话发消息，DSH 会照常运行，但这些回合不进入 Pockymoe 线程，面板会显示“DSH 正在回合外运行”。对话应继续在 Pockymoe 里进行。

## 保证不出错的原则

1. **可选项以协议为准，状态读回确认。** 模型以 ACP options 为准；权限、plan、goal 以 DSH projection 为准，不假设命令已生效。
2. **按功能降级。** bridge 对每个服务做存在性探测；hello 带协议版本；只有 hello 失败才拒绝会话，并给出升级提示。
3. **同一 profile 的多进程语义要讲清楚。** acp 没有 HMR，设置只在执行写入的进程立即生效，其他线程需要重连；revision 是进程内计数，写入一律带 CAS。
4. **不在 ACP 进程里开 HMR**：acp 行一旦重载，会断掉所有会话，并在同一 stdio 上挂第二个读者。应用 bundle 锁定，写前备份。
5. **凭据只写不读；永不导出配置。** pi-ai 的 headers 未标记为 secret，不能出现在任何视图里。
6. **外发数据先告知。** DSH 默认遥测模式是 `FEEDBACK_ONLY`：提交 `/feedback` 时会上传会话历史。面板对 `/feedback` 显示警告并二次确认；测试环境一律设置 `DSH_TELEMETRY_DISABLED=1`。
7. **自治工作必须在回合内，或者可见、可停止。**
8. **问答没有 active turn 时 fail closed。**
9. **无密钥回归**：用 scripted provider 驱动真实 DSH 做端到端测试；升级 DSH 时至少覆盖当前 latest 与下一 alpha。

## 路线图

- **P1**
  - ✓ 已完成：对齐 `--profile web --patch <dsh-acp-app>` 与旧 `acp` 托管路由平滑迁移；复用 `embed: true` / `EmbeddedPreview` 在 Pockymoe 内嵌入 DSH 控制台（设备侧 cookie 注入、仅限设备主人、支持线程停靠栏 / `/harness` / 设置 → Harnesses 独立入口、本地与 Relay、桌面与手机）；补齐多模态目录与默认路由图片能力（`input` / `inputModalities`、`default_web_route`、会话空闲切换视觉模型自动重建）。
  - 后续：工具富展示，MCP 透传，子代理与后台任务面板。
- **P2**
  - 插件安装/卸载：pnpm 长任务，含进度、registry 选择（DSH 内置 npmmirror 回退）、版本兼容检查和重启编排。
  - 向上游争取：ACP 的 mode/permission config options、流式 chunk、`_meta` 中的工具展示。

## 图片

DSH 的 ACP 在 `initialize` 时按其配置的 `provider`/`model` 以及该模型条目声明的输入模态（`llm-pi-ai` 为 `input`，`llm-deepseek` 为 `inputModalities`，受 DSH schema 限制仅包含 `["text"]` 或 `["text","image"]`）判断是否声明 `promptCapabilities.image`。DSH 自带的 `dsh-acp-app` 默认写的是 `deepseek-v4-flash`，不在模型目录里，会被当作纯文本模型；而在 `web` profile 下，`profiles/web/cordis.patch.yml` 的 `acp` 行又早于 `--patch dsh-acp-app` 执行。

因此 Pockymoe 在三条链路上保证视觉模型可读图片：

1. **目录与上游投影**：Relay 模型目录（从 LiteLLM 导入 `supports_vision` / `supports_audio_input` / `supports_pdf_input` 为 `input`，`schemaVersion: 2`）与内置目录携带模型输入模态（如 `deepseek-v4-1-flash-1017` 为 `["text","image"]`）。上游 `/models` 未声明输入模态时由目录补齐；设备主人也可在「设置 → 上游」中按模型显式勾选或取消「支持图片输入」（`modelInputs`），其覆盖值优先于上游与目录，并在应用到 DSH 时写入 `input`（`llm-pi-ai`）或 `inputModalities`（`llm-deepseek`）。
2. **启动补丁顺序与默认路由**：启动 DSH 时在 `--patch dsh-acp-app` 之后追加尾随 `patch.json`，把 `acp` 的 `provider`/`model` 设为线程路由，未指定线程模型时回退到 `profiles/web/cordis.patch.yml` 中已配置的默认路由（`agent-default-model` 或 `acp`）。
3. **运行中切换保护与自动恢复**：DSH 在历史里保存了内嵌图片后，换成不读图片的模型会让之后请求失败，因此向纯文本模型发送 `[PHOTO]` 仍降级为 `resource_link`；反之，在空闲会话中从纯文本模型切换到声明支持图片的视觉模型并附带图片时，Supervisor 透明重启并恢复该会话以使 `promptCapabilities.image` 生效。bridge 在 `hello` 发现模型时同步上报各模型实际 `input`，输入框在发送前对不支持图片的模型立即标出提示。

## 测试

无需模型密钥：用 scripted provider 驱动真实 DSH（`dsh` 需在 PATH 上），`DSH_HOME` 与工作区都必须是隔离的绝对路径。

```sh
node --test scripts/dsh-bridge.test.mjs
E2E_REAL_DSH=1 E2E_DSH_SCRIPTED=1 E2E_DSH_HOME=/absolute/isolated-dsh-home \
  E2E_API_PORT=18875 E2E_WEB_PORT=15179 E2E_WORKSPACE_ROOT=/absolute/isolated-workspaces \
  pnpm exec playwright test e2e/dsh-bridge.spec.ts e2e/dsh-console-relay.spec.ts e2e/dsh-vision.spec.ts --project=desktop-chromium
```

Playwright 配置在真实 DSH 运行时设置 `DSH_TELEMETRY_DISABLED=1`。真实模型的 `e2e/dsh.spec.ts` 需要 DeepSeek 或其他 provider 凭据。

## 活动轮次中的消息

DSH bridge 在检测到原生 agent loop 时声明 steer 能力。主代理和子代理同时工作时，
线程显示后台机器人和数量。只剩子代理工作时，当前轮次继续，显示等待沙漏。
子代理启动工具返回后，bridge 仍按原生代理状态跟踪子代理。外部提供方的子代理
按 `subagent/start` 和 `subagent/end` 的运行 ID 配对。

主代理运行时，文本 steer 通过 `inject` 进入下一步输入。主代理空闲但当前轮次
仍有运行中的子代理时，bridge 调用主代理原生的 `steer` 唤醒它。两种情况
都由同一个 Pockymoe 轮次接收后续输出，避免重复提交 ACP `session/prompt`。
发送方的回执把前者记为 `injected`，后者记为 `awakened`，只有这两种结果算作已确认。
bridge 在同一次同步操作中核对会话、轮次和运行状态。整棵会话树已空闲、
轮次已变更或原生方法缺失时明确拒绝。queue 仍由 Supervisor 在当前轮次结束后
启动后续轮次。
