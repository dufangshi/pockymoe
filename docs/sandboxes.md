# Org sandboxes

Org sandboxes are not available yet. An org sandbox is a device that an org
owns and assigns to one person: a Dokploy container or a bare-metal machine.
The parts below exist on their own; nothing in the Web or the relay creates a
sandbox yet.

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
`~/.local/bin` is on `PATH`. The image has no pip. The Supervisor listens on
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
anything starts, so the Supervisor and its harnesses never see it. The sandbox
record is kept, unverified and without effect, in
`~/.remote-codex/sandbox-record.pending.json`; the Supervisor's sandbox mode
will verify and install it.

**Later boots.** The configuration exists, so nothing is bound again. A
changed relay address or device token in the environment is written to the
configuration. A different `POCKYMOE_ACCOUNT_KEY` is logged and ignored: the
bound account stays, and a new assignee needs a new state volume.

**Keeping the Supervisor running.** `container-run` stays the container's main
process and runs `device-run` with `POCKYMOE_MANAGED_SERVICE=container`. Each
start chooses the executable:

- the release that `native/current.json` on the state volume names, when it is
  complete and not older than the image's own executable;
- otherwise the image's executable and `/opt/pockymoe/web`.

So an image with a newer runtime wins over an older update, and an older image
never starts an older runtime on a state volume that a newer one has migrated.
If the Supervisor exits, the keeper starts it again after a backoff of 1 to
30 seconds, reset after a minute of running. When the container stops, it
stops the Supervisor and exits.

**Updates.** The assignee updates the runtime through Settings, the same
management Check/Update API as on any device. The `container` service kind
changes three things in the update worker:

- a container Supervisor can update even while it runs the image's baked
  executable, which is outside `native/releases`;
- the worker stops it by its process ID. While the update lock exists the
  keeper does not restart it;
- instead of starting a service, the worker writes
  `~/.remote-codex/container-supervisor.start`. The keeper starts the newly
  activated release at once and removes the request.

The worker then verifies health and the relay connection as usual. A
rollback asks for a start the same way. If no request comes within three
minutes of the stop, the keeper assumes the worker is gone and starts the
Supervisor itself. A container restart in the middle of an update starts at
once: no worker survives it. The update stays on the state volume, so
restarting or recreating the container keeps it. A new image changes only the
OS, the tools and the baked fallback.

**Test.** `containers/sandbox/test/run.sh` builds the image from a local
build (default `target/debug/pockymoe` and `apps/supervisor-web/dist`) and runs
it beside a stand-in relay that only accepts the device tunnel. It checks the
first-boot binding and strict mode, that the secret is not in the
Supervisor's environment, the read-only root, a management restart into a
release on the state volume (the container keeps running), that a recreated
container keeps the identity, binding, update and workspace, and that an older
installed release is not started. It needs Docker and the environment image.
It creates only `pockymoe-sbx-test-*` containers, volumes and an image, and
removes them at the end (`--keep` leaves them for inspection).
