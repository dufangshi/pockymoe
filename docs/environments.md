# Dokploy connections and persistent sandboxes

A persistent sandbox is a Linux container that Dokploy keeps running on this
device (or on a Dokploy remote server) with its own Pockymoe Supervisor inside.
It is a separate computer, not a place where this device's threads run: it has
its own identity, its own harness sign-ins and its own workspaces, and it joins
Relay as a device when it is given a device token. The device owner creates
standalone sandboxes from Settings → Persistent sandboxes or with
`pockymoe sandbox`; an org admin creates [org sandboxes](sandboxes.md) on a
provisioner. Both kinds share the Dokploy connection, the budget, the image, the
privilege profiles and the Compose renderer described here.

Thread-level execution environments (a thread's Harness running in a container
that the host Supervisor drove through a worker bridge) were removed in this
version, with no migration. Their Dokploy connections are kept and now serve
sandboxes; their environment records, thread bindings and isolation requests are
dropped from the private sidecar on the first start, and their Dokploy Compose
resources (named `pockymoe-env-…`) are left for the owner to delete in Dokploy.

## Local Dokploy discovery, one-step connect and updates

When Dokploy runs on the same Linux host, Pockymoe discovers it through the
local Docker CLI/socket (`GET /api/environments/dokploy/status`):

- **Status**: `notInstalled`, `stopped`, `running` or `unsupportedVersion`
  against the validated range (`>=0.30.0, <0.31.0`, validated on `v0.30.6`),
  preferring the primary Swarm service over unrelated fixture containers. It
  also reports Docker availability, the storage driver, whether the default
  sandbox image is pulled locally, host CPU and memory, and default
  `allowedRoots` (the dev home, the workspace root and workspace parents, never
  `$HOME` itself).
- **One-step connect** (`POST /api/environments/dokploy/connect`): Dokploy has
  no unauthenticated key minting, so the owner pastes one API key (with a link
  to `${localUrl}/dashboard/settings/profile`). The Supervisor verifies it,
  finds or creates a `Pockymoe` project and environment, and saves a connection
  with the default sandbox image, the local socket, host-sized limits and the
  default roots. The key is write-only and never returned or logged.
- **Management jobs**, owner only, with status and logs on `dokploy/status`:
  Linux installation (`POST …/dokploy/install`), a validated Swarm service
  update (`POST …/dokploy/update`, `docker service update --force --image
  dokploy/dokploy:<version> <service>`, after a warning that running Dokploy
  services may restart; sandboxes keep their containers) and an image pull
  (`POST …/dokploy/pull-image`). Remote Dokploy URLs, environment IDs, Docker
  sockets, allowed roots and the budget are under **Advanced settings**.

## Connections

A connection names a Dokploy URL and environment, a write-only API key, a
default image, a local Unix Docker socket, `allowedRoots` and CPU, memory, PID
and open-file caps. Responses expose `configured`, never the key; saving without
`apiKey` keeps the stored key. Every connection serves sandboxes (its
`purposes` is `["sandboxes"]`; an `environments` purpose saved by an older
version reads as `sandboxes`). The optional `dokployServerId` places sandboxes
on a Dokploy remote server; such a connection cannot mount host directories or
sign-ins. `sandboxImageRepositories` lists extra image repositories an org
provisioner may deploy. While a connection owns sandboxes, its URL, Dokploy
environment and server cannot change.

Connections, sandbox records and the budget live in the private sidecar
`<database>.environments/resources.json` (directory `0700`, file `0600`,
atomically replaced, one process lock per Supervisor database). A failed write
disables the manager until the Supervisor restarts. Errors redact the API key,
device tokens and enrolment secrets.

## Standalone sandboxes

**Create** (`POST /api/sandboxes`, `pockymoe sandbox create`) records a stopped
sandbox; with `start` it deploys at once. Every field is optional:

| Field | Meaning |
| --- | --- |
| `connectionId` | Defaults to the only configured connection |
| `name` | Defaults to `sandbox-<short id>` |
| `size` or `limits` | `small` (default, 2 CPU / 4 GiB), `medium` (4 / 8), `large` (8 / 16), each with 4096 PIDs and 65536 files, capped by the connection; or explicit `cpu`, `memoryBytes`, `pids`, `nofile` within the caps |
| `profile` | `standard` (default) or `locked`, see below |
| `allowTun` | `NET_ADMIN` and `/dev/net/tun`; `standard` only |
| `extraMounts` | Host directories, see below |
| `signInPicks` | Host harness sign-ins, see below |
| `relayServerUrl`, `relayAgentToken`, `webOrigin`, `accountKey`, `enrollSecret` | Relay registration, see below |
| `image` | Defaults to `ghcr.io/dufangshi/pockymoe-sandbox:<runtime version>`; a tag other than `latest`, or a digest |

The ID is `sbx-<16 hex>`; the container, Compose app and volumes are named
`pmsbx-<id>`, `pmsbx-<id>-state` and `pmsbx-<id>-work`.

**Lifecycle** (`POST /api/sandboxes/{id}/start|stop|rebuild`,
`DELETE /api/sandboxes/{id}`): Start creates or adopts the Dokploy Compose
resource and deploys it. Stop stops the container and keeps both volumes.
Rebuild, only on request, recreates the container (optionally with a new
image) on the same volumes; packages installed into the container layer are
lost, the volumes are not. Delete removes the container **and both volumes**;
the record stays as `deleted`. These routes refuse org sandboxes, whose
lifecycle follows the org's signed records. `GET /api/sandboxes` lists both
kinds with the budget; `PUT /api/sandboxes/budget` sets the budget
(`maxRunning`, `maxCpu`, `maxMemoryBytes`; default 4, 16 CPUs, 32 GiB), which
running sandboxes of both kinds share.

**Persistence.** The container has `restart: unless-stopped` and a fixed name.
Nothing in the host Supervisor's startup, shutdown or update touches it: a
restart of the host Supervisor only turns an operation that was in flight
(`starting`, `stopping`) into `error` so the owner can repeat it. A running
sandbox stays running and keeps counting against the budget.

**Who may manage them.** The HTTP routes need the device owner (a local
session, or an owner browser over Relay); Treer hosts and managed agent
credentials are refused. The CLI (`pockymoe sandbox …`) works from this
computer's credential and from the owner's own threads; a thread that others
can prompt (shares, guest turns, project-member workspaces), remote peers and a
Supervisor that itself runs in a sandbox are refused, because a sandbox can
mount the owner's sign-ins and directories and enrol to any account.

## Privilege profiles

The image (`containers/sandbox`) runs as UID 1000 and contains `sudo`. Every
other setuid or setgid bit is removed; `/usr/bin/sudo` stays `4755`, and
`/etc/sudoers.d/pockymoe` lets UID 1000 run anything without a password. One
image serves both profiles:

| | `standard` (default) | `locked` |
| --- | --- | --- |
| User | `1000:1000` | `1000:1000` |
| Root filesystem | writable container layer (packages survive restarts, not rebuilds) | read-only, 1 GiB tmpfs `/tmp` |
| `no-new-privileges` | off, so `sudo` works | on, so the kernel ignores `sudo`'s setuid bit |
| Capabilities | `cap_drop: ALL`, then `CHOWN`, `DAC_OVERRIDE`, `FOWNER`, `FSETID`, `SETUID`, `SETGID`, `SETFCAP`, `KILL`, `NET_BIND_SERVICE`, `AUDIT_WRITE` (plus `NET_ADMIN` with TUN) | `cap_drop: ALL` |
| Devices | `/dev/net/tun` with `allowTun` | none |

Both are `privileged: false`, with `init`, a private IPC namespace, no published
ports, no Docker socket and mandatory CPU, memory (equal swap), PID and
open-file limits. `SYS_ADMIN`, `SYS_PTRACE`, `SYS_MODULE`, `NET_RAW` and
`MKNOD` are never granted. The renderer refuses `allowTun` with `locked`.
Agents and terminals keep running as UID 1000 (Claude Code refuses
`bypassPermissions` as root) and use `sudo` to install packages or edit `/etc`.

Each sandbox has its own bridge network (`pmsbx-<id>-net`) with ordinary
outbound access and is detached from the Dokploy network. As with any
container on a bridge, it can reach the internet, the LAN and host services
bound to `0.0.0.0`, not services bound to `127.0.0.1`.

## Host directories and sign-ins

Only on a connection without `dokployServerId` (the sandbox runs on this host):

- **`extraMounts`** (`{source, readOnly}`, at most 32) are bound at the same
  absolute path. Each must be an existing directory inside the connection's
  `allowedRoots`; duplicates and overlaps are refused. Never allowed: `$HOME`
  itself or a parent of it, `.ssh`, `.gnupg`, `.aws`, `.kube`, `.docker`,
  `.remote-codex` anywhere in the path (and the resolved target of a symlinked
  `$HOME` or `~/.ssh`), `~/.config`, `~/.codex`, `~/.claude`
  (use sign-in picks), the Supervisor's sidecar, database, CLI config,
  upstreams and executable, Docker sockets, `/proc`, `/sys`, `/dev`, `/run`,
  `/etc`, `/root`, and the sandbox's own paths (`/pockymoe`, `/opt/pockymoe`,
  `/credentials`, `/tmp`). `POST /api/environments/validate-path` checks a path
  live (`exists`, `notFound`, `notDirectory`, `outsideAllowedRoots`,
  `forbidden`, `invalid`); for a directory outside the roots the owner can
  confirm `POST /api/environments/connections/{id}/allow-root`, which only ever
  adds a root.
- **`signInPicks`** (`{harness, readOnly?, keyPath?}`) mount this device's harness
  sign-ins, listed by `GET /api/sandboxes/sign-ins`, and set the variable that
  points the harness at them:

  | Harness | Read-only default | Writable | Variable |
  | --- | --- | --- | --- |
  | `codex` | `~/.codex/auth.json` → `/pockymoe/state/codex/auth.json` | `~/.codex` → `/credentials/codex` | `CODEX_HOME` |
  | `claude` | `~/.claude/.credentials.json` → `/pockymoe/state/claude/.credentials.json` | `~/.claude` → `/credentials/claude` | `CLAUDE_CONFIG_DIR` |
  | `github` | `~/.config/gh` → `/credentials/gh` | the same, writable | `GH_CONFIG_DIR` |
  | `gemini`, `grok`, `deepseek` (DSH), `opencode` | on request | their home directory under `/credentials/…` (default) | `GEMINI_CLI_HOME`, `GROK_HOME`, `DSH_HOME`, `OPENCODE_HOME` |
  | `antigravity` | the token file, when file storage is on (Settings → Harnesses → Google Antigravity) | — | `AGY_CLI_FORCE_FILE_TOKEN_STORAGE` |
  | `ssh` | one key in `~/.ssh` → `/credentials/ssh/id`, and `~/.ssh/known_hosts` → `/credentials/ssh/known_hosts` | — | `GIT_SSH_COMMAND` |

  Cursor and Copilot keep their sign-in in the OS keyring and cannot be
  mounted. A writable mount shares refreshed tokens with the host.

### SSH key for Git

The `ssh` pick is the only way anything from `~/.ssh` reaches a sandbox.
`GET /api/sandboxes/sign-ins` lists `id_ed25519`, `id_ecdsa` and `id_rsa`
(with the fingerprint from the `.pub`; private key bodies are never read on the
host), one option each, with the reason when one cannot be used.
`keyPath` (or `pockymoe sandbox create --sign-in ssh:PATH`) names another key
directly in `~/.ssh`. The key must be a regular, single-link file owned by the
device user, with no group or other permissions (`chmod 600`), at most 16 KiB,
with its `.pub` beside it. The sandbox runs as UID 1000, so the device user must
be UID 1000 to mount an owner-only key. Symlinks, sockets (including agent
sockets), `config` and `authorized_keys` are refused; `~/.ssh` may itself be a
symlink and is resolved first. `/credentials/ssh` is reserved for this mount.

The sandbox gets, for its Supervisor, harnesses, terminals and Git panel:

```sh
GIT_SSH_COMMAND="'/usr/bin/ssh' -F none -i '/credentials/ssh/id' -o IdentitiesOnly=yes \
  -o IdentityAgent=none -o BatchMode=yes \
  -o 'UserKnownHostsFile=/pockymoe/state/ssh/known_hosts /credentials/ssh/known_hosts' \
  -o StrictHostKeyChecking=accept-new"
```

New hosts are accepted once into `/pockymoe/state/ssh/known_hosts` (created
`0700` in the state volume); `SSH_AUTH_SOCK` is never passed on. At every
container start `container-run` reads the key's first line and runs
`ssh-keygen -y -P ""` on it inside the sandbox. A key with a passphrase, a file
that is not a private key or an image without OpenSSH leaves Git with a
`GIT_SSH_COMMAND` that fails and prints the reason
(`unsupported_ssh_key_passphrase`, `unsupported_ssh_key`, `ssh_client_missing`);
the key is never logged. The passphrase check runs in the sandbox because the
host does not read private key bodies.

**Agents in the sandbox can read and copy the key.** It has to be readable
inside the container for `ssh` to use it, so any agent or command there can read
it, copy it or use it directly. Mount a dedicated deploy key limited to the
repositories the sandbox needs, not a personal key with wide access.

## Relay registration

Without Relay values a standalone sandbox runs in Dokploy only (its Supervisor
listens on `127.0.0.1` inside the container). To make it a device, the owner
pastes the command that **Devices → Add device** shows, from their own account
or a friend's; the Web reads `--relay`, `--token`, `--web-origin`,
`--account-key` and `POCKYMOE_ENROLL_SECRET` from it. On first boot
`container-run` registers with that token and binds the device to the account
key with the secret (strict mode from the first connection), exactly as a
setup command does; the browser that generated the command finishes the
enrolment when the device comes online. After the first successful start the
enrolment secret is dropped from the record and from the Dokploy spec. A token
without an account key registers an unbound device. The token and secret are
write-only: responses only say `relayConfigured` and `enrollmentPending`.

## Code

- `crates/runtime/src/environment.rs`: connections, path policy, sidecar;
  `environment/detect.rs` (local Dokploy), `environment/sign_in.rs` (sign-in
  discovery and mounts), `environment/storage.rs` (path helpers).
- `crates/runtime/src/sandbox.rs` and `sandbox/compose.rs`: records, lifecycle,
  budget and the Compose renderer for both kinds.
- `crates/supervisor/src/environments.rs`: HTTP routes and the CLI operations;
  `crates/supervisor/src/sandboxes.rs`: org sandboxes.
- `crates/supervisor/src/distribution/container.rs`: `container-run`, including
  standalone first boot (`POCKYMOE_SANDBOX_MODE=standalone`).
- Web: `components/DokploySettings.tsx`, `components/environments/`
  (`CreateSandboxDialog`, `EnvironmentCard`, `ConnectionEditor`,
  `BudgetEditor`, `DokployStatusCard`, `OneClickConnectDialog`),
  `lib/environmentApi.ts`, `lib/sandboxSetupCommand.ts`.
- CLI: `crates/cli/src/environments.rs` (`pockymoe sandbox`, aliases `env` and
  `environment`); agent guide `skills/thread-interaction/guides/sandboxes.md`.

The host process guardian that thread harnesses, terminals and automation
commands run under is unrelated to sandboxes; it is now the hidden
`pockymoe host-guardian run|shell` subcommand ([harness lifecycle](harness-lifecycle.md)).
