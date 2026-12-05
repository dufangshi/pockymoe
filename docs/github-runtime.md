# Native installation and GitHub runtime releases

GitHub Releases in `dufangshi/pockymoe` are the authoritative runtime versions.
Pockymoe no longer publishes runtime/npm packages. npm remains a possible
installation mechanism for third-party Agent/ACP dependencies, not for this runtime.

## Install and migrate

Copy the device's setup command from the Devices page. SH (macOS/Linux) or PowerShell
(Windows x64) resolves `releases/latest/download/runtime-version.txt`, downloads the
matching versioned Rust executable, verifies SHA256 and its `version`, then runs native
`setup`. When that release has no Windows build ([Windows builds](#windows-builds)),
PowerShell installs the newest release that has one instead, verified the same way.
Native setup downloads and verifies the same release's Web bundle. Linux
requires glibc 2.28 or newer; supported targets are Linux x64/ARM64, Apple Silicon,
and Windows x64. Downloads report progress; failures identify the failed stage.
Without relay arguments the same scripts run `setup --local`
([local mode](local-mode.md)), which keeps `~/.remote-codex/local-supervisor.json`
and its own service next to any relay device.

The native installer preserves `~/.remote-codex/relay-supervisor.json`, its database,
credentials and transport identity. An unrelated occupied port or mismatched device
configuration is rejected before installation; it never replaces another device's
configuration. Reusing an enrollment code requires the saved enrollment receipt.
Legacy database URLs only recover to the original SQLite file when its database and
transport identity both exist; ambiguous or relative paths require repair.

Devices still on npm (0.12.74 or older) only check the npm registry. Version 0.12.77
is also published as the final `remote-codex` npm package (`npm-final-release.yml`,
`scripts/prepare-npm-bridge.py`): its retired launcher runs the GitHub executable of
the same version. After the device installs it through Settings → Update, Settings
shows Update once more; that schedules the native worker, which installs the GitHub
release and moves the service to it. Windows Device Manager devices from before 0.2.0 keep their legacy bootstrap until
explicit migration; Manager 0.2.0 uses native setup and the same management APIs. No later npm
releases are published.

Alternatively, rerun the same setup command once for an existing npm device. The verified native
runtime stages itself, installs a small compatibility bridge beside the old writable
npm launcher, and invokes the existing management Update API. That API journals and
pauses active turns before the independent native worker restarts the service. The
old helper is backed up. Read-only/unrecognized legacy helpers fail before shutdown;
those require explicit service recovery instead of silently stopping the device.
The old npm package is not removed automatically. On Unix the native CLI is available
at `~/.local/bin/pockymoe` and `~/.local/bin/remote-codex` when those paths are free; restart your shell or use its
absolute path if an older npm CLI still wins PATH. Managed agents always receive the
running native executable's directory on PATH.

Native setup uses systemd user services or launchd where available. Other Linux
hosts use a detached session; Windows uses an independent WMI-created process.
Detached installations require a process owner to restart them after reboot.
Windows Device Manager 0.2.0 supplies tray/sign-in startup and resolves
`native/current.json` on each launch. Its Check/Update controls use native management
APIs. See [Windows Device Manager](windows-device-manager.md) for installation,
legacy migration and its independent release boundary.

## Update contract

Web Settings uses the same device-scoped management API. Check reads the stable
GitHub version (`githubLatestVersion`) and reports as `latestVersion` the newest
release with this device's build, which differs only on Windows
([Windows builds](#windows-builds)); Update copies a Rust worker outside the running Supervisor, stages
and verifies the native/Web release, drains active turns, verifies ownership of the
old PID/service, switches the versioned installation, and verifies HTTP health plus
Relay reconnection. Durable recovery markers resume only turns interrupted by this
maintenance operation. Queued user input and user-stopped threads retain their behavior.

State lives under `~/.local/share/remote-codex/native/`; per-device protected update
journals/logs live beside its SQLite database under `updates/`. No sudo or npm prefix
mutation is used after migration. Download/verification failure leaves the old runtime
intact. Once the new binary has been launched, it is retained on failure because it
may have migrated SQLite; automatically starting an older binary could corrupt recovery.

Node is checked/prepared only when a user installs an Agent or ACP adapter that needs
it. The private Agent Node runtime is checksum-verified from nodejs.org, and does not
modify the user's global Node/npm. ACP adapters install into a fresh versioned prefix
and activate only after their executable is verified, avoiding npm ENOTEMPTY leftovers.

## Disk cleanup

Each update installs a full release and copies a worker executable, so without
cleanup a device keeps every version it ever ran. A Supervisor started from an
installed release (`native/releases/<version>/`) cleans up 5 minutes after it
starts, which is after the update worker has verified it, and then once a day.
A source build or an npm-launched executable never cleans. The run is skipped
while an update job is scheduled, preparing, installing, restarting, verifying or
awaiting host-managed verification (`recoveryDeferred`), or while the update lock
exists, and tried again 5 minutes later. It runs on a blocking thread and logs
failures without failing anything.

| Location | Kept | Removed |
| --- | --- | --- |
| `native/releases/` | the `current.json` version and the `current` link's target, the newest version below it (the rollback target), every newer version, the release of the running executable, the job's `targetVersion`/`runningVersion`, any release a systemd or launchd definition (relay or local) names, any release a running process of this user runs from or names, and names that are not versions | older versions; `stage-*` directories (interrupted installs) after 24 hours. Without a readable `current.json` nothing is removed. |
| `updates/supervisor-<uuid>/` beside the database | the directory of the last job's log, and anything changed in the last 24 hours | finished staging directories (worker executable, log) |
| `updates/supervisor-XXXXXX/` (six letters and digits) beside the database | anything changed in the last 24 hours, and any a running process names | staging directories of the retired npm launcher's updater (`worker.mjs`, its log, the previous package). Without a readable process table nothing is removed. |
| `~/.remote-codex/bin/<version>/` | the newest version, versions changed in the last 7 days, and any a running process uses | older binaries of the retired npm launcher. Nothing in the native runtime reads this directory; that launcher downloads a missing binary again. A different `REMOTE_CODEX_NATIVE_CACHE_DIR` is never touched. |
| ACP adapter installations | see [managed ACP adapters](managed-acp-adapters.md#installations-and-cleanup) | |

Every removal is confined: it must be a real directory directly inside the
expected parent (symlinks, files and other paths are refused), and it is renamed
to a `.trash-<uuid>` sibling before it is deleted. Deletion never follows symlinks.
A trash directory that could not be fully deleted is removed on the next run.
Windows refuses to rename a directory whose executable is running, so a release
or worker in use there stays untouched; the running ones are kept anyway.

## Publish

Push the shared UI and pin it in `thread-ui.sha`, describe the change in a
`changes/<name>.md` fragment, run the relevant checks, then:

```sh
python3 scripts/ship.py check                # preflight only
python3 scripts/ship.py release              # version, notes, merge, release, verification
python3 scripts/ship.py release --windows    # the same, with a Windows build (owner's request)
```

`ship.py` picks the next free version, writes it and the release notes, merges
through a pull request, dispatches `runtime-release.yml` on the merge commit
and follows it; the release deploys the relay first when relay code changed
([CI](ci.md)). Do not bump historical npm manifests or Device Manager. The
workflow can still be dispatched by hand:

```sh
gh workflow run runtime-release.yml --ref main \
  -f channel=latest -f relay=auto -f thread_ui_sha=FULL_PUBLISHED_UI_SHA [-f windows=true]
```

The release workflow tests the workspace as its release gate, builds the native
platforms (Linux x64 and ARM64, Apple Silicon, and Windows x64 when asked) and the
pinned Web concurrently, then assembles all assets. It rejects a
candidate missing already-published runtime ancestry. Every version is immutable;
existing assets may only be verified, never overwritten with another build. `dry-run`
assembles artifacts without publishing. Verify the resulting version, the native
assets of the release's platforms, Web ZIP, `setup.sh`/`setup.ps1`, version file and SHA256SUMS. Then make sure `thread-ui.sha` on `main`
holds the same full shared UI SHA. The public Web UI and its `setup.sh`/`setup.ps1`
are a static GitHub Pages site that `pages-deploy.yml` builds from `main` whenever the
Web, the setup scripts or `thread-ui.sha` change. The setup scripts install the latest
published release, so a script change that needs a new runtime option fails on the
public site until that release is published. Each release also carries the
`setup.sh`/`setup.ps1` it was built with, so the README's
`releases/latest/download/setup.sh` always matches the latest runtime and needs
no Web origin. `relay-deploy.yml` deploys only the
API-only relay; dispatch it from `main` when the relay changed.

### Windows builds

A runtime release builds Windows x64 only when the owner asks for it
(`ship.py release --windows`, or the workflow input `windows=true`): the Windows build
takes far longer than the others and few devices run Windows. Without it the release
carries every other platform and no Windows asset, and its notes say so. Windows
devices then stay on the newest release that has a Windows build, even if it is
older or broken by later changes elsewhere; that is accepted. A published version
never gains a Windows asset later: to bring Windows up to date, release a new version
with `--windows` (and `--force` if nothing device-side changed since the last one).

- **Check/Update.** A device needs only its own platform's asset and the Web ZIP in a
  release's `SHA256SUMS`. When GitHub latest has no build for it, the Supervisor lists
  releases through the unauthenticated GitHub API (20 per page, up to 5 pages, the
  result remembered per latest version) and offers the newest one with its build if
  that is newer than the running version. Otherwise it reports the running version as
  `latestVersion`, so the device is up to date, and `reason` names the latest version
  without a Windows build. A refused listing (GitHub's hourly limit) fails Check with
  that explanation; nothing is installed.
- **`setup.ps1`** does the same before downloading, and keeps the checksum and
  version verification.
- **Windows Device Manager** (released separately) still reads
  `releases/latest/download/runtime-version.txt` and downloads that version's Windows
  asset, so connecting a new device or the offline migration of an old one fails
  while the latest release has no Windows build. Use the PowerShell setup command
  until a Manager release handles it. Its Check/Update uses the device's management
  API and is not affected. `windows-manager-release.yml` validates the Manager
  against the newest release with a Windows build.
- **Transition.** Up to 0.14.27 the updater refused any release without every
  platform's asset. The first release with this change (`FIRST_WINDOWS_OPTIONAL` in
  `scripts/ship.py`, 0.14.28) must therefore include Windows: `ship.py` requires
  `--windows` while the published latest is older, and before skipping Windows it
  checks that this version's tag really has the change. A device still on 0.14.27
  or older fails to update while the latest release has no Windows build. It updates
  again once a release with a Windows build is the latest; a Linux or macOS device
  can also rerun its setup command.

The runtime release is marked GitHub latest. Independent Device Manager/tool releases
must use `--latest=false` so they cannot replace the runtime's latest download alias.
If GitHub cannot be reached, Check/Update reports the error and preserves the installed
runtime; npm and unverified mirrors are never silent fallbacks.

Windows detached launchers keep PowerShell preflight errors strict, then allow
native stderr during execution and propagate the native exit code. Windows
PowerShell 5.1 otherwise treats ordinary tracing output as a terminating error.
Maintenance stops the already-drained headless Supervisor by its validated PID
with `taskkill /F`; a console-close request cannot stop a windowless process.

## Sandbox image

After the release job, the optional `sandbox-image` job builds
`ghcr.io/dufangshi/pockymoe-sandbox:VERSION` (linux/amd64) for
[org sandboxes](sandboxes.md#sandbox-image-and-container-run). It runs only
for `channel=latest` and only when the repository variable
`POCKYMOE_PUBLISH_SANDBOX_IMAGE` is `true`. It calls the reusable
`sandbox-image.yml` workflow, which downloads the published release's
`remote-codex-linux-x64-gnu` and `remote-codex-web.zip`, checks them against
its `SHA256SUMS`, builds the environment image and then the sandbox image with
`containers/sandbox/build.sh`, and pushes it with the workflow's token. A tag
that already exists is never replaced, like release assets: it pushes only
when the registry answers that the tag does not exist, and fails on any other
answer. It starts after the release is published, so a failure cannot change
the release. To publish the image of an existing release, dispatch
`sandbox-image.yml` with its version.

The package must be public so a provisioner's Dokploy can pull it without
registry credentials.

A sandbox container updates like any device, through the management
Update API, into `native/` on its state volume. Its keeper
(`pockymoe container-run`) restarts the Supervisor into the new release without
redeploying the container ([details](sandboxes.md#sandbox-image-and-container-run)).

## Portable release addresses

The runtime release contains no built-in production Relay or Web address.
`setup.sh` and `setup.ps1` fetch assets from GitHub; without connection arguments
an install is local, and relay mode requires an explicit Relay address and setup
code/device token. The Rust runtime reads connection settings at runtime.

`runtime-release.yml` builds Web assets with `POCKYMOE_RUNTIME_RELEASE=1` and an
empty `VITE_POCKYMOE_RELAY_ORIGIN`. The Vite release flag also overrides local
`.env` values, so the portable bundle uses its own origin instead of inheriting
a hosted deployment. A self-hosted separate-origin Web build may explicitly set
`VITE_POCKYMOE_RELAY_ORIGIN=https://relay.example.com`; this is deployment
configuration, not a default in published runtime assets.

Our Pages deployment deliberately keeps its own configured origin. Repository
secrets used by the deployment workflows are:

| Secret | Purpose | Example |
| --- | --- | --- |
| `POCKYMOE_RELAY_ORIGIN` | Existing Relay HTTPS origin, also fed into the Pages Web build | `https://relay.example.com` |
| `POCKYMOE_WEB_DOMAIN` | Pages CNAME, asset carry-forward host, and Relay redirect/preflight target | `app.example.com` |
| `POCKYMOE_LEGACY_RELAY_ORIGIN` | Former Relay origin whose isolation the deployment checks | `https://legacy-relay.example.com` |
| `POCKYMOE_PORT_PREVIEW_BASE_URL` | Optional: the Relay's preview base; the Pages Web CSP then frames its subdomains ([framing](port-previews.md#framing-and-embedding)) | `https://example.com` |

Relay deployment also requires the following repository secrets (available to
its `relay-rust-canary` job):

| Secret | Purpose |
| --- | --- |
| `POCKYMOE_RELAY_SSH_FINGERPRINT` | Expected SSH server `SHA256:…` fingerprint for all SSH/SCP actions |
| `POCKYMOE_RELAY_HOSTNAME` | Expected remote `hostname` checked before modifying the service |
| `REMOTE_CODEX_RELAY_DEPLOY_HOST` | SSH transport host |
| `REMOTE_CODEX_RELAY_DEPLOY_USER` | SSH login user |
| `REMOTE_CODEX_RELAY_DEPLOY_PASSWORD` | SSH authentication password |
| `REMOTE_CODEX_RELAY_DEPLOY_PORT` | SSH transport port |

`--mask --relay-host` validates these as well as the three origins before the
first network boundary check; missing values stop deployment. The fingerprint
and host identity are not stored in workflow source. Raw and derived fingerprint
values and hostnames are masked. Existing secret names keep their compatibility
spelling. Pages requires only the three address secrets, not the six SSH secrets.

The owner-confirmed deployment path is client → Cloudflare → host proxy/tunnel
→ Relay. The deploy archive includes checksum-verified audit and environment
helpers. Before replacing the service it captures NPM's active `nginx -T` output
privately, resolves generated includes and NPM upstream variables, and checks
that `CF-Connecting-IP` is passed unchanged. A dropped/substituted header, an
unresolved include, an invalid upstream or conditional forwarding fails with a
fixed category, such as `proxy-header-not-forwarded` or `include-unresolved`.
Public logs never include configuration, socket values, hosts or raw exception
messages. Unsupported syntax has its own fixed category instead of a blanket
network/configuration failure. Both scripts have fixed-code fallback errors.

**NPM Docker networking is measured, not guessed.** Configuration audit may
resolve a Docker host/gateway alias rather than a loopback literal. Its private
upstream plan feeds `configure-relay-proxy.py`, which reads only container running
state/network metadata (not container environment). It opens a short-lived TCP
connection from the running NPM container to each resolved Relay upstream without
sending HTTP data. The host's established socket table must show that connection
at the Relay listener. That observed source is the peer the Relay actually sees;
a bridge gateway is not assumed to be the source. Host-network observations are
checked against the client's reported source; bridge observations must belong to
that container's exact network addresses/gateways. Only those exact observed peers
are used, never a whole subnet. A private 0600 evidence file retains the observed
peers for the operator even if existing trust is rejected; public logs show only
the failure category. An unobserved connection or an existing trust
setting that excludes the observed peer fails closed (`peer-not-observed` or
`peer-not-trusted`). A failed container inspect/connect has its own category.

After successful observation, the helper privately backs up the original
environment (0700 parent, 0600 file), then independently appends a missing trust
setting containing the observed peers and the missing explicit visitor-header
setting. Existing canonical or legacy values remain untouched and are validated.
Repeated calls neither duplicate entries nor overwrite the original backup.
The later database backup preserves it; rollback restores it before restarting
the old binary. No manual edit is needed when these settings are absent. Trust
that became stale after a container network change is deliberately not silently
widened: the operator gets `peer-not-trusted` and must review it.

The explicit CDN mode does **not** depend on a public health/DNS probe or a
Cloudflare range download. Cloudflare topology is already an operator-confirmed
input, and those network calls cannot prove origin isolation. They no longer
block a deploy merely because an inside-host request is denied or unavailable.
The audit emits `WARN: origin-isolation-unverified` instead. Direct-origin access
restrictions/firewalls/tunnel authenticity must be maintained outside this
preflight. This warning downgrades only that unverifiable property: actual header
forwarding, loaded includes, upstream connectivity and peer trust remain gates.

The TCP peer observation establishes the container-to-Relay path, not the entire
public request path. It does not prove a public bypass is impossible or that the
CDN's visitor value is authentic. If bypassing Cloudflare through a trusted inner
proxy is possible, an attacker can forge the apparent IP and evade or exhaust an
IP bucket. Anonymous per-provider/global quotas, the pending-row cap and account/
login protections still hold. No live origin/firewall/tunnel restriction was
queried or verified while developing this change. Self-hosted runtime header/
forwarding defaults are unchanged.

See [mobile sign-in](mobile-host.md) for client IP resolution, anonymous/provider
limits, consent and remaining scheme risks.

Origins must have no trailing slash, path, query, credentials or port; the Web
hostname is lowercase. Set all three secrets to the corresponding current
hosts before using `pages-deploy.yml` or `relay-deploy.yml`. The preflight refuses
missing or malformed settings (both workflows require all three). The Relay
workflow passes its secrets into the SSH steps and checks the same systemd service, environment origins, redirect and
legacy boundary as before. Only missing deployment proxy/header defaults are provisioned after backup; existing values remain unchanged.
Repository secrets are available to the Pages build and the Relay job in the
`relay-rust-canary` environment; separate environment copies are not required.
An environment secret with the same name overrides the repository secret and
must be set consistently or removed. The `github-pages` deployment job does not
need separate copies. Do not use repository variables for these three addresses:
variables are not masked in public Actions logs. Each build/deploy preflight
registers `::add-mask::` for the secret values **and derived hostnames and Web/WS
origins** before they reach curl, SSH, systemd output or Web build diagnostics.
Existing logs from older runs are not retroactively redacted.
`POCKYMOE_DEV_ALLOWED_HOSTS` is an optional comma-separated environment variable
for local Vite development hosts; no deployment host is hard-coded in Vite.

Every PR runs `python3 scripts/check-production-address.py --tracked`, including
changes limited to docs. The guard compares candidate domains against a SHA-256
hash and never includes the forbidden spelling in its implementation or errors.
It checks ASCII, UTF-16, escaped dots/Unicode, and decompressed ZIP members.
The only tracked-source exception is the exact pre-existing Windows Device
Manager manifest, frozen by file hash because that product has an independent
release contract. Artifact scans have **no** exception. The runtime release
package job scans every platform binary, both setup scripts, checksums/version
files and the decompressed `remote-codex-web.zip` before uploading release assets.
Run it locally with `python3 scripts/check-production-address.py release-assets`.

The Windows Device Manager remains unchanged: its manifest supplies the initial
Relay URL for missing/invalid settings and a separate fixed destination for both
Open Web buttons. Removing the default without a replacement onboarding flow
would leave fresh/recovered installs without a usable Relay; clearing the portal
URI would also break Open Web. Existing saved Relay settings are independent of
that initial default. This exception must be handled in that product's release.

This removes the address from the current runtime release inputs, not from Git
history, existing tags/source archives, old release assets, old CI logs/artifacts,
installed copies or the configured hosted Pages output. Automatic source archives
also retain the independent Windows manifest, including for new tags. Those remain unchanged;
no history rewrite or retroactive release replacement is performed.
