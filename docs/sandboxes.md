# Org sandboxes

An org sandbox is a device owned by an org and assigned to one person. When it
runs on Dokploy, an org admin's always-on device, the provisioner, holds the
Dokploy connection and manages its container.

Sandboxes are not available in the product yet. Only the parts below exist:
the provisioner's Dokploy provider and the image its containers run. There is
no Relay, HTTP or Web interface for them.

## Dokploy provider

`SandboxManager` (`crates/runtime/src/sandbox.rs`) manages sandbox resources on
Dokploy v0.30.6 for the provisioner. It is a library: callers authorize every
request. It shares the Dokploy client, the connection store and the limit
validators with [execution environments](environments.md), but none of their
fencing, same-storage checks or local Docker inspection, because the container
may run on a remote Dokploy server.

**Connection.** A sandbox needs a Dokploy connection with the `sandboxes`
purpose. Its optional `dokployServerId` selects a Dokploy remote server; without
it the sandbox runs on the Dokploy host. While a connection owns sandboxes, its
base URL, Dokploy environment and server cannot change, and the `sandboxes`
purpose cannot be removed.

**Records.** Sandbox records live in the environments sidecar
`<database>.environments/resources.json` under `sandboxes`, with the same
process lock and atomic replacement as environments. Each sandbox has its own
operation lock, so a long deploy blocks neither environments nor other
sandboxes; the budget, the connection purpose and the sandbox identity are
checked inside the atomic write that depends on them. They keep
the relay device token, the deployment settings and the escrowed enrolment
secret. Responses (`SandboxResourceDto`) contain none of them. Errors redact the
Dokploy key, the device token and the secret.

**Names.** Every resource name derives from the sandbox ID (lowercase letters,
digits and `-`, up to 36 characters):

| Resource | Name |
| --- | --- |
| Dokploy Compose (`name`; Dokploy suffixes `appName`) | `pmsbx-<id>` |
| Container | `pmsbx-<id>` |
| State volume, mounted at `/pockymoe/state` (`HOME`) | `pmsbx-<id>-state` |
| Work volume, mounted at `/pockymoe/workspace` | `pmsbx-<id>-work` |
| Bridge network | `pmsbx-<id>-net` |

Start finds an existing resource by exact name with `environment.one` and
verifies it with `compose.one`: name, Dokploy environment, server, raw Compose
type and the pinned `appName`. Another provisioner with a connection to the
same Dokploy environment therefore adopts the resources and volumes instead of
creating new ones. A create whose response was lost is recovered the same way.
While no resource is visible, it refuses to create a duplicate.

**Compose.** One `supervisor` service:

- user `1000:1000`, `init`, all capabilities dropped, `no-new-privileges`, a
  read-only root and a 1 GiB tmpfs `/tmp` (mode `1777`), the only writable
  path besides the volumes;
- `restart: unless-stopped`, so running sandboxes do not depend on the
  provisioner;
- mandatory CPU, memory (equal swap), PID and open-file limits;
- the two named volumes and its own bridge network with outbound access. The
  service is detached from the Dokploy network, so it cannot reach Traefik or
  other apps there;
- no published ports, Docker socket or host bind mounts. The Supervisor listens
  on `127.0.0.1:8787` inside the container.

Its environment follows the image's `pockymoe container-run` contract:
`POCKYMOE_RELAY_SERVER_URL`, `POCKYMOE_RELAY_AGENT_TOKEN`, `POCKYMOE_ACCOUNT_KEY`
(the assignee's public key) and, while escrowed, `POCKYMOE_ENROLL_SECRET`; the
optional `POCKYMOE_WEB_ORIGIN`; `POCKYMOE_WORKSPACE_ROOT`; and
`POCKYMOE_SANDBOX_RECORD` (base64url JSON). `HOME` and `POCKYMOE_HOST=127.0.0.1`
repeat the image's values. The relay URL and Web origin must be origins over
TLS, or plain HTTP to loopback. Values are written literally into the Compose file
(`$` is escaped); Dokploy's own env file is not used. Dokploy stores the file,
which is acceptable because Dokploy access is local authority over the sandbox.

**Image.** The default is `ghcr.io/dufangshi/pockymoe-sandbox:<runtime version>`.
A create or rebuild request can name another image, and
`SandboxManager::with_default_image` changes the default. An image needs an
explicit tag other than `latest`, or a digest.

**Limits and budget.** A sandbox has a size or explicit limits:

| Size | CPU | Memory | PIDs | Open files |
| --- | --- | --- | --- | --- |
| `small` (default) | 2 | 4 GiB | 4096 | 65536 |
| `medium` | 4 | 8 GiB | 4096 | 65536 |
| `large` | 8 | 16 GiB | 4096 | 65536 |

The connection's `cpuLimit` and `memoryLimitBytes` cap them. The provisioner
has its own budget (`maxRunning`, `maxCpu`, `maxMemoryBytes`; default 4, 16 and
32 GiB), separate from environments' host reserves. A running sandbox counts
against it, and so does one whose last operation failed while a Dokploy
resource exists. Named volumes have no disk quota (`diskQuotaSupported: false`).

**Lifecycle.** Each step waits until Dokploy's deployment queue for the
resource is empty and `composeStatus` is `done`; `error` fails the step.

| Operation | Dokploy |
| --- | --- |
| Create | Nothing; records a stopped sandbox and escrows a new 32-byte enrolment secret (base64url) |
| Start | Create or adopt, `compose.update` (spec, no command), `compose.deploy` |
| Stop | Clear queued jobs, re-apply the spec, fixed `compose -p <appName> -f docker-compose.yml stop` |
| Rebuild | Fixed `down --remove-orphans`, optionally a new image, then Start. Volumes stay |
| Reassign | `down`, fixed `volume rm -f pmsbx-<id>-state` (and `-work` unless `keepWork`), new token, key, record and secret, then Start |
| Delete | `down`, `volume rm -f` of both volumes, `compose.delete` with `deleteVolumes: true`. The record stays as `deleted` without secrets |

Fixed commands run through Dokploy's deployment runner on the resource's
server; no caller command is accepted. A Supervisor restart during an operation
turns the sandbox into `error`, keeps its capacity reserved and keeps the
escrowed secret; starting, stopping or deleting it again reconciles it.

**Enrolment escrow.** `enrollment_secret` returns the escrowed secret for the
caller to release to the assignee only. `mark_enrolled` drops it and removes
`POCKYMOE_ENROLL_SECRET` from the Dokploy spec with `compose.update`, without
redeploying the running container.

## Sandbox image and `container-run`

`containers/sandbox/` builds the container a sandbox runs in. It extends the
[environment image](../containers/environment/README.md) (same pinned Ubuntu,
Node, git, gh and harnesses) with `openssh-client`, the runtime executable at
`/opt/pockymoe/bin/pockymoe` and its Web bundle at `/opt/pockymoe/web`. The
image tag is the runtime version. Its entrypoint is `pockymoe container-run`.

```sh
docker build --platform linux/amd64 -t pockymoe-environment-api:2026-11-07 containers/environment
containers/sandbox/build.sh --binary remote-codex-linux-x64-gnu \
  --web remote-codex-web.zip --tag pockymoe-sandbox:VERSION
```

`build.sh` takes a Linux x64 executable and the Web bundle (directory or the
release's `remote-codex-web.zip`). The release workflow can publish
`ghcr.io/dufangshi/pockymoe-sandbox:VERSION`; see
[GitHub runtime releases](github-runtime.md#sandbox-image).

**Running it.** The container runs as user 1000 with an init (`init: true`,
or `docker run --init`), all capabilities dropped, `no-new-privileges`, a
read-only root with a writable tmpfs `/tmp` (an extra `/run` tmpfs is
harmless but not needed), no published ports, no Docker
socket and no host bind mounts. It needs two named volumes:

| Volume | Path | Holds |
| --- | --- | --- |
| `state` | `/pockymoe/state` (`HOME`) | device configuration and database, identity key, harness logins, gh config, `~/.ssh`, and releases installed by updates |
| `work` | `/pockymoe/workspace` (`POCKYMOE_WORKSPACE_ROOT`) | repositories |

Nothing else is writable, and nothing else needs to be.
The image sets `HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `XDG_CONFIG_HOME` and
`XDG_CACHE_HOME` under `/pockymoe/state`, and `NPM_CONFIG_PREFIX` to
`/pockymoe/state/.local`, so `npm install -g`, gh logins, managed harness
installs and updated releases all land on the state volume;
`~/.local/bin` is last on `PATH`, after the system directories. The image has no pip, and no setuid or setgid programs. The Supervisor listens on
`127.0.0.1:8787` inside the container and reaches users only through the
relay.

**First boot.** When the state volume has no device configuration,
`container-run` reads these environment variables:

| Variable | |
| --- | --- |
| `POCKYMOE_RELAY_SERVER_URL` | required; the relay origin (`https://` or `wss://`; plain HTTP only on loopback) |
| `POCKYMOE_RELAY_AGENT_TOKEN` | required; the device token |
| `POCKYMOE_ACCOUNT_KEY` | required; the assignee's account public key |
| `POCKYMOE_ENROLL_SECRET` | required; the enrolment secret (32 bytes, base64url) |
| `POCKYMOE_WEB_ORIGIN` | optional; the trusted Web origin for enrolment |
| `POCKYMOE_WORKSPACE_ROOT` | optional; defaults to `/pockymoe/workspace` |
| `POCKYMOE_SANDBOX_RECORD` | optional; base64url JSON of the admin-signed sandbox record |

It binds the database to the account key with the secret, as `pockymoe bind
--account-key` does, so strict mode is on before the first relay connection.
The device then refuses all work until the assignee's browser enrols it with
the same secret ([account key trust](account-key-trust.md)). Only after the
binding does it write the device configuration
(`~/.remote-codex/relay-supervisor.json`, with a random local login). An
interrupted first boot therefore runs again, and binding the same key again
changes nothing. The secret is removed from the process environment before
anything starts and is never passed to a child, so the Supervisor, its
harnesses and the update worker do not have it. The original process
environment of the keeper and of the container's init (`/proc/<pid>/environ`)
still holds it, readable by every process of the sandbox user, until the
provisioner removes it from the Compose spec after enrolment and the container
is recreated. The sandbox
record is kept, unverified and without effect, in
`~/.remote-codex/sandbox-record.pending.json`; the Supervisor's sandbox mode
will verify and install it.

**Every start.** Before each start of the Supervisor, the keeper resolves the
database exactly as `device-run --config` will and requires it to be bound
and in strict mode, and, when `POCKYMOE_ACCOUNT_KEY` is set, bound to that
key. Otherwise it exits with an error and starts nothing: later boots never
bind from the environment, and a new assignee needs a new state volume. A
changed relay address or device token in the environment is written to the
configuration.

**Keeping the Supervisor running.** `container-run` stays the container's main
process and runs `device-run` with `POCKYMOE_MANAGED_SERVICE=container`. Each
start chooses the executable:

- the release that `native/current.json` on the state volume names, when it is
  complete and not older than the image's own executable;
- otherwise the image's executable and `/opt/pockymoe/web`.

So an image with a newer runtime wins over an older update, and an older image
never starts an older runtime on a state volume that a newer one has migrated.
The version check only prevents downgrades: `current.json` is on the state
volume, which the sandbox's own processes can write, so it is not a security
boundary. `POCKYMOE_SANDBOX_FORCE_IMAGE_RUNTIME=1` in the container
environment makes the keeper ignore it and always run the image's executable;
Update is then off, and a rebuild with a newer image is the way to update. If
an installed release cannot be started, the keeper starts the image's
executable for that start.
If the Supervisor exits, the keeper starts it again after a backoff of 1 to
30 seconds, reset after a minute of running. When the container stops, it
stops the Supervisor and exits. Without an init the keeper is PID 1 and reaps
orphaned processes itself.

**Updates.** The assignee updates the runtime through Settings, the same
management Check/Update API as on any device. The `container` service kind
changes four things in the update worker:

- a container Supervisor can update even while it runs the image's baked
  executable, which is outside `native/releases`;
- the worker stops it by its process ID. While the update lock exists the
  keeper does not restart it;
- instead of starting a service, the worker writes
  `~/.remote-codex/container-supervisor.start`. The keeper starts the newly
  activated release at once and removes the request;
- Restart restarts whatever the keeper runs, including the image's
  executable, without activating a release.

The worker then verifies health and the relay connection as usual. A
rollback asks for a start the same way. If no request comes within three
minutes of the stop, the keeper assumes the worker is gone and starts the
Supervisor itself. A container restart in the middle of an update starts at
once: no worker survives it. The update stays on the state volume, so
restarting or recreating the container keeps it. A new image changes only the
OS, the tools and the baked fallback.

**Test.** `containers/sandbox/test/run.sh` builds the image from a local
build (default `target/debug/pockymoe` and `apps/supervisor-web/dist`) and runs
it beside a stand-in relay that only accepts the device tunnel. It runs the container
as the Compose does (user 1000, init, read-only root, tmpfs `/tmp`, all
capabilities dropped) and checks the first-boot binding and strict mode, that
the secret is not in the Supervisor's environment, the writable paths, a
management Restart of the image's executable and one into a release on the
state volume (the container keeps running), that a recreated container keeps
the identity, binding, update and workspace, that an older or unstartable
release is not used, the override, and that state bound to another account
key stops the container. It needs Docker and the environment image.
It creates only `pockymoe-sbx-test-*` containers, volumes and an image, and
removes them at the end (`--keep` leaves them for inspection).
