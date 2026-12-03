# Isolated environments

`pockymoe env` (alias for `pockymoe environment`) creates, inspects, and controls
isolated Docker/Dokploy environments directly from the owner's machine CLI or
from any local Host thread that belongs to the device owner.

## Quick workflow

1. Discover available connections, host resource ceilings, and installed harness
   sign-in options:
   `pockymoe env connections`
2. Create an environment directly — **every flag is optional** and there is **no
   owner approval step**:
   `pockymoe env create`
   Or specify options:
   `pockymoe env create --name NAME --cpu 2 --memory 4 --mount /path/to/data:ro --sign-in codex --start`
3. Inspect or control environments you created:
   - `pockymoe env list` — environments owned by or inherited by this thread
   - `pockymoe env status [ID]` — reconciled live status
   - `pockymoe env show ID` — full environment record (mounts, sign-ins, limits)
   - `pockymoe env start ID` / `pockymoe env stop ID` / `pockymoe env destroy ID`

Every environment created by an agent appears immediately in the Web Settings
list and the thread's dock, marked as agent-created along with every mounted
directory and harness sign-in.

## Options and defaults

- `--name NAME`: optional; defaults to `<workspace>-<short-id>`.
- `--cpu CORES`, `--memory GIB`, `--pids N`, `--nofile N`: optional; omitted
  values inherit the Dokploy connection defaults. Mandatory cgroups stay active;
  disk storage is Docker bind storage with no enforceable hard disk quota.
- `--mount PATH[:ro|:rw]` (repeatable, default `ro`): extra host directories to
  bind into the container at the same path. Every directory must already exist,
  stay inside the connection's `allowedRoots`, avoid forbidden system/Supervisor
  paths, and respect agent workspace isolation.
- `--sign-in HARNESS[:ro|:rw]` (repeatable): mount an installed harness's host
  sign-in directly (no copying, no secret body read):
  - `codex`: defaults to read-only `~/.codex/auth.json` (`CODEX_HOME=/pockymoe/state/codex`); pass `codex:rw` for writable `~/.codex` directory refresh.
  - `claude`: defaults to read-only `~/.claude/.credentials.json` (`CLAUDE_CONFIG_DIR=/pockymoe/state/claude`); pass `claude:rw` for writable `~/.claude` directory refresh.
  - `github` (`gh`): defaults to read-only `~/.config/gh` (`GH_CONFIG_DIR=/credentials/gh`); pass `github:rw` if legacy `config.yml` needs writes.
  - `gemini`, `grok`, `deepseek`, `opencode`: default to read-write config directories (`GEMINI_CLI_HOME`, `GROK_HOME`, `DSH_HOME`, `OPENCODE_HOME`) because those CLIs write session/state files into their home directory; pass `:ro` to force read-only.
  - `antigravity`: read-only `~/.gemini/antigravity-cli/antigravity-oauth-token` when file sign-in storage is enabled in Settings → Harnesses → Google Antigravity.
  - `cursor`, `copilot`: store credentials in the OS keyring/Keychain and are **unsupported** for directory sign-in mounts.
  - `ssh[:PATH]`: one private key from `~/.ssh`, read-only, for git over SSH (default `id_ed25519`, `id_ecdsa` or `id_rsa`; the key needs mode `600` and its `.pub` beside it). `~/.ssh/known_hosts` is mounted read-only too; new hosts are accepted once into the environment's own state. Keys with a passphrase are refused, and no SSH agent is forwarded. Anything running in the environment can read and copy the mounted key, so mount a dedicated deploy key.
- `--start`: start the container immediately after creating the record.

Environments provide file isolation (only mounted directories plus private state)
on their own per-environment Docker bridge network with ordinary open outbound
network access by default (DNS, HTTP/HTTPS, SSH, package registries). No egress
host allowlist is needed.

## Limits and security boundaries

- **Owner local Host threads only**: a thread running *inside* an isolated
  environment cannot create or control environments (no sandbox escape). Share
  recipients, guest turns, project members, and remote peers are always refused.
- **Allowed roots are owner-only**: if a `--mount` directory is outside
  `allowedRoots`, creation fails and you must ask the device owner to allow that
  directory in **Settings -> 隔离环境**. An agent cannot extend `allowedRoots`.
- **Forbidden paths**: `$HOME` itself, Supervisor state/DB/config, Docker/SSH
  sockets, `.ssh`, `.gnupg`, `.aws`, `.docker`, `.kube`, `.config`, and reserved
  container paths (`/pockymoe`, `/opt/pockymoe`, `/credentials`, `/tmp`, `/run`)
  are always forbidden.
- **Workspace isolation & budget**: extra mounts cannot cross into an
  agent-isolated workspace, and the device's running environment / CPU / memory
  budget is always enforced.
- **Own environment lifecycle only**: an agent thread may `start`, `stop`, and
  `destroy` only the environment it owns, never another thread's or a parent's
  inherited environment.
- **No secrets in CLI args**: never pass API keys, OAuth tokens, or credential
  file contents in flags, prompts, or output.

## Legacy migration requests

Older same-thread Host-to-container migration requests (`environment request
--spec FILE`, `requests`, `cancel ID`) remain supported when migrating an
already-running Host thread into a fresh container session after owner review.
