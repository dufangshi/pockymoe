# Dokploy execution environments

An execution environment runs the Pockymoe worker in a Linux Docker container
managed by Dokploy. The host Supervisor keeps thread identity, approvals,
database, API-broker credentials and the execution gateway. Optional owner-approved
native/file credential binds are described below. The environment is not a
registered device. Lifecycle operations use the Dokploy REST API, validated
against Dokploy v0.30.6. The trusted control plane uses Docker CLI for storage
proofs, inspection, verified stopping of fenced writers and worker exec stdio.
Agent work uses the Supervisor worker transport; the worker has no Docker access.
An unavailable environment never requests host execution.

## Local Dokploy discovery, one-step connect and updates

When Dokploy runs on the same Linux host, Pockymoe discovers it automatically
through the local Docker CLI/socket (`GET /api/environments/dokploy/status`)
without asking the owner for URLs, environment IDs or image names:

- **Status detection**: classifies local Dokploy as `notInstalled`, `stopped`,
  `running`, or `unsupportedVersion` against the validated range
  (`0.30.x`, i.e. `>=0.30.0, <0.31.0`, validated on `v0.30.6`), preferring the primary Swarm
  service over unrelated fixture containers, and reports Docker availability,
  storage driver, whether the default harness image is pulled locally, host CPU
  and memory defaults, and safe default `allowedRoots` (dev home, workspace root
  and workspace parents — never `$HOME` itself).
- **One-step connect (`POST /api/environments/dokploy/connect`)**: Dokploy uses
  `better-auth` API keys and does not expose unauthenticated local key minting,
  so the owner pastes one API key (with a link to
  `${localUrl}/dashboard/settings/profile`). The Supervisor verifies the key,
  finds or creates a dedicated `Pockymoe` project/environment in Dokploy, and
  saves sensible defaults (pinned image `pockymoe-environment-api:2026-11-07`,
  local socket, host-sized CPU/memory defaults, default `allowedRoots`,
  `purposes: ["environments"]`). One-step connect never
  overwrites a connection that serves `sandboxes`; when the default ID or local
  URL is already used by a sandbox connection, it allocates a separate
  environments-only connection ID. The API key is write-only and never returned
  or logged.
- **Management jobs**: owner-only endpoints run fixed commands and report
  status/logs on `dokploy/status`: Linux-only official installation
  (`POST /api/environments/dokploy/install`), validated Swarm service update
  (`POST /api/environments/dokploy/update`, running
  `docker service update --force --image dokploy/dokploy:<version> <service>`
  with a confirmation warning that running Dokploy services and isolated
  environments may restart), and explicit versioned image pull
  (`POST /api/environments/dokploy/pull-image`). Manual/remote Dokploy URLs,
  environment IDs, Docker sockets, allowed roots and device budgets remain
  editable under **Advanced settings**.

## Connections and storage

A connection selects an existing Dokploy environment, an explicitly versioned
Linux image with compatible glibc, Git and the required harness dependencies, a
local Unix Docker socket and explicit `allowedRoots`. Remote storage without a
replication adapter is rejected. Rootless Docker and daemon UID remapping need
a storage ownership adapter and are rejected. The Docker socket and Dokploy key are never
mounted or passed to the worker. Connection responses expose `configured`, not
the key. Omitting `apiKey` when updating preserves the saved key. Changing
storage, image or limits requires destroying the connection's retained
environments first; the name and key can be updated independently.

A connection has `purposes`: `environments`, `sandboxes` or both. Connections
saved without the field are environment connections, and a save that omits
`purposes` or `dokployServerId` keeps the saved values. Only a connection with
the `environments` purpose can create environments, and that purpose cannot be
removed while it owns environments. Adding `sandboxes` is always allowed. The
optional `dokployServerId` applies to [sandboxes](sandboxes.md#dokploy-provider) only;
environments always deploy with `serverId: null`. A connection without the
`environments` purpose needs no worker image or `allowedRoots`, is never offered
for a thread environment (the create window, the thread isolation dock, New
thread and `dokploy/status` connection detection ignore it), and its test calls
only `project.all` and `environment.one`, without local Docker. Settings →
Isolated environments → Advanced still lists it, tagged as a sandbox connection,
so its owner can edit it and use it for an org's sandboxes.

Environments and sandboxes share the Dokploy REST client
(`crates/runtime/src/dokploy.rs`), the connection store in the private sidecar
below, and the limit validators. Environments pass the same request values as
before: `serverId: null`, the `worker` service detached from the Dokploy
network, and `deleteVolumes: false`.

The [harness image recipe](../containers/environment/README.md) supplies a
pinned Ubuntu 24.04 x86_64 image with Git, gh, Python, Node and native Codex/Claude
ACP dependencies. Build and validate it on a dedicated test host before use.

The Supervisor derives project paths from the trusted thread record. Creating
an environment records its owner but does not bind a thread. The HTTP owner
must validate idle/native-session transitions before calling `bind_thread`.
Multiple authorized child threads can inherit the same environment through
`inherit_thread`; they share its mounted storage and limits.

Only the selected checkout is mounted. A linked worktree additionally mounts
the necessary private gitdir, common gitdir and recursive local object
alternates. Each path is canonicalized and must be under an allowed root;
symlink and metadata pointers cannot extend that grant. Sources are revalidated
at every start: a changed canonical checkout path requires recreating the
environment. Project/Git grants cannot include the private control-plane
sidecar, the Supervisor home itself or its authentication/configuration roots.
Mounting a common
gitdir grants its shared Git metadata, including shared references, but does
not mount sibling checkouts. Submodule working copies and HTTP alternates
require an additional storage adapter and are rejected.

The Supervisor also creates one empty managed-worktree root next to the
workspace: `<workspace-name>.worktrees/<environment-owner-thread-id>`. Only
that exact directory is mounted, not its parent or sibling thread directories.
Inherited threads use that same environment root. Git creation happens through
the worker, not during control-plane directory preparation.

Docker bind sources belong to the daemon's namespace. When the Supervisor
itself runs in a container, the provider resolves the most specific inspected
bind or named-volume mount to its daemon source. Paths in the Supervisor image
layer are rejected. Random file challenges prove that each directory source is
the same storage the Supervisor sees; the current executable is checked by
SHA-256 before its read-only worker bind. The probe itself uses the non-root
checkout UID:GID, so private directory permissions are exercised without
adding capabilities. Same-spelling empty directories on a
different host do not pass this check. The CLI probe cannot represent source
paths containing commas and rejects them.

## Isolation and limits

The worker runs as the checkout's non-root UID:GID, with an init/reaper,
private PID/IPC namespaces, a read-only root filesystem, all capabilities
dropped and `no-new-privileges`. The container has no host devices, published
ports, Docker socket, host home or Supervisor database/configuration. Writable
project mounts retain their original absolute paths. Private state is mounted
at `/pockymoe/state`; `HOME` and `CODEX_HOME` refer to that state.

Every generation has a separate private `/pockymoe/bridge` directory for the
Supervisor's restricted Unix gateway socket (`gateway.sock`). The worker mounts
this directory read-only, so it can connect to the Pockymoe CLI and API model
broker on loopback without replacing socket paths. No long-lived credential is
placed there, and no `HTTPS_PROXY` is injected.

Each environment runs on its own dedicated Docker bridge network
(`pockymoe-env-<id>-net`, `driver: bridge`) with ordinary outbound network
access by default: any host, any port, TCP and UDP, DNS, plain HTTP/HTTPS,
package registries (`pip`, `npm`, Hugging Face, etc.) and `git` over SSH work
directly. The container is isolated at the file level and from peer containers:
distinct environments cannot reach each other's containers, and Dokploy's
`isolatedDeployment` is disabled while `serviceNetworks` sets
`detachDokployNetwork: true` so the container is not attached to
`dokploy-network` and cannot reach Dokploy services by internal Swarm/Docker
DNS names. Container verification (`docker inspect`) refuses containers whose
`NetworkMode` or `NetworkSettings.Networks` differs from the environment's own
bridge network (including `host`, `none`, default `bridge`, or an extra
`dokploy-network` attachment). Existing environments created under the older
offline mode switch to their dedicated bridge network automatically on their
next **Start** or **Rebuild** with no data migration.

Because isolated environments are for **file isolation** rather than network
isolation, processes inside a container can reach the internet, the host's LAN,
and host services bound to `0.0.0.0` (or the bridge gateway address) via the
bridge gateway (for example, Dokploy's dashboard on port `3000` if exposed on
all interfaces). Services bound strictly to `127.0.0.1` remain unreachable over
the bridge.

The generated Compose file uses long bind syntax with `create_host_path:
false`, and escapes Compose variable interpolation in paths.

CPU, memory, swap, PIDs and open-file limits are mandatory. Running-count, CPU
and memory budgets apply across owned active or uncertain resources, in
addition to configured host CPU/memory reserves. Limits are inspected on the
actual container, alongside mounts, ownership labels and security settings,
before the state becomes `running`. `observedLimits` records that result.
When creating an environment, name, CPU and memory are all optional: omitting
name generates `<workspace>-<short-id>`, and omitting CPU or memory inherits
the connection's defaults without ever disabling mandatory cgroup limits.
Disk defaults to the maximum available host storage without pre-allocation;
ordinary Docker bind storage has no enforceable hard disk quota
(`diskQuotaSupported` is `false`), and explicit `diskBytes` limits are rejected
rather than silently ignored.

Extra host directories (`extraMounts`) may be attached read-only or read-write
at their original absolute path. `POST /api/environments/validate-path`
validates paths live on the device (`exists`, `notFound`, `notDirectory`,
`outsideAllowedRoots`, `forbidden`, `invalid`). For a valid directory outside
`allowedRoots`, the owner can confirm a one-click extension
(`POST /api/environments/connections/{id}/allow-root`) that monotonically adds
that canonical directory to `allowedRoots`. Forbidden paths (Supervisor
sidecar/DB/config, `$HOME` itself, `.config`, `.ssh`, `.gnupg`, `.aws`,
`.docker`, `.kube`, Docker sockets and reserved container paths `/pockymoe`,
`/opt/pockymoe`, `/credentials`, `/tmp`, `/run`) remain forbidden for everyone.
Read-only extra mounts verify storage identity by device/inode metadata without
writing probe files into the source directory. Standalone environments created
from Settings (`threadId` empty) can later be adopted and bound to an idle
thread in the same workspace.

## Lifecycle and recovery

`EnvironmentManager::new(database_path)` owns the private sidecar
`<database_path>.environments`. Directories use mode `0700`, records use `0600`,
and a process lock prevents a second manager from overwriting the same store.
Between reconciliation ticks, the periodic worker holds only a weak Supervisor
reference, allowing an idle Supervisor and its ownership locks to be released.
Resource records and connection credentials are replaced atomically. A failed
persistence operation disables that manager's execution authority until
Supervisor recovery. Public
errors omit raw Dokploy response bodies and redact the configured key.

Creating an environment produces a stopped resource record. Start verifies
storage and budgets, creates or recovers the Dokploy Compose resource by its
exact deterministic name, deploys it, and verifies the actual container. Dokploy
appends a suffix to `appName`; its returned value is pinned in the private record
and used unchanged for lifecycle commands. Recovery queries `environment.one`
for the exact name, rejects ambiguous/incomplete listings, and verifies the
resource's full name, environment, source type and server using `compose.one`.
An uncertain create without a visible matching resource blocks another create.
Stop fences the old generation, clears queued deployments and waits for active deployments before
running a fixed `compose -p <owned-app> -f docker-compose.yml stop` command
through the Dokploy deployment runner. It checks that no owned container is
running. Rebuild stops the old generation and deploys a new worker using the
same project and state paths. Destroy first runs a fixed Compose
`down --remove-orphans` command and confirms container removal before calling
`compose.delete` with `deleteVolumes: false`. It retains project data, state, bridge
directories and the destroyed resource record. Destroying a resource does not
implicitly remove thread bindings; a bound destroyed resource remains
unavailable until the owner explicitly changes the binding.

A Supervisor restart changes previously active states to `interrupted` and
advances generation. Before clearing the public execution target, the same
atomic write retains the old full container ID, generation and daemon identity
in a private pending-quiescence record. Startup/background reconciliation and
unsafe running-container observations stop this exact old writer through the
trusted local Docker driver. The driver checks the daemon, full ID and immutable
environment/generation labels before stopping, then inspects again to confirm
the container is stopped or absent. This operation retains the Dokploy record,
data, capacity reservation and original interrupted reason. Failure leaves the
target durable for retry and blocks Start/Rebuild until quiescence is confirmed.
Before requesting deployment, a separate durable marker records that its
outcome is unconfirmed. If the Supervisor exits before persisting the full
container ID, reconciliation verifies the pinned Dokploy resource, clears its
queued jobs and runs the owned Stop path. It confirms actual stopped containers
and daemon identity before clearing the marker, retaining the interrupted
reason and budget. An empty Docker listing alone cannot confirm this window:
a queued deployment may still create a writer later.
Legacy interrupted records that already lost their full container ID require an
explicit Dokploy-owned Stop; they cannot infer or adopt a writer by name/label.
The Supervisor does not resume a harness or replay commands. An explicit start
or rebuild can deploy a new generation after confirmed quiescence and cleanup.
Errors retain uncertain resource reservations until stop/destroy confirms the
actual outcome. Dokploy deletion can succeed before its asynchronous cleanup;
remaining containers are reported as a failure rather than a successful
destroy. External administrators can still change Docker resources after an
inspection; the execution transport must validate generation and container
identity on use.

`reconcile(id)` and `reconcile_all()` inspect running resources without resuming
work. Exit, OOM, missing or replaced containers, weakened limits or isolation,
and an unreachable Docker daemon change the resource to `interrupted`, advance
generation and clear the execution target and observed limits. An already
interrupted resource stays fenced until an explicit lifecycle action. The
integration calls these methods before reporting live state or authorizing
execution; the synchronous getters return the last observed state.

The integration owns `Arc<EnvironmentManager>` on the Supervisor, registers the
environment HTTP routes, enforces thread authorization and idle/native-session
changes, and revokes worker capabilities before lifecycle transitions. The
provider does not register HTTP routes or start the worker gateway itself.

## Thread entry, direct CLI creation and execution compatibility

The default workflow is direct creation via Web (`新建隔离环境` in Settings or
the thread dock) or CLI (`pockymoe env`, alias for `pockymoe environment`):

- `pockymoe env connections` discovers non-secret connections, device budget and
  installed harness sign-in options (`signInOptions`).
- `pockymoe env create [--name N] [--cpu C] [--memory GIB] [--mount PATH[:ro|:rw]] [--sign-in HARNESS[:ro|:rw]] [--sign-in ssh[:PATH]] [--start]`
  creates an environment directly with **no owner approval step** when invoked
  by the owner's machine CLI or by a local Host thread belonging to the device
  owner. Every flag is optional (a deprecated `--egress` flag still parses for
  compatibility and is ignored with a one-line notice). Agent-created environments record
  `createdBy: "agent"` and appear immediately in Settings and the thread dock
  with every extra mount and sign-in mount visible.
- `pockymoe env list`, `status [ID]`, `show ID`, `start ID`, `stop ID` and
  `destroy ID` inspect and control environments. An agent thread sees only
  environments it owns or inherits, and may start, stop or destroy only its own
  environment.

Direct agent creation enforces the following boundaries on the device:

1. **No sandbox escape**: threads running inside an isolated environment (or
   already bound to/inheriting one) cannot create or control environments; the
   in-container `gateway_cli` allows only read-only `environmentList` and
   `environmentStatus`.
2. **Owner lineage only**: remote peers, threads whose lineage contains any
   `guest` turn, and threads/workspaces reachable by a live share, grant or
   verified project membership with `threadAccess: "control"` or
   `canCreateThreads` are refused.
3. **Owner-only allowed roots & workspace isolation**: extra mounts must exist
   inside `allowedRoots`, cannot touch forbidden paths, and cannot cross into an
   agent-isolated workspace. Agents cannot call `allow-root`; an outside-root
   refusal instructs the agent to ask the owner to allow the directory in
   Settings.
4. **Device budget & visibility**: running-count, CPU and memory budgets apply
   identically to owner and agent creations, and every mounted harness sign-in
   is recorded in `signInMounts` and displayed in Web.

Older owner-approved same-thread Host-to-container migration requests
(`pockymoe environment request --spec FILE --request-id ID`, `requests`,
`cancel ID`) remain supported for migrating an existing Host thread into a fresh
container session. In that flow, the owner reviews the prepared proposal in the
thread's isolation inspector or Settings and approves/rejects its immutable
SHA-256 digest. In the dock the request opens in place with its decision pinned
at the panel's foot. The review states in words where the thread will run, its
paths, resources, model,
per-harness authentication (API broker or native file), every credential
mapping with its source → target, file/directory and RO/RW, the migration and
the agent's handoff; the full digest and IDs are under
**Technical details**. While a request awaits approval, is migrating or has
failed, the rail entry reads "Isolated environments · approval needed /
migrating / migration failed" and its icon carries a mark; it is read when the thread's status or
environment changes, not polled. It
covers normalized paths, their original filesystem identities and connection
policy. A changed spec requires a new request. Tool/yolo approval, gateway/CLI
capabilities and sharing grants cannot approve. A valid owner-signed browser or
the administrator session configured at **server startup** is required. Unsigned
loopback and a self-bootstrapped local passcode are not owner proof. The same
check protects legacy direct connection/lifecycle/binding and isolated-thread
creation controls; they cannot bypass this ceremony from a Host agent.

The thread's isolation panel answers three things. **Where it runs** is one
list: the current place first, as a status block (name, state, connection and
image, CPU/memory/process/file limits as labelled chips, what the state means
for turns, lifecycle actions, paths and generation under **Details**), then the
other places the thread can run, which act on a click. A thread owns at most
one environment that is not destroyed, so the list is This device, that
environment, or **New isolated environment**. Switching asks once when a live
native session would end (`resetSession`); a stopped or interrupted target is
started right after the switch, and **Create and switch** creates, binds and
starts, because a bound stopped environment would hold every turn and terminal
(`environment_not_running`). An environment the thread no longer uses but that
still runs says that it counts toward the budget and offers Stop. Why nothing
can change is one visible line, not a bare mark: not the owner, a browser that
is not owner proof, a busy thread, an inherited environment, an approved request
in charge, an unsupported Harness, or a missing Dokploy connection (with
**Set up**, which opens Settings → Isolated environments). An active request is a
banner above the list with Review or Resolve; a failed migration names its
reason (a full device budget, a generation that must stop first). Other
requests are listed below; with none, one line says how agents ask.
`GET /api/threads/{id}/environment` reports `ownerAuthorized` (the same owner
check the write routes apply, so a local unsigned browser learns up front that
it can only look), `fenced`, and `limitationKeys` beside the English
`limitations`. A thread fenced by a failed migration still opens: reading the
thread record (`GET /api/threads/{id}`) and where it runs passes the fence, while
everything that executes or reads its working copy stays refused. **Retry** on a
failed request first stops the request's failed or interrupted generation, which
the Supervisor otherwise refuses to restart. Start, Stop, Rebuild and Destroy
run to completion on their own task: closing the tab or navigating away during
one no longer leaves the environment marked `stopping` or `starting`.

Requests persist as `pending`, `waitingIdle`, `provisioning`, `ready`, `failed`,
`rejected` or `cancelled` in the private sidecar. Approval is idempotent. It waits
for the current turn and admitted tasks; it never holds the proposing command
open waiting for its own admission. After an exclusive transition revalidates
settings/worktree and closed descendants, it persists a Host fence, ends the old
harness and background descendants, closes PTYs and revokes CLI/previews. It then
clears `providerSessionId`, provisions/binds Dokploy and initializes a fresh native
session. The original thread ID, journal, queue, approvals, model and effort stay
on the original Supervisor. The new session receives bounded public journal
text, original/latest owner instructions and the agent's untrusted handoff. This
is a text projection, not a new LLM summary or copied native state. A deterministic
continuation receipt prevents replay after a crash, including after consumption.

Host Linux ACP, callback commands, controlled commands and PTYs use a local
subreaper guardian with a private metadata-only exit receipt. Transport EOF on
Supervisor death ends/reaps its native/tool descendants before recording success.
Migration accepts that durable proof, never a missing PID alone. Startup recovering
turns without a receipt from a legacy binary cannot migrate automatically. A
killed/uncertain guardian blocks migration for explicit process recovery; unfinished
commands are marked interrupted and never replayed. This guardian is not an OS
isolation environment or a second registered device.

Failures retain the execution fence and actionable state. The owner can retry
the same grant after stopping/rebuilding retained computation, or explicitly
**Restore Host execution**: end the old process domain, destroy this request's
computation, retain project/state and clear its binding/fence. It does not replay
the old command. Connection/source changes can be recovered this way before
submitting a new proposal. Completed migrations offer the same explicit owner
recovery. The old binding selector cannot remove an approved isolation fence;
use this action to destroy its retained computation before restoring Host.
There is no automatic Host fallback. Approved waiting
requests can be cancelled before the fence. Execution settings, worktree and
manual binding changes are blocked during approved migration.

Owner direct management remains available. A new thread can select
`environmentConnectionId` on `POST /api/threads/start` (also the workspace route)
to create/bind a stopped resource; start it before prompting. Existing direct
switches explicitly confirm `resetSession: true`. Inherited child bindings cannot
switch to Host.

Binding changes are mutually exclusive with admitted commands, hooks and HTTP
file request bodies. A busy request returns HTTP 409; retry after the operation
finishes. Before acknowledging a successful switch, the Supervisor ends old
PTYs and revokes the old host CLI identity. Close every open descendant before
switching a parent. Historical children without the same environment as their
ancestor cannot resume or probe the host; create a new child from the isolated
parent instead.

The adapter supports Codex and Claude API upstream profiles, approved native
Linux file logins and custom
ACP commands present in the configured image. Readiness comes from that
image's actual ACP transport, rather than host installation. The image must
contain compatible glibc, the harness/adapter and its tools. Project configuration
and skills remain in original project storage; global host homes and skills are
not projected. Project files, including an existing `.env`, are part of the
explicit storage grant and are readable by the agent. Do not place host-only
secrets in an approved project and expect a broker to hide those files.

API mode uses the host's selected upstream profile and exact thread model.
The broker streams HTTP Responses/Messages, keeps long-lived upstream keys on
the host, and replaces credentials echoed in response chunks. Worker keys are
opaque one-hour thread/environment/generation capabilities. Reconnecting or a
new admitted load renews them; stop, rebuild and binding changes revoke them.
The worker cannot choose another model, redirect an upstream request, forward
arbitrary host headers or open the general local HTTP service. Subscription
OAuth/auth refresh is not proxied by the API broker. Selecting an API profile is
an explicit user configuration, never an automatic login or billing conversion.
Native file mode below uses the native CLI over the environment's ordinary
outbound network.

For Claude Messages, the broker preserves the SDK's date-shaped
`anthropic-version` and bounded `anthropic-beta` feature selectors. Missing
version uses `2023-06-01`. It rejects duplicate versions, malformed beta names,
more than 32 beta names or more than 2048 input beta-header bytes. Authentication
still comes only from the selected host profile. These headers follow the
[Claude version](https://platform.claude.com/docs/en/api/versioning) and
[beta header](https://platform.claude.com/docs/en/api/beta-headers) protocols
(checked 2026-11-07); they do not enable additional endpoints or imply every
beta feature is supported by the installed native harness.

Isolated Claude requires `claude-agent-acp` 0.101.0. Before creating or restoring
a session, the thin ACP adapter verifies its reported identity/version and pins
its selected auth route in both SDK environment options and programmatic
settings. API mode pins the loopback broker/capability and clears subscription
environment overrides. Native mode pins the approved CLAUDE_CONFIG_DIR and public
Anthropic route, clears API/helper/ambient OAuth env precedence, and lets the
native CLI read and refresh its file login. Both retain project rules, tools and
settings sources. An unverified version or incompatible metadata fails with an
`unsupported_environment_claude_*` error; there is no environment-only fallback.
The requested model must be accepted by the adapter's advertised model picker;
a rejected model selection also fails explicitly before a prompt is sent.
Explicit full access selects Claude's advertised `bypassPermissions` mode. If
project settings or the adapter disable that mode, the request fails explicitly
instead of silently entering another permission mode. Guarded policies retain
their existing permission mapping.
The native protocols (the default for Codex and Claude threads) run in environments with the same
projection. Native Claude starts the image's `claude` stream-json CLI through
the worker, requires Claude Code 2.1.318 and pins the same route as the ACP
adapter in the process environment and the CLI's `--settings` tier. Native Codex
runs `codex app-server` through the worker; a native file login uses the image's
`codex-subscription` launcher and requires Codex 0.167.0. Both use
environment-scoped session IDs, hide native forks and never read host homes;
see [native harness protocols](native-harnesses.md#isolated-environments).
The image's Codex 0.167.0 sends no tools for models it does not know, on either
protocol; select a model that release knows or rebuild the image.
The image's package/ELF installation checks do not establish native protocol
compatibility. Validate its actual ACP/native CLI with a dedicated API fixture
and enforced worker limits before enabling that image.

Capabilities use only the selected harness's API profile and protocol: Codex
Responses or Claude Messages. Custom ACP commands use the explicitly configured
Codex Responses profile and cannot select a Claude credential.

Git status/diff/stage/commit and managed worktrees execute through worker Git.
Host SSH agents, `.ssh`, global Git helpers and credentialed/global MCP are not
projected. Local Git operations and public HTTPS/SSH Git fetches work directly
over the environment's bridge network; optional `gh` file login installs a
container-local HTTPS credential helper, and the optional SSH key sign-in mount
(below) lets Git use one chosen key. Other private remote Git/MCP authentication
needs its own precise file/config mount or token inside the container; SSH agent
forwarding remains unsupported. Project/image stdio and network MCP execute
inside the container. Host plugins, native thread forks, host-home role templates,
legacy delegate `--worktree`, cross-device file transfers and workspace downloads
have explicit unsupported errors. A child can use the managed-worktree CLI
within the environment's dedicated root instead. Unrecognized environment CLI
operations are refused by an allowlist.

Native subagents may execute in the container and report live ACP metadata.
Native transcript inspection, scheduled-history recovery, host usage hydration
and full context inspection are unavailable for isolated threads until they
have an environment state adapter. They never scan host harness homes to fill
missing environment history. Supervisor conversation history remains available.
Environment capability snapshots hide native fork and fork-at actions even if
the ACP adapter advertises them. This does not change host session capabilities
or live ACP token and context-window usage reporting.

A private worker loopback gateway implements thread self, messages, child
creation and managed-worktree access without a device registration, machine
CLI config, database or Docker socket. Workspace file HTTP requests include
`threadId`; an ambiguous isolated workspace request is rejected. Selecting a
managed worktree updates the file backend and next harness cwd. Preview mappings
store environment + generation + port and forward through worker TCP, retaining
existing Relay sharing, leases, revocation and HTTP/WS/SSE transport. Rebuilding
invalidates an old mapping's execution target; create a current mapping again.
Changing a thread binding revokes its old preview leases and waits for their
active streams to close before acknowledging the change. Arbitrary linked host
file previews are unavailable for isolated threads. Attachment images are read
and validated inside the worker; the UI serves the original instead of creating
a host thumbnail cache. Use scoped file reads for individual workspace files;
the existing file/archive download endpoint is explicitly unsupported.
Treer/externally hosted harness integration has no execution adapter in this
version. Creating or binding an isolated environment with that integration is
rejected; enabling it later also blocks execution of retained isolated bindings.

## Network boundary

Each environment uses its own Docker bridge network (`pockymoe-env-<id>-net`)
with open outbound connectivity (TCP, UDP, DNS, HTTP, HTTPS, SSH) and no
`HTTPS_PROXY` broker. Environments cannot reach each other's containers or
Dokploy's internal `dokploy-network`, while outbound traffic can reach the
internet, the LAN, and any host service listening on `0.0.0.0` via the bridge
gateway. The container remains a shared-kernel Docker file-isolation boundary,
not a VM, network firewall, or untrusted multi-tenant host boundary. E2B is a
future remote provider and would require an explicit storage/transport adapter;
local absolute paths do not become remote mounts.


## Harness sign-in mounts (quick picks) and direct credential grants

`GET /api/environments/sign-in-options` inspects installed harnesses on this
device using filesystem metadata only (never reading credential contents; the
SSH key option also reads the public `.pub` for its fingerprint). When
creating an environment in Web or via `pockymoe env create --sign-in HARNESS`,
the owner or an owner Host thread can attach installed file-backed sign-ins
without copying secrets. Every selected mount is stored in `signInMounts` and
shown on the environment card in Web:

| Harness | Host path | Container target & env pointer | Default mode | Notes |
| --- | --- | --- | --- | --- |
| `codex` | `~/.codex/auth.json` (RO) or `~/.codex` (RW) | `/pockymoe/state/codex/auth.json` (`CODEX_HOME=/pockymoe/state/codex`) or `/credentials/codex` (`CODEX_HOME=/credentials/codex`) | **RO** | RO keeps session files in writable `/pockymoe/state/codex` and avoids host daemon sockets/locks; RW enables OAuth refresh when host `~/.codex` has no live sockets. |
| `claude` | `~/.claude/.credentials.json` (RO) or `~/.claude` (RW) | `/pockymoe/state/claude/.credentials.json` (`CLAUDE_CONFIG_DIR=/pockymoe/state/claude`) or `/credentials/claude` (`CLAUDE_CONFIG_DIR=/credentials/claude`) | **RO** | RO keeps session files in container state; RW enables OAuth refresh. |
| `github` (`gh`) | `~/.config/gh` | `/credentials/gh` (`GH_CONFIG_DIR=/credentials/gh`) | **RO** | Requires file-backed `hosts.yml` and `config.yml` schema `version: 1` for RO; optional RW for older schemas. |
| `gemini` | `~/.gemini` | `/credentials/gemini/.gemini` (`GEMINI_CLI_HOME=/credentials/gemini`) | **RW** | CLI writes session/cache files into its home directory; optional RO toggle supported. Not bundled in the default harness image. |
| `grok` | `~/.grok` | `/credentials/grok` (`GROK_HOME=/credentials/grok`) | **RW** | Writes session state in its home directory; optional RO toggle supported. Not bundled in the default harness image. |
| `deepseek` (`dsh`) | `~/.dsh` | `/credentials/deepseek` (`DSH_HOME=/credentials/deepseek`) | **RW** | Writes session state in its home directory; optional RO toggle supported. Not bundled in the default harness image. |
| `opencode` | `~/.local/share/opencode` | `/credentials/opencode` (`OPENCODE_HOME=/credentials/opencode`) | **RW** | Writes session/storage state in its directory; optional RO toggle supported. Not bundled in the default harness image. |
| `antigravity` | `~/.gemini/antigravity-cli/antigravity-oauth-token` (RO) | `/pockymoe/state/.gemini/antigravity-cli/antigravity-oauth-token` | **RO** | Available when the owner enables **Keep sign-in in a file** in Settings → Harnesses → Google Antigravity (off by default; runs host `agy` launches with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`) and signs in once so the `0600` token file exists. Single-file RO bind keeps container sessions/state writable in `/pockymoe/state/.gemini/antigravity-cli/`, avoids copying credentials or exposing host conversations / `cli.log` symlinks, and works across access-token refreshes (`agy`'s `savingTokenSource` keeps refreshed tokens in memory when disk persistence fails, and Google refresh tokens do not rotate). Not bundled in the default harness image. When file mode is off and no token file exists, reported as `antigravityKeyring`. |
| `ssh` | `~/.ssh/id_*` (one chosen key) and `~/.ssh/known_hosts` | `/credentials/ssh/id`, `/credentials/ssh/known_hosts` | **RO** | Git uses it through `GIT_SSH_COMMAND` with `-F none`, `IdentitiesOnly` and `IdentityAgent=none`. New hosts are accepted once into the environment's state. Agents in the environment can read and copy the key; use a dedicated deploy key. Keys with a passphrase are refused. Agent sockets are never forwarded. |
| `cursor`, `copilot` | OS keyring / Keychain | Unsupported | N/A | Credentials live in the OS keyring/Keychain rather than portable files; directory sign-in mounts are rejected and explained plainly in the UI. |

The `ssh` quick pick lists `id_ed25519`, `id_ecdsa` and `id_rsa` in `~/.ssh`
that have a `.pub` beside them, with the fingerprint read from the `.pub`;
`pockymoe env create --sign-in ssh:PATH` names another key directly in `~/.ssh`.
Discovery and review read only metadata and the public file. A key is accepted
only as a regular, single-link file owned by the Supervisor's user with no group
or other permissions (`chmod 600`), at most 16 KiB; symlinks, sockets (including
agent sockets), `config` and `authorized_keys` are refused. Inside the
environment the worker reads the key's first line and runs
`ssh-keygen -y -P ""` on it; a key with a passphrase fails every launch with
`unsupported_ssh_key_passphrase` and is never logged. It then sets for harness
processes, terminals and worker Git:

```sh
GIT_SSH_COMMAND="/usr/bin/ssh -F none -i /credentials/ssh/id -o IdentitiesOnly=yes \
  -o IdentityAgent=none -o BatchMode=yes \
  -o 'UserKnownHostsFile=/pockymoe/state/ssh/known_hosts /credentials/ssh/known_hosts' \
  -o StrictHostKeyChecking=accept-new"
```

`/pockymoe/state/ssh` is created `0700`; `SSH_AUTH_SOCK` is removed from every
environment process.

**The mounted key is exposed to the environment.** It has to be readable inside
the container (the worker and `ssh` read it), so any agent or command running
there can read, copy or use it, for example with its own `ssh -i`. The mount
keeps the key off other environments and keeps agents from using the owner's
SSH agent; it does not keep the key secret from this environment. Mount a
dedicated deploy key limited to the repositories the environment needs, not a
personal key with wide access.

**Upgrading the image for SSH.** The environment image is built on each device
from [`containers/environment`](../containers/environment/README.md); it is not
pulled from a registry. The recipe gained `openssh-client` on 2026-12-03 under
the same tag, so new connections and environments keep working with an image
built earlier, and only an environment with the `ssh` mount needs the newer
build. On an older image its first launch (harness, terminal or command) fails
with `ssh_client_missing`, naming the fix: on the device run

```sh
docker build --platform linux/amd64 -t pockymoe-environment-api:2026-11-07 containers/environment
```

from the Pockymoe source (or rebuild whatever image the connection names), then
**Rebuild** the environment so it starts from the new image.

All non-broker credentials are absent by default. Agent proposals may request up
to 16 existing regular files/directories with exact absolute source/target paths,
RO/RW, purpose (`generic`, `codex`, `claude`, `antigravity`, `github`, `ssh`) and allowlisted config-path
pointers. Purpose `ssh` is the only way to reach `~/.ssh`, by its spelled
or resolved path: one read-only key at `/credentials/ssh/id` and optionally
`known_hosts` at `/credentials/ssh/known_hosts`, with no environment pointer;
`/credentials/ssh` is reserved for it. Targets are under `/credentials`; the only state exceptions are native
read-only auth-file slots. Whole HOME, private control-plane/DB/identity storage,
system/special files, nested symlinks or hardlinks, Docker/SSH sockets, worker/bridge/identity paths and overlapping
targets are rejected. Symlink/non-normal source paths and source replacement
require new review. Directory contents are part of the explicit grant, including
nested files. Directory metadata review is bounded to 100,000 entries; narrow a larger grant.
The only nested-link exception is Codex's generated `tmp/arg0[-linux]/codex-arg0*/`
helper aliases (`apply_patch`, `applypatch`, `codex-linux-sandbox`,
`codex-execve-wrapper`) to an absolute `codex` executable. Review never follows
those links; they resolve inside the container namespace. Other links, sockets
and hardlinks remain unsupported. This permits reapproval/rebuild after native
Codex has created its own dispatch helpers.
Metadata-only dev/inode/type checks prove the daemon source and the
running bind match Supervisor storage without reading/hashing credential bodies or
writing a challenge into an RO directory. Source identity is checked on admission
and reconciliation; replacement fences/quiesces the environment.

A direct bind exposes the approved long-term credential to environment processes;
it does **not** keep that credential Host-only. No credential is copied to state.
RW grants reserve overlapping sources exclusively across Pockymoe environments
until computation destruction, even while stopped/failed. Native sessions have
one supported active process per tool/config in an environment; in-process native
subagents remain supported. Arbitrary external Host programs do not honor our lock.

`nativeFile` Codex requires a real ChatGPT `auth.json` file store and an approved
`CODEX_HOME` directory, pinned Codex 0.167.0/codex-acp 2.5.0 and a compatible model.
It forces ChatGPT/file/openai startup and removes API-only overrides. Conflicting
custom providers/profiles in native config are rejected instead of changing
billing. `nativeFile` Claude requires Linux `.credentials.json` under the approved
`CLAUDE_CONFIG_DIR` and claude-agent-acp 0.101.0 / SDK 0.3.318. The native CLI owns
its OAuth refresh. OS keyring/auto-with-only-keyring and macOS Keychain credentials
are not exported or treated as file authentication.

A native directory must be writable for native state and atomic auth replacement;
its config/history are explicitly included. Alternatively a single RO auth file can
bind to `/pockymoe/state/codex/auth.json` or
`/pockymoe/state/claude/.credentials.json` with its tool home pointing to that state
parent. This does not authorize the source parent and cannot persist OAuth refresh.
A cached Codex account response does not prove refresh succeeded: the pinned native
CLI can log a proactive refresh error and still return the cached account.
A Host atomic replacement of a single file changes its inode and invalidates the
grant; a direct directory bind sees native atomic replacements inside it.

`github` projects a file-backed `hosts.yml` directory via `GH_CONFIG_DIR`. The image
supplies gh and the worker installs a non-secret HTTPS Git helper invoking that
gh. Ambient GH_TOKEN/GITHUB_TOKEN cannot override it. Keyring-only hosts.yml
fails explicitly. A host with `git_protocol: ssh` is accepted only when the
environment also has the `ssh` sign-in mount (`unsupported_gh_git_protocol`
otherwise); its SSH remotes then use that key, and HTTPS remotes still use the
helper. The pinned gh 2.45 needs `config.yml` schema
`version: 1` on a read-only directory. Migrate the original configuration on Host
first, or submit a new request approving that directory read-write; the worker
rejects the older read-only schema and never copies credentials to bypass it.
Generic grants support tool config-path variables
and CA file pointers (SSL_CERT_FILE, NODE_EXTRA_CA_CERTS, CURL_CA_BUNDLE), not arbitrary
Host environment forwarding, executable paths, API token values or identities.

No egress host allowlist is required for Codex, Claude, Antigravity, `gh`, or
any other harness sign-in: environments connect directly over their dedicated
bridge network. An expired capability must be renewed by a fresh admitted
session; a native auth refresh is distinct from gateway capability renewal.

Authentication source contracts checked 2026-11-07: [Codex file/keyring/auth and
refresh](https://learn.chatgpt.com/docs/auth), [Claude Linux file/Keychain and env
precedence](https://code.claude.com/docs/en/authentication), [gh auth storage](https://cli.github.com/manual/gh_auth_login)
and [gh config/token environment](https://cli.github.com/manual/gh_help_environment).
The gh read-only migration contract comes from its
[versioned multiple-account migration documentation](https://github.com/cli/cli/blob/v2.45.0/docs/multiple-accounts.md#immutable-config-users).
