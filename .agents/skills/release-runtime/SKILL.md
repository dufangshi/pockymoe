---
name: release-runtime
description: 发版（ship / release）Pockymoe runtime：用 scripts/ship.py 一条命令完成版本号、发版说明、合并、中继部署、GitHub runtime release 与核对；也用于排查原生安装与更新、Windows Device Manager 独立发布。用户说「发版」「发布新版本」「release」「部署中继」或更新失败时使用。
---

# Pockymoe 原生更新与发布

GitHub Releases 是 runtime 的权威版本。不要发布新的 runtime/npm 包；npm 目录只保留旧版本兼容和历史测试。参考 [安装与迁移](../../../docs/github-runtime.md)。

## 先判断：要不要发、发哪一部分

每次发布只发改动了的那部分，不需要发的就不发：

- **只改了网页或共享 UI**（`apps/supervisor-web`、`pockymoe-thread-ui`、`themes/`）：合并到 `main` 后 `pages-deploy.yml` 自动部署，已经上线。**不发 runtime 版本**，告诉用户"已上线、设备无需更新"。
- **改了设备端**（`crates/` 中的 Supervisor/runtime/CLI 代码、`config/`、`skills/`、`scripts/setup.*`、依赖）：用 `ship.py release` 发 runtime 版本，设备需要更新。
- **改了中继**（`crates/relay`、`crates/protocol`）：随 runtime 版本时由发版自动部署；只有中继改动时单独 dispatch `relay-deploy.yml`，不发 runtime 版本。
- **Windows Device Manager**：只在它自己的界面、安装器、托盘或自更新改动时单独发布。
- **Windows 构建**：runtime 版本默认不构建、不测试、不发布 Windows。只有用户明确要求「发 Windows 版」时才加 `--windows`；`ship.py` 在过渡期（已发布 latest 早于 `FIRST_WINDOWS_OPTIONAL`）会要求加 `--windows`，照做即可。没有 Windows 构建的版本里，Windows 设备停在最新一个有 Windows 构建的版本，可能落后甚至因版本差异出问题，这是用户接受的。见 [Windows 构建](../../../docs/github-runtime.md#windows-builds)。

`ship.py release` 会检查上一个版本以来的改动，没有设备端改动时拒绝发版；只有用户明确要求时才加 `--force`。不要"顺手发一版"，也不要因为前几次用户要求过发版就默认发版：每次都按这一节重新判断。

## 排查安装与更新

先比较实际 CLI 路径、`pockymoe version`、设备管理 API 的 installed/running/latest 版本及 job/log。Windows 设备的 `latestVersion` 落后于 `githubLatestVersion` 是预期行为（latest 没有 Windows 构建），`reason` 会说明。Unix 用 `type -a pockymoe` 和 `~/.local/bin/pockymoe version`；Windows 用 `Get-Command pockymoe -All`。CLI 版本不等于后台正在运行的版本。

旧 npm 安装需通过相同设备 setup 命令完成一次迁移，保留配置、SQLite 和设备身份。运行中的设备优先使用 Settings 对应的 device-scoped Check/Update API；更新 worker 必须独立运行、暂停和恢复受本次维护影响的线程。API 不可用或不能完成迁移时才手动分离恢复，不盲目 kill 或降级已迁移数据库。

## 固定内容与检查

记录 runtime 候选提交、稳定版本和共享 UI 的完整已发布 SHA。共享 UI origin 必须为 `dufangshi/pockymoe-thread-ui-rust`。若别人还在修改 checkout，用独立 worktree，不能把未授权的其它改动顺手发布。

版本号和 `docs/runtime-release-notes.md` 只由 `scripts/ship.py release` 在发版时写入：功能分支不改它们，用户可见的改动写成 `changes/<名字>.md` 片段（格式见 `changes/README.md`）。一个版本的所有平台资产来自同一次不可变发布（Windows 只在要求时包含）；不要改 Windows Device Manager 版本或 seed。它的独立 release 必须 `--latest=false`，保留 runtime latest alias。

按最终 diff 一次选择相关 crate/测试名、fmt/check、SH/bootstrap/打包脚本及 Web 检查。Web E2E 遵循 focused-e2e，显式 spec/project、隔离数据库和环境。工作流用 actionlint。普通修复不跑全 workspace/全浏览器/跨平台矩阵；已授权的真实 runtime 发布才执行其 release gates。已经通过且源码未变的检查不重复跑。检查通过后在各受影响仓库提交相关文件。

## 发布与部署

共享 UI 先 push 并在 `thread-ui.sha` 固定完整 SHA，相关检查通过并提交后，用一条命令发版：

```sh
python3 scripts/ship.py check              # 只做前置检查，不改任何东西
python3 scripts/ship.py release            # 在功能分支上运行：它的 PR 就是这次发版；在 main 上运行：新建 release/X.Y.Z 小 PR
python3 scripts/ship.py release --windows  # 同上，并构建、发布 Windows（仅在用户要求或 ship.py 要求时）
```

`ship.py release` 依次做：前置检查（没有别的发版在进行、工作区干净、共享 UI 的 pin 在其 main 上）→ 合并 origin/main → 取下一个空闲版本并写入 `package.json`、`Cargo.toml`、`Cargo.lock` → 用 `changes/*.md` 生成发版说明 → 推送、开 PR、开启自动合并 → 等合并 → 等发布门禁 → dispatch `runtime-release.yml`（`windows=true|false`）并跟到结束 → 核对已发布的资产（按是否含 Windows）、校验和、版本，并输出本版本包含哪些平台。需要中继时由发版自己先部署（`relay=auto`：中继代码相对线上提交有变化才部署；`--relay deploy|skip` 可强制），发布步骤等它成功，不要再单独 dispatch `relay-deploy.yml`。

最佳实践：

- **用后台任务运行 `ship.py release`，等它退出，不要设定时去轮询。** 它每几秒查询一次，在第一个失败的检查、冲突或失败的 job 处立即停下并说明下一步；退出码 0 才表示发布且已核对。
- **发版前不要让 PR 久等。** 版本号在发版那一刻才选，所以别的会话先发版也不会冲突；但 PR 开着的时间越长，合并 main 时的冲突越多。要问用户的事在开始发版前问完。
- **只有一个会话在发版。** `check` 报告别的发版 PR 或运行时，等它结束再发，不要抢同一个版本号。
- **停下后先读原因再重跑。** 失败的检查：`gh pr checks N`；失败的发版 job：`gh run view RUN --log-failed`。修复、提交后再次运行 `ship.py release` 即可接着走；已发布的版本不可覆盖，只能发下一个版本。
- **合并后门禁立即通过的条件**：分支合并时已包含 main（`ship.py` 会先合并 main），这样合并提交和 PR 头的文件完全相同，门禁直接采用 PR 的检查结果；main 的 push CI 也因此跳过各套件、直接通过，即使 main 的运行之后红了（同一文件树的重跑只会因时序或 runner 不同），门禁和发布前复查仍采用 PR 的结果。合并期间 main 又变了时，main 照常跑所选套件，门禁等它通过。
- **Web 单测在 CI 里失败一次会自动重跑一次**（Rust 的 nextest 也是）。只在重跑时通过的测试在 job 摘要和警告注释里列为 flaky：发版不受阻，但要修。
- **沙箱镜像 job（optional）失败不影响发版**：发版运行保持绿色，job 里有警告；之后用 `gh workflow run sandbox-image.yml -f version=X.Y.Z` 补发该版本的镜像。

手动 dispatch 仍然可用（例如只重发）：

```sh
gh workflow run runtime-release.yml --ref main \
  -f channel=latest -f validation=auto -f relay=auto -f thread_ui_sha=FULL_PUBLISHED_UI_SHA \
  -f windows=false   # 用户要求 Windows 时为 true
```

`dry-run` 只在用户明确要求或已授权发布需要验证 job/artifact 链路时调用。保存唯一 run ID/headSha，只保留一个 watch 进程，工具单次等待不超过 60 秒。失败先读日志，不盲目重跑或覆盖同版本资产。

verify 默认 `validation=auto`：从最近可信 runtime release SHA 到最终 SHA 的完整 diff 选择受影响 crate 及其 workspace 消费者测试；数据库、迁移、登录/鉴权、更新代码都遵循相同规则，不强制全 workspace。只有显式 `validation=full` 才跑全 workspace。verify、native（Linux x64/ARM64、Apple Silicon，`windows=true` 时加 Windows x64）、固定 UI 的 Web 构建并行，package 依赖全部成功后才能 release。`channel=dry-run` 保留完整构建/组装/扫描链但不发布，含不含 Windows 都可以；不能跳过祖先检查、计划内平台齐全、固定 Web pin、checksums、版本 smoke 和不可变发布约束。Windows 单测试（仅 `windows=true`）使用共享生产 launcher 的小型 rustc smoke，不重新链接整个 Supervisor release 测试二进制；setup.ps1 语法每次都在 Linux 上用 PowerShell 检查。核对 GitHub 版本、计划内平台资产、Web ZIP、setup.sh/setup.ps1、runtime-version.txt 和 SHA256SUMS，下载代表平台验证真实版本；发版说明末尾写明本版本是否有 Windows 构建。GitHub 查询失败不等于尚未发布。没有 npm publish job。

公开网页及 setup 脚本是 GitHub Pages 静态站点（https://app.example.com）：main 上 Web 路径、setup 脚本或 `thread-ui.sha` 的推送（或手动 dispatch）触发 `pages-deploy.yml`，用 `thread-ui.sha` 中的共享 UI 完整 SHA 构建并部署。共享 UI 提交须先推送到其 main；Release 资产可用后，确认主仓 main 的 `thread-ui.sha` 是同一完整 SHA，不是则提交并推送。Relay（https://relay.example.com）只提供 API；Relay 代码有变更时从 main dispatch `relay-deploy.yml`，它只部署 Relay，没有 `thread_ui_sha` 输入。重启设备 Supervisor 不会更新公开网页。按用户已有授权执行发布/部署，技能不额外扩大授权。

需要当前设备更新时通过设备管理 API，或旧版迁移所需的 setup 兼容桥。核对 job completed、运行版本/PID/Relay 重连和受维护线程恢复。交付提交、版本、run 链接、相关验证及真实限制；不要把安装成功等同于后台已更新。

发布前运行 `python3 scripts/check-production-address.py --tracked`，打包后扫描整个 release-assets（含 ZIP 解包内容）。runtime Web 使用 `POCKYMOE_RUNTIME_RELEASE=1` 且不内置 Relay；自有 Pages/Relay 的地址只读仓库 secrets `POCKYMOE_RELAY_ORIGIN`、`POCKYMOE_WEB_DOMAIN`、`POCKYMOE_LEGACY_RELAY_ORIGIN`，见 `docs/github-runtime.md`。Windows Device Manager 的既有 manifest 是独立发布的固定例外，不纳入 runtime 资产。

部署前先运行地址 preflight（`--mask`）：三个地址 secrets 必须齐全，且派生的主机名也要注册 `::add-mask::`，不能用未遮罩的仓库 variables。Relay 的 `relay-rust-canary` 环境可继承仓库 secrets；同名环境 secret 会覆盖仓库值。

Relay 部署还需 `POCKYMOE_RELAY_SSH_FINGERPRINT`、`POCKYMOE_RELAY_HOSTNAME` 和既有 `REMOTE_CODEX_RELAY_DEPLOY_HOST/USER/PASSWORD/PORT` secrets，先运行 `--mask --relay-host`。此部署已确认在 Cloudflare 后：审计 NPM 是否原样保留 visitor header，再通过运行容器到 Relay 的短暂 TCP 连接和宿主机 socket 表观察实际 peer（不能假设 loopback 或 bridge gateway）。同一原始备份下，仅补齐缺失的 peer 信任/visitor-header 配置，保留已有值与备份。失败只输出固定类别；源站不可绕过这一无法从内部证明的属性只输出 `origin-isolation-unverified` 警告，不能冒充认证或现场验证。转发配置与实际 peer 验证仍然是部署门禁。

发布前最终 main SHA 必须被一次通过的 `PR checks complete` 覆盖：可信 main push 最新尝试的聚合成功；或者合并成该提交、来自本仓库、目标为 main 且头部文件树与之完全相同的 PR 的最新聚合成功（无论 main 的运行是否结束、是否失败）。两者都没有则阻止：不发布任何没有通过运行检查过的文件树。写入前再次核对。quarantine 的独立非必需 job 失败不阻塞聚合。紧急 `allow_unchecked_ci` 输入仅覆盖此 CI 聚合，日志记录最终 SHA 与原因摘要，不输出任意事故文本；所有资产/签名/扫描/祖先/不可变门禁仍必需。Relay build-only 和 runtime dry-run 不发布，不需要已有 main 聚合。正式发布/部署不取消写入中的运行。

启用 main 保护后，主仓的版本和 `thread-ui.sha` 更新通过 PR 合并，再从 main dispatch；不要直接 push main。共享 UI 仓仍无必需 CI，保持先推送完整 SHA，再在主仓 PR 更新 pin。
