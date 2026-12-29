# Device setup and upstream management

On the relay Devices page, create a device and copy its setup command: SH for
macOS and Linux, PowerShell for Windows. The command downloads `/setup.sh` or
`/setup.ps1` from the Web origin (the relay itself unless the Web UI is
[hosted separately](self-host-relay.md#separate-web-origin)) and carries the
relay URL, the device's permanent token, the Web origin and the values that bind
the device to your account key (see below). It
installs the native runtime from GitHub Releases, verifies its checksum and
version, and starts the device; see
[native installation and releases](github-runtime.md) for the details,
migration of older npm installations and updates. Existing online Supervisors
update through their management API. No shell profile is changed. The existing
database, credentials and transport identity are preserved.

The Add device window follows the command after it is shown: **Waiting for the
device to connect…**, then **Connected and protected.** with **Open device**
(see [binding](#binding-to-your-account-key) for the step in between).

### Running a setup command again

Setup can be run again on an installed computer; what it does depends on the
command and on the device's state.

| Command | The device | Result |
| --- | --- | --- |
| Same device | Not running | Starts it and waits until it is online. |
| Same device | Running and connected | Leaves it running ("Device is already running"). |
| Same device | Running, not connected, no work in progress | Restarts it and waits until it is online. With work in progress it is not restarted and setup says so. |
| Same device | Refused by the relay | Stops with the reason: the device was removed on the Devices page or its token was replaced. Copy the command again from the device's page, or add the device again. |
| Another device of the same relay (same port) | Not running, or running but not connected | Registers this computer as that device: the saved token is replaced, the database, port and local login stay, and the device restarts. Everything issued for the old device ID is dropped (see [binding](#binding-to-your-account-key)). |
| Another device of the same relay | Online as the saved device | Refused: remove the saved device on the Devices page first. A working device is never taken over by a pasted command. |
| Another relay, or another port | Any | Refused: "A different device configuration already exists; it will not be overwritten". |

Removing a device on the Devices page and adding a new one for the same computer
is therefore two steps: remove, then run the new device's command there. The
computer keeps its threads and workspaces.

A device the relay refuses reports `unauthorized` in `relayStatus` of `/healthz`
and in `pockymoe bind --status`, like `device_id_mismatch` below.

Before downloading anything, setup checks a database left at
`~/.remote-codex/relay-supervisor.sqlite` by an earlier installation. A Remote
Codex (Node) database from any earlier migration is upgraded automatically: it is
first copied to `relay-supervisor.pre-rust-0.12.sqlite`, then the missing Node
migrations and the runtime migrations run in transactions. A database that cannot
be upgraded (another schema, or a gap in its migration history) is never deleted:
setup asks on the terminal whether to move it aside as
`relay-supervisor.unusable-<time>.sqlite` and continue with an empty database.
Without a terminal it stops and asks to rerun the command with `--reset-database`
(PowerShell: `-ResetDatabase`), which moves it aside without asking. A database
another program is still writing stops setup until that program is stopped.

Upgrading a Rust installation across the history storage change also
creates a [private database backup](storage.md#upgrade-backup-and-returning-to-a-schema-42-runtime).
If the backup fails, setup stops and keeps the database in place, even
with `--reset-database`. Binding while an older Supervisor owns the device
leaves that history upgrade to the next Supervisor startup.

`setup.sh` must stay ASCII: macOS `/bin/sh` (bash 3.2) reads a UTF-8 byte right
after `$name` as part of the variable name and stops with "unbound variable".
`scripts/native-setup.test.mjs` enforces this.

Run without relay arguments, the same scripts install [local mode](local-mode.md)
instead: one computer and its network, no relay.

Supported platforms are Apple Silicon macOS, glibc Linux on ARM64/x64 and
Windows x64. macOS uses a user LaunchAgent; Linux uses a systemd user service
when available. These start with the user session. Linux machines requiring
startup before login need user lingering configured by their administrator.
Without a user service manager (including some containers), setup starts a
detached process and reports that reboot startup is unavailable.

Linux units use `WorkingDirectory=%h`: systemd resolves the service user's home.
Unlike `ExecStart` arguments and `Environment` assignments, this directive must
not contain surrounding quotes. If an older setup left a failed unit with a
quoted home path, running a **fixed launcher** with the same relay/token/port
while the device is offline regenerates the unit, reloads systemd and starts it,
preserving the saved configuration and history. An already-online device is
left running; setup does not rewrite or restart its service just for this repair.

The parser regression can be run in an isolated Linux environment with Node and
systemd installed: `POCKYMOE_TEST_SYSTEMD=1 node --test scripts/setup.test.mjs`.
It verifies generated units without starting a Supervisor or contacting a relay.

## Binding to your account key

A bound device accepts only requests signed by browsers of your account, so the
relay cannot command it ([account key trust](account-key-trust.md)). Copying a
setup command needs your password if this browser has not unlocked the account key
in the last 10 minutes, and a sign-in or verification within the last 10 minutes
for the device token. The command passes `--account-key` (`-AccountKey` in
PowerShell) and a one-time enrollment secret in the `POCKYMOE_ENROLL_SECRET`
environment variable, never as an argument; setup binds the device before
starting it, and the Supervisor does not inherit the secret. The Web refuses to
build a command from a malformed device token. When the device first connects,
the browser that copied the command finishes the enrollment by itself, as long as
the account key is still unlocked (10 minutes from the password), and the device
shows **Protected**. After that window the device is connected but refuses work
until the reader presses **Finish protection**, which asks for the password once.
The step is offered where the reader meets the device: on its card on the Devices
page, on its row's protection chip, in the Add device window and on the device's
own page in place of a bare load error
([enrollment](account-key-trust.md#enrollment)). That browser
keeps the enrollment for 7 days; after that, copy the setup command again and rerun
it on the device. On an
installed device, rerunning the same device's setup command binds the existing
installation and keeps its registration, provided the Web origin saved at
installation matches the command's.

A command for another device registers the computer as that device (see
[running a setup command again](#running-a-setup-command-again)). The device ID
is part of what the account certified, so the old certificate, grants, browser
registrations and browser-created port mappings are removed and enrollment starts
again for the new ID, in one transaction. The account must be the same: a
computer bound to another account key refuses the command until `pockymoe bind
--reset`, and a bound computer refuses a command without an account key.

Devices installed without the binding flags show **Not protected**.
**Protect all devices** on the Devices page binds them from the browser
in one step and offers **Update and protect** for older runtimes; it trusts the
relay at the moment of binding ([one-click protection](account-key-trust.md#protect-all-devices)).
**Protect this device** offers the same for one device, or **Show local bind
command**, the most secure option, a command to run on the device:

```sh
POCKYMOE_ENROLL_SECRET='<secret>' pockymoe bind --account-key '<key>' --web-origin 'https://app.example.com'
```

The PowerShell form sets `$env:POCKYMOE_ENROLL_SECRET` and removes it after the
command. `pockymoe bind --enroll-stdin` reads the secret from standard input
instead.

It writes the Supervisor database directly, needs no network access and works
whether or not the Supervisor is running. `pockymoe bind --status` prints the
device identity fingerprint and the bound account fingerprint, and `pockymoe bind --reset` (`--yes` skips the prompt)
removes the binding and every browser registration, grant and browser-created
port mapping, restoring relay trust; removed browsers stay removed if the device
is bound to the same key again. Use it before binding to a new account key after
**Start over**. A bound device that the relay greets with a different device ID
(its configuration was edited by hand) retries with backoff and reports
`device_id_mismatch` in `/healthz` and `pockymoe bind --status`; running the
setup command of the device it should be fixes that. **Remove device** in the
Web deletes the device's relay registration but leaves its local binding in
place; the next setup command run on that computer replaces both.

A device whose identity file or certificate was lost shows **Certificate
missing**. **Repair device binding** gives a new bind command; after it runs, the
browser completes enrollment and, if the device's identity changed, asks you to
confirm the reinstalled device before trusting it.

## Settings and upstreams

Open a device's Settings to manage its Supervisor, harnesses and upstreams.
Only the device owner can change these settings. Install/Update jobs keep running
when the page closes; their progress is visible when reopening Settings. The
managed install catalog includes Codex, Claude Code, Gemini CLI, Grok Build,
Cursor Agent, Google Antigravity, GitHub Copilot, OpenCode and DeepSeek Harness.
Codex and Claude also install the ACP adapter. Grok Build, Cursor Agent and Google
Antigravity install with their vendor's official script (not on Windows);
Antigravity's (`curl -fsSL https://antigravity.google/cli/install.sh | bash`)
puts `agy` in `~/.local/bin`, Pockymoe starts it as `agy acp` (with mid-turn
steering over concurrent `session/prompt`; see
[thread interaction](thread-interaction.md#mid-turn-steering-across-harnesses)),
and Update runs `agy update`. DeepSeek Harness is one npm package (`@deepseek-ai/dsh`)
with ACP and its Web console built in, so it has no separate adapter; Install and
Update use its `latest` tag, which is currently a release candidate. Updates
preserve the detected installation owner, and a global npm installation of
`@deepseek-ai/dsh` updates in place. Custom executables still need an externally
managed installation. npm installs use Node `^22.19 || >=24`; without one, the
Supervisor installs a private Node 22. Harness inventory (`GET /api/management/harnesses`)
caches CLI `--version` output in process memory by resolved executable path,
modification time and file size so repeated opens do not re-run every binary;
replacing or updating a binary changes the key automatically, and failed or
timed-out probes are suppressed briefly rather than cached as a version.

Settings → VS Code installs Microsoft's VS Code CLI from Microsoft once the owner
accepts Microsoft's licence terms, signs it in to GitHub or Microsoft, and runs
its Remote Tunnel as a child of the Supervisor; see [VS Code](vscode.md).

### Signing in to a harness

**Sign in** on a harness in Settings → Harnesses opens a guided sign-in card
backed by a terminal on that device, running the harness's own sign-in command.
The card turns recognized terminal output into direct steps: an **Open sign-in
page** button (with a copy button), a large one-time code with one-tap copy and
live expiry countdown when the CLI prints one, and a **Paste** / **Submit**
field when the CLI waits for an authorization code or redirect URL. Only `https:`
URLs on the provider's known auth hosts become the primary link button; any
unverified URL triggers a warning and stays in the raw terminal only. The live
terminal stays folded under **Details** (and opens automatically if the CLI's
output is unrecognized or prints an unverified URL). On phones, the window opens
as a full-screen sheet with 44 px tap targets.

The command comes from the device's harness catalog (`sign_in_command` in
`crates/runtime/src/acp/catalog.rs`), built from the same executable the
Supervisor launches (`CODEX_COMMAND` and friends), and runs as the Supervisor's
user in the device's home directory with the configuration home its ACP launch
passes (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `GROK_HOME`, `OPENCODE_HOME`), so the
login lands where the harness reads it. Where a CLI has a device-code or
headless flow it is used, because a browser callback on the device's own
loopback cannot be completed from another machine:

| Harness | Command | Checked against |
| --- | --- | --- |
| OpenAI Codex | `codex login --device-auth` | `codex login --help`, codex-cli 0.167.0 |
| Claude Code | `claude auth login` | `claude auth login --help`, 2.1.318 |
| Gemini CLI | `gemini` (with `NO_BROWSER=true`) | `gemini --help`, headless OAuth flow |
| GitHub Copilot CLI | `copilot login --device-code` | `copilot login --help`, 1.0.116 |
| OpenCode | `opencode auth login` | `opencode auth login --help`, 1.19.6 |
| Grok Build | `grok login --device-auth` | `grok login --help`, 1.0.92 |
| Cursor Agent | `cursor-agent login` (with `NO_OPEN_BROWSER=1`) | `cursor-agent login --help`, 2026.11.22 |
| Google Antigravity | `agy acp --login` | `agy acp --help`, 1.5.18 |

Google Antigravity stores its sign-in in the OS keyring by default on desktop
systems. Device owners can enable **Keep sign-in in a file** in Settings →
Harnesses → Google Antigravity (`PATCH /api/management/harnesses/antigravity/settings`,
off by default) so every host `agy` command Pockymoe starts (ACP sessions,
sign-in, usage checks and forks) passes `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`
and stores the OAuth token with `0600` permissions in
`~/.gemini/antigravity-cli/antigravity-oauth-token`. Because file mode does not
read the OS keyring, turning it on while signed in via keyring requires a
one-time sign-in; Pockymoe never reads or copies keyring entries. It shows where
the sign-in lives (`keyring`, `file`, `both`, or `none`) using file metadata and
`agy models`, lets persistent sandboxes mount the file read-only
([persistent sandboxes](environments.md#host-directories-and-sign-ins)), and warns (`envVarIgnored` /
`fileStorageIgnored`) if a sign-in succeeds without creating the token file.

DeepSeek Harness and a custom ACP agent have no sign-in command; they get no
button. The button shows once the command-line tool is installed and is
highlighted when the harness's last ACP check answered `auth_required`
(**Sign-in needed**).

The endpoint is `POST /api/shells/sign-in` with only `{agentId, cols, rows}`; a
command line from the client is refused. It is a terminal route, so only the
device owner reaches it (no share or grant, and never a scoped agent interface),
and it needs a device with a Web terminal (not Windows). The terminal belongs to
no thread, uses the ordinary terminal stream, and
one sign-in per harness is open at a time: a new one ends the previous. Its
output is not logged or sent anywhere but the terminal stream. When the command
exits, or the window closes and ends it, the device checks the harness again
with a prompt-free ACP session and records the result as the harness's `signIn`
job (`signedIn`, or the "Sign-in required: …" message), which Settings shows on
the harness and the window shows before it closes. A completed login of a real
account is not covered by automated tests.

The VS Code tunnel signs in through the same window and endpoint, with
`{agentId: "vscode-tunnel", provider: "github" | "microsoft"}`, running
`code tunnel user login --provider <provider>` ([VS Code](vscode.md)).
The GitHub CLI signs in the same way with `{agentId: "github-cli"}`, running
`gh auth login --web --git-protocol https` (checked against gh 2.98.0) in the
Supervisor's HOME without `GH_TOKEN` and the other gh overrides; it needs `gh`
on the device (`not_installed` otherwise). Afterwards the `github-cli` job is
`signedIn` only for a login that changed gh's accounts, not for an abandoned one. Git identity, SSH keys
and pasted tokens are in [source control](source-control.md#git-identity-keys-and-sign-in).

When an agent answers a new or resumed session with ACP's `auth_required` error
(code -32000, "Authentication required"), starting a thread or listing its models
fails with "Sign-in required: …" instead of the raw RPC error, and the new-thread
agent list marks it **Sign-in needed** and says how to sign in. For the device
owner, an agent with a sign-in command has a **Sign in** button there that opens
the same window; everyone else is told to run the command in a terminal on the
device.

Every process that may run a harness gets the managed harness, adapter and
private Node directories in front of its PATH, computed when it starts: ACP
processes and the tools they run, Pockymoe terminals, automation commands and
plugins. A first install therefore works without restarting the Supervisor,
and `codex`, `claude` and the other managed CLIs work in a Pockymoe terminal.
When an adapter exits before answering, the thread error names its exit status
and its last stderr lines (for example `env: node: No such file or directory`).

Upstream profiles support OpenAI Codex Responses, Claude Agent Messages, Gemini
GenerateContent, Grok Responses/Chat Completions, and DSH DeepSeek official /
OpenAI-compatible (Chat Completions or Responses) APIs. Profiles, keys and exact
configuration backups are stored privately on the device. The browser receives
a `hasApiKey` flag and redacted provider fragments. Activation updates provider-owned fields while preserving
MCP, skills and other settings. It retires idle ACP processes; the next turn
reloads the configuration and resumes the session. A busy harness returns a
conflict; finish or stop its current tasks before switching. Restore recovers
the previous files. CLI configuration follows the Supervisor's OS user and
native config-home overrides; two Supervisors sharing those directories share
the live CLI configuration.

Model discovery preserves per-model reasoning capabilities from upstream
`reasoningEfforts` / `reasoning_efforts` or `capabilities.reasoning_effort`
metadata. Unknown effort names are ignored; defaults must belong to the advertised
options. An explicit unsupported/empty declaration takes precedence over ACP;
only missing metadata is supplemented by a fresh, bounded-cache ACP probe.
No common effort list is assigned to every model.

For Grok, discovered options are written to both the wire model ID and its legacy
managed alias. Refreshing the directory invalidates discovery/probe caches;
changed catalogs reload an idle session before its next settings change or prompt.
Harness Check/Update/restart also invalidates caches. Active turns are not killed
by directory refresh. Explicit effort changes use ACP `session/set_config_option`
with a string value and verify the returned setting; Auto selects the model's
advertised default. Original local model settings are retained for restoration.

### Signing in to a harness

Settings shows a **Sign in** action only when the harness catalog provides a
known login command. The command runs in a device terminal with the same config
home used by the harness, so Claude Code and Codex write credentials where their
ACP launch will read them. A terminal that exits unsuccessfully is always shown
as a failed sign-in, even if an older credential is still present. The Supervisor
then performs a prompt-free harness check; both the command exit code and that
check must succeed before the job is marked **Signed in**.

The Harness row also reports whether a native account is currently available and
shows a non-secret email or account name when the harness exposes one. Tokens,
API keys and refresh credentials are never returned to the browser. If a harness
does not expose account identity, Settings shows the login state without inventing
an account name.

[Shared upstream connections](upstream-connections.md) separate saving a connection
from applying it to a harness. The same Add connection form serves settings,
harnesses, and plugins. Sync copies a remote API connection to this device;
Apply is a separate action on a locally available connection. Editing or syncing
never implicitly switches a running harness. Account discovery metadata lives on
the relay, while credentials travel only between certified devices over the
existing encrypted peer transport.

Connection tests make a small authenticated model request and may incur charges.
Claude profiles support both API-key and bearer-token authentication; imported
profiles preserve that choice and connection tests use the same header as the CLI.
They validate the API response shape, without returning upstream response bodies.
Import accepts native provider TOML/JSON or a CC Switch provider's `settingsConfig`
object, not its database or arbitrary commands. OAuth-only providers still require
their vendor login flow; an API key template does not replace OAuth authorization.

## Templates

Import first shows a preview. Apply installs missing harnesses/adapters, then
activates the profiles. A failed step stops the job and reports completed steps;
successful installations are retained and configuration backups remain available.
Jobs run within the Supervisor, so do not restart it during a template apply.
Exports omit API keys; fill these before importing on a new device.

```json
{
  "schemaVersion": 1,
  "harnesses": ["codex", "claude"],
  "profiles": [
    {
      "name": "Team Codex",
      "harness": "codex",
      "baseUrl": "https://api.example.com/v1",
      "apiKey": "REPLACE_WITH_DEVICE_KEY",
      "apiType": "responses"
    }
  ]
}
```

The model field is optional. When omitted, applying the template probes the
upstream model catalog and selects the first generative model returned. The
schema accepts one active profile per harness and fixed catalog IDs only.
It never installs imported shell commands, arbitrary package names or URLs.

## Isolated acceptance

`scripts/device-setup-live.mjs` runs on an isolated Linux machine with a supplied
candidate native binary. It creates its own HOME, relay, registry fixture and
database, fetches official Node and harness packages, exercises device-scoped
management, and stops only the processes it created. Evidence remains in its
printed temporary directory. Restart/configuration ACP tests use deterministic
fixtures; no host credentials or model quota are required.

`scripts/upstream-models-live.mjs <candidate-runtime> <grok-binary>` is an opt-in
isolated Linux regression with real Grok and a synthetic upstream. It checks
new-model capabilities, actual request effort values, Auto, directory refresh,
session restoration, upstream switching and exact native-config restoration.
Run with `TEST_GROK_API_TYPE=chat_completions` as well as the default Responses
mode. It sends requests only to its loopback fixture, not a paid model provider.

## Device rename

`PATCH /relay/devices/:deviceId` accepts `{ "name": "Work Laptop" }` for the
signed-in **owning user only**. Device/thread/workspace control grants, thread
shares and hosted membership do not confer ownership.
Non-owners receive 403, unauthenticated requests receive 401, and missing devices
receive 404. Names are trimmed, must contain 1–64 Unicode characters after trimming,
and must contain no control characters (including leading/trailing tabs/newlines).
Invalid names receive 400.

The response is the updated `RelayDeviceDto` directly (no `device` wrapper), with
the same camelCase fields and presence/hosted metadata as an entry in
`GET /relay/devices`. It does not return device credentials. This updates the
relay display name only and does not restart or reconnect a device.

## Settings navigation

Settings contains Preferences, Notifications, Harness, Upstreams, Resources,
Device, Workspace, VS Code ([Remote Tunnels](vscode.md)) and Plugins. There are no Session or Advanced sections; stale
section links fall back to the first section. The composer's model key selects
model and effort. Model menu → Harness settings retains harness plugins and the
DSH panel, including on Treer scoped surfaces. New threads get full access. The
composer's permission key changes that at any time, also during a turn, and the
new-thread form can start one thread with **Ask first**, or with
[**Auto-approve**](auto-approval.md) where the agent supports it; neither choice
becomes a default. Over the API, creation takes `approvalMode` (`yolo`, `auto` or
`guarded`) and `PATCH /api/threads/{id}/settings` takes `sandboxMode`
(`danger-full-access`, `workspace-write` or `read-only`) or `approvalMode: "auto"`. For Claude full access is its
`bypassPermissions` mode, not its own `auto` default; where Claude does not offer
bypass (root without a sandbox, or disabled in its settings), the thread keeps
Claude's mode and Pockymoe still approves each request. The thread menu has no
Session details window.

Under Settings → Harness, select a harness to maintain its installation. Host
file editing and configuration backup management are not exposed there.

Signed-in accounts use the same avatar menu in wide and phone navigation.
In the desktop client's avatar menu, the name/email header also shows Pockymoe
and the host's `shellVersion`. A ready client update adds an action to install
the offered version through the same native update flow as the rail icon. Plain
browsers and mobile hosts do not show a client version line.
