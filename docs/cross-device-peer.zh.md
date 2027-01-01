# 跨 device 线程通信与文件传输（同一 owner）

本文是同一 owner 名下 device 之间线程通信、委派（§18）与文件传输的接口契约，§16 记录了相对最初设计的调整。两端 device 和 relay 都需要包含本功能的版本；只升级其中一端不会生效。

## 1. 范围

- 只在**同一 relay 用户名下**的 device 之间（`relay_devices.owner_user_id` 相同）。不含分享设备、Web UI。不同账号的 device 在同一 project（或 admin 开通的通道）里只能互发被动收件箱消息，走单独的 `/api/project-peer/*`，见 [orgs 和 projects](orgs-and-projects.md#project-messaging)。
- 消息：设备目录；对远端 thread 的 info / workspaces / list / status / show / transcript / send（inbox、direct、queue、steer）/ backends / models / create；跨 device 的 `--notify-on-complete`（结果落到发起方本机 inbox）；目标离线时 inbox/queue 消息进**发送端** outbox，稍后重投。
- 文件：随消息推送附件（分片上传到目标 thread 的 incoming 目录）。
- 上游连接：复用设备证书和加密传输，但不向 agent 开放凭据导出。必须由账户所有者浏览器额外签发短期、单次、指定目标设备及版本的授权；同步只保存连接，应用到 Harness 是另一项操作。协议与限制见[上游连接](upstream-connections.md)。
- 传输：除密钥握手外全部端到端 HPKE 加密，relay 只见路由元数据。放开隧道 WebSocket 的 16 MiB 帧上限。
- 委派：thread 在另一台 device 上创建的 thread 是它的子线程，用与本机相同的名字、`parent` 和命令（status / send / ask / wait / wake / stop / queue / close / delete / tree）管理，见 §18。
- 不做：远端的 task 看板和 inbox 操作；对没有委派关系的远端 thread 做 wait / stop / close / delete；relay 存储任何消息或文件；分享设备权限映射（跨账号的共享永远不产生父子关系）。结果和回复都落到发起方本机 inbox，所以发起方也可以用本机的邮件唤醒（`inbox wait --from-thread DEVICE/THREAD --kind result --wake`）代替轮询，见 [线程交互](thread-interaction.md#delegate-outcomes-asks-and-mail-wakes)。

## 2. 总体流程

```text
A 上的 agent ── pockymoe CLI ── loopback /api/cli (A supervisor)
   A supervisor ── peer_send::intercept ── peer_link::request（HPKE 加密）
      ── A 的隧道帧 peer.request ──▶ relay（核对同一 owner、路径前缀、密文）
      ── B 的隧道帧 relay.request + relay 写入的 peer 身份 ──▶ B supervisor
         tunnel 解密 → dispatch_raw 注入 PeerCaller → /api/peer/... handler
      ◀── relay.response ── relay ── peer.response ◀── A（解密）
```

## 3. 身份与开关

- **relay device ID**：relay 在 `relay.connected` 中发送 `deviceId` 和（新增）`deviceName`。supervisor 记录在 `peer_link`，`relay_identity()` 返回。本地 `hosts.id` 保持不变；`/api/cli` 的 `info` 增加 `relayDeviceId`、`deviceName`。
- **PeerCaller**（`crates/supervisor/src/auth.rs`）：`{device_id, device_name, user_id, shared_control}`，只能由隧道根据 relay 写入的 `peer` 对象构造，作为请求 extension，与 `TrustedRelayForward` 同时存在。`shared_control` 来自 `peer.sharedControl`；旧 relay 不发送时为 `None`（视为未知，行为不变），值不是布尔时整帧按无效身份拒绝。
- **开关**：每台 device 独立，默认关闭。`Supervisor::peer_access_enabled()` / `set_peer_access(bool)`（已实现，KV `peer:settings`）。只管接收：关闭时其他 device 访问不了本机，本机仍可访问其他 device（对方按自己的开关和隔离决定是否接受）。例外是**回复**：本机某个 thread 向 device B 发过消息或在 B 上建过 thread 后（KV `peer:contact:{B}:{thread}`，每次发送刷新，30 天有效），B 仍可在开关关闭时向这个 thread 投递 inbox 邮件（回复、完成通知），带附件时可上传到它的 incoming 目录，并登记设备证书（§17）。queue/direct/steer、读取、列表和 `fs` 照旧被拒；隔离仍拒绝一切。Web/本机 owner 通过 `GET|PATCH /api/config/peer-access`（`{"enabled":bool}`）设置；CLI `pockymoe device access on|off` 只接受本机 machine credential（`CliCaller(None)`），thread 凭据只能查看。远端 device 无法修改开关（PeerCaller 只能访问 `/api/peer/*`）。
- **隔离**：owner 可在 Devices 页隔离整台 device（只剩 `info` 可用，返回 `isolated:true`），或在 Workspaces 页隔离单个 workspace（`workspaces`/`list` 不再列出，读取、发送、创建和 `fs` 均被拒绝）。只限制入站，见 [agent 隔离](agent-isolation.md)。
- **共享给他人操控的 device**：只要 device 上有一条有效（未撤销、未过期）的 share 或 access grant，让 owner 以外的用户能操控它的 agent（thread 权限 `control`，或可以新建 thread `can_create_threads`），它就不能访问同一 owner 的其他 device。只读的 share/grant、以及对方还没[接受](account-key-trust.md#invitation-acceptance--site-inbox)的 share/grant 都不算。project 挂载同样计入：一条有效挂载的上限是 `control`，所在 project 未关闭、org 未关闭，且有 owner 以外的 contributor（还在等 owner 批准的成员、被 relay 管理员停用的 org 也算，宁严勿松），见 [orgs 和 projects](orgs-and-projects.md#project-access)；拒绝消息里这类条目带 `projectId`、`projectName`。原因：被共享者控制的 agent 与 supervisor 同属一个系统用户，能读取本机 machine credential 并自己打开 peer 开关，所以发起端的开关保护不了其他 device，规则必须在接收方向执行。只限制这台 device 作为**发起方**；其他 device 访问它仍只由它自己的开关和隔离决定。relay 是「是否共享操控」的唯一依据（§5 第 8 条），被攻破的 relay 可以隐瞒共享，但仍无法自己操控任何 device。Web 的 Devices 页在这样的 device 行上显示一个小图标，点开列出造成限制的每一条共享（范围、线程/工作区名、共享对象、权限）；拒绝消息同样列出它们（见 §5 第 8 条），隐私规则见 [agent 隔离](agent-isolation.md#devices-shared-with-other-people)。
- **身份钉扎**：未绑定账户密钥的 A 首次与 B 握手时 TOFU 钉住 B 的 identity key（runtime KV `peer:pin:{relayDeviceId}` = `{"identityKey","fingerprint","pinnedAt"}`），之后变化即 `PeerError::IdentityChanged`。`pockymoe device trust DEVICE --reset`（machine credential）清除。已绑定的 A 改用设备证书核对 B，见 §17。

## 4. 隧道帧（relay ↔ supervisor）

device → relay：

```json
{"type":"peer.request","requestId":"<A 生成的 uuid>","targetDeviceId":"<relay device id>",
 "payload":{"method":"POST","path":"/api/peer/cli","headers":{...},"body":"<base64>","bodyEncoding":"base64"}}
{"type":"peer.directory","requestId":"<uuid>"}
```

relay → 发起方：

```json
{"type":"peer.response","requestId":"<A 的 id>","payload":{"statusCode":200,"headers":{...},"body":"...","bodyEncoding":"base64"}}
{"type":"peer.directory.result","requestId":"<A 的 id>",
 "devices":[{"deviceId":"...","name":"...","online":true,"self":false,"sharedControl":false}]}
```

relay → 目标（沿用 `relay.request`，多一个只由 relay 写入的 `peer`）：

```json
{"type":"relay.request","requestId":"<relay 新 uuid>","deviceId":"<B>","payload":{...},
 "peer":{"deviceId":"<A>","deviceName":"<A 的名字>","userId":"<owner>","sharedControl":false}}
```

目标回复仍是 `relay.response`，relay 按自己的 requestId 映射回 A 的 `peer.response`。relay 自己产生的错误也用 `peer.response`，`statusCode` 为 4xx/5xx，`headers` 不含 `x-rcd-encrypted`，`body` 为 JSON 字符串 `{"code","message"}`：

| 情况 | statusCode | code |
| --- | --- | --- |
| 目标不存在或不属于同一 owner | 404 | `device_not_found` |
| 目标离线 | 503 | `device_offline` |
| 目标 30 s 内无响应 | 504 | `timeout` |
| 路径/方法/明文规则不满足 | 403 | `peer_forbidden` |
| 发起方共享给他人操控（§5 第 8 条） | 403 | `peer_source_shared` |
| 请求体超过上限 | 413 | `payload_too_large` |
| 发起方并发超过 32 | 429 | `busy` |

## 5. Relay 规则

1. 发起方 device = 该隧道 socket 已认证的 device；绝不取自帧内容。目标必须存在、`owner_user_id` 相同、owner 用户 enabled，且目标 ≠ 发起方。
2. `payload.path`（去掉 query）必须以 `/api/peer/` 开头；method ∈ GET/POST/PUT。
3. 除 `GET .../transport/key` 握手外必须带 `x-rcd-key`（即密文）；否则 403。
4. 只转发这些 header：`content-type`、`accept`、`x-rcd-key`、`x-rcd-request`、`x-rcd-enc`、`x-rcd-sealed`、`x-rcd-peer-device`、`x-rcd-peer-signature`。丢弃 `x-rcd-resource`、浏览器签名头 `x-rcd-session`／`x-rcd-signature` 等其他头；两个 peer 头也只在 peer 帧上转发。`peer` 对象只由 relay 构造；浏览器路径永远不带 `peer`。
5. `payload.body` 字符串 ≤ 8 MiB；每个发起方同时在途 ≤ 32；沿用全局 pending 上限。
6. 目录：同 owner 的全部 device（含自己 `self:true`），`online` 取当前隧道连接，`sharedControl` 按第 8 条计算。
7. `/supervisor/tunnel` 升级时把 WebSocket message/frame 上限提到 128 MiB。
8. 发起方共享给他人操控（`peer::device_shared_for_control`：`relay_shares` 中 `thread_access='control'`，或 `relay_access_grants` 中 `thread_access='control'` 或 `can_create_threads=1`；`revoked_at IS NULL`、`expires_at` 为空或晚于现在、`pending=0`、目标用户不是 device owner）时，relay 拒绝它的请求：403 `peer_source_shared`，message「This device is shared with other people who can control its agents, so your other devices do not accept its requests.」，body 另带 `shares`：每条造成限制的共享 `{scope, threadId, threadTitle, workspaceId, workspaceLabel, recipient, threadAccess, canCreateThreads}`（`peer::control_shares`）。发起方 supervisor 把它变成 `PeerError::SourceShared`，再由 `peer_shared::explain` 写成 agent 读到的消息：逐条列出共享；若其中某条共享覆盖发起调用的线程（线程本身或三层内祖先、它的工作区或整台设备），只说明 owner 可在 Devices 页的共享里查看，不列名字。只放行不能让它行动的三种请求：`GET /api/peer/transport/key`、`POST /api/peer/transport/certificate` 和 `POST /api/peer/connections/{id}/export`（导出还需要 owner 浏览器为这台 device 签发的单次授权，见[上游连接](upstream-connections.md)）。转发给目标的 `peer` 对象总带 `sharedControl`（布尔），由目标再检查一次（§6）。同一结果也作为 `sharedControl` 出现在 owner 的设备列表（`GET /relay/devices`、`/relay/portal` 的 `devices`）里。

## 6. Supervisor 入站规则（目标 B）

- `relay.request` 带 `peer` 时，`forward_local` / `dispatch_*` 在 `TrustedRelayForward` 之外注入 `PeerCaller`。
- `require_auth`：带 `PeerCaller` 的请求只能访问 `/api/peer/` 前缀；`/api/peer/` 前缀的请求必须带 `PeerCaller`（否则 403，包括 owner 浏览器）。`/api/cli` 规则不变。
- 带 `PeerCaller` 的请求，除 `.../transport/key` 和 `.../transport/stream/...` 外必须是密文，否则 400。
- `PeerCaller.shared_control == Some(true)` 时，`/api/peer/cli`（`info` 除外）和 `/api/peer/files/*` 返回 403 `peer_source_shared`，与隔离的检查位置相同；`None` 和 `false` 不受影响。
- 绑定了账户密钥（严格模式）的 B 还要求有效的设备证书登记和 peer 签名，否则 401 `peer_certificate_required`；没有 relay peer 身份的 `/api/peer/*` 请求返回 403 `device_strict_mode`。见 §17。
- 加密下载流对 `/api/peer/...` 路径的作用域是 `/api/peer`，续读路径为 `/api/peer/transport/stream/{id}?chunk=N`，从而仍满足 relay 的前缀规则。
- 隧道客户端连接时同样把 message/frame 上限提到 128 MiB（`connect_async_with_config`）。

## 7. 加密客户端（A）

与 `secure_transport.rs` 服务端逐字节兼容：

- 握手：`GET /api/peer/transport/key?challenge=<随机值>`（明文 peer 请求；调用方用 UUID，目标端只接受 8–128 个 `[A-Za-z0-9_-]` 字符，否则 400）。校验 identity key 对 `rcd-key-v1\n{challenge}\n{keyId}\n{expiresAt}\n{serverTime}\n{publicKey}` 的 P-256 签名、challenge 一致、`expiresAt` 未过期；未绑定时 TOFU 钉扎（§3），已绑定时核对设备证书（§17）。按 `serverTime` 计算时钟偏移，请求 ID 时间戳使用对端时钟（服务端只接受 ±120 s）。未绑定的 A 把描述符缓存到 `expiresAt` 前 5 分钟，已绑定的 A 每个请求都重新握手；收到 409 `transport_reconnect_required` 时刷新并重试一次。
- 请求：`x-rcd-request = "{uuid}.{ms}"`，AAD `rcd-http-v1\n{keyId}\n{requestId}\n{method}\n{path}\n`（resource 为空串），明文 `pack({"query":"?...","headers":{"content-type":...}}, body)`，密文放 body（base64），header 带 `x-rcd-key`、`x-rcd-request`、`x-rcd-enc`。
- 响应：`x-rcd-encrypted: 1` 时用 exporter `remote-codex/http-response/v1` 派生的 AES-256-GCM（零 nonce，AAD `{请求 AAD}\nresponse`）解密并 unpack，得到 `{headers,status,streamNext}` + body；有 `streamNext` 时继续加密 GET 拼接（总量 ≤ 64 MiB）。
- relay 产生的明文错误按 §4 表映射：503→`Offline`，504→`Timeout`，其余→`Remote`；隧道未连接→`RelayUnavailable`。

## 8. `peer_link` API

`relay_identity`、`directory`、`request`、`request_json`、`reset_pin`、`PeerError`（`retryable()` 仅对 `RelayUnavailable`/`Offline`/`Timeout` 为真）。链路状态按 `state.config.database_url` 区分（与 `secure_transport::transport` 相同），以便同一进程内的多个 supervisor 互不干扰。隧道断开时让所有在途请求失败为 `RelayUnavailable`。

## 9. 目标端 `/api/peer/cli`

请求体与本地 `/api/cli` 相同（`{"operation", ...}`）。先检查 `PeerCaller` 存在、本机开关已开或这是对本机 thread 的回复（§3；否则 403 `peer_access_disabled`），再按白名单处理；除 `info` 外还要求本机未隔离、发起方未共享给他人操控（§6）：

| operation | 行为 |
| --- | --- |
| `info` | `{deviceId(hosts.id), relayDeviceId, deviceName, peerAccess:true}` |
| `workspaces` | `[{id,name,absPath}]` |
| `list` / `status` / `show` / `transcript` / `backends` | 去掉 `fromThreadId` 后调用 `interaction::run` |
| `models` | 同上；可带 `workspaceId` 选择 cwd |
| `create` / `createConfigured` | 创建**没有父线程**的 thread：去掉 `fromThreadId`、`parentThreadId`、`name`；必须带 `workspaceId`；`approvalMode` 不继承；支持 `role`、`worktree`。新版发起方只在 owner 自己创建（没有发起 thread）或 `--detach` 时用它。可选 KV `peer:origin:{threadId}` 记录来源 `{deviceId, deviceName, threadId}` |
| `delegateCreate` / `delegateCreated` / `delegateWatch` / `delegateControl` | 委派的创建、结果查询、状态观察和控制，见 §18 |
| `lineageReserve` / `lineageCommit` / `lineageResolve` / `lineageTree` / `lineageReopen` | 由 lineage 的根 device 回答，见 §18 |
| `send` | 见 §10；`ask:true` 表示这是 `thread ask` 的问题，见 §18 |
| 其他 | 403 `peer_operation_forbidden` |

## 10. 远程发件人与完成通知（runtime）

- 远程发件人 `{deviceId, deviceName, threadId?}` 只来自 `PeerCaller` + 请求体的 `fromThreadId`，不能经本地 `/api/cli` JSON 设置。
- `send` 不在本机校验远程 `fromThreadId`。inbox 记录新增 `fromDeviceId`、`fromDeviceName`、`replyTo`（`"{deviceId}/{threadId}"`）。direct/queue/steer 的 prompt 头为 `[Pockymoe {kind} from {deviceId}/{threadId} (device "{deviceName}") | {subject}]`，其余（`In reply to`、正文）与本地一致。
- 去重键命名空间：`cli:request:{id}:peer:{deviceId}:{threadId}:{key}`。
- `notifyOnComplete`：订阅值增加 `deviceId`、`deviceName`。`finish_notification` 遇到远程订阅时不写本机 inbox，而是写一条 outbox 记录（§12），内容与本地完成通知相同（kind `result`），`fromThreadId` 为完成的本机 thread。
- 等结果的发起方：远端完成通知和回复是本机 inbox 邮件（`fromThreadId` 为远端 thread UUID），本机邮件唤醒按它匹配，与本地邮件相同；不经过 relay，也不需要远端支持。`thread ask` 由发起方 supervisor 执行（§18）：问题在远端是 inbox 邮件，只有收件 thread 是提问者已核实的上级时才立即投递给它。

## 11. 本地 `/api/cli` 扩展与 CLI（A）

`peer_send::intercept` 处理：

- `devices` → 目录（标注 `self`）；`peerAccess`（带 `enabled` 即设置，需 machine credential）；`peerTrust`（`{deviceId, reset:true}`，需 machine credential）；`outbox`（列出待投递记录）。
- 带 `deviceId` 的操作：先按 relay device ID 或名字（不区分大小写、唯一匹配）解析；等于本机（relay id、hosts.id 或本机名）时去掉 `deviceId` 交给本地处理。远端：先由 `remote_delegates::route` 处理涉及委派的操作（§18：带发起 thread 的创建、`send`、`ask`、`wait`、`wake`、`stop`、`queueList`、`queueRemove`、`close`、`delete`、`resolve`、`tree`）；其余白名单 §9 的操作经 `request_json(…, "/api/peer/cli", …)` 转发。其他操作报错 `not available across devices`。
- `send` 带 `attachments`（本机路径数组，≤ 20 个）：先 `peer_files::stage` 到 `{数据目录}/peer-outbox/{outboxId}/`，再 `peer_files::upload` 到目标 thread，最后发送消息。正文末尾附上目标端路径清单，请求体带结构化 `attachments`。
- `fsList` / `fsGet`（`deviceId`、`workspaceId`、`path`、`out?`）→ `peer_files::fs_list` / `fs_get`；目标是本机时报错（直接用文件系统）。
- 本地 `info` 增加 `relayDeviceId`、`deviceName`。

CLI：

```sh
pockymoe device list
pockymoe device access [on|off]
pockymoe device trust DEVICE --reset
pockymoe device workspaces DEVICE
pockymoe thread list --device DEVICE
pockymoe thread list --children [--all]
pockymoe thread capabilities --view agents --device DEVICE
pockymoe model list --agent ID --device DEVICE
pockymoe thread create --device DEVICE --workspace WS [--name NAME] [TASK | --count N | --tasks-file PATH]
pockymoe thread wait|stop|queue|unqueue|close|delete NAME|DEVICE/THREAD ...
pockymoe thread ask parent|NAME|DEVICE/THREAD ...
pockymoe thread status DEVICE/THREAD
pockymoe transcript DEVICE/THREAD ...
pockymoe thread send DEVICE/THREAD [--attach PATH ...] ...
pockymoe outbox
```

目标解析：`DEVICE/THREAD`（THREAD 为 UUID，DEVICE 为名字或 relay id）；完整网页 URL 用 `info.relayDeviceId`（兼容 `hosts.id`）判断本机/远端，修复现有 URL 误判；名字、`parent`、`root` 由本机 supervisor 在整个 lineage 中解析，结果在另一台 device 时带 `deviceId`，CLI 把命令发往那里；带 `--device` 时必须给 UUID。

## 12. Outbox

KV `peer:outbox:{id}`：

```json
{"id":"...","targetDeviceId":"...",
 "request":{"operation":"send","threadId":"...","text":"...","delivery":"inbox|queue","kind":"...","subject":"...","inReplyTo":null,"fromThreadId":"...","notifyOnComplete":false,"clientRequestId":"outbox-{id}"},
 "attachments":["/abs/staged/file", "..."],
 "createdAt":"...","attempts":0,"nextAttemptAt":"...","lastError":null,"expiresAt":"createdAt+7d"}
```

- 只有 inbox/queue 的 `send` 且错误 `retryable()` 时进入 outbox，回执为 `{"delivery":"outboxed","outboxId",...}`；direct、steer、create 和其他错误直接失败。direct、steer 的错误说明结果：目标离线或中继未连接时为“未发送”，超时为“是否送达未知”，并给出可安全重试的 `clientRequestId`。目标设备返回的回执带有 `steering`，含义与本机相同（[thread-interaction.md](thread-interaction.md#what-a-corrections-receipt-says)）。带 `replyToSender` 的 `send` 在发送端核对原消息的发件 device 和 thread，此字段不转发。
- 投递：每 5 s 扫描到期记录；先上传附件再发送；重试间隔 5 s、15 s、60 s、5 min，之后每 15 min。成功后删除记录及暂存目录。
- 过期或遇到不可重试错误时删除，并在本机发件 thread（若存在）的 inbox 里放一条 kind `status` 的失败说明。`peer_source_shared` 不可重试：直接发送时 CLI 立即报错，已在 outbox 里的记录下次投递时失败并通知发件 thread。共享给他人操控的 device 上的完成通知（§10）因此也送不回其他 device；发起方改用 `status`/`transcript` 查看。
- runtime（§10 完成通知）只写记录，投递由 supervisor 的 worker 负责。

## 13. 文件（`/api/peer/files/*`，目标 B）

都要求 `PeerCaller` 和开关已开（上传另接受对本机 thread 的回复，§3），本机未隔离，发起方未共享给他人操控。

- `POST /uploads` `{threadId, name, size, sha256, uploadId?}` → `{uploadId, received, chunkSize: 4194304}`。`name` 取 basename，不得为空或含分隔符，长度 ≤ 255；`size` ≤ 1 GiB；`sha256` 为 64 位十六进制。带已有 `uploadId` 时返回当前 `received`，用于续传。暂存于 `{数据目录}/peer-uploads/{uploadId}.part|.json`；超过 24 h 未提交的清理。
- `PUT /uploads/{id}?offset=N`（原始字节，≤ chunkSize）：`offset == received` 才追加，否则 409 并返回当前 `received`。
- `POST /uploads/{id}/commit`：校验大小与 sha256 后移动到 `{thread 的 cwd}/.temp/threads/{threadId}/incoming/{uploadId}/{name}`（cwd：有 worktree 用 worktree，否则 workspace 根目录）。返回 `{name, size, sha256, path, relativePath}`。
- `POST /list` `{workspaceId, path}` → `{entries:[{name,path,kind,size?,modifiedAt?}]}`。`POST /stat` → `{kind,size,sha256,modifiedAt}`（v1 只支持普通文件）。`GET /read?workspaceId=&path=&offset=&length=`：返回原始字节，单次 ≤ 1 MiB，带 `content-range`。路径都用 `files::assert_within` 限定在 workspace 内。
- 调用方函数（骨架已提交）：`stage`（复制文件，目录打 zip）、`upload`（按 `chunkSize` 分片上传，支持续传）、`fs_list`、`fs_get`（默认保存到 `{调用方 thread cwd}/.temp/threads/{caller}/downloads/{deviceName}/{name}`，无调用方时保存到 workspace 根目录下的 `.temp/downloads/...`；校验 sha256）。

## 14. 安全清单

- relay：同 owner、前缀、密文、header 白名单、不信任设备提供的 `peer`、体积与并发上限、拒绝共享给他人操控的发起方。
- supervisor：`PeerCaller` 只来自 relay 帧；`PeerCaller` ⇔ `/api/peer/*`；目标端开关与回复例外；拒绝 `sharedControl:true` 的发起方；操作白名单；路径限定 workspace；上传只落在 thread incoming 目录；大小与哈希校验；远程发件人由服务端填写；prompt 头标明远程来源。
- 未绑定：钉扎 TOFU；身份变化即失败，只有 machine credential 能重置。
- 已绑定：双方用同一账户密钥签名的设备证书互相认证（§17），relay 无法冒充任何一方。

## 15. 测试与验收

- relay：鉴权（同 owner 通过；他人设备 404；离线 503；超时 504；共享给他人操控的发起方 403 `peer_source_shared`，只读共享、过期或撤销的不算）、前缀与明文规则、header 过滤、响应路由回发起方、目录。
- 传输：Rust client ↔ `secure_transport` 服务端往返；签名错误；钉扎变化；streamNext 续读；时钟偏移；隧道 pending 关联与断线失败。
- 目标端：`router().oneshot()` 注入 `TrustedRelayForward` + `PeerCaller` 测白名单、开关、远程发件人、去重、完成通知写 outbox；无 `PeerCaller` 访问 `/api/peer/*` 被拒；带 `PeerCaller` 访问其他路由被拒。
- 文件：分片、续传、偏移冲突、哈希不符、名字清洗、路径越界、incoming 落点。
- 集成：`scripts/peer-e2e-live.mjs` 用真实二进制在临时目录跑 relay + 两台 fake-runtime supervisor，覆盖目录、开关、远端 list/status/send/transcript/create、完成通知回到 A 的 inbox、B 离线时进 outbox 并在恢复后送达、附件（含 > 16 MiB）、`fs get`，以及一个经 relay 的 20 MiB 浏览器式上传不再断隧道。
- 委派：`remote_delegates/tests.rs` 在一个进程里连接两三个 supervisor（真实的目标端处理，可模拟离线、回复丢失、旧版本）；`scripts/remote-delegates-live.mjs` 用真实二进制和 relay 跑三台同 owner device 与一台他人 device，设 `OLD_POCKYMOE=旧版二进制` 时再加一台未升级的 device。两个脚本共用 `scripts/peer-lab.mjs`。

## 16. 相对设计的调整

- 目录不要求本机开关：它只询问 relay，不接触其他 device，便于开启前先查看。`device list` 返回 `{devices, peerAccess}`。发往其他 device 的请求只要求目标端开启；发起方的开关只影响别人访问它，回复见 §3。
- 远程完成通知把 transcript 提示写成 `DEVICE/THREAD`，并说明 DEVICE 即该邮件的 `fromDeviceId`（runtime 不知道本机 relay ID）。
- relay 与 supervisor 都拒绝非字面的 peer 路径：`.`、`..` 或空段，以及 `%`、`\`。两端各自检查，不依赖对方规范化路径。
- 附件发送的回执带 `attachments`（每个文件在目标端的路径、大小与 sha256）。
- 发布版二进制带平台后缀（如 `remote-codex-linux-x64-gnu`），受管 agent 的 `pockymoe` 曾落到 PATH 上更旧的全局安装。supervisor 现在在 `<数据库>.cli-bin/` 中链接 `pockymoe`（Unix 用 symlink，Windows 用硬链接或复制），并把该目录放在受管 PATH 的最前面。

## 17. 绑定账户密钥的设备：设备证书

绑定到账户密钥的 device（`pockymoe bind` 或带绑定参数的安装命令，见 [Account key trust](account-key-trust.md)）进入严格模式，不再单凭 relay 写入的 `PeerCaller` 认定调用方，也不再对目标 TOFU。每台完成注册（enrollment）的 device 在本机保存自己的设备证书：由账户密钥签名，绑定 relay device ID 和 identity key。

- **A 核对 B（调用方）**：B 返回的 `GET /api/peer/transport/key` 描述符带 `certificate`（B 的设备证书，没有时为 `null`）。已绑定的 A 每个请求都重新取描述符，要求证书能用 **A 自己钉住的** 账户公钥验证，device ID 与 identity key 都与描述符一致，且 B 没有被撤销；通过后更新 B 的钉扎。否则请求失败：`peer_target_unverified: cannot verify device …; bind the target device to the same account key`。已绑定但还没有自己证书的 A 不能发出任何 peer 请求。
- **B 核对 A（目标端）**：严格模式的 B 只接受同时满足以下条件的 peer 请求：`x-rcd-peer-device` 等于 relay 写入的 `PeerCaller.device_id`；B 存有该 device 在 B 钉住的账户密钥下的登记，且该 device 没有被撤销；`x-rcd-peer-signature` 能用登记的 identity key 验证。签名是 A 的 identity key 对 `pockymoe-peer-request-v1\n{A 的 device ID}\n{aad}\n{B64(SHA256(密文))}` 的 P-256 签名（raw r‖s）。不满足时返回 401 `peer_certificate_required`。已绑定的 A 收到后用加密的 `POST /api/peer/transport/certificate`（请求体为 A 的设备证书）登记一次并重试；B 用自己钉住的账户公钥验证证书。未绑定的 A 无法登记。
- 未绑定的 B 忽略这两个 header，行为不变；它收到登记请求时直接返回 `{}`。目标端仍需开启 peer 开关（`pockymoe device access on`），回复本机 thread 的 device 除外（§3）。
- 账户的 device 撤销（在网页「Remove device」）到达 B 后，B 删除该 device 的登记并拒绝它。B 逐条验证撤销记录，只接受自己钉住的账户密钥签名的 device 撤销，其他条目忽略。`pockymoe bind --reset` 删除 B 上的全部登记，但保留撤销记录，被移除的 device 在 B 重新绑定到同一密钥后仍被拒绝。
- 这两个错误都不可重试，不会进入 outbox。

两个错误的原因相同：两台 device 没有绑定到同一个账户密钥，或其中一台还没完成注册。只有一台绑定时，另一台也必须绑定：已绑定的调用方拒绝未绑定的目标，严格模式的目标拒绝未绑定的调用方。

## 18. 跨 device 委派

同一 owner 的 thread 在另一台 device 上创建的 thread 是它的子线程，权限和规则与本机子线程相同，只有 device 和 workspace 的选择不同。实现：发起方与根在 `crates/supervisor/src/remote_delegates.rs`，目标端在 `remote_delegates/target.rs`，状态同步在 `sync.rs`，提问在 `ask.rs`；记录和规则在 `crates/runtime/src/interaction/remote.rs`、`remote_ask.rs`。

### 记录与权限

| KV | 所在 device | 内容 |
| --- | --- | --- |
| `peer:lineage:{thread}` | 子线程所在（目标） | 委派 ID、全部上级 `{deviceId, threadId}`（最近的在前，最后一个是根）、父线程名 |
| `peer:delegate:{委派}[:{thread}]` | 父线程所在和根所在 | 子线程的名字、占用的名额、最近一次确认的状态；没有 thread 时是创建中的预留 |
| `peer:delegation:{委派}` | 目标 | 一次创建的结果，30 天 |
| `peer:delegation-thread:{委派}:{thread}` | 目标 | 和线程在同一事务中写入，回执丢失后用于确认实际创建了哪些成员，保留 30 天 |
| `peer:ask:{提问者}:{请求 ID}` | 提问者所在 | 一个问题、期限和唯一结局，30 天 |

- 发起 device 的身份由传输证明（§3、§17）。创建时目标要求父线程就在发起 device 上，并记录完整的上级链；此后每个控制请求都按**这份记录**核对 `deviceId + threadId`。请求自称的来源、同名 thread、知道 thread UUID 都不给任何权限，兄弟 thread 也没有。
- 任意层级的上级可以 `stop`、`queueList`、`queueRemove`、`close`、读取状态；`delete` 只限直接父线程，并要求它自己的 thread 凭据。空闲、排队、未确认执行、web 预览和 worktree 的检查由目标执行，与本机相同。目标的开关、隔离（§3）和 `peer_source_shared`（§5）始终有效：撤回后不再接受任何控制。
- 父线程所在 device 的开关关闭时，仍接受**它自己委派出去的**子线程发来的 inbox 邮件和 `lineage*` 请求，其余照旧被拒。
- 跨账号的 project 邮件和共享不经过这些操作，不产生父子关系。

### 创建

1. 发起方向根所在 device 预留名额和名字（`lineageReserve`；根在本机时直接在一个事务里完成）。深度 3、每个根 20 个未结束 thread、名字唯一，都按整个 lineage 跨 device 计算；占满时先向各 device 刷新一次状态再拒绝。
2. `delegateCreate` 把委派 ID、上级链、获准名额、已用名字和原始请求发给目标。目标在创建 thread 的同一事务中写入 `peer:lineage`，并把结果存在委派 ID 下。
3. 回复丢失时发起方只用 `delegateCreated` 询问结果，不会再次创建。约 100 秒后仍不清楚时命令以 `conflict:` 结束，预留保留（`thread tree` 显示 `creating`）；目标恢复应答后对账，并用一封 `status` 邮件告诉父线程实际结果。
4. 目标离线时什么都不创建，也不进 outbox。**旧版本目标**不认识 `delegateCreate`，命令提示在那台 device 上升级，不会退回成没有父线程的创建。
5. `clientRequestId` 决定委派 ID：同一请求重复执行得到同一个 thread；内容不同则 `conflict:`。`operation=createBatch` 要求带 `clientRequestId`，按 `count` 或 `members` 校验并预留名额（不足时批次得到剩余的名额），整个批次作为一个委派转发，每个成员的结果由批次自己的回执给出。
6. `--detach` 创建没有父线程的独立 thread，走普通 `create`；每个 lineage 每小时 10 个，与本机的合并计算。

子线程在目标上再创建的 thread（本机或第三台 device）属于同一个 lineage，同样先向根预留。根所在 device 离线时无法再创建，已有的 thread 不受影响。

### 状态与等待

- 有人等待（`wait`、`wait --wake`）的子线程由 `delegateWatch` 长请求跟踪，每台 device 一个，最长挂起 10 秒；其余每 5 分钟问一次。状态带 `lastConfirmedAt`。
- device 不应答时状态是 `unverified`（附 `lastConfirmedState`、`unreachableSince`），永远不算结束；阻塞等待在静默 30 秒后返回。device 拒绝时是 `blocked` 加 `refused`。目标重启中断的工作按目标报告的真实结果返回，不算成功。
- `--wake` 在离线期间保留，恢复后按真实状态触发；静默超过 2 分钟时父线程收到一封说明邮件（一次）。
- 所有 `stop`、`close`、`delete`、撤回队列都**不进 outbox、不自动重发**：离线时直接失败；结果不明时报告“可能已生效”，并在状态里显示 `unconfirmedRequest`，直到下一次确认。inbox/queue 消息仍按 §12 重投。
- `tree` 在 lineage 内任何 device 上显示同一棵树；根离线时返回本机部分并标 `partial`。`thread list --children` 同样保留 `partial` 和原因，区别于 `--limit` 的截断。

### 提问

- 直属子线程的问题等待投递期间，父线程所在设备会主动核实子线程的运行状态。父线程即使没有注册等待，也能在支持的会话中收到轮中提醒。
- 期限和结局由提问者所在 device 保存。向父线程提问时，问题带 `askExpiresAt` 一起送达；父线程所在 device 在期限后不再为它开始一轮，即使问题是恢复连接后才到。
- 只接受来自被提问 thread 的 `--in-reply-to` 回复。回复时 `answered:true`；无人回复时 `timedOut:true`，附 `questionId` 和“自行决定并继续，需要明确批准的事项仍须等待”的说明；未能确认送达时另有 `deliveryUnconfirmed:true`；被拒绝时 `refused:true` 加 `error`。四种结果互不混淆。
- 过期后到达的回复存入提问者 inbox 并标 `lateReply`，不提醒、不重开问题；回答者的回执同样说明。
- 同一 `--request-id` 重复提问接回原来的问题，不延长向父线程提问的期限。向父线程以外的 thread 提问没有最终期限：超时只结束这次等待，回复仍然有效。

### 限制

- Web 的线程列表不显示其他 device 上的子线程。
- 互相等待的检测只看本机的问题，不跨 device。
- 位于第三台 device 上的中间上级，在它第一次等待或读取该子线程之前，收到它的提问时不会立即开始一轮，问题留在 inbox。
