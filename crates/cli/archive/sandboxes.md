# Persistent sandboxes

`pockymoe sandbox` (aliases `pockymoe env`, `pockymoe environment`) creates and
controls persistent Linux sandboxes on this device's Dokploy. A sandbox is its
own container (`restart: unless-stopped`, fixed name `pmsbx-<id>`) running its
own Pockymoe, with two named volumes: `state` (its home: device identity,
harness sign-ins, installed tools) and `work` (repositories). Restarting or
updating this Supervisor never stops, restarts or rebuilds a sandbox. A sandbox
does not run this thread's work: it is a separate computer.

## Quick workflow

1. See the Dokploy connections, the budget and the sign-ins you could mount:
   `pockymoe sandbox connections`
2. Create one. Every flag is optional:
   `pockymoe sandbox create --start`
   or, for example:
   `pockymoe sandbox create --name dev-box --size medium --allow-tun --mount /home/me/dev/app:rw --sign-in codex --start`
3. Look at it and control it:
   - `pockymoe sandbox list`, `pockymoe sandbox status [ID]`, `pockymoe sandbox show ID`
   - `pockymoe sandbox start ID`, `pockymoe sandbox stop ID` (volumes stay)
   - `pockymoe sandbox rebuild ID [--image IMAGE]`: a new container on the same
     volumes; only when asked, it stops everything running inside
   - `pockymoe sandbox delete ID`: removes the container **and both volumes**

The sandbox appears at once in Settings → Persistent sandboxes.

## Options

- `--size small|medium|large` (2 CPU / 4 GiB, 4 / 8, 8 / 16; capped by the
  connection), or `--cpu CORES --memory GIB [--pids N] [--nofile N]`.
- `--profile standard` (default): the processes run as UID 1000 and may use
  `sudo` without a password inside the container (`sudo apt install …`); the
  container filesystem is writable, so installed packages survive restarts but
  not a rebuild. Never `--privileged`, no Docker socket.
- `--profile locked`: read-only root filesystem and `no-new-privileges`; `sudo`
  does not work.
- `--allow-tun` (standard only): adds `NET_ADMIN` and `/dev/net/tun` so
  Tailscale or WireGuard run inside the sandbox.
- `--mount PATH[:ro|:rw]` (repeatable, default `ro`): a host directory, mounted
  at the same path. It must exist and lie inside the connection's
  `allowedRoots`; only the owner can add a root (Settings → Persistent
  sandboxes). Local Dokploy only.
- `--sign-in HARNESS[:ro|:rw]` (repeatable): mounts this device's sign-in of
  `codex`, `claude`, `github`, `gemini`, `grok`, `deepseek`, `opencode` or
  `antigravity` and sets the matching variable (`CODEX_HOME`,
  `CLAUDE_CONFIG_DIR`, `GH_CONFIG_DIR`, …). Codex, Claude and GitHub default to
  read-only, the others to read-write. Keyring sign-ins (Cursor, Copilot) cannot
  be mounted. Local Dokploy only.
- `--sign-in ssh[:PATH]`: one SSH key from `~/.ssh` (default `id_ed25519`,
  `id_ecdsa` or `id_rsa`; mode `600`, `.pub` beside it), read-only, used by Git
  through `GIT_SSH_COMMAND`. Anything running in the sandbox can read and copy
  the key, so mount a dedicated deploy key. Keys with a passphrase are refused.
- Relay: to make the sandbox a device of an account, take the command that
  Devices → Add device shows in that account and pass its values:
  `--relay-url URL --web-origin URL --account-key KEY`, with the token and the
  enrolment secret in `POCKYMOE_SANDBOX_RELAY_TOKEN` and
  `POCKYMOE_SANDBOX_ENROLL_SECRET`. Without them the sandbox runs in Dokploy
  only.

## Rules

- Only the device owner's own threads on this device, or this computer's CLI
  credential, may manage sandboxes. Shared threads, guest turns, project-member
  workspaces, remote peers and processes inside a sandbox are refused.
- Org sandboxes (created by an org admin) appear in `list`, but `start`, `stop`,
  `rebuild` and `delete` refuse them: their lifecycle follows the org's records.
- Never put tokens, keys or credential contents in flags, prompts or output.
- Forbidden mounts, for everyone: `$HOME` itself, the Supervisor's own data,
  `.ssh`, `.gnupg`, `.aws`, `.docker`, `.kube`, `.config`, Docker sockets and
  system directories.
