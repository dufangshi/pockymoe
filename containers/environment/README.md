# Harness base image

This Linux x86_64 image provides Ubuntu 24.04, Git, Python 3, CA certificates,
Node and the Codex/Claude ACP adapters. It exposes `codex`, `codex-acp`, `claude`
and `claude-agent-acp` on `/usr/local/bin`. It contains no Supervisor executable,
database, CLI home, login or API credential. The build context is this directory;
`.dockerignore` admits only the build inputs.

## Fixed inputs

Versions were checked against publisher metadata on 2026-11-07.

| Input | Version or selection | Source |
| --- | --- | --- |
| Ubuntu | 24.04, amd64 manifest digest in Dockerfile | [Official image](https://hub.docker.com/_/ubuntu) |
| Ubuntu packages | Signed snapshot `20261101T000000Z`, including updates/security | [Snapshot service](https://snapshot.ubuntu.com/) |
| Node / npm | 24.22.2 / 11.19.1, amd64 image digest in Dockerfile | [Node release metadata](https://nodejs.org/dist/v24.22.2/SHASUMS256.txt), [official image recipe](https://github.com/nodejs/docker-node/blob/main/24/bookworm/Dockerfile) |
| Codex CLI | `@openai/codex` 0.167.0 | [npm metadata](https://registry.npmjs.org/@openai/codex/0.167.0) |
| Codex ACP | `@agentclientprotocol/codex-acp` 2.5.0 | [npm metadata](https://registry.npmjs.org/@agentclientprotocol/codex-acp/2.5.0) |
| Claude ACP | `@agentclientprotocol/claude-agent-acp` 0.101.0 | [npm metadata](https://registry.npmjs.org/@agentclientprotocol/claude-agent-acp/0.101.0) |
| Claude native CLI / SDK | SDK 0.3.318 and its Linux x64 glibc native package | [SDK metadata](https://registry.npmjs.org/@anthropic-ai/claude-agent-sdk/0.3.318), [native metadata](https://registry.npmjs.org/@anthropic-ai/claude-agent-sdk-linux-x64/0.3.318) |

`package-lock.json` fixes the complete npm dependency graph and SHA-512
integrities. Install with `npm ci`, including optional dependencies and published
install scripts. The image selects Linux/x64/glibc. Claude ACP requires Node 22
or newer; Node 24 satisfies it. The `claude` command uses the SDK's own native
CLI, avoiding a second large binary. The adapter resolves that same CLI from
the SDK's platform package ([source](https://github.com/agentclientprotocol/claude-agent-acp/blob/85aec26ef984a421fe8064ce43f60138a3372384/src/claude-cli.ts#L45)).

The official full Node stage supplies Node/npm and a CA bundle for the first
HTTPS apt request. Ubuntu then installs its own CA package from the fixed
snapshot. Historical Release expiry is disabled for this snapshot; archive
signature checks remain enabled. No current-mirror fallback is configured.
`verify-install.mjs` checks package versions, executable paths and native ELF
architecture without launching a harness or creating a CLI configuration.

## Build and runtime contract

Build on a dedicated test host when image construction is scheduled:

```sh
docker build --platform linux/amd64 \
  --tag pockymoe-environment-api:2026-11-07 containers/environment
```

It is the base of the [sandbox image](../sandbox/Dockerfile)
([docs](../../docs/sandboxes.md#sandbox-image-and-container-run)), which adds
the Pockymoe executable, its Web bundle, `openssh-client` and `sudo`; nothing
runs this image on its own. It defaults to UID/GID 1000, sets `HOME`,
`CODEX_HOME`, `CLAUDE_CONFIG_DIR` and the XDG directories under
`/pockymoe/state`, and sets `DISABLE_AUTOUPDATER=1` and
`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`. Ubuntu supplies glibc, OpenSSL 3
and the C++/atomic runtimes the Pockymoe executable needs.

Keep both native binaries and the adapters in the immutable image. Do not run
`npx` to download an adapter at runtime. The image contains gh and a
`codex-subscription` launcher that pins ChatGPT/file/openai startup; it contains
no login material. Do not add provider keys, Docker sockets or CLI homes to it.

## Rebuild

Keep the base manifests, snapshot timestamp, Node/npm versions and npm lock in
one reviewed change. Resolve each new image tag to its Linux amd64 manifest,
review publisher release notes and update `package.json` with exact versions.
With the selected Node/npm installed, regenerate only dependency metadata using
empty configuration files:

```sh
cd containers/environment
harness_config_dir="$(mktemp -d)"
touch "$harness_config_dir/user.npmrc" "$harness_config_dir/global.npmrc"
npm install --package-lock-only --ignore-scripts --no-audit --no-fund \
  --registry=https://registry.npmjs.org \
  --userconfig="$harness_config_dir/user.npmrc" \
  --globalconfig="$harness_config_dir/global.npmrc"
rm -rf "$harness_config_dir"
```

Use an approved build host to build and run acceptance afterward. Preserve the
selected inputs in an artifact archive if rebuilding beyond Ubuntu Snapshot's
published retention period is required.
